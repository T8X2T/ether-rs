//! Pure, zero-heap WiGLE CSV v1.4 formatter and bounded MAC deduplicator for
//! Wi-Fi + BLE wardriving logs saved to `/ether/gps/WIGLE###.CSV` (8.3 FAT32).

use crate::modules::{
    ble::advert::BleScanRecord,
    ext::gps::GpsFix,
    wifi::scan::{WifiApRecord, WifiAuthMode},
};
use core::fmt::Write;
use heapless::String;

#[allow(dead_code)]
pub const WIGLE_HEADER_LINE1: &str = "WigleWifi-1.4,appRelease=0.1.0,model=T-Embed-CC1101,release=ether-rs,device=ESP32-S3,display=320x170,board=ether-rs,brand=LilyGO";
#[allow(dead_code)]
pub const WIGLE_HEADER_LINE2: &str = "MAC,SSID,AuthMode,FirstSeen,Channel,RSSI,CurrentLatitude,CurrentLongitude,AltitudeMeters,AccuracyMeters,Type";
pub const WIGLE_HEADER: &str = "WigleWifi-1.4,appRelease=0.1.0,model=T-Embed-CC1101,release=ether-rs,device=ESP32-S3,display=320x170,board=ether-rs,brand=LilyGO\nMAC,SSID,AuthMode,FirstSeen,Channel,RSSI,CurrentLatitude,CurrentLongitude,AltitudeMeters,AccuracyMeters,Type\n";

/// Maximum unique BSSID/MAC entries tracked per wardriving session.
pub const WIGLE_SEEN_CAPACITY: usize = 256;

/// Maps `WifiAuthMode` to WiGLE CSV v1.4 capability tags.
#[inline]
pub const fn wigle_auth_mode_str(auth: WifiAuthMode) -> &'static str {
    match auth {
        WifiAuthMode::Open => "[OPEN][ESS]",
        WifiAuthMode::Wep => "[WEP][ESS]",
        WifiAuthMode::Wpa => "[WPA-PSK][ESS]",
        WifiAuthMode::Wpa2 => "[WPA2-PSK][ESS]",
        WifiAuthMode::WpaWpa2 => "[WPA-PSK][WPA2-PSK][ESS]",
        WifiAuthMode::Wpa3 => "[WPA3-SAE][ESS]",
    }
}

/// Formats an 8.3-compatible WiGLE CSV filename (`WIGLE001.CSV`..`WIGLE999.CSV`).
pub fn format_wigle_filename(seq: u16) -> String<16> {
    let mut name: String<16> = String::new();
    let clamped = (seq % 1000).max(1);
    let _ = write!(name, "WIGLE{:03}.CSV", clamped);
    name
}

fn parse_2digits(bytes: &[u8]) -> Option<u8> {
    if bytes.len() < 2 || !bytes[0].is_ascii_digit() || !bytes[1].is_ascii_digit() {
        return None;
    }
    Some((bytes[0] - b'0') * 10 + (bytes[1] - b'0'))
}

/// Formats `FirstSeen` as `YYYY-MM-DD HH:MM:SS` from `GpsFix` UTC date/time,
/// falling back cleanly to `1970-01-01 00:00:00` when date/time is unavailable.
pub fn format_wigle_timestamp(fix: &GpsFix, out: &mut String<20>) {
    out.clear();
    if fix.valid
        && let (Some(dd), Some(mm), Some(yy), Some(hh), Some(min), Some(ss)) = (
            parse_2digits(&fix.date_ddmmyy[0..2]),
            parse_2digits(&fix.date_ddmmyy[2..4]),
            parse_2digits(&fix.date_ddmmyy[4..6]),
            parse_2digits(&fix.utc_hhmmss[0..2]),
            parse_2digits(&fix.utc_hhmmss[2..4]),
            parse_2digits(&fix.utc_hhmmss[4..6]),
        )
        && (1..=31).contains(&dd)
        && (1..=12).contains(&mm)
        && hh <= 23
        && min <= 59
        && ss <= 59
    {
        let _ = write!(
            out,
            "20{:02}-{:02}-{:02} {:02}:{:02}:{:02}",
            yy, mm, dd, hh, min, ss
        );
        return;
    }
    let _ = out.push_str("1970-01-01 00:00:00");
}

fn estimated_accuracy_m(fix: &GpsFix) -> f32 {
    if !fix.valid {
        0.0
    } else if fix.sats >= 6 {
        5.0
    } else if fix.sats >= 4 {
        10.0
    } else {
        25.0
    }
}

/// Appends a sanitized CSV field to `out`: strips `\r`/`\n` and control characters,
/// and applies RFC 4180 quoting (`"..."` with `""` escaping) if commas or quotes are present.
fn push_csv_escaped(raw: &str, out: &mut String<256>) {
    let needs_quotes = raw.bytes().any(|b| b == b',' || b == b'"');
    if needs_quotes {
        let _ = out.push('"');
    }
    for ch in raw.chars() {
        if ch == '\r' || ch == '\n' || (ch as u32) < 0x20 {
            continue;
        }
        if ch == '"' && needs_quotes {
            let _ = out.push('"');
            let _ = out.push('"');
        } else {
            let _ = out.push(ch);
        }
    }
    if needs_quotes {
        let _ = out.push('"');
    }
}

fn push_mac(mac: &[u8; 6], out: &mut String<256>) {
    let _ = write!(
        out,
        "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]
    );
}

/// Formats one Wi-Fi AP observation as a WiGLE CSV v1.4 row (`Type=WIFI`) terminated with `\n`.
pub fn format_wigle_wifi_row(ap: &WifiApRecord, fix: &GpsFix, out: &mut String<256>) {
    out.clear();
    let mut ts: String<20> = String::new();
    format_wigle_timestamp(fix, &mut ts);
    let acc = estimated_accuracy_m(fix);

    push_mac(&ap.bssid, out);
    let _ = out.push(',');
    if !ap.hidden_ssid {
        push_csv_escaped(ap.ssid.as_str(), out);
    }
    let _ = writeln!(
        out,
        ",{},{},{},{},{:.6},{:.6},{:.1},{:.1},WIFI",
        wigle_auth_mode_str(ap.auth),
        ts.as_str(),
        ap.channel,
        ap.rssi,
        fix.lat_deg,
        fix.lon_deg,
        fix.alt_m,
        acc
    );
}

/// Formats one BLE device observation as a WiGLE CSV v1.4 row (`Type=BLE`) terminated with `\n`.
pub fn format_wigle_ble_row(dev: &BleScanRecord, fix: &GpsFix, out: &mut String<256>) {
    out.clear();
    let mut ts: String<20> = String::new();
    format_wigle_timestamp(fix, &mut ts);
    let acc = estimated_accuracy_m(fix);

    push_mac(&dev.mac, out);
    let _ = out.push(',');
    push_csv_escaped(dev.name.as_str(), out);
    let _ = writeln!(
        out,
        ",[BLE],{},0,{},{:.6},{:.6},{:.1},{:.1},BLE",
        ts.as_str(),
        dev.rssi,
        fix.lat_deg,
        fix.lon_deg,
        fix.alt_m,
        acc
    );
}

/// Bounded `no_std` first-seen MAC deduplication table (`N × 6` bytes, zero heap).
pub struct WigleSeenSet<const N: usize> {
    entries: [[u8; 6]; N],
    len: usize,
}

impl<const N: usize> WigleSeenSet<N> {
    pub const fn new() -> Self {
        Self {
            entries: [[0u8; 6]; N],
            len: 0,
        }
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    #[allow(dead_code)]
    pub const fn len(&self) -> usize {
        self.len
    }

    #[allow(dead_code)]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[allow(dead_code)]
    pub const fn is_full(&self) -> bool {
        self.len >= N
    }

    pub fn contains(&self, mac: &[u8; 6]) -> bool {
        let mut i = 0;
        while i < self.len {
            if &self.entries[i] == mac {
                return true;
            }
            i += 1;
        }
        false
    }

    /// Inserts `mac` if not already present and space remains.
    /// Returns `true` if newly inserted, `false` if duplicate or table is full.
    pub fn insert(&mut self, mac: [u8; 6]) -> bool {
        if self.contains(&mac) || self.len >= N {
            return false;
        }
        self.entries[self.len] = mac;
        self.len += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heapless::Vec;

    fn sample_fix() -> GpsFix {
        GpsFix {
            valid: true,
            lat_deg: -33.868820,
            lon_deg: 151.209290,
            alt_m: 42.5,
            speed_kmh: 12.0,
            sats: 8,
            fix_quality: 1,
            utc_hhmmss: *b"143522",
            date_ddmmyy: *b"191226",
            sentences_rx: 42,
        }
    }

    #[test]
    fn wigle_v14_header_and_filename_format() {
        let mut lines = WIGLE_HEADER.lines();
        assert_eq!(lines.next(), Some(WIGLE_HEADER_LINE1));
        assert_eq!(lines.next(), Some(WIGLE_HEADER_LINE2));
        assert_eq!(lines.next(), None);
        assert!(WIGLE_HEADER_LINE1.starts_with("WigleWifi-1.4,"));
        assert!(WIGLE_HEADER_LINE2.ends_with(",AccuracyMeters,Type"));

        assert_eq!(format_wigle_filename(0).as_str(), "WIGLE001.CSV");
        assert_eq!(format_wigle_filename(7).as_str(), "WIGLE007.CSV");
        assert_eq!(format_wigle_filename(123).as_str(), "WIGLE123.CSV");
    }

    #[test]
    fn wigle_wifi_row_escapes_ssid_maps_auth_and_formats_negative_coords() {
        let fix = sample_fix();
        let mut ssid: String<32> = String::new();
        let _ = ssid.push_str("Cafe, \"Free\"\r\nWiFi");
        let ap = WifiApRecord {
            bssid: [0xAA, 0xBB, 0xCC, 0x01, 0x02, 0x0F],
            ssid,
            hidden_ssid: false,
            channel: 6,
            rssi: -62,
            auth: WifiAuthMode::Wpa2,
            is_probe_resp: false,
        };
        let mut row: String<256> = String::new();
        format_wigle_wifi_row(&ap, &fix, &mut row);
        assert_eq!(
            row.as_str(),
            "aa:bb:cc:01:02:0f,\"Cafe, \"\"Free\"\"WiFi\",[WPA2-PSK][ESS],2026-12-19 14:35:22,6,-62,-33.868820,151.209290,42.5,5.0,WIFI\n"
        );

        // Verify all auth modes and fallback timestamp when GPS fix is invalid.
        assert_eq!(wigle_auth_mode_str(WifiAuthMode::Open), "[OPEN][ESS]");
        assert_eq!(wigle_auth_mode_str(WifiAuthMode::Wep), "[WEP][ESS]");
        assert_eq!(wigle_auth_mode_str(WifiAuthMode::Wpa), "[WPA-PSK][ESS]");
        assert_eq!(
            wigle_auth_mode_str(WifiAuthMode::WpaWpa2),
            "[WPA-PSK][WPA2-PSK][ESS]"
        );
        assert_eq!(wigle_auth_mode_str(WifiAuthMode::Wpa3), "[WPA3-SAE][ESS]");

        let invalid_fix = GpsFix::empty();
        let mut ts: String<20> = String::new();
        format_wigle_timestamp(&invalid_fix, &mut ts);
        assert_eq!(ts.as_str(), "1970-01-01 00:00:00");
    }

    #[test]
    fn wigle_ble_row_formats_type_ble_and_channel_zero() {
        let fix = sample_fix();
        let mut name: String<31> = String::new();
        let _ = name.push_str("AirPods,Pro");
        let dev = BleScanRecord {
            mac: [0x11, 0x22, 0x33, 0x44, 0x55, 0x66],
            addr_type: 1,
            rssi: -71,
            flags: Some(0x06),
            name,
            name_complete: true,
            manufacturer_id: Some(0x004C),
            manufacturer_data: Vec::new(),
            service_uuid16: None,
            tx_power: None,
        };
        let mut row: String<256> = String::new();
        format_wigle_ble_row(&dev, &fix, &mut row);
        assert_eq!(
            row.as_str(),
            "11:22:33:44:55:66,\"AirPods,Pro\",[BLE],2026-12-19 14:35:22,0,-71,-33.868820,151.209290,42.5,5.0,BLE\n"
        );
    }

    #[test]
    fn wigle_seen_set_deduplicates_and_saturates_without_panic() {
        let mut seen: WigleSeenSet<4> = WigleSeenSet::new();
        assert!(seen.is_empty());
        assert!(!seen.is_full());

        let m0 = [0, 1, 2, 3, 4, 0];
        let m1 = [0, 1, 2, 3, 4, 1];
        let m2 = [0, 1, 2, 3, 4, 2];
        let m3 = [0, 1, 2, 3, 4, 3];
        let m4 = [0, 1, 2, 3, 4, 4];

        assert!(seen.insert(m0));
        assert!(!seen.insert(m0)); // duplicate rejected
        assert!(seen.contains(&m0));
        assert!(seen.insert(m1));
        assert!(seen.insert(m2));
        assert!(seen.insert(m3));
        assert!(seen.is_full());
        assert_eq!(seen.len(), 4);

        // Saturated table rejects new entries cleanly without panic
        assert!(!seen.insert(m4));
        assert!(!seen.contains(&m4));
        assert_eq!(seen.len(), 4);

        seen.clear();
        assert!(seen.is_empty());
        assert!(seen.insert(m4));
    }
}
