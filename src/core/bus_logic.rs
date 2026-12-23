//! Pure, host-testable bus/RPC/backoff and RMT-borrow state machine transitions.

/// Bounded backoff (ms) applied after consecutive SPI2/SD RPC timeouts so a
/// stalled or removed card cannot cause tight retry livelock on the executor.
pub const fn bus_timeout_backoff_ms(consecutive_timeouts: u8) -> u64 {
    match consecutive_timeouts {
        0 => 0,
        1 => 10,
        2 => 25,
        3 => 50,
        _ => 100,
    }
}

/// Bounded backoff (in 2-second WDT ticks) applied after repeated I2C0 bus
/// recovery cycles (`2s -> 4s -> 8s -> 16s -> 30s` cap) while still keeping
/// `wdt0` fed every 2 seconds.
pub const fn i2c_recovery_backoff_ticks(consecutive_recoveries: u8) -> u8 {
    match consecutive_recoveries {
        0 => 0,
        1 => 1,
        2 => 2,
        3 => 4,
        4 => 8,
        _ => 15,
    }
}

/// Matches a tagged RPC response against the caller's expected monotonic `req_id`.
/// Returns `None` for late/stale responses from earlier timed-out requests.
#[inline]
pub fn match_rpc_response<T>(expected_req_id: u32, incoming_req_id: u32, payload: T) -> Option<T> {
    if incoming_req_id == expected_req_id {
        Some(payload)
    } else {
        None
    }
}

/// Gate predicate for SD RPC callers:
/// - All SD RPC is blocked while `quiescing == true` (entering deep sleep / shutdown).
/// - WebUI SD RPC is also blocked while `msc_active == true` (USB MSC owns SD access).
#[inline]
pub const fn sd_rpc_allowed(quiescing: bool, msc_active: bool, is_webui: bool) -> bool {
    !quiescing && !(is_webui && msc_active)
}

/// Shared state machine for race-free borrowing of RMT `CH0` from `rgb_led_task`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RmtBorrowState {
    Idle,
    Requested,
    Granted,
}

impl RmtBorrowState {
    /// Borrower publishes a new borrow request.
    pub fn begin_request(&mut self) {
        *self = Self::Requested;
    }

    /// `rgb_led_task` grants CH0 iff a request is currently active.
    pub fn try_grant(&mut self) -> bool {
        if *self == Self::Requested {
            *self = Self::Granted;
            true
        } else {
            false
        }
    }

    /// Borrower times out or aborts: resets to `Idle` and returns whether CH0 had
    /// already been granted (so the caller knows to wait briefly and return it).
    pub fn cancel_or_timeout(&mut self) -> bool {
        let was_granted = *self == Self::Granted;
        *self = Self::Idle;
        was_granted
    }

    /// Borrower returns CH0 to `rgb_led_task`.
    pub fn release(&mut self) {
        *self = Self::Idle;
    }
}

/// Pure state machine modeling `AUDIO_DISPLAY_LOCK` / `AUDIO_SPEAKER_ACTIVE` / `DISPLAY_REINIT_NEEDED`.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioDisplayMuxState {
    speaker_active: bool,
    display_reinit_pending: bool,
}

#[cfg(test)]
impl AudioDisplayMuxState {
    pub const fn new() -> Self {
        Self {
            speaker_active: false,
            display_reinit_pending: false,
        }
    }

    pub fn begin_speaker(&mut self) {
        self.speaker_active = true;
    }

    pub fn end_speaker(&mut self) {
        self.speaker_active = false;
        self.display_reinit_pending = true;
    }

    pub const fn can_render_display(&self) -> bool {
        !self.speaker_active
    }

    pub fn consume_display_reinit(&mut self) -> bool {
        let was_pending = self.display_reinit_pending;
        self.display_reinit_pending = false;
        was_pending
    }
}

/// Pure idle screen dimmer/off stage calculator (`0 = active`, `1 = dim`, `2 = off`).
pub const fn next_idle_stage(current_stage: u8, elapsed_secs: u64, timeout_secs: u64) -> u8 {
    if timeout_secs == 0 {
        return 0;
    }
    let dim_secs = if timeout_secs / 2 > 5 {
        timeout_secs / 2
    } else {
        5
    };
    if elapsed_secs >= timeout_secs {
        2
    } else if elapsed_secs >= dim_secs && current_stage < 1 {
        1
    } else {
        current_stage
    }
}

/// Monotonic sequence matcher for sleep quiescing (`SLEEP_QUIESCE_SEQ` vs `*_SLEEP_DONE`).
#[inline]
pub const fn sleep_quiesce_acked(expected_seq: u32, acked_seq: u32) -> bool {
    expected_seq != 0 && acked_seq == expected_seq
}

/// Converts a raw 8-bit ESP32-S3 TSENS ADC reading (default DAC offset = 0, range -10..80 °C,
/// TRM Section 39.4) into Celsius: `0.4386 * raw - 20.52`.
#[inline]
pub fn tsens_raw_to_celsius(raw: u8) -> f32 {
    (raw as f32) * 0.4386 - 20.52
}

/// Converts a Celsius float reading from the ESP32-S3 TSENS peripheral to clamped decidegrees
/// (`°C * 10`, range `-400..=1250` matching TRM Ch. 39.4 `-40 °C` to `125 °C`).
/// Returns `None` for non-finite inputs (`NaN`, `±Inf`).
#[inline]
pub fn celsius_to_decidegrees(celsius: f32) -> Option<i16> {
    if !celsius.is_finite() {
        return None;
    }
    let clamped = celsius.clamp(-40.0, 125.0);
    let scaled = clamped * 10.0;
    let rounded = if scaled >= 0.0 {
        (scaled + 0.5) as i16
    } else {
        (scaled - 0.5) as i16
    };
    Some(rounded.clamp(-400, 1250))
}

/// Formats an optional SoC temperature in decidegrees Celsius (e.g. `Some(425)` -> `"42.5C"`,
/// `Some(-5)` -> `"-0.5C"`, `None` -> `fallback` such as `"--.-C"` or `"n/a"`).
pub fn format_soc_temp_c(temp_c_x10: Option<i16>, fallback: &str) -> heapless::String<12> {
    use core::fmt::Write as _;
    let mut out: heapless::String<12> = heapless::String::new();
    match temp_c_x10 {
        Some(v) => {
            let sign = if v < 0 { "-" } else { "" };
            let abs = v.unsigned_abs();
            let _ = write!(out, "{}{}.{}C", sign, abs / 10, abs % 10);
        }
        None => {
            let _ = out.push_str(fallback);
        }
    }
    out
}

/// Hardware 4-bit maximum threshold for `I2C_FILTER_CFG_REG` (`scl_filter_thres` / `sda_filter_thres`).
pub const I2C_FILTER_MAX_THRES: u8 = 15;
/// Default ESP32-S3 I2C0 glitch filter threshold (~87.5 ns at 80 MHz APB, well below 100/400 kHz pulses).
pub const I2C_DEFAULT_FILTER_THRES: u8 = 7;
/// Standard 9-clock SCL reset pulse count to release a slave holding SDA low (TRM Ch. 27.4.4).
pub const I2C_DEFAULT_SCL_PULSE_COUNT: u8 = 9;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct I2cFilterSetting {
    pub thres: u8,
    pub enabled: bool,
}

/// Clamps a requested I2C hardware noise filter threshold into the 4-bit hardware limit (`0..=15`)
/// and derives the corresponding enable flag (`0` disables filtering; `1..=15` enables it).
#[inline]
pub const fn clamp_i2c_filter_setting(thres: u8) -> I2cFilterSetting {
    if thres == 0 {
        I2cFilterSetting {
            thres: 0,
            enabled: false,
        }
    } else if thres > I2C_FILTER_MAX_THRES {
        I2cFilterSetting {
            thres: I2C_FILTER_MAX_THRES,
            enabled: true,
        }
    } else {
        I2cFilterSetting {
            thres,
            enabled: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum I2cRecoveryAction {
    /// Non-destructive hardware idle SCL pulse (`I2C_SCL_SP_CONF_REG`).
    HwSclPulse,
    /// Full GPIO bit-bang bus clear + I2C0 peripheral teardown/re-init.
    BitBangRebuild,
}

/// Selects the initial I2C recovery strategy: first attempt uses non-destructive hardware SCL
/// pulses when the peripheral is initialized; repeated failures without an intervening healthy
/// transaction (or an uninitialized bus) escalate to GPIO bit-bang + peripheral rebuild.
#[inline]
pub const fn select_i2c_recovery_action(
    bus_initialized: bool,
    consecutive_hw_recoveries: u8,
) -> I2cRecoveryAction {
    if bus_initialized && consecutive_hw_recoveries == 0 {
        I2cRecoveryAction::HwSclPulse
    } else {
        I2cRecoveryAction::BitBangRebuild
    }
}

/// Decides whether to escalate to `BitBangRebuild` after a hardware SCL pulse attempt.
#[inline]
pub const fn escalate_after_hw_scl_pulse(pulse_completed: bool, bus_busy: bool) -> I2cRecoveryAction {
    if pulse_completed && !bus_busy {
        I2cRecoveryAction::HwSclPulse
    } else {
        I2cRecoveryAction::BitBangRebuild
    }
}

/// ESP32-S3 RMT RX glitch filter clock (`APB_CLK` = 80 MHz, TRM Section 37.3.5.3).
pub const RMT_FILTER_CLK_HZ: u32 = 80_000_000;
/// Maximum 8-bit `RMT_RX_FILTER_THRES_CHn` register value (`255` APB ticks = 3,187 ns at 80 MHz).
pub const RMT_FILTER_MAX_TICKS: u8 = u8::MAX;

/// Converts a desired RMT RX hardware glitch filter width (nanoseconds) into `APB_CLK` ticks,
/// clamped to the 8-bit hardware register range `0..=255` (TRM Section 37.3.5.3).
#[inline]
pub const fn compute_rmt_filter_threshold_ticks(apb_clk_hz: u32, glitch_ns: u32) -> u8 {
    if apb_clk_hz == 0 || glitch_ns == 0 {
        return 0;
    }
    let ticks = ((glitch_ns as u64).saturating_mul(apb_clk_hz as u64)) / 1_000_000_000;
    if ticks > RMT_FILTER_MAX_TICKS as u64 {
        RMT_FILTER_MAX_TICKS
    } else {
        ticks as u8
    }
}

/// Converts a desired RMT RX hardware glitch filter width (microseconds) into `APB_CLK` ticks,
/// clamped to `0..=255`.
#[cfg(test)]
#[inline]
pub const fn compute_rmt_filter_threshold_us(apb_clk_hz: u32, glitch_us: u32) -> u8 {
    compute_rmt_filter_threshold_ticks(apb_clk_hz, glitch_us.saturating_mul(1_000))
}

/// Returns the effective hardware glitch rejection width in nanoseconds for `ticks` APB cycles.
#[cfg(test)]
#[inline]
pub const fn rmt_filter_ticks_to_ns(apb_clk_hz: u32, ticks: u8) -> u32 {
    if apb_clk_hz == 0 {
        return 0;
    }
    (((ticks as u64) * 1_000_000_000) / (apb_clk_hz as u64)) as u32
}

/// Validates that two ESP32-S3 RMT RX channel block allocations (`4..8`) are non-empty,
/// stay within the 4 RX blocks (`4..=7`), and do not overlap.
#[inline]
pub const fn rmt_rx_blocks_disjoint(ch_a: u8, mem_a: u8, ch_b: u8, mem_b: u8) -> bool {
    if mem_a == 0 || mem_b == 0 || ch_a < 4 || ch_b < 4 {
        return false;
    }
    let end_a = ch_a.saturating_add(mem_a);
    let end_b = ch_b.saturating_add(mem_b);
    if end_a > 8 || end_b > 8 {
        return false;
    }
    end_a <= ch_b || end_b <= ch_a
}

// Compile-time guarantee that IR RX (CH4, 2 blocks) and Sub-GHz RX (CH6, 2 blocks) never overlap.
const _: () = assert!(rmt_rx_blocks_disjoint(4, 2, 6, 2));

/// ESP32-S3 GP-SPI2 input timing compensation settings (`SPI_DIN_MODE_REG` / `SPI_DIN_NUM_REG`,
/// TRM Section 30.8) for GPIO-Matrix-routed full-duplex SPI clocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpiDinTiming {
    /// 2-bit `dinN_mode`: `0` = no delay, `1` = delayed by posedge of `clk_apb`.
    pub din_mode: u8,
    /// 2-bit `dinN_num`: `0` = 1 APB cycle delay (12.5 ns at 80 MHz).
    pub din_num: u8,
    /// `timing_hclk_active` bit in `SPI_DIN_MODE_REG`.
    pub timing_hclk_active: bool,
}

/// Frequency threshold (kHz) above which GP-SPI2 GPIO-matrix MISO input compensation is enabled.
pub const SPI2_TIMING_COMP_THRESHOLD_KHZ: u32 = 20_000;

/// Adaptive SD data clock fallback ladder (kHz) used by Dedicated USB MSC: `24 -> 20 -> 16 MHz`.
pub const SD_DATA_FREQ_LADDER_KHZ: [u32; 3] = [24_000, 20_000, 16_000];

/// Adaptive SD data clock fallback ladder (kHz) used by Main Menu storage: `20 -> 16 MHz`.
pub const MAIN_MENU_SD_FREQ_LADDER_KHZ: [u32; 2] = [20_000, 16_000];

/// Returns the TRM Section 30.8 GP-SPI2 input timing compensation profile for `freq_khz`:
/// - `< 20 MHz`: compensation disabled (standard sampling for 400 kHz SD init, 4 MHz CC1101, 16 MHz SD).
/// - `>= 20 MHz`: 1 APB posedge cycle delay (`din_mode = 1`, `din_num = 0`, `timing_hclk_active = true`).
#[inline]
pub const fn spi2_din_timing_for_freq_khz(freq_khz: u32) -> SpiDinTiming {
    if freq_khz >= SPI2_TIMING_COMP_THRESHOLD_KHZ {
        SpiDinTiming {
            din_mode: 1,
            din_num: 0,
            timing_hclk_active: true,
        }
    } else {
        SpiDinTiming {
            din_mode: 0,
            din_num: 0,
            timing_hclk_active: false,
        }
    }
}

/// Steps down a descending SD data clock ladder (kHz) to the next strictly slower candidate,
/// returning `None` once at or below the floor frequency.
#[inline]
pub const fn next_fallback_sd_freq_from_ladder(ladder: &[u32], current_khz: u32) -> Option<u32> {
    let mut i = 0;
    while i < ladder.len() {
        if ladder[i] < current_khz {
            return Some(ladder[i]);
        }
        i += 1;
    }
    None
}

/// Steps down the Dedicated USB MSC SD data clock ladder (`24_000 -> 20_000 -> 16_000 -> None`)
/// when a high-speed self-test fails on a marginal SD card.
#[inline]
pub const fn next_fallback_sd_freq_khz(current_khz: u32) -> Option<u32> {
    next_fallback_sd_freq_from_ladder(&SD_DATA_FREQ_LADDER_KHZ, current_khz)
}

/// Steps down the Main Menu SD data clock ladder (`20_000 -> 16_000 -> None`) when a high-speed
/// mount probe fails on a marginal SD card.
#[inline]
pub const fn next_fallback_main_menu_sd_freq_khz(current_khz: u32) -> Option<u32> {
    next_fallback_sd_freq_from_ladder(&MAIN_MENU_SD_FREQ_LADDER_KHZ, current_khz)
}

/// Decides whether Dedicated USB MSC should step down to a slower SD clock after a self-test pass.
/// Steps down on any read failure, or on an invalid MBR signature (`!mbr_ok`) while a slower
/// fallback frequency remains (catching MISO bit-shift corruption at 24/20 MHz while still allowing
/// genuinely unformatted cards to mount at the 16 MHz floor).
#[inline]
pub const fn should_step_down_sd_freq(read_ok: bool, mbr_ok: bool, current_khz: u32) -> Option<u32> {
    if read_ok && mbr_ok {
        None
    } else {
        next_fallback_sd_freq_khz(current_khz)
    }
}

/// Decides whether Main Menu storage should step down from `20 MHz` to `16 MHz` after its LBA 0
/// mount probe. Steps down on any read failure or invalid MBR signature while above the `16 MHz`
/// floor, and accepts genuinely unformatted cards at `16 MHz`.
#[inline]
pub const fn should_step_down_main_menu_sd_freq(
    read_ok: bool,
    mbr_ok: bool,
    current_khz: u32,
) -> Option<u32> {
    if read_ok && mbr_ok {
        None
    } else {
        next_fallback_main_menu_sd_freq_khz(current_khz)
    }
}

/// Minimum battery voltage delta (mV) required to trigger a status-bar redraw when SoC and
/// charging state are unchanged, preventing FastCharging ADC jitter from flickering the header.
pub const BATTERY_STATUS_MV_DEADBAND: u16 = 20;

/// Returns `true` when the top status-bar battery display should be updated and redrawn.
#[inline]
pub const fn should_update_status_battery(
    prev_soc: u8,
    prev_mv: u16,
    prev_charging: bool,
    new_soc: u8,
    new_mv: u16,
    new_charging: bool,
) -> bool {
    new_soc != prev_soc
        || new_charging != prev_charging
        || prev_mv.abs_diff(new_mv) >= BATTERY_STATUS_MV_DEADBAND
}

/// Core 1 (`APP_CPU`) thread-mode executor stack size in bytes (16-byte aligned; async tasks live
/// in the shared Embassy arena and large buffers live in `.bss`, so 5 KiB is ample for polling frames).
pub const CORE1_STACK_BYTES: usize = 12288;
const _: () = assert!(CORE1_STACK_BYTES.is_multiple_of(16));

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoreAffinity {
    Core0Pro,
    Core1App,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirmwareTask {
    Input,
    Rf,
    Wifi,
    Ble,
    PowerGauge,
    RgbLed,
    Ir,
    Nfc,
    UsbHid,
    Audio,
    Ext,
    Cli,
    Ui,
    Storage,
    Script,
}

/// Returns the target ESP32-S3 core for each Main Menu firmware task.
#[cfg(test)]
#[inline]
pub const fn task_core_affinity(task: FirmwareTask) -> CoreAffinity {
    match task {
        FirmwareTask::Ui | FirmwareTask::Storage | FirmwareTask::Script => CoreAffinity::Core1App,
        _ => CoreAffinity::Core0Pro,
    }
}

/// Returns active CPU core count (`2` when Core 1 is running, `1` when Core 0 fallback is active).
#[inline]
pub const fn active_core_count(app_core_running: bool) -> u8 {
    if app_core_running { 2 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monotonic_rpc_req_id_rejects_stale_and_mismatched_responses() {
        let mut seq = 1u32;
        let expected = seq;
        seq = seq.wrapping_add(1);
        assert_eq!(seq, 2);

        // Stale response from an older request is ignored
        assert_eq!(match_rpc_response(expected, 0, "stale"), None);
        // Future/mismatched response is ignored
        assert_eq!(match_rpc_response(expected, 99, "wrong"), None);
        // Exact req_id match succeeds
        assert_eq!(match_rpc_response(expected, expected, "ok"), Some("ok"));
    }

    #[test]
    fn bounded_bus_timeout_and_i2c_recovery_backoff_caps() {
        assert_eq!(bus_timeout_backoff_ms(0), 0);
        assert_eq!(bus_timeout_backoff_ms(1), 10);
        assert_eq!(bus_timeout_backoff_ms(2), 25);
        assert_eq!(bus_timeout_backoff_ms(3), 50);
        assert_eq!(bus_timeout_backoff_ms(4), 100);
        assert_eq!(bus_timeout_backoff_ms(255), 100);

        assert_eq!(i2c_recovery_backoff_ticks(0), 0);
        assert_eq!(i2c_recovery_backoff_ticks(1), 1);
        assert_eq!(i2c_recovery_backoff_ticks(2), 2);
        assert_eq!(i2c_recovery_backoff_ticks(3), 4);
        assert_eq!(i2c_recovery_backoff_ticks(4), 8);
        assert_eq!(i2c_recovery_backoff_ticks(5), 15);
        assert_eq!(i2c_recovery_backoff_ticks(255), 15);
    }

    #[test]
    fn sd_rpc_quiescing_and_msc_gate_rules() {
        // Normal operation: both MSC and WebUI allowed
        assert!(sd_rpc_allowed(false, false, false));
        assert!(sd_rpc_allowed(false, false, true));

        // MSC active: MSC RPC allowed, WebUI RPC blocked
        assert!(sd_rpc_allowed(false, true, false));
        assert!(!sd_rpc_allowed(false, true, true));

        // Quiescing: all SD RPC blocked
        assert!(!sd_rpc_allowed(true, false, false));
        assert!(!sd_rpc_allowed(true, false, true));
        assert!(!sd_rpc_allowed(true, true, false));
        assert!(!sd_rpc_allowed(true, true, true));
    }

    #[test]
    fn rmt_borrow_state_transitions_and_timeout_recovery() {
        let mut st = RmtBorrowState::Idle;

        // Grant while Idle is rejected
        assert!(!st.try_grant());
        assert_eq!(st, RmtBorrowState::Idle);

        // Normal borrow -> grant -> release cycle
        st.begin_request();
        assert_eq!(st, RmtBorrowState::Requested);
        assert!(st.try_grant());
        assert_eq!(st, RmtBorrowState::Granted);
        st.release();
        assert_eq!(st, RmtBorrowState::Idle);

        // Timeout before grant: returns false, resets to Idle
        st.begin_request();
        assert!(!st.cancel_or_timeout());
        assert_eq!(st, RmtBorrowState::Idle);

        // Timeout AFTER grant: returns true so caller returns CH0, resets to Idle
        st.begin_request();
        assert!(st.try_grant());
        assert!(st.cancel_or_timeout());
        assert_eq!(st, RmtBorrowState::Idle);
    }

    #[test]
    fn audio_display_mux_state_blocks_display_and_tracks_reinit() {
        let mut mux = AudioDisplayMuxState::new();
        assert!(mux.can_render_display());
        assert!(!mux.consume_display_reinit());

        mux.begin_speaker();
        assert!(!mux.can_render_display());

        mux.end_speaker();
        assert!(mux.can_render_display());
        assert!(mux.consume_display_reinit());
        assert!(!mux.consume_display_reinit());
    }

    #[test]
    fn idle_screen_stage_progression_and_never_timeout() {
        // timeout == 0 ("Never") always returns stage 0
        assert_eq!(next_idle_stage(2, 999, 0), 0);

        // 30s timeout -> dim at 15s, off at 30s
        assert_eq!(next_idle_stage(0, 14, 30), 0);
        assert_eq!(next_idle_stage(0, 15, 30), 1);
        assert_eq!(next_idle_stage(1, 29, 30), 1);
        assert_eq!(next_idle_stage(1, 30, 30), 2);

        // Short 8s timeout -> dim floor is 5s, off at 8s
        assert_eq!(next_idle_stage(0, 4, 8), 0);
        assert_eq!(next_idle_stage(0, 5, 8), 1);
        assert_eq!(next_idle_stage(1, 8, 8), 2);
    }

    #[test]
    fn sleep_quiesce_sequence_rejects_zero_and_stale_acks() {
        assert!(!sleep_quiesce_acked(0, 0));
        assert!(!sleep_quiesce_acked(3, 2));
        assert!(sleep_quiesce_acked(3, 3));
    }

    #[test]
    fn soc_temp_conversion_clamping_rounding_and_formatting() {
        // Raw ESP32-S3 TSENS conversion (default offset 0: 0.4386 * raw - 20.52)
        assert_eq!(celsius_to_decidegrees(tsens_raw_to_celsius(104)), Some(251));
        assert_eq!(celsius_to_decidegrees(tsens_raw_to_celsius(149)), Some(448));

        // Positive, zero, and negative conversions with rounding
        assert_eq!(celsius_to_decidegrees(42.54), Some(425));
        assert_eq!(celsius_to_decidegrees(42.56), Some(426));
        assert_eq!(celsius_to_decidegrees(0.0), Some(0));
        assert_eq!(celsius_to_decidegrees(-0.04), Some(0));
        assert_eq!(celsius_to_decidegrees(-0.5), Some(-5));
        assert_eq!(celsius_to_decidegrees(-5.36), Some(-54));

        // Physical range clamping (-40.0..=125.0 °C) and non-finite rejection
        assert_eq!(celsius_to_decidegrees(-60.0), Some(-400));
        assert_eq!(celsius_to_decidegrees(150.0), Some(1250));
        assert_eq!(celsius_to_decidegrees(f32::NAN), None);
        assert_eq!(celsius_to_decidegrees(f32::INFINITY), None);
        assert_eq!(celsius_to_decidegrees(f32::NEG_INFINITY), None);

        // String formatting (including negative sub-degree and None fallbacks)
        assert_eq!(format_soc_temp_c(Some(425), "--.-C").as_str(), "42.5C");
        assert_eq!(format_soc_temp_c(Some(0), "--.-C").as_str(), "0.0C");
        assert_eq!(format_soc_temp_c(Some(-5), "--.-C").as_str(), "-0.5C");
        assert_eq!(format_soc_temp_c(Some(-54), "--.-C").as_str(), "-5.4C");
        assert_eq!(format_soc_temp_c(None, "--.-C").as_str(), "--.-C");
        assert_eq!(format_soc_temp_c(None, "n/a").as_str(), "n/a");
    }

    #[test]
    fn i2c_filter_threshold_clamping_and_enable_logic() {
        assert_eq!(
            clamp_i2c_filter_setting(0),
            I2cFilterSetting {
                thres: 0,
                enabled: false,
            }
        );
        assert_eq!(
            clamp_i2c_filter_setting(I2C_DEFAULT_FILTER_THRES),
            I2cFilterSetting {
                thres: 7,
                enabled: true,
            }
        );
        assert_eq!(
            clamp_i2c_filter_setting(15),
            I2cFilterSetting {
                thres: 15,
                enabled: true,
            }
        );
        assert_eq!(
            clamp_i2c_filter_setting(200),
            I2cFilterSetting {
                thres: 15,
                enabled: true,
            }
        );
    }

    #[test]
    fn i2c_recovery_escalation_selects_hw_pulse_then_bitbang() {
        // First recovery on an initialized bus tries non-destructive HW SCL pulses
        assert_eq!(
            select_i2c_recovery_action(true, 0),
            I2cRecoveryAction::HwSclPulse
        );
        // Repeated failure without a healthy transaction escalates to bit-bang rebuild
        assert_eq!(
            select_i2c_recovery_action(true, 1),
            I2cRecoveryAction::BitBangRebuild
        );
        // Uninitialized bus always rebuilds
        assert_eq!(
            select_i2c_recovery_action(false, 0),
            I2cRecoveryAction::BitBangRebuild
        );

        // Post-pulse check: clean idle completes without rebuild; busy or timeout escalates
        assert_eq!(
            escalate_after_hw_scl_pulse(true, false),
            I2cRecoveryAction::HwSclPulse
        );
        assert_eq!(
            escalate_after_hw_scl_pulse(true, true),
            I2cRecoveryAction::BitBangRebuild
        );
        assert_eq!(
            escalate_after_hw_scl_pulse(false, false),
            I2cRecoveryAction::BitBangRebuild
        );
    }

    #[test]
    fn rmt_rx_filter_ticks_clamping_and_disjoint_blocks() {
        assert_eq!(compute_rmt_filter_threshold_ticks(RMT_FILTER_CLK_HZ, 0), 0);
        assert_eq!(compute_rmt_filter_threshold_ticks(0, 1_000), 0);
        // At 80 MHz APB: 1 us = 80 ticks, 2 us = 160 ticks, 3 us = 240 ticks
        assert_eq!(
            compute_rmt_filter_threshold_ticks(RMT_FILTER_CLK_HZ, 1_000),
            80
        );
        assert_eq!(
            compute_rmt_filter_threshold_us(RMT_FILTER_CLK_HZ, 2),
            160
        );
        assert_eq!(
            compute_rmt_filter_threshold_us(RMT_FILTER_CLK_HZ, 3),
            240
        );
        // Anything >= 3.2 us clamps cleanly to u8::MAX (255 APB ticks = 3,187 ns)
        assert_eq!(
            compute_rmt_filter_threshold_us(RMT_FILTER_CLK_HZ, 100),
            RMT_FILTER_MAX_TICKS
        );
        assert_eq!(
            rmt_filter_ticks_to_ns(RMT_FILTER_CLK_HZ, RMT_FILTER_MAX_TICKS),
            3_187
        );

        // CH4 (IR, memsize=2 -> blocks 4..6) and CH6 (Sub-GHz, memsize=2 -> blocks 6..8) are disjoint
        assert!(rmt_rx_blocks_disjoint(4, 2, 6, 2));
        assert!(!rmt_rx_blocks_disjoint(4, 3, 6, 2));
        assert!(!rmt_rx_blocks_disjoint(6, 3, 4, 2));
        assert!(!rmt_rx_blocks_disjoint(0, 2, 6, 2));
    }

    #[test]
    fn spi2_din_timing_thresholds_and_sd_fallback_ladder() {
        let off = SpiDinTiming {
            din_mode: 0,
            din_num: 0,
            timing_hclk_active: false,
        };
        let on = SpiDinTiming {
            din_mode: 1,
            din_num: 0,
            timing_hclk_active: true,
        };

        // Low/medium SPI clocks disable input delay compensation
        assert_eq!(spi2_din_timing_for_freq_khz(400), off);
        assert_eq!(spi2_din_timing_for_freq_khz(4_000), off);
        assert_eq!(spi2_din_timing_for_freq_khz(16_000), off);
        assert_eq!(spi2_din_timing_for_freq_khz(19_999), off);

        // High SPI clocks (>= 20 MHz) enable 1-cycle APB posedge compensation
        assert_eq!(spi2_din_timing_for_freq_khz(20_000), on);
        assert_eq!(spi2_din_timing_for_freq_khz(24_000), on);
        assert_eq!(spi2_din_timing_for_freq_khz(40_000), on);

        // Full SD clock fallback ladder: 24 -> 20 -> 16 -> None
        assert_eq!(next_fallback_sd_freq_khz(24_000), Some(20_000));
        assert_eq!(next_fallback_sd_freq_khz(20_000), Some(16_000));
        assert_eq!(next_fallback_sd_freq_khz(16_000), None);
        assert_eq!(next_fallback_sd_freq_khz(12_000), None);

        // Self-test step-down policy: healthy MBR stays at 24 MHz; invalid MBR steps down to 20->16 MHz,
        // then accepts genuinely unformatted cards at the 16 MHz floor.
        assert_eq!(should_step_down_sd_freq(true, true, 24_000), None);
        assert_eq!(should_step_down_sd_freq(true, false, 24_000), Some(20_000));
        assert_eq!(should_step_down_sd_freq(true, false, 20_000), Some(16_000));
        assert_eq!(should_step_down_sd_freq(true, false, 16_000), None);
        assert_eq!(should_step_down_sd_freq(false, false, 24_000), Some(20_000));
        assert_eq!(should_step_down_sd_freq(false, false, 16_000), None);

        // Main Menu SD clock ladder (20 -> 16 MHz) and step-down policy
        assert_eq!(MAIN_MENU_SD_FREQ_LADDER_KHZ, [20_000, 16_000]);
        assert_eq!(next_fallback_main_menu_sd_freq_khz(20_000), Some(16_000));
        assert_eq!(next_fallback_main_menu_sd_freq_khz(16_000), None);
        assert_eq!(next_fallback_main_menu_sd_freq_khz(12_000), None);
        assert_eq!(should_step_down_main_menu_sd_freq(true, true, 20_000), None);
        assert_eq!(
            should_step_down_main_menu_sd_freq(true, false, 20_000),
            Some(16_000)
        );
        assert_eq!(
            should_step_down_main_menu_sd_freq(false, false, 20_000),
            Some(16_000)
        );
        assert_eq!(
            should_step_down_main_menu_sd_freq(true, false, 16_000),
            None
        );
        assert_eq!(
            should_step_down_main_menu_sd_freq(false, false, 16_000),
            None
        );
    }

    #[test]
    fn dual_core_affinity_and_active_core_count() {
        assert_eq!(CORE1_STACK_BYTES % 16, 0);
        assert_eq!(active_core_count(false), 1);
        assert_eq!(active_core_count(true), 2);

        // UI, Storage, and Script run on Core 1 (APP_CPU)
        assert_eq!(task_core_affinity(FirmwareTask::Ui), CoreAffinity::Core1App);
        assert_eq!(
            task_core_affinity(FirmwareTask::Storage),
            CoreAffinity::Core1App
        );
        assert_eq!(
            task_core_affinity(FirmwareTask::Script),
            CoreAffinity::Core1App
        );

        // Radio, Priority-2 input/RF, WDT0 power gauge, and peripherals stay on Core 0 (PRO_CPU)
        for task in [
            FirmwareTask::Input,
            FirmwareTask::Rf,
            FirmwareTask::Wifi,
            FirmwareTask::Ble,
            FirmwareTask::PowerGauge,
            FirmwareTask::RgbLed,
            FirmwareTask::Ir,
            FirmwareTask::Nfc,
            FirmwareTask::UsbHid,
            FirmwareTask::Audio,
            FirmwareTask::Ext,
            FirmwareTask::Cli,
        ] {
            assert_eq!(task_core_affinity(task), CoreAffinity::Core0Pro);
        }
    }

    #[test]
    fn battery_status_hysteresis_filters_small_mv_jitter() {
        // Identical or sub-deadband (< 20 mV) jitter during FastCharging must not redraw status bar.
        assert!(!should_update_status_battery(
            86, 4134, true, 86, 4134, true
        ));
        assert!(!should_update_status_battery(
            86, 4134, true, 86, 4120, true
        ));
        assert!(!should_update_status_battery(
            86, 4134, true, 86, 4153, true
        ));

        // >= 20 mV change, SoC change, or charging-state change must trigger status-bar redraw.
        assert!(should_update_status_battery(86, 4134, true, 86, 4154, true));
        assert!(should_update_status_battery(86, 4134, true, 86, 4114, true));
        assert!(should_update_status_battery(86, 4134, true, 87, 4134, true));
        assert!(should_update_status_battery(
            86, 4134, true, 86, 4134, false
        ));
    }

    #[test]
    fn power_diagnostics_formatting_and_conversions() {
        assert_eq!(compute_power_mw(4000, -250), -1000);
        assert_eq!(compute_power_mw(4200, 832), 3494);
        assert_eq!(compute_power_mw(3700, 0), 0);

        assert_eq!(format_power_mw(1250).as_str(), "+1250mW");
        assert_eq!(format_power_mw(-420).as_str(), "-420mW");
        assert_eq!(format_power_mw(0).as_str(), "0mW");

        assert_eq!(bq27220_temp_dk_to_c_x10(2982), Some(250)); // 25.0 C
        assert_eq!(bq27220_temp_dk_to_c_x10(2732), Some(0)); // 0.0 C
        assert_eq!(bq27220_temp_dk_to_c_x10(0), None);
        assert_eq!(bq27220_temp_dk_to_c_x10(0xFFFF), None);

        assert_eq!(format_duration_min(Some(135)).as_str(), "2h15m");
        assert_eq!(format_duration_min(Some(45)).as_str(), "45m");
        assert_eq!(format_duration_min(Some(0)).as_str(), "0m");
        assert_eq!(format_duration_min(Some(0xFFFF)).as_str(), "--");
        assert_eq!(format_duration_min(None).as_str(), "--");
    }
}

/// Computes signed battery power in milliwatts from voltage (mV) and signed current (mA).
pub const fn compute_power_mw(voltage_mv: u16, current_ma: i16) -> i32 {
    ((voltage_mv as i32) * (current_ma as i32)) / 1000
}

/// Converts a BQ27220 raw temperature register (0.1 K units) to decidegrees Celsius (`°C × 10`).
/// Returns `None` for out-of-range/invalid readings (`< -50.0°C` or `> 120.0°C`).
pub const fn bq27220_temp_dk_to_c_x10(raw_dk: u16) -> Option<i16> {
    if raw_dk < 2232 || raw_dk > 3932 {
        None
    } else {
        Some((raw_dk as i32 - 2732) as i16)
    }
}

/// Formats signed power in milliwatts (e.g. `"+1250mW"`, `"-420mW"`, `"0mW"`).
pub fn format_power_mw(power_mw: i32) -> heapless::String<16> {
    use core::fmt::Write;
    let mut s: heapless::String<16> = heapless::String::new();
    if power_mw > 0 {
        let _ = write!(s, "+{}mW", power_mw);
    } else {
        let _ = write!(s, "{}mW", power_mw);
    }
    s
}

/// Formats BQ27220 time-to-empty or time-to-full in minutes (e.g. `"2h15m"`, `"45m"`, `"--"`).
pub fn format_duration_min(mins: Option<u16>) -> heapless::String<12> {
    use core::fmt::Write;
    let mut s: heapless::String<12> = heapless::String::new();
    match mins {
        Some(m) if m < 0xFFFE => {
            let h = m / 60;
            let rem = m % 60;
            if h > 0 {
                let _ = write!(s, "{}h{:02}m", h, rem);
            } else {
                let _ = write!(s, "{}m", rem);
            }
        }
        _ => {
            let _ = s.push_str("--");
        }
    }
    s
}
