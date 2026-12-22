use heapless::{String, Vec};

pub const MAX_BLE_ADV_LEN: usize = 31;

pub const AD_TYPE_FLAGS: u8 = 0x01;
pub const AD_TYPE_INCOMPLETE_UUID16: u8 = 0x02;
pub const AD_TYPE_COMPLETE_UUID16: u8 = 0x03;
pub const AD_TYPE_SERVICE_DATA_UUID16: u8 = 0x16;
pub const AD_TYPE_SHORT_NAME: u8 = 0x08;
pub const AD_TYPE_COMPLETE_NAME: u8 = 0x09;
pub const AD_TYPE_TX_POWER: u8 = 0x0A;
#[allow(dead_code)]
pub const AD_TYPE_SERVICE_DATA_16: u8 = 0x16;
pub const AD_TYPE_MANUFACTURER_DATA: u8 = 0xFF;

pub const ADV_FLAGS_LE_GENERAL_NO_BREDR: u8 = 0x06;
pub const COMPANY_ID_MICROSOFT: u16 = 0x0006;
pub const COMPANY_ID_APPLE: u16 = 0x004C;
pub const COMPANY_ID_SAMSUNG: u16 = 0x0075;
pub const UUID16_FASTPAIR: u16 = 0xFE2C;

/// Apple Continuity ProximityPair device IDs (from Bruce `ble_spam.cpp`, stored in flash).
pub const APPLE_PROXIMITY_DEVICES: [u16; 27] = [
    0x0E20, 0x1420, 0x2420, 0x2820, 0x2920, 0x2B20, 0x2C20, 0x0620, 0x0A20, 0x1020, 0x0055,
    0x0030, 0x0220, 0x0F20, 0x1320, 0x0320, 0x0B20, 0x0C20, 0x1120, 0x0520, 0x0920, 0x1720,
    0x1220, 0x1620, 0x2520, 0x2620, 0x2F20,
];

/// Apple Continuity NearbyAction type codes (from Bruce `ble_spam.cpp`, stored in flash).
pub const APPLE_NEARBY_ACTIONS: [u8; 15] = [
    0x13, 0x24, 0x05, 0x27, 0x20, 0x19, 0x1E, 0x09, 0x2F, 0x02, 0x0B, 0x01, 0x06, 0x0D, 0x2B,
];

/// Google FastPair 3-byte model IDs (from Bruce `ble_spam.cpp`, stored in flash).
pub const ANDROID_FASTPAIR_MODELS: [u32; 82] = [
    0x0001F0, 0x000047, 0x470000, 0x00000A, 0x0A0000, 0x00000B, 0x0B0000, 0x00000D, 0x000007,
    0x070000, 0x000009, 0x090000, 0x000048, 0x001000, 0x00B727, 0x01E5CE, 0x0200F0, 0x00F7D4,
    0xF00002, 0xF00400, 0x1E89A7, 0x0577B1, 0x05A9BC, 0xCD8256, 0x0000F0, 0xF00000, 0x821F66,
    0xF52494, 0x718FA4, 0x0002F0, 0x92BBBD, 0x000006, 0x060000, 0xD446A7, 0x2D7A23, 0x038B91,
    0x02F637, 0x02D886, 0xF00001, 0xF00201, 0xF00209, 0xF00205, 0xF00305, 0xF00E97, 0x04ACFC,
    0x04AA91, 0x04AFB8, 0x05A963, 0x05AA91, 0x05C452, 0x05C95C, 0x0602F0, 0x0603F0, 0x1E8B18,
    0x1E955B, 0x06AE20, 0x06C197, 0x06C95C, 0x06D8FC, 0x0744B6, 0x07A41C, 0x07C95C, 0x07F426,
    0x0102F0, 0x054B2D, 0x0660D7, 0x0103F0, 0x0903F0, 0x9ADB11, 0x8B66AB, 0xD99CA1, 0x77FF67,
    0xAA187F, 0xDCE9EA, 0x87B25F, 0x1448C9, 0x13B39D, 0x7C6CDB, 0x005EF9, 0xE2106F, 0xB37A62,
    0x92ADC9,
];

/// Samsung EasySetup Galaxy Watch model codes (from Bruce `ble_spam.cpp`, stored in flash).
pub const SAMSUNG_WATCH_MODELS: [u8; 48] = [
    0x1A, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x11, 0x12,
    0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x1B, 0x1C, 0x1D, 0x1E, 0x20, 0x21, 0x22, 0x23, 0x24,
    0x25, 0x26, 0x27, 0x28, 0x29, 0x2A, 0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x40, 0x41, 0x42,
    0x60, 0x61, 0x62,
];

/// Samsung EasySetup Galaxy Buds 3-byte model/color codes (from Bruce `ble_spam.cpp`, stored in flash).
pub const SAMSUNG_BUDS_MODELS: [u32; 30] = [
    0xEE7A0C, 0x9D1700, 0x39EA48, 0xA7C62C, 0x850116, 0x3D8F41, 0x3B6D02, 0xAE063C, 0xB8B905,
    0xEAAA17, 0xD30704, 0x9DB006, 0x101F1A, 0x859608, 0x8E4503, 0x2C6740, 0x3F6718, 0x42C519,
    0xAE073A, 0x011716, 0x123456, 0x654321, 0x789ABC, 0xDEF123, 0x456789, 0xABC123, 0x321654,
    0x987654, 0x654987, 0x321987,
];

/// Formats 6 random bytes as a valid BLE Static Random Address in HCI little-endian order
/// (top 2 bits of MSB `bytes[5]` set to `0b11`, avoiding all-0 or all-1 in the remaining 46 bits).
pub fn format_ble_static_random_mac(mut bytes: [u8; 6]) -> [u8; 6] {
    bytes[5] |= 0xC0;
    if (bytes[0..5] == [0; 5] && (bytes[5] & 0x3F) == 0)
        || (bytes[0..5] == [0xFF; 5] && (bytes[5] & 0x3F) == 0x3F)
    {
        bytes[0] ^= 0x5A;
    }
    bytes
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BleAdvError {
    PayloadTooLarge,
    Truncated,
    InvalidLength,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BleAdvBuilder {
    data: [u8; MAX_BLE_ADV_LEN],
    len: usize,
}

impl Default for BleAdvBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl BleAdvBuilder {
    pub const fn new() -> Self {
        Self {
            data: [0; MAX_BLE_ADV_LEN],
            len: 0,
        }
    }

    pub const fn len(&self) -> usize {
        self.len
    }

    #[allow(dead_code)]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub const fn remaining(&self) -> usize {
        MAX_BLE_ADV_LEN - self.len
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn as_slice(&self) -> &[u8] {
        &self.data[..self.len]
    }

    pub const fn to_padded_31(&self) -> [u8; MAX_BLE_ADV_LEN] {
        self.data
    }

    pub fn push_ad(&mut self, ad_type: u8, payload: &[u8]) -> Result<(), BleAdvError> {
        let total_elem = 2 + payload.len();
        if total_elem > self.remaining() || payload.len() + 1 > u8::MAX as usize {
            return Err(BleAdvError::PayloadTooLarge);
        }
        self.data[self.len] = (1 + payload.len()) as u8;
        self.data[self.len + 1] = ad_type;
        let start = self.len + 2;
        self.data[start..start + payload.len()].copy_from_slice(payload);
        self.len += total_elem;
        Ok(())
    }

    pub fn push_raw(&mut self, raw: &[u8]) -> Result<(), BleAdvError> {
        if raw.len() > self.remaining() {
            return Err(BleAdvError::PayloadTooLarge);
        }
        self.data[self.len..self.len + raw.len()].copy_from_slice(raw);
        self.len += raw.len();
        Ok(())
    }

    pub fn add_flags(&mut self, flags: u8) -> Result<(), BleAdvError> {
        self.push_ad(AD_TYPE_FLAGS, &[flags])
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn add_name(&mut self, name: &str, complete: bool) -> Result<(), BleAdvError> {
        let ad_type = if complete {
            AD_TYPE_COMPLETE_NAME
        } else {
            AD_TYPE_SHORT_NAME
        };
        self.push_ad(ad_type, name.as_bytes())
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn add_tx_power(&mut self, tx_power_dbm: i8) -> Result<(), BleAdvError> {
        self.push_ad(AD_TYPE_TX_POWER, &[tx_power_dbm as u8])
    }

    #[allow(dead_code)]
    pub fn add_uuid16(&mut self, uuid: u16, complete: bool) -> Result<(), BleAdvError> {
        let ad_type = if complete {
            AD_TYPE_COMPLETE_UUID16
        } else {
            AD_TYPE_INCOMPLETE_UUID16
        };
        self.push_ad(ad_type, &uuid.to_le_bytes())
    }

    pub fn add_manufacturer_data(
        &mut self,
        company_id: u16,
        payload: &[u8],
    ) -> Result<(), BleAdvError> {
        if 4 + payload.len() > self.remaining() {
            return Err(BleAdvError::PayloadTooLarge);
        }
        let mut buf: Vec<u8, 29> = Vec::new();
        let _ = buf.extend_from_slice(&company_id.to_le_bytes());
        buf.extend_from_slice(payload)
            .map_err(|_| BleAdvError::PayloadTooLarge)?;
        self.push_ad(AD_TYPE_MANUFACTURER_DATA, &buf)
    }

    pub fn add_ibeacon(
        &mut self,
        uuid: &[u8; 16],
        major: u16,
        minor: u16,
        tx_power: i8,
    ) -> Result<(), BleAdvError> {
        let mut payload = [0u8; 23];
        payload[0] = 0x02;
        payload[1] = 0x15;
        payload[2..18].copy_from_slice(uuid);
        payload[18..20].copy_from_slice(&major.to_be_bytes());
        payload[20..22].copy_from_slice(&minor.to_be_bytes());
        payload[22] = tx_power as u8;
        self.add_manufacturer_data(COMPANY_ID_APPLE, &payload)
    }

    pub fn add_swift_pair(&mut self, display_name: &str) -> Result<(), BleAdvError> {
        let bytes = display_name.as_bytes();
        let clamped_len = bytes.len().min(21);
        let mut payload: Vec<u8, 24> = Vec::new();
        let _ = payload.extend_from_slice(&[0x03, 0x00, 0x80]);
        let _ = payload.extend_from_slice(&bytes[..clamped_len]);
        self.add_manufacturer_data(COMPANY_ID_MICROSOFT, &payload)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BleScanRecord {
    pub mac: [u8; 6],
    pub addr_type: u8,
    pub rssi: i8,
    pub flags: Option<u8>,
    pub name: String<31>,
    pub name_complete: bool,
    pub manufacturer_id: Option<u16>,
    pub manufacturer_data: Vec<u8, 29>,
    pub service_uuid16: Option<u16>,
    pub tx_power: Option<i8>,
}

pub fn parse_ble_adv(
    mac: [u8; 6],
    addr_type: u8,
    rssi: i8,
    raw: &[u8],
) -> Result<BleScanRecord, BleAdvError> {
    if raw.len() > MAX_BLE_ADV_LEN {
        return Err(BleAdvError::InvalidLength);
    }

    let mut rec = BleScanRecord {
        mac,
        addr_type,
        rssi,
        flags: None,
        name: String::new(),
        name_complete: false,
        manufacturer_id: None,
        manufacturer_data: Vec::new(),
        service_uuid16: None,
        tx_power: None,
    };

    let mut pos = 0usize;
    while pos < raw.len() {
        let field_len = raw[pos] as usize;
        if field_len == 0 {
            break;
        }
        if pos + 1 + field_len > raw.len() {
            return Err(BleAdvError::Truncated);
        }
        let ad_type = raw[pos + 1];
        let value = &raw[pos + 2..pos + 1 + field_len];
        match ad_type {
            AD_TYPE_FLAGS if !value.is_empty() => {
                rec.flags = Some(value[0]);
            }
            AD_TYPE_SHORT_NAME | AD_TYPE_COMPLETE_NAME => {
                rec.name.clear();
                for &b in value {
                    let ch = if b.is_ascii() { b as char } else { '?' };
                    let _ = rec.name.push(ch);
                }
                rec.name_complete = ad_type == AD_TYPE_COMPLETE_NAME;
            }
            AD_TYPE_TX_POWER if !value.is_empty() => {
                rec.tx_power = Some(value[0] as i8);
            }
            AD_TYPE_INCOMPLETE_UUID16
            | AD_TYPE_COMPLETE_UUID16
            | AD_TYPE_SERVICE_DATA_UUID16
                if value.len() >= 2 =>
            {
                rec.service_uuid16 = Some(u16::from_le_bytes([value[0], value[1]]));
            }
            AD_TYPE_MANUFACTURER_DATA if value.len() >= 2 => {
                rec.manufacturer_id = Some(u16::from_le_bytes([value[0], value[1]]));
                rec.manufacturer_data.clear();
                let _ = rec.manufacturer_data.extend_from_slice(&value[2..]);
            }
            _ => {}
        }
        pos += 1 + field_len;
    }

    Ok(rec)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BleTrackerKind {
    AirTag,
    SmartTag,
    Tile,
}

impl BleTrackerKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::AirTag => "AirTag",
            Self::SmartTag => "SmartTag",
            Self::Tile => "Tile",
        }
    }
}

/// Classifies a passive BLE advertisement as a known personal tracker:
/// - Apple AirTag / FindMy: Manufacturer ID `0x004C`, Offline Finding payload type `0x12`
/// - Samsung SmartTag: Service UUID `0xFD5A`
/// - Tile: Service UUID `0xFEED`
pub fn classify_ble_tracker(rec: &BleScanRecord) -> Option<BleTrackerKind> {
    if rec.manufacturer_id == Some(0x004C) && rec.manufacturer_data.first() == Some(&0x12) {
        return Some(BleTrackerKind::AirTag);
    }
    match rec.service_uuid16 {
        Some(0xFD5A) => Some(BleTrackerKind::SmartTag),
        Some(0xFEED) => Some(BleTrackerKind::Tile),
        _ => None,
    }
}

/// Maps BLE RSSI (`-95..-35 dBm`) to a `0..=100` proximity percentage for radar bars.
pub fn tracker_proximity_pct(rssi: i8) -> u8 {
    let clamped = (rssi as i16).clamp(-95, -35);
    (((clamped + 95) * 100) / 60) as u8
}

pub struct BleScanTable<const N: usize> {
    records: Vec<BleScanRecord, N>,
}

impl<const N: usize> Default for BleScanTable<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> BleScanTable<N> {
    pub const fn new() -> Self {
        Self {
            records: Vec::new(),
        }
    }

    pub fn clear(&mut self) {
        self.records.clear();
    }

    pub fn as_slice(&self) -> &[BleScanRecord] {
        &self.records
    }

    pub fn upsert(&mut self, incoming: BleScanRecord) {
        if let Some(existing) = self.records.iter_mut().find(|r| r.mac == incoming.mac) {
            existing.rssi = incoming.rssi;
            existing.addr_type = incoming.addr_type;
            if incoming.flags.is_some() {
                existing.flags = incoming.flags;
            }
            if !incoming.name.is_empty() && (existing.name.is_empty() || incoming.name_complete) {
                existing.name = incoming.name;
                existing.name_complete = incoming.name_complete;
            }
            if incoming.manufacturer_id.is_some() {
                existing.manufacturer_id = incoming.manufacturer_id;
                existing.manufacturer_data = incoming.manufacturer_data;
            }
            if incoming.service_uuid16.is_some() {
                existing.service_uuid16 = incoming.service_uuid16;
            }
            if incoming.tx_power.is_some() {
                existing.tx_power = incoming.tx_power;
            }
            return;
        }

        if self.records.is_full() {
            if let Some((min_idx, _)) = self
                .records
                .iter()
                .enumerate()
                .min_by_key(|(_, r)| r.rssi)
                && incoming.rssi > self.records[min_idx].rssi
            {
                self.records[min_idx] = incoming;
            }
            return;
        }

        let _ = self.records.push(incoming);
    }

    pub fn sort_by_rssi(&mut self) {
        for i in 1..self.records.len() {
            let mut j = i;
            while j > 0 && self.records[j].rssi > self.records[j - 1].rssi {
                self.records.swap(j, j - 1);
                j -= 1;
            }
        }
    }
}

pub const HCI_PKT_CMD: u8 = 0x01;
pub const HCI_PKT_EVENT: u8 = 0x04;

#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const HCI_EVT_CMD_COMPLETE: u8 = 0x0E;
pub const HCI_EVT_LE_META: u8 = 0x3E;
pub const HCI_LE_SUBEVT_ADV_REPORT: u8 = 0x02;

#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const HCI_CMD_SET_EVENT_MASK: u16 = 0x0C01;
pub const HCI_CMD_RESET: u16 = 0x0C03;
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const HCI_CMD_LE_SET_EVENT_MASK: u16 = 0x2001;
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const HCI_CMD_LE_SET_RANDOM_ADDRESS: u16 = 0x2005;
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const HCI_CMD_LE_SET_ADV_PARAMS: u16 = 0x2006;
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const HCI_CMD_LE_SET_ADV_DATA: u16 = 0x2008;
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const HCI_CMD_LE_SET_ADV_ENABLE: u16 = 0x200A;
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const HCI_CMD_LE_SET_SCAN_PARAMS: u16 = 0x200B;
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const HCI_CMD_LE_SET_SCAN_ENABLE: u16 = 0x200C;

pub fn build_hci_command(opcode: u16, params: &[u8]) -> Vec<u8, 40> {
    let mut pkt: Vec<u8, 40> = Vec::new();
    let [lo, hi] = opcode.to_le_bytes();
    let _ = pkt.push(HCI_PKT_CMD);
    let _ = pkt.push(lo);
    let _ = pkt.push(hi);
    let _ = pkt.push(params.len() as u8);
    let _ = pkt.extend_from_slice(params);
    pkt
}

#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub fn build_ibeacon_adv(major: u16, minor: u16) -> BleAdvBuilder {
    let mut b = BleAdvBuilder::new();
    let _ = b.add_flags(ADV_FLAGS_LE_GENERAL_NO_BREDR);
    let uuid = [
        0xE2, 0xC5, 0x6D, 0xB5, 0xDF, 0xFB, 0x48, 0xD2, 0xB0, 0x60, 0xD0, 0xF5, 0xA7, 0x10, 0x96,
        0xE0,
    ];
    let _ = b.add_ibeacon(&uuid, major, minor, -59);
    b
}

#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub fn build_swiftpair_adv(name: &str) -> BleAdvBuilder {
    let mut b = BleAdvBuilder::new();
    let _ = b.add_flags(ADV_FLAGS_LE_GENERAL_NO_BREDR);
    let _ = b.add_swift_pair(name);
    b
}

/// Builds a cycling Apple Continuity advertisement matching Bruce `ble_spam.cpp`:
/// even `idx` emits ProximityPair (31 bytes, AirPods/Beats/AirTag);
/// odd `idx` emits NearbyAction (14 bytes with Flags + Continuity TLV 0x0F).
pub fn build_apple_continuity_adv(idx: usize, rand_bytes: [u8; 19]) -> BleAdvBuilder {
    let mut b = BleAdvBuilder::new();
    if idx.is_multiple_of(2) {
        let dev_id = APPLE_PROXIMITY_DEVICES[(idx / 2) % APPLE_PROXIMITY_DEVICES.len()];
        let [dev_hi, dev_lo] = dev_id.to_be_bytes();
        let mut payload = [0u8; 27];
        payload[0] = 0x07; // Continuity type: ProximityPair
        payload[1] = 0x19; // Continuity size: 25
        payload[2] = 0x07; // Prefix: new device
        payload[3] = dev_hi;
        payload[4] = dev_lo;
        payload[5] = 0x55; // Status
        payload[6..9].copy_from_slice(&rand_bytes[0..3]); // Battery bytes
        payload[9] = 0x00; // Color
        payload[10] = 0x00; // Reserved
        payload[11..27].copy_from_slice(&rand_bytes[3..19]); // Encrypted payload
        let _ = b.add_manufacturer_data(COMPANY_ID_APPLE, &payload);
    } else {
        let action = APPLE_NEARBY_ACTIONS[(idx / 2) % APPLE_NEARBY_ACTIONS.len()];
        let mut flags = 0xC0u8;
        if action == 0x20 && (rand_bytes[0] & 1) != 0 {
            flags = flags.wrapping_sub(1);
        }
        if action == 0x09 && (rand_bytes[0] & 1) != 0 {
            flags = 0x40;
        }
        let payload = [
            0x0F, // Continuity type: NearbyAction
            0x05, // Continuity size: 5
            flags,
            action,
            rand_bytes[0],
            rand_bytes[1],
            rand_bytes[2],
        ];
        let _ = b.add_flags(ADV_FLAGS_LE_GENERAL_NO_BREDR);
        let _ = b.add_manufacturer_data(COMPANY_ID_APPLE, &payload);
    }
    b
}

/// Builds a Google Android FastPair advertisement (`UUID16 0xFE2C` + 3-byte model + TX power).
pub fn build_android_fastpair_adv(idx: usize, tx_power: i8) -> BleAdvBuilder {
    let model = ANDROID_FASTPAIR_MODELS[idx % ANDROID_FASTPAIR_MODELS.len()];
    let mut b = BleAdvBuilder::new();
    let _ = b.add_flags(ADV_FLAGS_LE_GENERAL_NO_BREDR);
    let _ = b.add_uuid16(UUID16_FASTPAIR, true);
    let svc = [
        (UUID16_FASTPAIR & 0xFF) as u8,
        (UUID16_FASTPAIR >> 8) as u8,
        ((model >> 16) & 0xFF) as u8,
        ((model >> 8) & 0xFF) as u8,
        (model & 0xFF) as u8,
    ];
    let _ = b.push_ad(AD_TYPE_SERVICE_DATA_16, &svc);
    let _ = b.add_tx_power(tx_power);
    b
}

/// Builds a cycling Samsung EasySetup advertisement matching Bruce `ble_spam.cpp`:
/// even `idx` emits Galaxy Watch (Flags + 15-byte MFR record);
/// odd `idx` emits Galaxy Buds (exact 31-byte record with trailing `0x10, 0xFF, 0x75` stub).
pub fn build_samsung_easysetup_adv(idx: usize) -> BleAdvBuilder {
    let mut b = BleAdvBuilder::new();
    if idx.is_multiple_of(2) {
        let model = SAMSUNG_WATCH_MODELS[(idx / 2) % SAMSUNG_WATCH_MODELS.len()];
        let _ = b.add_flags(ADV_FLAGS_LE_GENERAL_NO_BREDR);
        let payload = [
            0x01, 0x00, 0x02, 0x00, 0x01, 0x01, 0xFF, 0x00, 0x00, 0x43, model,
        ];
        let _ = b.add_manufacturer_data(COMPANY_ID_SAMSUNG, &payload);
    } else {
        let model = SAMSUNG_BUDS_MODELS[(idx / 2) % SAMSUNG_BUDS_MODELS.len()];
        let buds_raw: [u8; 31] = [
            27,
            AD_TYPE_MANUFACTURER_DATA,
            (COMPANY_ID_SAMSUNG & 0xFF) as u8,
            (COMPANY_ID_SAMSUNG >> 8) as u8,
            0x42,
            0x09,
            0x81,
            0x02,
            0x14,
            0x15,
            0x03,
            0x21,
            0x01,
            0x09,
            ((model >> 16) & 0xFF) as u8,
            ((model >> 8) & 0xFF) as u8,
            0x01,
            (model & 0xFF) as u8,
            0x06,
            0x3C,
            0x94,
            0x8E,
            0x00,
            0x00,
            0x00,
            0x00,
            0xC7,
            0x00,
            // Trailing stub record required for Samsung EasySetup Buds recognition
            0x10,
            AD_TYPE_MANUFACTURER_DATA,
            (COMPANY_ID_SAMSUNG & 0xFF) as u8,
        ];
        let _ = b.push_raw(&buds_raw);
    }
    b
}

/// Parses an H4 HCI Event packet (`[0x04, evt_code, param_len, ...]`).
/// Extracts all `LE Advertising Report` (`0x3E` / subevent `0x02`) records into `out`.
pub fn parse_hci_adv_event<const N: usize>(
    pkt: &[u8],
    out: &mut Vec<BleScanRecord, N>,
) -> usize {
    if pkt.len() < 6 || pkt[0] != HCI_PKT_EVENT || pkt[1] != HCI_EVT_LE_META {
        return 0;
    }
    let param_len = pkt[2] as usize;
    if 3 + param_len > pkt.len() || param_len < 2 || pkt[3] != HCI_LE_SUBEVT_ADV_REPORT {
        return 0;
    }
    let num_reports = pkt[4] as usize;
    if num_reports == 0 {
        return 0;
    }

    // Standard single/sequential HCI LE Advertising Report layout
    let mut pos = 5usize;
    let end = 3 + param_len;
    let mut count = 0usize;
    for _ in 0..num_reports {
        if pos + 9 > end {
            break;
        }
        let _evt_type = pkt[pos];
        let addr_type = pkt[pos + 1];
        let mac = [
            pkt[pos + 7],
            pkt[pos + 6],
            pkt[pos + 5],
            pkt[pos + 4],
            pkt[pos + 3],
            pkt[pos + 2],
        ];
        let data_len = pkt[pos + 8] as usize;
        if data_len > MAX_BLE_ADV_LEN || pos + 9 + data_len + 1 > end {
            break;
        }
        let adv_slice = &pkt[pos + 9..pos + 9 + data_len];
        let rssi = pkt[pos + 9 + data_len] as i8;
        if let Ok(rec) = parse_ble_adv(mac, addr_type, rssi, adv_slice)
            && out.push(rec).is_ok()
        {
            count += 1;
        }
        pos += 9 + data_len + 1;
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ble_adv_builder_and_scan_parser_roundtrip() {
        let mut builder = BleAdvBuilder::new();
        builder.add_flags(ADV_FLAGS_LE_GENERAL_NO_BREDR).unwrap();
        builder.add_name("EtherNode", true).unwrap();
        builder
            .add_manufacturer_data(0x1234, &[0xDE, 0xAD, 0xBE, 0xEF])
            .unwrap();
        builder.add_tx_power(-12).unwrap();

        let padded = builder.to_padded_31();
        let mac = [0x88, 0x3B, 0x5F, 0x7A, 0x3F, 0x1E];
        let parsed = parse_ble_adv(mac, 1, -58, &padded).unwrap();

        assert_eq!(parsed.mac, mac);
        assert_eq!(parsed.addr_type, 1);
        assert_eq!(parsed.rssi, -58);
        assert_eq!(parsed.flags, Some(ADV_FLAGS_LE_GENERAL_NO_BREDR));
        assert_eq!(parsed.name.as_str(), "EtherNode");
        assert!(parsed.name_complete);
        assert_eq!(parsed.manufacturer_id, Some(0x1234));
        assert_eq!(parsed.manufacturer_data.as_slice(), &[0xDE, 0xAD, 0xBE, 0xEF]);
        assert_eq!(parsed.tx_power, Some(-12));
    }

    #[test]
    fn ble_scan_table_deduplicates_merges_and_sorts() {
        let mut adv_only = BleAdvBuilder::new();
        adv_only.add_flags(ADV_FLAGS_LE_GENERAL_NO_BREDR).unwrap();
        adv_only.add_ibeacon(&[0x11; 16], 1, 2, -59).unwrap();
        assert_eq!(adv_only.len(), 30);

        let mut scan_rsp = BleAdvBuilder::new();
        scan_rsp.add_name("BeaconA", true).unwrap();

        let mac_a = [0xAA, 0xBB, 0xCC, 0x00, 0x00, 0x01];
        let mac_b = [0xAA, 0xBB, 0xCC, 0x00, 0x00, 0x02];

        let mut table: BleScanTable<8> = BleScanTable::new();
        table.upsert(parse_ble_adv(mac_b, 0, -72, scan_rsp.as_slice()).unwrap());
        table.upsert(parse_ble_adv(mac_a, 1, -65, adv_only.as_slice()).unwrap());
        table.upsert(parse_ble_adv(mac_a, 1, -54, scan_rsp.as_slice()).unwrap());
        table.sort_by_rssi();

        assert_eq!(table.as_slice().len(), 2);
        assert_eq!(table.as_slice()[0].mac, mac_a);
        assert_eq!(table.as_slice()[0].rssi, -54);
        assert_eq!(table.as_slice()[0].name.as_str(), "BeaconA");
        assert_eq!(table.as_slice()[0].manufacturer_id, Some(COMPANY_ID_APPLE));
        assert_eq!(table.as_slice()[1].mac, mac_b);
    }

    #[test]
    fn ble_hci_command_and_adv_report_roundtrip() {
        let reset = build_hci_command(HCI_CMD_RESET, &[]);
        assert_eq!(reset.as_slice(), &[0x01, 0x03, 0x0C, 0x00]);

        let ibeacon = build_ibeacon_adv(1, 2);
        let swift = build_swiftpair_adv("EtherRS");
        assert_eq!(ibeacon.len(), 30);
        assert!(swift.len() <= MAX_BLE_ADV_LEN);

        // H4 LE Meta Event (0x3E), subevent 0x02, num_reports=1, evt_type=0, addr_type=1, LE mac, adv
        let adv = swift.as_slice();
        let mut h4: Vec<u8, 64> = Vec::new();
        let param_len = 2 + 9 + adv.len() + 1;
        let _ = h4.extend_from_slice(&[
            HCI_PKT_EVENT,
            HCI_EVT_LE_META,
            param_len as u8,
            HCI_LE_SUBEVT_ADV_REPORT,
            0x01,
            0x00,
            0x01,
            0xEF,
            0xBE,
            0xAD,
            0xDE,
            0x02,
            0x01,
            adv.len() as u8,
        ]);
        let _ = h4.extend_from_slice(adv);
        let _ = h4.push((-61i8) as u8);

        let mut out: Vec<BleScanRecord, 4> = Vec::new();
        assert_eq!(parse_hci_adv_event(&h4, &mut out), 1);
        assert_eq!(out[0].mac, [0x01, 0x02, 0xDE, 0xAD, 0xBE, 0xEF]);
        assert_eq!(out[0].rssi, -61);
        assert_eq!(out[0].manufacturer_id, Some(COMPANY_ID_MICROSOFT));
    }

    #[test]
    fn ble_random_mac_and_spam_builders_match_spec() {
        // Static random MAC must set top 2 bits of MSB (bytes[5]) to 0b11 and avoid all-0 / all-1
        let mac_zero = format_ble_static_random_mac([0x00; 6]);
        assert_eq!(mac_zero[5] & 0xC0, 0xC0);
        assert_ne!(&mac_zero[..5], &[0x00; 5]);

        let mac_ones = format_ble_static_random_mac([0xFF; 6]);
        assert_eq!(mac_ones[5] & 0xC0, 0xC0);
        assert_ne!(&mac_ones[..5], &[0xFF; 5]);

        // Apple Continuity ProximityPair (idx=0) & NearbyAction (idx=1)
        let seed = [0x11u8; 19];
        let apple_pair = build_apple_continuity_adv(0, seed);
        assert_eq!(apple_pair.len(), 31);
        assert_eq!(apple_pair.as_slice()[0..6], [0x1E, 0xFF, 0x4C, 0x00, 0x07, 0x19]);
        let parsed_pair = parse_ble_adv(mac_zero, 1, -55, apple_pair.as_slice()).unwrap();
        assert_eq!(parsed_pair.manufacturer_id, Some(COMPANY_ID_APPLE));

        let apple_act = build_apple_continuity_adv(1, seed);
        assert_eq!(apple_act.len(), 14);
        assert_eq!(apple_act.as_slice()[3..9], [0x0A, 0xFF, 0x4C, 0x00, 0x0F, 0x05]);

        // Android FastPair
        let fp = build_android_fastpair_adv(0, -12);
        assert_eq!(fp.len(), 17);
        let parsed_fp = parse_ble_adv(mac_ones, 1, -50, fp.as_slice()).unwrap();
        assert_eq!(parsed_fp.service_uuid16, Some(UUID16_FASTPAIR));
        assert_eq!(parsed_fp.tx_power, Some(-12));

        // Samsung EasySetup Watch (idx=0) & Buds (idx=1)
        let watch = build_samsung_easysetup_adv(0);
        assert_eq!(watch.len(), 18);
        let parsed_watch = parse_ble_adv(mac_zero, 1, -58, watch.as_slice()).unwrap();
        assert_eq!(parsed_watch.manufacturer_id, Some(COMPANY_ID_SAMSUNG));

        let buds = build_samsung_easysetup_adv(1);
        assert_eq!(buds.len(), 31);
        assert_eq!(buds.as_slice()[0..4], [27, 0xFF, 0x75, 0x00]);
        assert_eq!(buds.as_slice()[28..31], [0x10, 0xFF, 0x75]);
    }

    #[test]
    fn ble_tracker_detector_classifies_airtag_smarttag_tile_and_ignores_others() {
        // Apple AirTag / FindMy: Manufacturer ID 0x004C + payload type 0x12
        let airtag_raw = [0x06, 0xFF, 0x4C, 0x00, 0x12, 0x19, 0x10];
        let airtag = parse_ble_adv([0xAA, 0xBB, 0xCC, 0x11, 0x22, 0x33], 1, -52, &airtag_raw)
            .expect("airtag adv");
        assert_eq!(classify_ble_tracker(&airtag), Some(BleTrackerKind::AirTag));
        assert_eq!(BleTrackerKind::AirTag.label(), "AirTag");

        // Samsung SmartTag: Service Data UUID16 0xFD5A
        let smarttag_raw = [0x05, 0x16, 0x5A, 0xFD, 0x01, 0x02];
        let smarttag = parse_ble_adv([0x11, 0x22, 0x33, 0x44, 0x55, 0x66], 0, -68, &smarttag_raw)
            .expect("smarttag adv");
        assert_eq!(
            classify_ble_tracker(&smarttag),
            Some(BleTrackerKind::SmartTag)
        );
        assert_eq!(BleTrackerKind::SmartTag.label(), "SmartTag");

        // Tile: Complete 16-bit Service UUID 0xFEED
        let tile_raw = [0x03, 0x03, 0xED, 0xFE];
        let tile =
            parse_ble_adv([0xDE, 0xAD, 0xBE, 0xEF, 0x00, 0x01], 1, -80, &tile_raw).expect("tile");
        assert_eq!(classify_ble_tracker(&tile), Some(BleTrackerKind::Tile));
        assert_eq!(BleTrackerKind::Tile.label(), "Tile");

        // Non-tracker Apple Continuity (type 0x07 AirPods, not 0x12)
        let other_raw = [0x05, 0xFF, 0x4C, 0x00, 0x07, 0x19];
        let other = parse_ble_adv([0x01, 0x02, 0x03, 0x04, 0x05, 0x06], 0, -60, &other_raw)
            .expect("other");
        assert_eq!(classify_ble_tracker(&other), None);

        // Proximity percentage mapping
        assert_eq!(tracker_proximity_pct(-95), 0);
        assert_eq!(tracker_proximity_pct(-65), 50);
        assert_eq!(tracker_proximity_pct(-35), 100);
        assert_eq!(tracker_proximity_pct(-20), 100);
    }
}
