//! Shared SPI2/I2C0 bus helpers and active-board re-exports.

use core::sync::atomic::{AtomicU32, Ordering};
use embassy_embedded_hal::shared_bus::asynch::{i2c::I2cDevice, spi::SpiDevice};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex};
use embassy_time::Timer;
use embedded_hal_async::i2c::{Error as I2cError, ErrorKind, ErrorType, I2c as AsyncI2c, Operation};
use esp_hal::{
    Async,
    gpio::{DriveMode, Flex, Output, OutputConfig},
    i2c::master::{
        BusTimeout, Config as I2cConfig, Error as EspI2cError, FsmTimeout, I2c, SoftwareTimeout,
    },
    peripherals::{GPIO8, GPIO18, I2C0},
    spi::{
        Mode as SpiMode,
        master::{Config as SpiConfig, ConfigError as SpiConfigError, SpiDmaBus},
    },
    time::{Duration as HalDuration, Rate},
};
use static_cell::StaticCell;

pub use crate::boards::active::*;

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

pub struct RecoverableI2c(Option<I2c<'static, Async>>);

impl RecoverableI2c {
    pub const fn new(i2c: I2c<'static, Async>) -> Self {
        Self(Some(i2c))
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
        match self.0.as_mut() {
            Some(bus) => AsyncI2c::transaction(bus, address, operations)
                .await
                .map_err(RecoverableI2cError::Bus),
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

pub fn init_spi_freq_cache(khz: u32) {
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
    CURRENT_SPI_KHZ.store(khz, Ordering::Relaxed);
    Ok(())
}

pub fn default_i2c_config() -> I2cConfig {
    I2cConfig::default()
        .with_frequency(Rate::from_khz(100))
        .with_timeout(BusTimeout::Maximum)
        .with_software_timeout(SoftwareTimeout::Transaction(HalDuration::from_millis(50)))
        .with_scl_st_timeout(FsmTimeout::new_const::<23>())
        .with_scl_main_st_timeout(FsmTimeout::new_const::<23>())
}

pub async fn recover_i2c_bus(sda_pin: &mut GPIO8<'static>, scl_pin: &mut GPIO18<'static>) {
    let od_cfg = OutputConfig::default().with_drive_mode(DriveMode::OpenDrain);
    let mut sda = Flex::new(sda_pin.reborrow());
    let mut scl = Flex::new(scl_pin.reborrow());
    sda.apply_output_config(&od_cfg);
    scl.apply_output_config(&od_cfg);
    sda.set_output_enable(true);
    scl.set_output_enable(true);
    sda.set_input_enable(true);
    scl.set_input_enable(true);

    sda.set_high();
    scl.set_high();
    Timer::after_micros(5).await;

    for _ in 0..9 {
        if sda.is_high() {
            break;
        }
        scl.set_low();
        Timer::after_micros(5).await;
        scl.set_high();
        Timer::after_micros(5).await;
    }

    sda.set_low();
    Timer::after_micros(5).await;
    scl.set_high();
    Timer::after_micros(5).await;
    sda.set_high();
    Timer::after_micros(5).await;
}

/// Runtime I2C0 stuck-bus recovery matching Bruce's `checkAndRecoverSysI2CBus()`.
/// Locks `i2c_bus`, drops the old driver (`None`), clocks 9 SCL pulses + STOP on GPIO8/GPIO18,
/// and re-initializes I2C0 via a cancel-safe drop guard (leaving `None` cleanly on failure).
pub async fn recover_i2c0_runtime(i2c_bus: &'static SharedI2cBus) {
    struct ReinitGuard<'a>(&'a mut Option<I2c<'static, Async>>);
    impl Drop for ReinitGuard<'_> {
        fn drop(&mut self) {
            let sda = unsafe { GPIO8::steal() };
            let scl = unsafe { GPIO18::steal() };
            if let Ok(reinit) = I2c::new(unsafe { I2C0::steal() }, default_i2c_config()) {
                *self.0 = Some(reinit.with_sda(sda).with_scl(scl).into_async());
            }
        }
    }

    let mut guard = i2c_bus.lock().await;
    // Drop old `I2c` BEFORE bit-banging GPIO8/GPIO18 so `I2c::drop` cannot clobber recovery.
    guard.0 = None;
    let _reinit = ReinitGuard(&mut guard.0);
    let mut sda = unsafe { GPIO8::steal() };
    let mut scl = unsafe { GPIO18::steal() };
    recover_i2c_bus(&mut sda, &mut scl).await;
}
