//! Pure `no_std` passive IEEE 802.11 Probe Request parser and bounded deduplication table.

use core::{
    fmt::Write as _,
    sync::atomic::{AtomicBool, Ordering},
};
use heapless::String;

pub const PROBE_TABLE_CAPACITY: usize = 24;

static PROBE_SNIFFER_ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn is_active() -> bool {
    PROBE_SNIFFER_ACTIVE.load(Ordering::Acquire)
}

pub fn set_active(active: bool) {
    PROBE_SNIFFER_ACTIVE.store(active, Ordering::Release);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeRequestHit {
    pub client_mac: [u8; 6],
    pub ssid: String<32>,
    pub rssi: i8,
}

/// Parses a raw IEEE 802.11 management Probe Request frame (`(frame[0] & 0xFC) == 0x40`).
///
/// Rejects wildcard/empty SSIDs (`len == 0`), oversized SSIDs (`len > 32`), non-printable control
/// bytes, non-probe frames, and truncated frames.
pub fn parse_probe_request(frame: &[u8], rssi: i8) -> Option<ProbeRequestHit> {
    if frame.len() < 26 {
        return None;
    }
    // Frame Control byte 0: Type = Management (00), Subtype = Probe Request (0100) => 0x40.
    if (frame[0] & 0xFC) != 0x40 {
        return None;
    }

    let mut client_mac = [0u8; 6];
    client_mac.copy_from_slice(&frame[10..16]);

    // Tagged parameters begin immediately after the 24-byte 802.11 management header.
    let mut offset = 24usize;
    while offset + 2 <= frame.len() {
        let tag_id = frame[offset];
        let tag_len = frame[offset + 1] as usize;
        let data_start = offset + 2;
        let data_end = data_start.saturating_add(tag_len);
        if data_end > frame.len() {
            break;
        }
        if tag_id == 0 {
            if tag_len == 0 || tag_len > 32 {
                return None;
            }
            let raw = &frame[data_start..data_end];
            let text = core::str::from_utf8(raw).ok()?;
            if text.chars().any(|c| c.is_control()) {
                return None;
            }
            let mut ssid: String<32> = String::new();
            let _ = ssid.push_str(text);
            return Some(ProbeRequestHit {
                client_mac,
                ssid,
                rssi,
            });
        }
        offset = data_end;
    }
    None
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeRecord {
    pub client_mac: [u8; 6],
    pub ssid: String<32>,
    pub rssi: i8,
    pub count: u16,
}

impl ProbeRecord {
    pub const fn empty() -> Self {
        Self {
            client_mac: [0; 6],
            ssid: String::new(),
            rssi: -100,
            count: 0,
        }
    }
}

/// Bounded zero-heap table deduplicating probe requests by `(client_mac, ssid)`.
#[derive(Clone, Debug)]
pub struct ProbeTable<const N: usize> {
    entries: [ProbeRecord; N],
    len: usize,
    pub total_probes: u32,
    pub active_channel: u8,
}

impl<const N: usize> Default for ProbeTable<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> ProbeTable<N> {
    pub const fn new() -> Self {
        Self {
            entries: [const { ProbeRecord::empty() }; N],
            len: 0,
            total_probes: 0,
            active_channel: 1,
        }
    }

    pub fn clear(&mut self) {
        for slot in &mut self.entries[..self.len] {
            *slot = ProbeRecord::empty();
        }
        self.len = 0;
        self.total_probes = 0;
    }

    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.len
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn as_slice(&self) -> &[ProbeRecord] {
        &self.entries[..self.len]
    }

    /// Upserts a probe hit by `(client_mac, ssid)`, updating RSSI and incrementing `count`.
    /// Returns `true` if inserted or updated, `false` if the table is saturated.
    pub fn upsert(&mut self, hit: &ProbeRequestHit) -> bool {
        self.total_probes = self.total_probes.saturating_add(1);
        for rec in &mut self.entries[..self.len] {
            if rec.client_mac == hit.client_mac && rec.ssid == hit.ssid {
                rec.rssi = hit.rssi;
                rec.count = rec.count.saturating_add(1);
                return true;
            }
        }
        if self.len >= N {
            return false;
        }
        self.entries[self.len] = ProbeRecord {
            client_mac: hit.client_mac,
            ssid: hit.ssid.clone(),
            rssi: hit.rssi,
            count: 1,
        };
        self.len += 1;
        true
    }
}

/// Formats a single probe row as `<SSID>  <RSSI>dBm x<Count>`.
pub fn format_probe_line(rec: &ProbeRecord, out: &mut String<64>) {
    out.clear();
    let ssid_str = rec.ssid.as_str();
    let trunc = ssid_str
        .char_indices()
        .nth(24)
        .map_or(ssid_str, |(idx, _)| &ssid_str[..idx]);
    let _ = write!(out, "{}  {}dBm x{}", trunc, rec.rssi, rec.count);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_probe_frame(fc0: u8, src_mac: [u8; 6], ssid: &[u8]) -> [u8; 64] {
        let mut buf = [0u8; 64];
        buf[0] = fc0;
        // Addr1 (DA) = broadcast
        buf[4..10].copy_from_slice(&[0xFF; 6]);
        // Addr2 (SA) = client_mac
        buf[10..16].copy_from_slice(&src_mac);
        // Addr3 (BSSID) = broadcast
        buf[16..22].copy_from_slice(&[0xFF; 6]);
        // Tag 0: SSID
        buf[24] = 0;
        buf[25] = ssid.len() as u8;
        let n = ssid.len().min(38);
        buf[26..26 + n].copy_from_slice(&ssid[..n]);
        buf
    }

    #[test]
    fn parse_probe_request_extracts_mac_ssid_and_rssi() {
        let mac = [0xAA, 0xBB, 0xCC, 0x11, 0x22, 0x33];
        let frame = build_probe_frame(0x40, mac, b"MyHomeWiFi");
        let hit = parse_probe_request(&frame[..36], -62).expect("valid probe");
        assert_eq!(hit.client_mac, mac);
        assert_eq!(hit.ssid.as_str(), "MyHomeWiFi");
        assert_eq!(hit.rssi, -62);
    }

    #[test]
    fn parse_probe_request_rejects_wildcard_non_probe_and_truncated() {
        let mac = [0x10, 0x20, 0x30, 0x40, 0x50, 0x60];
        // Wildcard (empty SSID)
        let wildcard = build_probe_frame(0x40, mac, b"");
        assert!(parse_probe_request(&wildcard[..26], -50).is_none());

        // Beacon (0x80) and Data (0x08)
        let beacon = build_probe_frame(0x80, mac, b"CorpNet");
        assert!(parse_probe_request(&beacon[..33], -55).is_none());
        let data = build_probe_frame(0x08, mac, b"CorpNet");
        assert!(parse_probe_request(&data[..33], -55).is_none());

        // Truncated header (< 26 bytes) and truncated SSID TLV
        let valid = build_probe_frame(0x40, mac, b"LongSSIDName");
        assert!(parse_probe_request(&valid[..20], -60).is_none());
        assert!(parse_probe_request(&valid[..30], -60).is_none());

        // Control character inside SSID
        let ctrl = build_probe_frame(0x40, mac, b"Bad\x07SSID");
        assert!(parse_probe_request(&ctrl[..34], -60).is_none());
    }

    #[test]
    fn probe_table_upserts_deduplicates_saturates_and_clears() {
        let mut tbl: ProbeTable<2> = ProbeTable::new();
        let mut s1: String<32> = String::new();
        let _ = s1.push_str("CafeGuest");
        let mut s2: String<32> = String::new();
        let _ = s2.push_str("Office5G");
        let mut s3: String<32> = String::new();
        let _ = s3.push_str("OverflowNet");

        let h1 = ProbeRequestHit {
            client_mac: [1, 2, 3, 4, 5, 6],
            ssid: s1,
            rssi: -70,
        };
        let h1_again = ProbeRequestHit {
            client_mac: [1, 2, 3, 4, 5, 6],
            ssid: h1.ssid.clone(),
            rssi: -58,
        };
        let h2 = ProbeRequestHit {
            client_mac: [9, 8, 7, 6, 5, 4],
            ssid: s2,
            rssi: -64,
        };
        let h3 = ProbeRequestHit {
            client_mac: [7, 7, 7, 7, 7, 7],
            ssid: s3,
            rssi: -80,
        };

        assert!(tbl.upsert(&h1));
        assert!(tbl.upsert(&h1_again));
        assert!(tbl.upsert(&h2));
        assert!(!tbl.upsert(&h3)); // saturated at capacity 2
        assert_eq!(tbl.len(), 2);
        assert_eq!(tbl.total_probes, 4);
        assert_eq!(tbl.as_slice()[0].count, 2);
        assert_eq!(tbl.as_slice()[0].rssi, -58);

        let mut line: String<64> = String::new();
        format_probe_line(&tbl.as_slice()[0], &mut line);
        assert_eq!(line.as_str(), "CafeGuest  -58dBm x2");

        tbl.clear();
        assert!(tbl.is_empty());
        assert_eq!(tbl.total_probes, 0);
    }
}
