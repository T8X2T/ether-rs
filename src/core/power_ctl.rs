//! Low-level hang-proof power cut, RTC pad-hold, and deep-sleep helpers.

use esp_hal::{
    peripherals::{GPIO6, LPWR},
    rtc_cntl::{
        Rtc,
        sleep::{Ext0WakeupSource, WakeupLevel},
    },
};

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
