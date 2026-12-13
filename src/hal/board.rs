//! Shared SPI2/I2C0 bus helpers and active-board re-exports.

use core::sync::atomic::{AtomicU32, Ordering};
use embassy_embedded_hal::shared_bus::asynch::{i2c::I2cDevice, spi::SpiDevice};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex};
use embassy_time::Timer;
use esp_hal::{
    Async,
    gpio::{DriveMode, Flex, Output, OutputConfig},
    i2c::master::{BusTimeout, Config as I2cConfig, FsmTimeout, I2c, SoftwareTimeout},
    peripherals::{GPIO8, GPIO18, I2C0},
    spi::{
        Mode as SpiMode,
        master::{Config as SpiConfig, SpiDmaBus},
    },
    time::{Duration as HalDuration, Rate},
};
use static_cell::StaticCell;

pub use crate::boards::active::*;

pub type SharedSpiBus = Mutex<CriticalSectionRawMutex, SpiDmaBus<'static, Async>>;
pub type SharedSpiDevice =
    SpiDevice<'static, CriticalSectionRawMutex, SpiDmaBus<'static, Async>, Output<'static>>;

pub type SharedI2cBus = Mutex<CriticalSectionRawMutex, I2c<'static, Async>>;
pub type SharedI2cDevice = I2cDevice<'static, CriticalSectionRawMutex, I2c<'static, Async>>;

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
pub async fn set_spi_freq_khz(bus_mutex: &'static SharedSpiBus, khz: u32) {
    if CURRENT_SPI_KHZ.load(Ordering::Relaxed) == khz {
        return;
    }
    let mut bus = bus_mutex.lock().await;
    let cfg = SpiConfig::default()
        .with_frequency(Rate::from_khz(khz))
        .with_mode(SpiMode::_0);
    if bus.apply_config(&cfg).is_ok() {
        CURRENT_SPI_KHZ.store(khz, Ordering::Relaxed);
    }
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
/// Locks `i2c_bus`, drops the old driver first, clocks 9 SCL pulses + STOP on GPIO8/GPIO18,
/// and re-initializes I2C0 in-place via a cancel-safe drop guard.
pub async fn recover_i2c0_runtime(i2c_bus: &'static SharedI2cBus) {
    struct ReinitGuard(*mut I2c<'static, Async>);
    impl Drop for ReinitGuard {
        fn drop(&mut self) {
            // SAFETY: `self.0` was dropped in-place before recovery while holding `I2C_BUS`;
            // `write` initializes the slot without invoking `Drop` on the uninitialized target,
            // guaranteeing `*guard` is valid even if the recovery future were cancelled.
            let sda = unsafe { GPIO8::steal() };
            let scl = unsafe { GPIO18::steal() };
            if let Ok(reinit) = I2c::new(unsafe { I2C0::steal() }, default_i2c_config()) {
                unsafe {
                    self.0.write(reinit.with_sda(sda).with_scl(scl).into_async());
                }
            }
        }
    }

    let mut guard = i2c_bus.lock().await;
    let slot: *mut I2c<'static, Async> = &mut *guard;
    // SAFETY: Exclusive `I2C_BUS` lock is held; drop old `I2c` BEFORE bit-banging GPIO8/GPIO18
    // and re-creating `I2C0` so `I2c::drop` cannot clobber the freshly configured peripheral.
    unsafe {
        slot.drop_in_place();
    }
    let _reinit = ReinitGuard(slot);
    let mut sda = unsafe { GPIO8::steal() };
    let mut scl = unsafe { GPIO18::steal() };
    recover_i2c_bus(&mut sda, &mut scl).await;
}
