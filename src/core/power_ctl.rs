//! Low-level hang-proof power cut and RTC deep-sleep helpers.

use esp_hal::{
    peripherals::{GPIO6, LPWR},
    rtc_cntl::{
        Rtc,
        sleep::{Ext0WakeupSource, WakeupLevel},
    },
};

/// Immediately cuts display backlight (`GPIO21` LOW) and board power latch (`GPIO15` LOW).
/// Safe to invoke directly from `Priority2` even if Thread-Mode tasks are frozen.
pub fn power_cut_immediate() {
    #[cfg(feature = "has-power-hold")]
    {
        use esp_hal::{
            gpio::{Level, Output, OutputConfig},
            peripherals::{GPIO15, GPIO21},
        };
        // SAFETY: One-way terminal shutdown path; drives TFT_BL and BOARD_PWR_EN LOW directly.
        let _bl = Output::new(unsafe { GPIO21::steal() }, Level::Low, OutputConfig::default());
        let _pwr = Output::new(unsafe { GPIO15::steal() }, Level::Low, OutputConfig::default());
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
