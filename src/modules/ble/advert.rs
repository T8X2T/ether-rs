use heapless::{String, Vec};

pub const MAX_BLE_ADV_LEN: usize = 31;

pub const AD_TYPE_FLAGS: u8 = 0x01;
pub const AD_TYPE_INCOMPLETE_UUID16: u8 = 0x02;
pub const AD_TYPE_COMPLETE_UUID16: u8 = 0x03;
pub const AD_TYPE_SHORT_NAME: u8 = 0x08;
pub const AD_TYPE_COMPLETE_NAME: u8 = 0x09;
pub const AD_TYPE_TX_POWER: u8 = 0x0A;
#[allow(dead_code)]
pub const AD_TYPE_SERVICE_DATA_16: u8 = 0x16;
pub const AD_TYPE_MANUFACTURER_DATA: u8 = 0xFF;

pub const ADV_FLAGS_LE_GENERAL_NO_BREDR: u8 = 0x06;
pub const COMPANY_ID_MICROSOFT: u16 = 0x0006;
pub const COMPANY_ID_APPLE: u16 = 0x004C;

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
            AD_TYPE_INCOMPLETE_UUID16 | AD_TYPE_COMPLETE_UUID16 if value.len() >= 2 => {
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
}
