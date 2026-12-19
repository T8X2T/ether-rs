//! Shared bus gates and I2C recovery wrapper.

use crate::sys::bus_logic::spi2_din_timing_for_freq_khz;
use core::sync::atomic::{AtomicU32, Ordering};
use embassy_embedded_hal::shared_bus::asynch::{i2c::I2cDevice, spi::SpiDevice};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex};
use embedded_hal_async::i2c::{
    Error as I2cError, ErrorKind, ErrorType, I2c as AsyncI2c, Operation,
};
use esp_hal::{
    Async,
    gpio::Output,
    i2c::master::{Config as I2cConfig, Error as EspI2cError, I2c},
    peripherals::SPI2,
    spi::{
        Mode as SpiMode,
        master::{Config as SpiConfig, ConfigError as SpiConfigError, SpiDmaBus},
    },
    time::{Duration as HalDuration, Rate},
};
use static_cell::StaticCell;

#[derive(Clone, Copy, Debug)]
pub enum RecoverableI2cError {
    NotInitialized,
    Bus(EspI2cError),
}

impl I2cError for RecoverableI2cError {
    fn kind(&self) -> ErrorKind {
        match self {
            Self::NotInitialized => ErrorKind::Other,
            Self::Bus(err) => err.kind(),
        }
    }
}

pub struct RecoverableI2c {
    inner: Option<I2c<'static, Async>>,
    consecutive_hw_recoveries: u8,
}

impl RecoverableI2c {
    pub const fn new(i2c: I2c<'static, Async>) -> Self {
        Self {
            inner: Some(i2c),
            consecutive_hw_recoveries: 0,
        }
    }

    pub(crate) const fn is_initialized(&self) -> bool {
        self.inner.is_some()
    }

    pub(crate) const fn consecutive_hw_recoveries(&self) -> u8 {
        self.consecutive_hw_recoveries
    }

    pub(crate) fn record_hw_recovery(&mut self) {
        self.consecutive_hw_recoveries = self.consecutive_hw_recoveries.saturating_add(1);
    }

    pub(crate) fn reset_hw_recoveries(&mut self) {
        self.consecutive_hw_recoveries = 0;
    }

    pub(crate) fn take_inner(&mut self) -> Option<I2c<'static, Async>> {
        self.inner.take()
    }

    pub(crate) fn replace_inner(&mut self, i2c: Option<I2c<'static, Async>>) {
        self.inner = i2c;
    }
}

impl ErrorType for RecoverableI2c {
    type Error = RecoverableI2cError;
}

impl AsyncI2c for RecoverableI2c {
    async fn transaction(
        &mut self,
        address: u8,
        operations: &mut [Operation<'_>],
    ) -> Result<(), Self::Error> {
        match self.inner.as_mut() {
            Some(bus) => {
                let res = AsyncI2c::transaction(bus, address, operations)
                    .await
                    .map_err(RecoverableI2cError::Bus);
                if res.is_ok() {
                    self.consecutive_hw_recoveries = 0;
                }
                res
            }
            None => Err(RecoverableI2cError::NotInitialized),
        }
    }
}

pub type SharedSpiBus = Mutex<CriticalSectionRawMutex, SpiDmaBus<'static, Async>>;
pub type SharedSpiDevice =
    SpiDevice<'static, CriticalSectionRawMutex, SpiDmaBus<'static, Async>, Output<'static>>;

pub type SharedI2cBus = Mutex<CriticalSectionRawMutex, RecoverableI2c>;
pub type SharedI2cDevice = I2cDevice<'static, CriticalSectionRawMutex, RecoverableI2c>;

pub static SPI_BUS: StaticCell<SharedSpiBus> = StaticCell::new();
static CURRENT_SPI_KHZ: AtomicU32 = AtomicU32::new(0);
pub static SPI_TRANSACTION_GATE: Mutex<CriticalSectionRawMutex, ()> = Mutex::new(());
pub static I2C_BUS: StaticCell<SharedI2cBus> = StaticCell::new();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RfBand {
    Mhz315,
    Mhz433,
    Mhz868Or915,
}

/// Applies ESP32-S3 GP-SPI2 hardware input timing compensation (`SPI_DIN_MODE_REG` and
/// `SPI_DIN_NUM_REG`, TRM Section 30.8) for `khz` and synchronizes via `SPI_CMD_REG.update`.
fn apply_spi2_din_timing(khz: u32) {
    let timing = spi2_din_timing_for_freq_khz(khz);
    let regs = SPI2::regs();
    regs.din_mode().modify(|_, w| {
        // SAFETY: `timing.din_mode` is 0 or 1 (fits 2-bit fields), and the caller holds
        // `SPI_TRANSACTION_GATE` / `SPI_BUS` lock (or runs during single-owner boot init).
        unsafe {
            w.din0_mode()
                .bits(timing.din_mode)
                .din1_mode()
                .bits(timing.din_mode)
                .din2_mode()
                .bits(timing.din_mode)
                .din3_mode()
                .bits(timing.din_mode)
        }
        .timing_hclk_active()
        .bit(timing.timing_hclk_active)
    });
    regs.din_num().modify(|_, w| {
        // SAFETY: `timing.din_num` is 0 (fits 2-bit fields) under exclusive SPI2 bus ownership.
        unsafe {
            w.din0_num()
                .bits(timing.din_num)
                .din1_num()
                .bits(timing.din_num)
                .din2_num()
                .bits(timing.din_num)
                .din3_num()
                .bits(timing.din_num)
        }
    });
    regs.cmd().modify(|_, w| w.update().set_bit());
    for _ in 0..1024 {
        if regs.cmd().read().update().bit_is_clear() {
            break;
        }
    }
}

pub fn init_spi_freq_cache(khz: u32) {
    apply_spi2_din_timing(khz);
    CURRENT_SPI_KHZ.store(khz, Ordering::Relaxed);
}

/// Reconfigure the shared SPI2 clock while the caller holds `SPI_TRANSACTION_GATE`.
/// All CS lines are deasserted (HIGH) between `SpiDevice` transactions.
pub async fn set_spi_freq_khz(
    bus_mutex: &'static SharedSpiBus,
    khz: u32,
) -> Result<(), SpiConfigError> {
    if CURRENT_SPI_KHZ.load(Ordering::Relaxed) == khz {
        return Ok(());
    }
    let mut bus = bus_mutex.lock().await;
    let cfg = SpiConfig::default()
        .with_frequency(Rate::from_khz(khz))
        .with_mode(SpiMode::_0);
    bus.apply_config(&cfg)?;
    apply_spi2_din_timing(khz);
    CURRENT_SPI_KHZ.store(khz, Ordering::Relaxed);
    Ok(())
}

pub fn default_i2c_config() -> I2cConfig {
    use esp_hal::i2c::master::{BusTimeout, FsmTimeout, SoftwareTimeout};

    I2cConfig::default()
        .with_frequency(Rate::from_khz(100))
        .with_timeout(BusTimeout::Maximum)
        .with_software_timeout(SoftwareTimeout::Transaction(HalDuration::from_millis(50)))
        .with_scl_st_timeout(FsmTimeout::new_const::<23>())
        .with_scl_main_st_timeout(FsmTimeout::new_const::<23>())
}
