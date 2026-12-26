//! Low-level hang-proof power cut, RTC pad-hold, peripheral rail gating, and deep-sleep helpers.

use super::rail_logic::{PeripheralRailState, RAIL_STABILIZE_MS, RailConsumer, RailTransition};
use core::{
    cell::RefCell,
    sync::atomic::{AtomicBool, Ordering},
};
use embassy_sync::blocking_mutex::{Mutex as BlockingMutex, raw::CriticalSectionRawMutex};
use esp_hal::{
    peripherals::{GPIO6, LPWR},
    rtc_cntl::{
        Rtc,
        sleep::{Ext0WakeupSource, WakeupLevel},
    },
};

/// Ref-counted state of active consumers (`Led`, `Ir`, `Audio`) on `U2 (VCC3V3 / GPIO15)`.
static PERIPHERAL_RAIL: BlockingMutex<CriticalSectionRawMutex, RefCell<PeripheralRailState>> =
    BlockingMutex::new(RefCell::new(PeripheralRailState::new()));

/// Opt-in guard for runtime `GPIO15` (`U2 / VCC3V3`) idle shutoff.
///
/// Kept `false` by default because `src/main.rs` documents that cutting `GPIO15` while I2C0
/// peripherals are active can risk SDA/SCL ESD-diode clamping on some board revisions, and
/// `PowerHold` keeps `GPIO15` HIGH during normal operation. Call `set_peripheral_rail_gating(true)`
/// to enable dynamic idle shutoff; `ShutdownMode::PowerOff` and Deep Sleep always cut `GPIO15`
/// unconditionally via [`power_cut_immediate`].
static PERIPHERAL_RAIL_GATING_ENABLED: AtomicBool = AtomicBool::new(false);

/// Enables or disables dynamic runtime `GPIO15` (`VCC3V3`) idle shutoff.
#[allow(dead_code)]
pub fn set_peripheral_rail_gating(enabled: bool) {
    PERIPHERAL_RAIL_GATING_ENABLED.store(enabled, Ordering::Release);
    #[cfg(feature = "has-power-hold")]
    {
        let should_be_high =
            !enabled || PERIPHERAL_RAIL.lock(|cell| cell.borrow().is_enabled());
        drive_peripheral_rail_pin(should_be_high);
    }
}

/// Returns whether dynamic runtime `GPIO15` (`VCC3V3`) idle shutoff is currently enabled.
#[allow(dead_code)]
pub fn is_peripheral_rail_gating_enabled() -> bool {
    PERIPHERAL_RAIL_GATING_ENABLED.load(Ordering::Acquire)
}

#[cfg(feature = "has-power-hold")]
fn drive_peripheral_rail_pin(high: bool) {
    use esp_hal::{
        gpio::{Level, Output, OutputConfig},
        peripherals::GPIO15,
    };
    let level = if high { Level::High } else { Level::Low };
    // SAFETY: `GPIO15` is configured once as a push-pull output during `initialize_board`;
    // all runtime level transitions are serialized under `PERIPHERAL_RAIL` or terminal shutdown.
    let mut pwr = Output::new(unsafe { GPIO15::steal() }, level, OutputConfig::default());
    if high {
        pwr.set_high();
    } else {
        pwr.set_low();
    }
}

/// Acquires the `VCC3V3` peripheral rail for `consumer`.
///
/// When dynamic rail gating is enabled and the rail transitions `OFF -> ON`, drives `GPIO15`
/// HIGH and waits [`RAIL_STABILIZE_MS`] so `U2 (ME6217)` settles before LED/IR/Audio TX.
#[allow(dead_code)]
pub async fn peripheral_rail_acquire(consumer: RailConsumer) {
    let trans = PERIPHERAL_RAIL.lock(|cell| cell.borrow_mut().acquire(consumer));
    if trans == RailTransition::PowerOn && PERIPHERAL_RAIL_GATING_ENABLED.load(Ordering::Acquire) {
        #[cfg(feature = "has-power-hold")]
        drive_peripheral_rail_pin(true);
        embassy_time::Timer::after(embassy_time::Duration::from_millis(RAIL_STABILIZE_MS)).await;
    }
}

/// Releases the `VCC3V3` peripheral rail for `consumer`.
///
/// When dynamic rail gating is enabled and the last active consumer releases, drives `GPIO15` LOW.
#[allow(dead_code)]
pub fn peripheral_rail_release(consumer: RailConsumer) {
    let trans = PERIPHERAL_RAIL.lock(|cell| cell.borrow_mut().release(consumer));
    if trans == RailTransition::PowerOff && PERIPHERAL_RAIL_GATING_ENABLED.load(Ordering::Acquire)
    {
        #[cfg(feature = "has-power-hold")]
        drive_peripheral_rail_pin(false);
    }
}

/// Releases ESP32-S3 RTC pad hold on `GPIO15` (`PWR_EN`) and `GPIO21` (`BL_EN`) early at boot
/// (after Deep Sleep wakeup) so `initialize_board` can drive the peripheral rail and backlight.
pub fn release_deep_sleep_pin_holds() {
    #[cfg(feature = "has-power-hold")]
    {
        use esp_hal::{
            gpio::RtcPin as _,
            peripherals::{GPIO15, GPIO21},
        };
        // SAFETY: Invoked once at early boot before `initialize_board` owns GPIO15/GPIO21.
        unsafe { GPIO15::steal() }.rtcio_pad_hold(false);
        unsafe { GPIO21::steal() }.rtcio_pad_hold(false);
    }
}

/// Immediately cuts display backlight (`GPIO21` LOW >= 3.5 ms for AW9364 shutdown) and board power
/// latch (`GPIO15` LOW), then enables ESP32-S3 RTC pad hold on both pins so neither rail nor
/// backlight can float HIGH when the digital GPIO domain powers down in Deep Sleep.
/// Safe to invoke directly from `Priority2` even if Thread-Mode tasks are frozen.
pub fn power_cut_immediate() {
    PERIPHERAL_RAIL.lock(|cell| {
        let _ = cell.borrow_mut().force_off();
    });
    #[cfg(feature = "has-power-hold")]
    {
        use esp_hal::{
            gpio::{Level, Output, OutputConfig, RtcPin as _},
            peripherals::{GPIO15, GPIO21},
        };
        // SAFETY: One-way terminal shutdown path; drives BL_EN and PWR_EN LOW, waits for AW9364
        // >= 3 ms hardware shutdown, and latches RTC pad hold across Deep Sleep.
        let _bl = Output::new(unsafe { GPIO21::steal() }, Level::Low, OutputConfig::default());
        let _pwr = Output::new(unsafe { GPIO15::steal() }, Level::Low, OutputConfig::default());
        esp_hal::delay::Delay::new().delay_micros(crate::hal::display::AW9364_SHUTDOWN_US);
        unsafe { GPIO21::steal() }.rtcio_pad_hold(true);
        unsafe { GPIO15::steal() }.rtcio_pad_hold(true);
    }
}

/// Shared terminal deep-sleep entry with EXT0 wakeup on `BK_BTN` (`GPIO6` LOW).
/// Caller must ensure `EncoderInputs` (`GPIO6`) has been dropped before calling.
pub fn enter_deep_sleep_rtc(lpwr: LPWR<'static>) -> ! {
    let mut rtc = Rtc::new(lpwr);
    // SAFETY: Caller dropped `EncoderInputs` before invoking this terminal deep-sleep entry,
    // so `GPIO6` has no active owners when configured as the EXT0 wakeup source.
    let ext0 = Ext0WakeupSource::new(unsafe { GPIO6::steal() }, WakeupLevel::Low);
    rtc.sleep_deep(&[&ext0]);
}
