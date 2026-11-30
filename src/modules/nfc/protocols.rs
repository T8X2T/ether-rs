use heapless::Vec;

#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const DEFAULT_MIFARE_KEYS: [[u8; 6]; 15] = [
    [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
    [0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5],
    [0xB0, 0xB1, 0xB2, 0xB3, 0xB4, 0xB5],
    [0x4D, 0x3A, 0x99, 0xC3, 0x51, 0xDD],
    [0x1A, 0x98, 0x2C, 0x7E, 0x45, 0x9A],
    [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF],
    [0x71, 0x4C, 0x5C, 0x88, 0x6E, 0x97],
    [0x58, 0x7E, 0xE5, 0xF9, 0x35, 0x0F],
    [0xA0, 0x47, 0x8C, 0xC3, 0x90, 0x91],
    [0x53, 0x3C, 0xB6, 0xC7, 0x23, 0xF6],
    [0x8F, 0xD0, 0xA4, 0xF2, 0x56, 0xE9],
    [0xA6, 0x45, 0x98, 0xA7, 0x74, 0x78],
    [0x26, 0x94, 0x0B, 0x21, 0xFF, 0x5D],
    [0xFC, 0x00, 0x01, 0x87, 0x78, 0xF7],
    [0x00, 0x00, 0x0F, 0xFE, 0x24, 0x88],
];

pub const PN532_PREAMBLE: u8 = 0x00;
pub const PN532_STARTCODE1: u8 = 0x00;
pub const PN532_STARTCODE2: u8 = 0xFF;
pub const PN532_POSTAMBLE: u8 = 0x00;
pub const PN532_HOSTTOPN532: u8 = 0xD4;
pub const PN532_PN532TOHOST: u8 = 0xD5;
pub const PN532_I2C_READY: u8 = 0x01;

pub const PN532_ACK_FRAME: [u8; 6] = [0x00, 0x00, 0xFF, 0x00, 0xFF, 0x00];

pub const CMD_GETFIRMWAREVERSION: u8 = 0x02;
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const CMD_SAMCONFIGURATION: u8 = 0x14;
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const CMD_POWERDOWN: u8 = 0x16;
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const CMD_INDATAEXCHANGE: u8 = 0x40;
pub const CMD_INLISTPASSIVETARGET: u8 = 0x4A;
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const CMD_TGINITASTARGET: u8 = 0x8C;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FirmwareVersion {
    pub ic: u8,
    pub ver: u8,
    pub rev: u8,
    pub support: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Iso14443aTag {
    pub target_num: u8,
    pub atqa: [u8; 2],
    pub sak: u8,
    pub uid: Vec<u8, 10>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameError {
    NotReady,
    Nack,
    InvalidFrame,
}

pub fn build_pn532_command_frame(payload: &[u8]) -> Result<Vec<u8, 64>, FrameError> {
    if payload.is_empty() || payload.len() + 8 > 64 {
        return Err(FrameError::InvalidFrame);
    }
    let mut frame: Vec<u8, 64> = Vec::new();
    let len = (payload.len() + 1) as u8;
    let lcs = (!len).wrapping_add(1);

    let _ = frame.push(PN532_PREAMBLE);
    let _ = frame.push(PN532_STARTCODE1);
    let _ = frame.push(PN532_STARTCODE2);
    let _ = frame.push(len);
    let _ = frame.push(lcs);
    let _ = frame.push(PN532_HOSTTOPN532);

    let mut sum = PN532_HOSTTOPN532;
    for &b in payload {
        let _ = frame.push(b);
        sum = sum.wrapping_add(b);
    }
    let dcs = (!sum).wrapping_add(1);
    let _ = frame.push(dcs);
    let _ = frame.push(PN532_POSTAMBLE);
    Ok(frame)
}

pub fn strip_i2c_ready(raw_i2c: &[u8]) -> Result<&[u8], FrameError> {
    if raw_i2c.first() != Some(&PN532_I2C_READY) {
        return Err(FrameError::NotReady);
    }
    Ok(&raw_i2c[1..])
}

pub fn parse_pn532_ack(raw_i2c: &[u8]) -> Result<(), FrameError> {
    let payload = strip_i2c_ready(raw_i2c)?;
    if payload.len() < PN532_ACK_FRAME.len() || payload[..6] != PN532_ACK_FRAME {
        return Err(FrameError::Nack);
    }
    Ok(())
}

pub fn parse_pn532_response(
    raw_i2c: &[u8],
    expected_cmd: u8,
    out: &mut [u8],
) -> Result<usize, FrameError> {
    let body = strip_i2c_ready(raw_i2c)?;
    // Skip any leading 0x00 preamble bytes before the 0x00 0x00 0xFF sync sequence.
    let mut start = 0usize;
    while start + 6 < body.len() && body[start] == 0x00 && body[start + 1] == 0x00 && body[start + 2] == 0x00 {
        start += 1;
    }
    let frame = &body[start..];
    if frame.len() < 9 || frame[0] != 0x00 || frame[1] != 0x00 || frame[2] != 0xFF {
        return Err(FrameError::InvalidFrame);
    }
    let len = frame[3] as usize;
    let lcs = frame[4];
    if (len as u8).wrapping_add(lcs) != 0 || len < 2 || 5 + len >= frame.len() {
        return Err(FrameError::InvalidFrame);
    }
    if frame[5] != PN532_PN532TOHOST || frame[6] != expected_cmd.wrapping_add(1) {
        return Err(FrameError::InvalidFrame);
    }
    let mut sum = 0u8;
    for &b in &frame[5..5 + len] {
        sum = sum.wrapping_add(b);
    }
    let dcs = frame[5 + len];
    if sum.wrapping_add(dcs) != 0 {
        return Err(FrameError::InvalidFrame);
    }
    let data_len = len - 2;
    let copy_len = data_len.min(out.len());
    out[..copy_len].copy_from_slice(&frame[7..7 + copy_len]);
    Ok(copy_len)
}

pub fn parse_firmware_version(payload: &[u8]) -> Result<FirmwareVersion, FrameError> {
    if payload.len() < 4 {
        return Err(FrameError::InvalidFrame);
    }
    Ok(FirmwareVersion {
        ic: payload[0],
        ver: payload[1],
        rev: payload[2],
        support: payload[3],
    })
}

pub fn parse_in_list_passive_target(payload: &[u8]) -> Result<Option<Iso14443aTag>, FrameError> {
    if payload.is_empty() || payload[0] == 0 {
        return Ok(None);
    }
    if payload.len() < 7 {
        return Err(FrameError::InvalidFrame);
    }
    let target_num = payload[1];
    let atqa = [payload[2], payload[3]];
    let sak = payload[4];
    let uid_len = payload[5] as usize;
    if uid_len == 0 || uid_len > 10 || payload.len() < 6 + uid_len {
        return Err(FrameError::InvalidFrame);
    }
    let mut uid = Vec::new();
    let _ = uid.extend_from_slice(&payload[6..6 + uid_len]);
    Ok(Some(Iso14443aTag {
        target_num,
        atqa,
        sak,
        uid,
    }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NfcDeviceType {
    MifareClassic1K,
    MifareClassic4K,
    Ntag213,
    Ntag215,
    Ntag216,
    Ultralight,
    Iso14443a,
}

impl NfcDeviceType {
    pub const fn flipper_name(self) -> &'static str {
        match self {
            Self::MifareClassic1K => "Mifare Classic 1K",
            Self::MifareClassic4K => "Mifare Classic 4K",
            Self::Ntag213 => "NTAG213",
            Self::Ntag215 => "NTAG215",
            Self::Ntag216 => "NTAG216",
            Self::Ultralight => "Mifare Ultralight",
            Self::Iso14443a => "ISO14443-3A",
        }
    }

    pub fn from_flipper_name(s: &str) -> Self {
        match s.trim() {
            "Mifare Classic 1K" | "Mifare Classic" => Self::MifareClassic1K,
            "Mifare Classic 4K" => Self::MifareClassic4K,
            "NTAG213" => Self::Ntag213,
            "NTAG215" => Self::Ntag215,
            "NTAG216" => Self::Ntag216,
            "Mifare Ultralight" | "NTAG/Ultralight" => Self::Ultralight,
            _ => Self::Iso14443a,
        }
    }

    #[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
    pub const fn ntag_page_count(self) -> u8 {
        match self {
            Self::Ntag213 => 45,
            Self::Ntag215 => 135,
            Self::Ntag216 => 231,
            Self::Ultralight => 16,
            _ => 0,
        }
    }

    pub const fn mifare_sector_count(self) -> u8 {
        match self {
            Self::MifareClassic1K => 16,
            Self::MifareClassic4K => 40,
            _ => 0,
        }
    }
}

/// Returns `(first_block, block_count)` for a MIFARE Classic 1K/4K sector.
/// Sectors `0..32` have 4 blocks each; sectors `32..40` (4K) have 16 blocks each.
pub const fn mifare_sector_layout(sector: u8) -> (u8, u8) {
    if sector < 32 {
        (sector * 4, 4)
    } else {
        (128 + (sector - 32) * 16, 16)
    }
}

/// Returns `true` if `block` is a safe writable MIFARE Classic data block
/// (skips block 0 manufacturer UID and every sector trailer block).
pub const fn is_writable_mifare_block(block: u8) -> bool {
    if block == 0 {
        return false;
    }
    if block < 128 {
        (block % 4) != 3
    } else {
        ((block - 128) % 16) != 15
    }
}

/// Returns `true` if `page` is a safe writable NTAG/Ultralight user page
/// (skips pages 0..4 UID/lock/CC and the final 5 configuration/lock/password pages).
pub const fn is_writable_ntag_page(dev_type: NfcDeviceType, page: u8) -> bool {
    let total = dev_type.ntag_page_count();
    if total <= 9 {
        return false;
    }
    page >= 4 && page < total.saturating_sub(5)
}

#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub fn classify_iso14443a(atqa: [u8; 2], sak: u8, cc_size_byte: Option<u8>) -> NfcDeviceType {
    match sak {
        0x08 | 0x88 => NfcDeviceType::MifareClassic1K,
        0x18 => NfcDeviceType::MifareClassic4K,
        0x00 if atqa == [0x00, 0x44] => match cc_size_byte {
            Some(0x12) => NfcDeviceType::Ntag213,
            Some(0x3E) => NfcDeviceType::Ntag215,
            Some(0x6D) => NfcDeviceType::Ntag216,
            _ => NfcDeviceType::Ultralight,
        },
        _ => NfcDeviceType::Iso14443a,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NfcDump {
    pub device_type: NfcDeviceType,
    pub uid: Vec<u8, 10>,
    pub atqa: [u8; 2],
    pub sak: u8,
    pub blocks: Vec<[u8; 16], 256>,
    pub pages: Vec<[u8; 4], 231>,
}

impl NfcDump {
    pub fn new(device_type: NfcDeviceType, uid: Vec<u8, 10>, atqa: [u8; 2], sak: u8) -> Self {
        Self {
            device_type,
            uid,
            atqa,
            sak,
            blocks: Vec::new(),
            pages: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pn532_command_frame_and_ack_parsing() {
        let frame = build_pn532_command_frame(&[CMD_GETFIRMWAREVERSION]).unwrap();
        assert_eq!(frame.as_slice(), &[0x00, 0x00, 0xFF, 0x02, 0xFE, 0xD4, 0x02, 0x2A, 0x00]);

        let ack_raw = [0x01, 0x00, 0x00, 0xFF, 0x00, 0xFF, 0x00];
        assert_eq!(parse_pn532_ack(&ack_raw), Ok(()));
        assert_eq!(strip_i2c_ready(&ack_raw).unwrap().len(), 6);

        let busy_raw = [0x00, 0x00, 0x00, 0xFF, 0x00, 0xFF, 0x00];
        assert_eq!(parse_pn532_ack(&busy_raw), Err(FrameError::NotReady));

        let bad_ack = [0x01, 0x00, 0x00, 0xFF, 0x01, 0xFF, 0x00];
        assert_eq!(parse_pn532_ack(&bad_ack), Err(FrameError::Nack));
    }

    #[test]
    fn pn532_response_dcs_firmware_and_inlist_decoding() {
        // GetFirmwareVersion (0x02 -> 0x03): IC=0x32, Ver=1, Rev=6, Support=7; DCS = !(D5+03+32+01+06+07)+1 = E8
        let fw_raw = [0x01, 0x00, 0x00, 0xFF, 0x06, 0xFA, 0xD5, 0x03, 0x32, 0x01, 0x06, 0x07, 0xE8, 0x00];
        let mut payload = [0u8; 32];
        let n = parse_pn532_response(&fw_raw, CMD_GETFIRMWAREVERSION, &mut payload).unwrap();
        assert_eq!(n, 4);
        assert_eq!(
            parse_firmware_version(&payload[..n]).unwrap(),
            FirmwareVersion {
                ic: 0x32,
                ver: 1,
                rev: 6,
                support: 7,
            }
        );

        // Corrupt DCS -> must reject
        let mut bad_dcs = fw_raw;
        bad_dcs[12] ^= 0x01;
        assert_eq!(
            parse_pn532_response(&bad_dcs, CMD_GETFIRMWAREVERSION, &mut payload),
            Err(FrameError::InvalidFrame)
        );

        // InListPassiveTarget (0x4A -> 0x4B): NbTg=1, Tg=1, ATQA=00 04, SAK=08, UID=[DE AD BE EF]
        // Data = [D5, 4B, 01, 01, 00, 04, 08, 04, DE, AD, BE, EF], LEN=12 (0x0C), LCS=0xF4
        let data = [0xD5u8, 0x4B, 0x01, 0x01, 0x00, 0x04, 0x08, 0x04, 0xDE, 0xAD, 0xBE, 0xEF];
        let sum = data.iter().fold(0u8, |acc, &b| acc.wrapping_add(b));
        let dcs = (!sum).wrapping_add(1);
        let mut inlist_raw = [0u8; 20];
        inlist_raw[0] = 0x01;
        inlist_raw[1] = 0x00;
        inlist_raw[2] = 0x00;
        inlist_raw[3] = 0xFF;
        inlist_raw[4] = 0x0C;
        inlist_raw[5] = 0xF4;
        inlist_raw[6..18].copy_from_slice(&data);
        inlist_raw[18] = dcs;
        inlist_raw[19] = 0x00;

        let n2 = parse_pn532_response(&inlist_raw, CMD_INLISTPASSIVETARGET, &mut payload).unwrap();
        let tag = parse_in_list_passive_target(&payload[..n2]).unwrap().unwrap();
        assert_eq!(tag.target_num, 1);
        assert_eq!(tag.atqa, [0x00, 0x04]);
        assert_eq!(tag.sak, 0x08);
        assert_eq!(tag.uid.as_slice(), &[0xDE, 0xAD, 0xBE, 0xEF]);
        assert_eq!(
            classify_iso14443a(tag.atqa, tag.sak, None),
            NfcDeviceType::MifareClassic1K
        );

        // Empty target count
        assert_eq!(parse_in_list_passive_target(&[0x00]), Ok(None));
    }

    #[test]
    fn mifare_4k_sector_layout_and_write_safety_guards() {
        assert_eq!(NfcDeviceType::MifareClassic1K.mifare_sector_count(), 16);
        assert_eq!(NfcDeviceType::MifareClassic4K.mifare_sector_count(), 40);
        assert_eq!(mifare_sector_layout(0), (0, 4));
        assert_eq!(mifare_sector_layout(31), (124, 4));
        assert_eq!(mifare_sector_layout(32), (128, 16));
        assert_eq!(mifare_sector_layout(39), (240, 16));

        // Block 0 (manufacturer) and sector trailers (3, 7, ..., 127, 143, ..., 255) are protected.
        assert!(!is_writable_mifare_block(0));
        assert!(is_writable_mifare_block(1));
        assert!(!is_writable_mifare_block(3));
        assert!(!is_writable_mifare_block(127));
        assert!(is_writable_mifare_block(128));
        assert!(!is_writable_mifare_block(143));
        assert!(!is_writable_mifare_block(255));

        // NTAG user pages skip 0..4 and last 5 config/lock pages.
        assert!(!is_writable_ntag_page(NfcDeviceType::Ntag215, 3));
        assert!(is_writable_ntag_page(NfcDeviceType::Ntag215, 4));
        assert!(is_writable_ntag_page(NfcDeviceType::Ntag215, 129));
        assert!(!is_writable_ntag_page(NfcDeviceType::Ntag215, 130));
    }
}
