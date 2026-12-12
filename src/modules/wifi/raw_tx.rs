//! Direct Wi-Fi channel control and raw IEEE 802.11 management frame injection.
//!
//! All `unsafe` FFI calls into `esp-wifi-sys` (`esp_wifi_set_channel`, `esp_wifi_80211_tx`)
//! and the linker-wrapped `ieee80211_raw_frame_sanity_check` bypass are isolated here.

use esp_wifi::wifi::{Sniffer, WifiError};
use esp_wifi_sys::include::{
    esp_wifi_80211_tx, esp_wifi_set_channel, wifi_interface_t, wifi_interface_t_WIFI_IF_AP,
    wifi_interface_t_WIFI_IF_STA, wifi_second_chan_t_WIFI_SECOND_CHAN_NONE,
};

/// Minimum and maximum IEEE 802.11 raw frame sizes accepted by `esp_wifi_80211_tx`.
pub const MIN_RAW_80211_LEN: usize = 24;
pub const MAX_RAW_80211_LEN: usize = 1500;

/// Target Wi-Fi interface for raw 802.11 frame transmission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum RawTxInterface {
    Sta,
    Ap,
}

/// Errors returned by direct channel control and raw 802.11 TX wrappers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum RawTxError {
    /// Channel outside the valid 2.4 GHz range (`1..=14`).
    InvalidChannel,
    /// Frame length outside `24..=1500` bytes.
    InvalidFrameLength,
    /// Non-zero `esp_err_t` returned by the ESP-IDF Wi-Fi driver.
    EspErr(i32),
}

/// Linker-wrapped bypass (`--wrap=ieee80211_raw_frame_sanity_check` in `.cargo/config.toml`)
/// for ESP-IDF `libnet80211.a`'s raw frame filter, allowing deauth/disassoc management frames.
#[unsafe(no_mangle)]
pub extern "C" fn __wrap_ieee80211_raw_frame_sanity_check(
    _arg: i32,
    _arg2: i32,
    _arg3: i32,
) -> i32 {
    0
}

/// Sets the Wi-Fi radio primary channel (`1..=14`, 20 MHz / no secondary channel) directly
/// via `esp_wifi_set_channel`, avoiding the `scan_with_config_async` dwell workaround.
pub fn set_channel(primary: u8) -> Result<(), RawTxError> {
    if !(1..=14).contains(&primary) {
        return Err(RawTxError::InvalidChannel);
    }
    // SAFETY: `esp_wifi_set_channel` is a thread-safe ESP-IDF Wi-Fi driver call once Wi-Fi
    // is started; `primary` is validated to `1..=14` and secondary channel is `NONE`.
    let rc = unsafe { esp_wifi_set_channel(primary, wifi_second_chan_t_WIFI_SECOND_CHAN_NONE) };
    if rc == 0 {
        Ok(())
    } else {
        Err(RawTxError::EspErr(rc))
    }
}

/// Transmits a raw IEEE 802.11 frame (`24..=1500` bytes) on `iface` via `esp_wifi_80211_tx`.
///
/// Set `use_sys_seq = true` when an active STA/AP connection exists so the driver assigns
/// the sequence number.
#[allow(dead_code)]
pub fn send_raw_80211(
    iface: RawTxInterface,
    frame: &[u8],
    use_sys_seq: bool,
) -> Result<(), RawTxError> {
    if !(MIN_RAW_80211_LEN..=MAX_RAW_80211_LEN).contains(&frame.len()) {
        return Err(RawTxError::InvalidFrameLength);
    }
    let ifx = match iface {
        RawTxInterface::Sta => wifi_interface_t_WIFI_IF_STA,
        RawTxInterface::Ap => wifi_interface_t_WIFI_IF_AP,
    } as wifi_interface_t;
    // SAFETY: `frame` is a valid slice whose length is verified to be within `24..=1500` bytes;
    // `esp_wifi_80211_tx` copies the buffer before returning.
    let rc = unsafe {
        esp_wifi_80211_tx(
            ifx,
            frame.as_ptr().cast(),
            frame.len() as i32,
            use_sys_seq,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(RawTxError::EspErr(rc))
    }
}

/// Safe wrapper over `esp-wifi 0.15`'s `Sniffer::send_raw_frame` for callers holding `Sniffer`.
#[allow(dead_code)]
pub fn send_raw_80211_sniffer(
    sniffer: &mut Sniffer,
    iface: RawTxInterface,
    frame: &[u8],
    use_sys_seq: bool,
) -> Result<(), WifiError> {
    if !(MIN_RAW_80211_LEN..=MAX_RAW_80211_LEN).contains(&frame.len()) {
        return Err(WifiError::InvalidArguments);
    }
    sniffer.send_raw_frame(matches!(iface, RawTxInterface::Sta), frame, use_sys_seq)
}
