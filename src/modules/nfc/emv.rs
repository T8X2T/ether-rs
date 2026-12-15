//! Zero-heap EMV Contactless (ISO14443-4 / ISO-DEP) APDU builders and BER-TLV parser.

use core::fmt::Write;
use heapless::{String, Vec};

/// `SELECT 2PAY.SYS.DDF01` (PPSE) contactless payment directory APDU.
pub const SELECT_PPSE_APDU: [u8; 20] = [
    0x00, 0xA4, 0x04, 0x00, 0x0E, b'2', b'P', b'A', b'Y', b'.', b'S', b'Y', b'S', b'.', b'D',
    b'D', b'F', b'0', b'1', 0x00,
];

/// Builds `SELECT AID` (`00 A4 04 00 <Lc> <AID> 00`).
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub fn build_select_aid_apdu(aid: &[u8]) -> Option<Vec<u8, 32>> {
    if aid.is_empty() || aid.len() > 16 {
        return None;
    }
    let mut apdu: Vec<u8, 32> = Vec::new();
    let _ = apdu.extend_from_slice(&[0x00, 0xA4, 0x04, 0x00, aid.len() as u8]);
    let _ = apdu.extend_from_slice(aid);
    let _ = apdu.push(0x00);
    Some(apdu)
}

/// Builds `GET PROCESSING OPTIONS` (`80 A8 00 00 <Lc> 83 <pdol_len> <zeros> 00`).
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub fn build_gpo_apdu(pdol_len: usize) -> Vec<u8, 48> {
    let plen = pdol_len.min(32);
    let mut apdu: Vec<u8, 48> = Vec::new();
    let _ = apdu.extend_from_slice(&[0x80, 0xA8, 0x00, 0x00, (plen + 2) as u8, 0x83, plen as u8]);
    for _ in 0..plen {
        let _ = apdu.push(0x00);
    }
    let _ = apdu.push(0x00);
    apdu
}

/// Builds `READ RECORD` (`00 B2 <record> <(sfi << 3) | 0x04> 00`).
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const fn build_read_record_apdu(sfi: u8, record: u8) -> [u8; 5] {
    [0x00, 0xB2, record, (sfi << 3) | 0x04, 0x00]
}

/// Parsed EMV contactless card fields (zero-heap, fixed-size).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmvCardInfo {
    pub aid: Vec<u8, 16>,
    pub app_label: String<24>,
    pub pan_bcd: Vec<u8, 10>,
    /// Expiry date `[YY, MM, DD]` in BCD (from tag `0x5F24`, or `[YY, MM, 0]` from Track 2).
    pub expiry_bcd: [u8; 3],
    pub has_expiry: bool,
    pub cardholder: String<32>,
    pub atc: Option<u16>,
    /// Application File Locator entries `[SFI<<3, first_rec, last_rec, offline_cnt]` (tag `0x94`).
    pub afl: Vec<[u8; 4], 8>,
    /// Total PDOL data length requested in tag `0x9F38`.
    pub pdol_total_len: u8,
}

impl EmvCardInfo {
    pub fn empty() -> Self {
        Self {
            aid: Vec::new(),
            app_label: String::new(),
            pan_bcd: Vec::new(),
            expiry_bcd: [0; 3],
            has_expiry: false,
            cardholder: String::new(),
            atc: None,
            afl: Vec::new(),
            pdol_total_len: 0,
        }
    }

    #[allow(dead_code)]
    pub fn has_any_data(&self) -> bool {
        !self.aid.is_empty() || !self.pan_bcd.is_empty() || !self.app_label.is_empty()
    }

    /// Identifies common payment network from the AID RID prefix.
    #[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
    pub fn brand_name(&self) -> &'static str {
        let a = self.aid.as_slice();
        if a.starts_with(&[0xA0, 0x00, 0x00, 0x00, 0x03]) {
            "Visa"
        } else if a.starts_with(&[0xA0, 0x00, 0x00, 0x00, 0x04, 0x30, 0x60]) {
            "Maestro"
        } else if a.starts_with(&[0xA0, 0x00, 0x00, 0x00, 0x04]) {
            "Mastercard"
        } else if a.starts_with(&[0xA0, 0x00, 0x00, 0x00, 0x25]) {
            "Amex"
        } else if a.starts_with(&[0xA0, 0x00, 0x00, 0x01, 0x52]) {
            "Discover"
        } else if a.starts_with(&[0xA0, 0x00, 0x00, 0x00, 0x65]) {
            "JCB"
        } else if a.starts_with(&[0xA0, 0x00, 0x00, 0x03, 0x33]) {
            "UnionPay"
        } else {
            "EMV Card"
        }
    }

    /// Formats the PAN into `out`. When `masked == true`, middle digits are masked (`4532 **** **** 1234`).
    pub fn format_pan(&self, masked: bool, out: &mut String<24>) {
        out.clear();
        let mut digits: Vec<u8, 20> = Vec::new();
        for &b in &self.pan_bcd {
            let hi = (b >> 4) & 0x0F;
            let lo = b & 0x0F;
            if hi <= 9 {
                let _ = digits.push(hi);
            }
            if lo <= 9 {
                let _ = digits.push(lo);
            }
        }
        let n = digits.len();
        if n == 0 {
            let _ = out.push_str("N/A");
            return;
        }
        for (i, &d) in digits.iter().enumerate() {
            if i > 0 && i % 4 == 0 {
                let _ = out.push(' ');
            }
            let hide = masked && n > 8 && i >= 4 && i < n - 4;
            let ch = if hide { '*' } else { (b'0' + d) as char };
            let _ = out.push(ch);
        }
    }

    /// Formats expiry as `MM/YY` into `out`.
    pub fn format_expiry(&self, out: &mut String<8>) {
        out.clear();
        if !self.has_expiry {
            let _ = out.push_str("--/--");
            return;
        }
        let yy = self.expiry_bcd[0];
        let mm = self.expiry_bcd[1];
        let _ = write!(out, "{:02X}/{:02X}", mm, yy);
    }
}

/// Computes the total byte length requested by an EMV PDOL (tag `0x9F38`) value.
fn parse_pdol_total_len(pdol: &[u8]) -> u8 {
    let mut i = 0usize;
    let mut total: u16 = 0;
    while i < pdol.len() {
        let first = pdol[i];
        i += 1;
        if (first & 0x1F) == 0x1F {
            while i < pdol.len() {
                let b = pdol[i];
                i += 1;
                if (b & 0x80) == 0 {
                    break;
                }
            }
        }
        if i >= pdol.len() {
            break;
        }
        let len_byte = pdol[i];
        i += 1;
        total = total.saturating_add(len_byte as u16);
    }
    total.min(32) as u8
}

/// Parses Track 2 Equivalent Data (`0x57`) for fallback PAN + YYMM expiry if `0x5A`/`0x5F24` are absent.
fn parse_track2_fallback(val: &[u8], info: &mut EmvCardInfo) {
    let mut nibbles: Vec<u8, 40> = Vec::new();
    for &b in val {
        let _ = nibbles.push((b >> 4) & 0x0F);
        let _ = nibbles.push(b & 0x0F);
    }
    let Some(sep_idx) = nibbles.iter().position(|&n| n == 0x0D) else {
        return;
    };
    if info.pan_bcd.is_empty() && sep_idx >= 8 {
        let mut i = 0usize;
        while i < sep_idx && info.pan_bcd.len() < 10 {
            let hi = nibbles[i];
            let lo = if i + 1 < sep_idx { nibbles[i + 1] } else { 0x0F };
            let _ = info.pan_bcd.push((hi << 4) | lo);
            i += 2;
        }
    }
    if !info.has_expiry && sep_idx + 4 < nibbles.len() {
        let yy = (nibbles[sep_idx + 1] << 4) | nibbles[sep_idx + 2];
        let mm = (nibbles[sep_idx + 3] << 4) | nibbles[sep_idx + 4];
        info.expiry_bcd = [yy, mm, 0x00];
        info.has_expiry = true;
    }
}

/// Recursively parses EMV BER-TLV payload bytes into `info` (bounded depth = 6, zero heap).
pub fn parse_emv_tlv(data: &[u8], info: &mut EmvCardInfo) {
    parse_emv_tlv_depth(data, info, 0);
}

fn parse_emv_tlv_depth(data: &[u8], info: &mut EmvCardInfo, depth: u8) {
    if depth >= 6 {
        return;
    }
    let mut i = 0usize;
    while i < data.len() {
        // Skip padding bytes (0x00 / 0xFF)
        if data[i] == 0x00 || data[i] == 0xFF {
            i += 1;
            continue;
        }
        let first = data[i];
        let constructed = (first & 0x20) != 0;
        let mut tag: u16 = first as u16;
        i += 1;
        if (first & 0x1F) == 0x1F {
            if i >= data.len() {
                break;
            }
            tag = (tag << 8) | (data[i] as u16);
            let cont = (data[i] & 0x80) != 0;
            i += 1;
            // Skip any 3rd tag byte if present
            if cont && i < data.len() {
                i += 1;
            }
        }
        if i >= data.len() {
            break;
        }
        let len_first = data[i];
        i += 1;
        let len: usize = if (len_first & 0x80) == 0 {
            len_first as usize
        } else {
            let num_bytes = (len_first & 0x7F) as usize;
            if num_bytes == 0 || num_bytes > 2 || i + num_bytes > data.len() {
                break;
            }
            let mut l = 0usize;
            for _ in 0..num_bytes {
                l = (l << 8) | (data[i] as usize);
                i += 1;
            }
            l
        };
        if i + len > data.len() {
            break;
        }
        let val = &data[i..i + len];
        i += len;

        if constructed {
            parse_emv_tlv_depth(val, info, depth + 1);
            continue;
        }

        match tag {
            0x004F => {
                if info.aid.is_empty() {
                    let take = val.len().min(16);
                    let _ = info.aid.extend_from_slice(&val[..take]);
                }
            }
            0x0050 => {
                if info.app_label.is_empty() {
                    for &b in val {
                        if b.is_ascii_graphic() || b == b' ' {
                            let _ = info.app_label.push(b as char);
                        }
                    }
                }
            }
            0x005A => {
                info.pan_bcd.clear();
                let take = val.len().min(10);
                let _ = info.pan_bcd.extend_from_slice(&val[..take]);
            }
            0x0057 => {
                parse_track2_fallback(val, info);
            }
            0x5F24 => {
                if val.len() >= 2 {
                    info.expiry_bcd[0] = val[0];
                    info.expiry_bcd[1] = val[1];
                    info.expiry_bcd[2] = val.get(2).copied().unwrap_or(0);
                    info.has_expiry = true;
                }
            }
            0x5F20 => {
                if info.cardholder.is_empty() {
                    for &b in val {
                        if b.is_ascii_graphic() || b == b' ' {
                            let _ = info.cardholder.push(b as char);
                        }
                    }
                }
            }
            0x9F36 => {
                if val.len() == 2 {
                    info.atc = Some(u16::from_be_bytes([val[0], val[1]]));
                }
            }
            0x0094 => {
                info.afl.clear();
                for chunk in val.chunks_exact(4) {
                    let _ = info.afl.push([chunk[0], chunk[1], chunk[2], chunk[3]]);
                }
            }
            0x0080 => {
                // GPO Format 1 response: 2 bytes AIP + N*4 bytes AFL
                if val.len() >= 6 && info.afl.is_empty() {
                    for chunk in val[2..].chunks_exact(4) {
                        let _ = info.afl.push([chunk[0], chunk[1], chunk[2], chunk[3]]);
                    }
                }
            }
            0x9F38 => {
                info.pdol_total_len = parse_pdol_total_len(val);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emv_ber_tlv_parses_aid_label_pan_expiry_name_and_atc() {
        // Constructed 0x70 record containing:
        // 0x4F (7B AID: Visa A0000000031010)
        // 0x50 (9B App Label: "VISA DEBIT" -> 10B)
        // 0x5A (8B PAN: 4532 1234 5678 9012)
        // 0x5F24 (3B Expiry: 28 12 31 -> 12/28)
        // 0x5F20 (8B Name: "DOE/JANE")
        // 0x9F36 (2B ATC: 0x0042)
        let record: &[u8] = &[
            0x70, 0x35,
            0x4F, 0x07, 0xA0, 0x00, 0x00, 0x00, 0x03, 0x10, 0x10,
            0x50, 0x0A, b'V', b'I', b'S', b'A', b' ', b'D', b'E', b'B', b'I', b'T',
            0x5A, 0x08, 0x45, 0x32, 0x12, 0x34, 0x56, 0x78, 0x90, 0x12,
            0x5F, 0x24, 0x03, 0x28, 0x12, 0x31,
            0x5F, 0x20, 0x08, b'D', b'O', b'E', b'/', b'J', b'A', b'N', b'E',
            0x9F, 0x36, 0x02, 0x00, 0x42,
        ];
        let mut info = EmvCardInfo::empty();
        parse_emv_tlv(record, &mut info);

        assert_eq!(info.aid.as_slice(), &[0xA0, 0x00, 0x00, 0x00, 0x03, 0x10, 0x10]);
        assert_eq!(info.brand_name(), "Visa");
        assert_eq!(info.app_label.as_str(), "VISA DEBIT");
        assert_eq!(info.cardholder.as_str(), "DOE/JANE");
        assert_eq!(info.atc, Some(0x0042));

        let mut masked: String<24> = String::new();
        info.format_pan(true, &mut masked);
        assert_eq!(masked.as_str(), "4532 **** **** 9012");

        let mut full: String<24> = String::new();
        info.format_pan(false, &mut full);
        assert_eq!(full.as_str(), "4532 1234 5678 9012");

        let mut exp: String<8> = String::new();
        info.format_expiry(&mut exp);
        assert_eq!(exp.as_str(), "12/28");
    }

    #[test]
    fn emv_gpo_format1_and_track2_fallback() {
        // Format 1 GPO response (0x80): AIP=1980, AFL=[08 01 02 00]
        let gpo: &[u8] = &[0x80, 0x06, 0x19, 0x80, 0x08, 0x01, 0x02, 0x00];
        let mut info = EmvCardInfo::empty();
        parse_emv_tlv(gpo, &mut info);
        assert_eq!(info.afl.as_slice(), &[[0x08, 0x01, 0x02, 0x00]]);

        // Track 2 fallback (0x57): 5413 3300 8900 1234 D 2705 ...
        let trk2: &[u8] = &[
            0x70, 0x0E,
            0x57, 0x0C, 0x54, 0x13, 0x33, 0x00, 0x89, 0x00, 0x12, 0x34, 0xD2, 0x70, 0x51, 0x01,
        ];
        parse_emv_tlv(trk2, &mut info);
        let mut pan: String<24> = String::new();
        info.format_pan(true, &mut pan);
        assert_eq!(pan.as_str(), "5413 **** **** 1234");
        let mut exp: String<8> = String::new();
        info.format_expiry(&mut exp);
        assert_eq!(exp.as_str(), "05/27");
    }
}
