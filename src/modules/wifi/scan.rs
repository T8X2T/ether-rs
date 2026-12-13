use heapless::{String, Vec};

#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const WIFI_PRIORITY_CHANNELS: [u8; 3] = [1, 6, 11];
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const WIFI_ALL_CHANNELS: [u8; 13] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13];

const MGMT_FRAME_HEADER_LEN: usize = 24;
const MGMT_FIXED_PARAMS_LEN: usize = 12;
const MIN_BEACON_LEN: usize = MGMT_FRAME_HEADER_LEN + MGMT_FIXED_PARAMS_LEN;

const FRAME_TYPE_MGMT: u8 = 0x00;
const SUBTYPE_PROBE_RESP: u8 = 0x05;
const SUBTYPE_BEACON: u8 = 0x08;

const CAP_PRIVACY_BIT: u16 = 0x0010;

const IE_SSID: u8 = 0;
const IE_DS_PARAM_SET: u8 = 3;
const IE_RSN: u8 = 48;
const IE_HT_OPERATION: u8 = 61;
const IE_VENDOR_SPECIFIC: u8 = 221;

const WPA_OUI: [u8; 4] = [0x00, 0x50, 0xF2, 0x01];
const RSN_AKM_SAE: [u8; 4] = [0x00, 0x0F, 0xAC, 0x08];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WifiAuthMode {
    Open,
    Wep,
    Wpa,
    Wpa2,
    WpaWpa2,
    Wpa3,
}

impl WifiAuthMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "OPEN",
            Self::Wep => "WEP",
            Self::Wpa => "WPA",
            Self::Wpa2 => "WPA2",
            Self::WpaWpa2 => "WPA/WPA2",
            Self::Wpa3 => "WPA3",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WifiApRecord {
    pub bssid: [u8; 6],
    pub ssid: String<32>,
    pub hidden_ssid: bool,
    pub channel: u8,
    pub rssi: i8,
    pub auth: WifiAuthMode,
    pub is_probe_resp: bool,
}

pub fn parse_mgmt_frame(frame: &[u8], rssi: i8, rx_channel: u8) -> Option<WifiApRecord> {
    if frame.len() < MIN_BEACON_LEN {
        return None;
    }

    let fc0 = frame[0];
    let frame_type = (fc0 >> 2) & 0x03;
    let subtype = (fc0 >> 4) & 0x0F;
    if frame_type != FRAME_TYPE_MGMT
        || (subtype != SUBTYPE_BEACON && subtype != SUBTYPE_PROBE_RESP)
    {
        return None;
    }

    let mut bssid = [0u8; 6];
    bssid.copy_from_slice(&frame[16..22]);

    let cap_info = u16::from_le_bytes([frame[34], frame[35]]);
    let privacy = (cap_info & CAP_PRIVACY_BIT) != 0;

    let mut ssid: String<32> = String::new();
    let mut hidden_ssid = false;
    let mut channel: u8 = 0;
    let mut has_rsn = false;
    let mut has_sae = false;
    let mut has_wpa = false;

    let mut pos = MIN_BEACON_LEN;
    while pos + 2 <= frame.len() {
        let ie_id = frame[pos];
        let ie_len = frame[pos + 1] as usize;
        let data_start = pos + 2;
        let data_end = data_start.saturating_add(ie_len);
        if data_end > frame.len() {
            break;
        }
        let val = &frame[data_start..data_end];

        match ie_id {
            IE_SSID => {
                let take = val.len().min(32);
                let slice = &val[..take];
                if slice.is_empty() || slice.iter().all(|&b| b == 0) {
                    hidden_ssid = true;
                } else {
                    ssid.clear();
                    for &b in slice {
                        let ch = if (0x20..=0x7E).contains(&b) {
                            b as char
                        } else {
                            '?'
                        };
                        let _ = ssid.push(ch);
                    }
                }
            }
            IE_DS_PARAM_SET if !val.is_empty() => {
                channel = val[0];
            }
            IE_HT_OPERATION if !val.is_empty() && channel == 0 => {
                channel = val[0];
            }
            IE_RSN => {
                has_rsn = true;
                if val.windows(4).any(|w| w == RSN_AKM_SAE) {
                    has_sae = true;
                }
            }
            IE_VENDOR_SPECIFIC if val.len() >= 4 && val[..4] == WPA_OUI => {
                has_wpa = true;
            }
            _ => {}
        }

        pos = data_end;
    }

    if ssid.is_empty() {
        hidden_ssid = true;
    }

    let auth = if has_sae {
        WifiAuthMode::Wpa3
    } else if has_rsn && has_wpa {
        WifiAuthMode::WpaWpa2
    } else if has_rsn {
        WifiAuthMode::Wpa2
    } else if has_wpa {
        WifiAuthMode::Wpa
    } else if privacy {
        WifiAuthMode::Wep
    } else {
        WifiAuthMode::Open
    };

    Some(WifiApRecord {
        bssid,
        ssid,
        hidden_ssid,
        channel: if channel != 0 { channel } else { rx_channel },
        rssi,
        auth,
        is_probe_resp: subtype == SUBTYPE_PROBE_RESP,
    })
}

pub struct WifiApTable<const N: usize> {
    aps: Vec<WifiApRecord, N>,
}

impl<const N: usize> Default for WifiApTable<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> WifiApTable<N> {
    pub const fn new() -> Self {
        Self { aps: Vec::new() }
    }

    pub fn clear(&mut self) {
        self.aps.clear();
    }

    pub fn as_slice(&self) -> &[WifiApRecord] {
        &self.aps
    }

    pub fn upsert(&mut self, incoming: WifiApRecord) {
        if let Some(existing) = self.aps.iter_mut().find(|ap| ap.bssid == incoming.bssid) {
            existing.rssi = incoming.rssi;
            existing.channel = incoming.channel;
            existing.auth = incoming.auth;
            if !incoming.hidden_ssid && !incoming.ssid.is_empty() {
                existing.ssid = incoming.ssid;
                existing.hidden_ssid = false;
            }
            existing.is_probe_resp |= incoming.is_probe_resp;
            return;
        }

        if self.aps.is_full() {
            if let Some((min_idx, _)) = self.aps.iter().enumerate().min_by_key(|(_, ap)| ap.rssi)
                && incoming.rssi > self.aps[min_idx].rssi
            {
                self.aps[min_idx] = incoming;
            }
            return;
        }

        let _ = self.aps.push(incoming);
    }

    /// Sorts APs with named networks (`!ssid.is_empty()`) first, followed by hidden/empty-SSID
    /// networks; within each group, APs are ordered by strongest RSSI descending.
    pub fn sort_by_rssi(&mut self) {
        fn ranks_before(a: &WifiApRecord, b: &WifiApRecord) -> bool {
            let a_named = !a.ssid.is_empty();
            let b_named = !b.ssid.is_empty();
            match (a_named, b_named) {
                (true, false) => true,
                (false, true) => false,
                _ => a.rssi > b.rssi,
            }
        }
        for i in 1..self.aps.len() {
            let mut j = i;
            while j > 0 && ranks_before(&self.aps[j], &self.aps[j - 1]) {
                self.aps.swap(j, j - 1);
                j -= 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_beacon_frame(bssid: [u8; 6], ssid: &[u8], channel: u8, rsn: bool) -> Vec<u8, 128> {
        let mut frame: Vec<u8, 128> = Vec::new();
        // Frame Control: Beacon (0x80, 0x00), Duration
        let _ = frame.extend_from_slice(&[0x80, 0x00, 0x00, 0x00]);
        // DA: broadcast
        let _ = frame.extend_from_slice(&[0xFF; 6]);
        // SA & BSSID
        let _ = frame.extend_from_slice(&bssid);
        let _ = frame.extend_from_slice(&bssid);
        // Sequence control
        let _ = frame.extend_from_slice(&[0x00, 0x00]);
        // Timestamp (8), Beacon interval (2)
        let _ = frame.extend_from_slice(&[0x00; 8]);
        let _ = frame.extend_from_slice(&[0x64, 0x00]);
        // Capability info: ESS + Privacy (if rsn)
        let cap: [u8; 2] = if rsn { [0x11, 0x00] } else { [0x01, 0x00] };
        let _ = frame.extend_from_slice(&cap);

        // IE 0: SSID
        let _ = frame.push(IE_SSID);
        let _ = frame.push(ssid.len() as u8);
        let _ = frame.extend_from_slice(ssid);

        // IE 3: DS Param Set (channel)
        let _ = frame.extend_from_slice(&[IE_DS_PARAM_SET, 1, channel]);

        if rsn {
            // Minimal RSN IE
            let _ = frame.extend_from_slice(&[IE_RSN, 4, 0x01, 0x00, 0x00, 0x0F]);
        }

        frame
    }

    #[test]
    fn wifi_beacon_ie_parsing_and_ap_table_sorting() {
        let bssid1 = [0x10, 0x20, 0x30, 0x40, 0x50, 0x01];
        let bssid2 = [0x10, 0x20, 0x30, 0x40, 0x50, 0x02];
        let bssid3 = [0x10, 0x20, 0x30, 0x40, 0x50, 0x03];

        let f1 = build_beacon_frame(bssid1, b"LabNet_24G", 6, true);
        let f2 = build_beacon_frame(bssid2, b"OpenGuest", 11, false);
        let f3 = build_beacon_frame(bssid3, b"", 1, true);

        let ap1 = parse_mgmt_frame(&f1, -68, 1).unwrap();
        assert_eq!(ap1.bssid, bssid1);
        assert_eq!(ap1.ssid.as_str(), "LabNet_24G");
        assert_eq!(ap1.channel, 6);
        assert_eq!(ap1.auth, WifiAuthMode::Wpa2);
        assert_eq!(ap1.auth.as_str(), "WPA2");
        assert!(!ap1.hidden_ssid);

        let ap2 = parse_mgmt_frame(&f2, -45, 1).unwrap();
        assert_eq!(ap2.auth, WifiAuthMode::Open);
        assert_eq!(ap2.auth.as_str(), "OPEN");
        assert_eq!(ap2.channel, 11);

        let ap3 = parse_mgmt_frame(&f3, -82, 1).unwrap();
        assert!(ap3.hidden_ssid);

        let mut table: WifiApTable<8> = WifiApTable::new();
        table.upsert(ap1);
        table.upsert(ap2);
        table.upsert(ap3);
        // Duplicate BSSID update with stronger RSSI
        let ap1_updated = parse_mgmt_frame(&f1, -39, 6).unwrap();
        table.upsert(ap1_updated);
        table.sort_by_rssi();

        let aps = table.as_slice();
        assert_eq!(aps.len(), 3);
        assert_eq!(aps[0].bssid, bssid1);
        assert_eq!(aps[0].rssi, -39);
        assert_eq!(aps[1].bssid, bssid2);
        assert_eq!(aps[1].rssi, -45);
        assert_eq!(aps[2].bssid, bssid3);
        assert_eq!(aps[2].rssi, -82);
    }

    #[test]
    fn wifi_ap_table_sorts_named_above_hidden_by_rssi() {
        let b_hidden_strong = [0xAA, 0x00, 0x00, 0x00, 0x00, 0x01];
        let b_hidden_weak = [0xAA, 0x00, 0x00, 0x00, 0x00, 0x02];
        let b_named_weak = [0xBB, 0x00, 0x00, 0x00, 0x00, 0x01];
        let b_named_strong = [0xBB, 0x00, 0x00, 0x00, 0x00, 0x02];

        let mut table: WifiApTable<8> = WifiApTable::new();
        table.upsert(parse_mgmt_frame(&build_beacon_frame(b_hidden_strong, b"", 6, true), -28, 6).unwrap());
        table.upsert(parse_mgmt_frame(&build_beacon_frame(b_named_weak, b"FarAP", 1, true), -84, 1).unwrap());
        table.upsert(parse_mgmt_frame(&build_beacon_frame(b_hidden_weak, b"", 11, true), -75, 11).unwrap());
        table.upsert(parse_mgmt_frame(&build_beacon_frame(b_named_strong, b"NearAP", 6, false), -42, 6).unwrap());
        table.sort_by_rssi();

        let aps = table.as_slice();
        assert_eq!(aps.len(), 4);
        assert_eq!(aps[0].bssid, b_named_strong);
        assert_eq!(aps[1].bssid, b_named_weak);
        assert_eq!(aps[2].bssid, b_hidden_strong);
        assert_eq!(aps[3].bssid, b_hidden_weak);
    }
}
