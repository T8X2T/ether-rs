use crate::modules::{
    ir::protocols::{IrFrame, IrProtocol},
    nfc::protocols::{NfcDeviceType, NfcDump},
    rf::protocols::{DecodedSubGhz, SubGhzProtocol},
};
use crate::storage::sd_browser::EtherFolder;
use core::fmt::Write;
use heapless::{String, Vec};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubGhzRawFile {
    pub frequency_hz: u32,
    #[allow(dead_code)]
    pub preset: String<40>,
    pub protocol: Option<SubGhzProtocol>,
    pub bits: u8,
    pub key: u64,
    pub te_us: u16,
    pub serial: u32,
    pub btn: u8,
    pub cnt: u16,
    pub extra: u8,
    pub raw_data: Vec<i32, 512>,
}

impl SubGhzRawFile {
    pub const fn is_truncated(&self) -> bool {
        (self.extra & 0x04) != 0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IrSignalFile {
    pub is_raw: bool,
    pub protocol: IrProtocol,
    pub frequency_hz: u32,
    pub address: u16,
    pub command: u8,
    pub raw_data: Vec<i32, 256>,
}

/// Formats a sequential 8.3 capture filename (`<prefix><4-hex>.<ext>`, e.g. `CAP0001.SUB`).
pub fn format_capture_filename(prefix: &str, seq: u16, ext: &str, out: &mut String<16>) {
    out.clear();
    let _ = write!(out, "{}{:04X}{}", prefix, seq, ext);
}

#[allow(dead_code)]
pub fn format_sub_raw_header(freq_hz: u32, out: &mut String<128>) {
    out.clear();
    let _ = write!(
        out,
        "Filetype: Flipper SubGhz RAW File\nVersion: 1\nFrequency: {}\nPreset: FuriHalSubGhzPresetOok650Async\nProtocol: RAW\n",
        freq_hz
    );
}

#[allow(dead_code)]
pub fn format_sub_raw_chunk(chunk: &[i32], out: &mut String<128>) {
    out.clear();
    let _ = out.push_str("RAW_Data:");
    for &v in chunk {
        let _ = write!(out, " {}", v);
    }
    let _ = out.push('\n');
}

#[allow(dead_code)]
pub fn format_sub_decoded(freq_hz: u32, dec: &DecodedSubGhz, out: &mut String<256>) {
    out.clear();
    let _ = write!(
        out,
        "Filetype: Flipper SubGhz Key File\nVersion: 1\nFrequency: {}\nPreset: FuriHalSubGhzPresetOok650Async\nProtocol: {}\nBit: {}\nKey: {:016X}\nTE: {}\n",
        freq_hz,
        dec.protocol.flipper_name(),
        dec.bits,
        dec.key,
        dec.te_us
    );
    match dec.protocol {
        SubGhzProtocol::KeeLoq => {
            let _ = write!(
                out,
                "Serial: {:07X}\nBtn: {:X}\nVLow: {}\nRepeat: {}\n",
                dec.serial,
                dec.btn,
                dec.keeloq_vlow() as u8,
                dec.keeloq_repeat() as u8
            );
        }
        SubGhzProtocol::SomfyTelis => {
            let _ = write!(
                out,
                "Serial: {:06X}\nBtn: {:X}\nCnt: {:04X}\nExtra: {:02X}\n",
                dec.serial, dec.btn, dec.cnt, dec.extra
            );
        }
        _ => {}
    }
}

pub fn parse_sub_line(line: &str, out: &mut SubGhzRawFile) {
    if let Some(val) = line.strip_prefix("Frequency:") {
        if let Ok(hz) = val.trim().parse::<u32>() {
            out.frequency_hz = hz;
        }
    } else if let Some(val) = line.strip_prefix("Preset:") {
        out.preset.clear();
        let _ = out.preset.push_str(val.trim());
    } else if let Some(val) = line.strip_prefix("Protocol:") {
        out.protocol = SubGhzProtocol::from_flipper_name(val);
    } else if let Some(val) = line.strip_prefix("Bit:") {
        if let Ok(b) = val.trim().parse::<u8>() {
            out.bits = b;
        }
    } else if let Some(val) = line.strip_prefix("Key:") {
        let mut acc: u64 = 0;
        let mut has_hex = false;
        for ch in val.chars() {
            if let Some(d) = ch.to_digit(16) {
                acc = (acc << 4) | (d as u64);
                has_hex = true;
            }
        }
        if has_hex {
            out.key = acc;
        }
    } else if let Some(val) = line.strip_prefix("TE:") {
        if let Ok(te) = val.trim().parse::<u16>() {
            out.te_us = te;
        }
    } else if let Some(val) = line.strip_prefix("Serial:") {
        if let Ok(ser) = u32::from_str_radix(val.trim(), 16) {
            out.serial = ser;
        }
    } else if let Some(val) = line.strip_prefix("Btn:") {
        if let Ok(b) = u8::from_str_radix(val.trim(), 16) {
            out.btn = b;
        }
    } else if let Some(val) = line.strip_prefix("Cnt:") {
        if let Ok(c) = u16::from_str_radix(val.trim(), 16) {
            out.cnt = c;
        }
    } else if let Some(val) = line.strip_prefix("Extra:") {
        if let Ok(ex) = u8::from_str_radix(val.trim(), 16) {
            out.extra = ex;
        }
    } else if let Some(val) = line.strip_prefix("VLow:") {
        if val.trim() == "1" {
            out.extra |= 0x01;
        }
    } else if let Some(val) = line.strip_prefix("Repeat:") {
        if val.trim() == "1" {
            out.extra |= 0x02;
        }
    } else if let Some(val) = line.strip_prefix("RAW_Data:") {
        for tok in val.split_whitespace() {
            if let Ok(dur) = tok.parse::<i32>()
                && out.raw_data.push(dur).is_err()
            {
                out.extra |= 0x04;
            }
        }
    }
}

#[allow(dead_code)]
pub fn format_ir_parsed(name: &str, frame: &IrFrame, out: &mut String<192>) {
    out.clear();
    let _ = write!(
        out,
        "Filetype: IR signals file\nVersion: 1\nname: {}\ntype: parsed\nprotocol: {}\naddress: {:02X} {:02X} 00 00\ncommand: {:02X} 00 00 00\n",
        name,
        frame.protocol.flipper_name(),
        frame.address & 0xFF,
        (frame.address >> 8) & 0xFF,
        frame.command
    );
}

#[allow(dead_code)]
pub fn format_ir_raw_header(name: &str, freq_hz: u32, out: &mut String<160>) {
    out.clear();
    let _ = write!(
        out,
        "Filetype: IR signals file\nVersion: 1\nname: {}\ntype: raw\nfrequency: {}\nduty_cycle: 0.330000\ndata:",
        name, freq_hz
    );
}

pub fn parse_ir_line(line: &str, out: &mut IrSignalFile) {
    if let Some(val) = line.strip_prefix("type:") {
        out.is_raw = val.trim() == "raw";
    } else if let Some(val) = line.strip_prefix("protocol:") {
        if let Some(proto) = IrProtocol::from_flipper_name(val) {
            out.protocol = proto;
        }
    } else if let Some(val) = line.strip_prefix("frequency:") {
        if let Ok(hz) = val.trim().parse::<u32>() {
            out.frequency_hz = hz;
        }
    } else if let Some(val) = line.strip_prefix("address:") {
        let mut bytes = [0u8; 2];
        for (i, tok) in val.split_whitespace().take(2).enumerate() {
            if let Ok(b) = u8::from_str_radix(tok, 16) {
                bytes[i] = b;
            }
        }
        out.address = (bytes[0] as u16) | ((bytes[1] as u16) << 8);
    } else if let Some(val) = line.strip_prefix("command:") {
        if let Some(tok) = val.split_whitespace().next()
            && let Ok(b) = u8::from_str_radix(tok, 16)
        {
            out.command = b;
        }
    } else if let Some(val) = line.strip_prefix("data:") {
        for (idx, tok) in val.split_whitespace().enumerate() {
            if let Ok(dur) = tok.parse::<u32>() {
                let signed = if idx % 2 == 0 {
                    dur.min(0x7FFF) as i32
                } else {
                    -(dur.min(0x7FFF) as i32)
                };
                let _ = out.raw_data.push(signed);
            }
        }
    }
}

#[allow(dead_code)]
pub fn format_nfc_header(dump: &NfcDump, out: &mut String<320>) {
    out.clear();
    let _ = write!(
        out,
        "Filetype: Flipper NFC device\nVersion: 2\nDevice type: {}\nUID:",
        dump.device_type.flipper_name()
    );
    for &b in &dump.uid {
        let _ = write!(out, " {:02X}", b);
    }
    let _ = write!(
        out,
        "\nATQA: {:02X} {:02X}\nSAK: {:02X}\n",
        dump.atqa[0], dump.atqa[1], dump.sak
    );
    if !dump.ats.is_empty() {
        let _ = out.push_str("ATS:");
        for &b in &dump.ats {
            let _ = write!(out, " {:02X}", b);
        }
        let _ = out.push('\n');
    }
    if let Some(emv) = dump.emv.as_ref() {
        if !emv.app_label.is_empty() {
            let _ = writeln!(out, "Application: {}", emv.app_label.as_str());
        }
        if !emv.aid.is_empty() {
            let _ = out.push_str("AID:");
            for &b in &emv.aid {
                let _ = write!(out, " {:02X}", b);
            }
            let _ = out.push('\n');
        }
        let mut masked_pan: String<24> = String::new();
        emv.format_pan(true, &mut masked_pan);
        let _ = writeln!(out, "Masked PAN: {}", masked_pan.as_str());
        if emv.has_expiry {
            let mut exp: String<8> = String::new();
            emv.format_expiry(&mut exp);
            let _ = writeln!(out, "Expiry: {}", exp.as_str());
        }
        if let Some(atc) = emv.atc {
            let _ = writeln!(out, "ATC: {:04X}", atc);
        }
    }
}

#[allow(dead_code)]
pub fn format_nfc_block(idx: usize, block: &[u8; 16], out: &mut String<96>) {
    out.clear();
    let _ = write!(out, "Block {}:", idx);
    for &b in block {
        let _ = write!(out, " {:02X}", b);
    }
    let _ = out.push('\n');
}

#[allow(dead_code)]
pub fn format_nfc_srix_block(idx: usize, block: &[u8; 4], out: &mut String<64>) {
    out.clear();
    let _ = writeln!(
        out,
        "Block {}: {:02X} {:02X} {:02X} {:02X}",
        idx, block[0], block[1], block[2], block[3]
    );
}

#[allow(dead_code)]
pub fn format_nfc_page(idx: usize, page: &[u8; 4], out: &mut String<64>) {
    out.clear();
    let _ = writeln!(
        out,
        "Page {}: {:02X} {:02X} {:02X} {:02X}",
        idx, page[0], page[1], page[2], page[3]
    );
}

pub fn parse_nfc_line(line: &str, out: &mut NfcDump) {
    if let Some(val) = line.strip_prefix("Device type:") {
        out.device_type = NfcDeviceType::from_flipper_name(val);
    } else if let Some(val) = line.strip_prefix("UID:") {
        out.uid.clear();
        for tok in val.split_whitespace() {
            if let Ok(b) = u8::from_str_radix(tok, 16) {
                let _ = out.uid.push(b);
            }
        }
    } else if let Some(val) = line.strip_prefix("ATQA:") {
        let mut idx = 0;
        for tok in val.split_whitespace().take(2) {
            if let Ok(b) = u8::from_str_radix(tok, 16) {
                out.atqa[idx] = b;
                idx += 1;
            }
        }
    } else if let Some(val) = line.strip_prefix("SAK:") {
        if let Ok(b) = u8::from_str_radix(val.trim(), 16) {
            out.sak = b;
        }
    } else if let Some(val) = line.strip_prefix("ATS:") {
        out.ats.clear();
        for tok in val.split_whitespace() {
            if let Ok(b) = u8::from_str_radix(tok, 16) {
                let _ = out.ats.push(b);
            }
        }
    } else if let Some(rest) = line.strip_prefix("Block ") {
        if let Some((_, data)) = rest.split_once(':') {
            let mut blk = [0u8; 16];
            let mut count = 0;
            for tok in data.split_whitespace().take(16) {
                if let Ok(b) = u8::from_str_radix(tok, 16) {
                    blk[count] = b;
                    count += 1;
                }
            }
            if count == 16 {
                let _ = out.blocks.push(blk);
            } else if count == 4 {
                let _ = out.pages.push([blk[0], blk[1], blk[2], blk[3]]);
            }
        }
    } else if let Some(rest) = line.strip_prefix("Page ")
        && let Some((_, data)) = rest.split_once(':')
    {
        let mut pg = [0u8; 4];
        let mut count = 0;
        for tok in data.split_whitespace().take(4) {
            if let Ok(b) = u8::from_str_radix(tok, 16) {
                pg[count] = b;
                count += 1;
            }
        }
        if count == 4 {
            let _ = out.pages.push(pg);
        }
    }
}

pub const MAX_IR_INDEX_SIGNALS: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IrSignalEntry {
    pub name: String<24>,
    pub is_raw: bool,
    pub frequency_hz: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilePreview {
    pub folder: EtherFolder,
    pub name: String<64>,
    pub size_bytes: u32,
    pub line_count: u16,
    pub lines: Vec<String<44>, 4>,
    pub ir_signals: Vec<IrSignalEntry, MAX_IR_INDEX_SIGNALS>,
}

impl FilePreview {
    pub const fn empty_const(folder: EtherFolder) -> Self {
        Self {
            folder,
            name: String::new(),
            size_bytes: 0,
            line_count: 0,
            lines: Vec::new(),
            ir_signals: Vec::new(),
        }
    }

    pub fn empty(folder: EtherFolder, name: &str) -> Self {
        let mut s = String::new();
        let _ = s.push_str(name);
        Self {
            folder,
            name: s,
            size_bytes: 0,
            line_count: 0,
            lines: Vec::new(),
            ir_signals: Vec::new(),
        }
    }
}

/// Parses a lightweight index of up to 32 named signals from a Flipper `.ir` file.
pub fn parse_ir_index(text: &str) -> Vec<IrSignalEntry, MAX_IR_INDEX_SIGNALS> {
    let mut list: Vec<IrSignalEntry, MAX_IR_INDEX_SIGNALS> = Vec::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if let Some(val) = line.strip_prefix("name:") {
            let mut nm: String<24> = String::new();
            for ch in val.trim().chars().take(24) {
                let _ = nm.push(ch);
            }
            let _ = list.push(IrSignalEntry {
                name: nm,
                is_raw: false,
                frequency_hz: 38_000,
            });
        } else if let Some(last) = list.last_mut() {
            if let Some(val) = line.strip_prefix("type:") {
                last.is_raw = val.trim().eq_ignore_ascii_case("raw");
            } else if let Some(val) = line.strip_prefix("frequency:")
                && let Ok(hz) = val.trim().parse::<u32>()
            {
                last.frequency_hz = hz;
            }
        }
    }
    list
}

/// Parses only the `target_idx`-th named signal block from a multi-button Flipper `.ir` file.
#[cfg_attr(target_arch = "xtensa", allow(dead_code))]
pub fn parse_ir_signal_by_index(text: &str, target_idx: usize) -> Option<IrSignalFile> {
    let mut sig = IrSignalFile {
        is_raw: false,
        protocol: IrProtocol::Nec,
        frequency_hz: 38_000,
        address: 0,
        command: 0,
        raw_data: Vec::new(),
    };
    let mut cur_idx: Option<usize> = None;
    let mut matched = false;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.starts_with("name:") {
            cur_idx = Some(cur_idx.map_or(0, |i| i + 1));
            if cur_idx == Some(target_idx) {
                matched = true;
            } else if matched {
                break;
            }
            continue;
        }
        if cur_idx == Some(target_idx) || (cur_idx.is_none() && target_idx == 0) {
            parse_ir_line(line, &mut sig);
        }
    }

    if matched || (cur_idx.is_none() && target_idx == 0) {
        Some(sig)
    } else {
        None
    }
}

#[inline(never)]
pub fn build_preview_into(
    folder: EtherFolder,
    filename: &str,
    size_bytes: u32,
    content: &str,
    preview: &mut FilePreview,
) {
    preview.folder = folder;
    preview.name.clear();
    let _ = preview.name.push_str(filename);
    preview.size_bytes = size_bytes;
    preview.line_count = 0;
    preview.lines.clear();
    preview.ir_signals.clear();

    match folder {
        EtherFolder::SubGhz => {
            let mut frequency_hz: u32 = 433_920_000;
            let mut protocol: Option<SubGhzProtocol> = None;
            let mut bits: u8 = 0;
            let mut key: u64 = 0;
            let mut te_us: u32 = 0;
            let mut raw_count: usize = 0;
            let mut p0: i32 = 0;
            let mut p1: i32 = 0;
            for line in content.lines() {
                preview.line_count = preview.line_count.saturating_add(1);
                let l = line.trim();
                if let Some(v) = l.strip_prefix("Frequency:") {
                    if let Ok(hz) = v.trim().parse::<u32>() {
                        frequency_hz = hz;
                    }
                } else if let Some(v) = l.strip_prefix("Protocol:") {
                    protocol = SubGhzProtocol::from_flipper_name(v.trim());
                } else if let Some(v) = l.strip_prefix("Bit:") {
                    if let Ok(b) = v.trim().parse::<u8>() {
                        bits = b;
                    }
                } else if let Some(v) = l.strip_prefix("Key:") {
                    let mut val = 0u64;
                    for tok in v.split_whitespace() {
                        if let Ok(byte) = u8::from_str_radix(tok, 16) {
                            val = (val << 8) | (byte as u64);
                        }
                    }
                    key = val;
                } else if let Some(v) = l.strip_prefix("TE:") {
                    if let Ok(t) = v.trim().parse::<u32>() {
                        te_us = t;
                    }
                } else if let Some(v) = l.strip_prefix("RAW_Data:") {
                    for tok in v.split_whitespace() {
                        if let Ok(p) = tok.parse::<i32>() {
                            if raw_count == 0 {
                                p0 = p;
                            } else if raw_count == 1 {
                                p1 = p;
                            }
                            raw_count = raw_count.saturating_add(1);
                        }
                    }
                }
            }
            let proto_str = protocol.map(|p| p.flipper_name()).unwrap_or("RAW");
            let mut l1: String<44> = String::new();
            let _ = write!(l1, "Proto: {}", proto_str);
            let mut l2: String<44> = String::new();
            let mhz = frequency_hz / 1_000_000;
            let khz2 = (frequency_hz % 1_000_000) / 10_000;
            let _ = write!(l2, "Freq : {}.{:02} MHz", mhz, khz2);
            let mut l3: String<44> = String::new();
            let mut l4: String<44> = String::new();
            if raw_count == 0 {
                let _ = write!(l3, "Bits : {}   TE: {} us", bits, te_us);
                let _ = write!(l4, "Key  : {:012X}", key);
            } else {
                let _ = write!(l3, "Raw  : {} pulses", raw_count);
                let _ = write!(l4, "Sample: {}, {} us", p0, p1);
            }
            let _ = preview.lines.push(l1);
            let _ = preview.lines.push(l2);
            let _ = preview.lines.push(l3);
            let _ = preview.lines.push(l4);
        }
        EtherFolder::Infrared => {
            preview.ir_signals = parse_ir_index(content);
            let mut is_raw = false;
            let mut protocol = IrProtocol::Nec;
            let mut frequency_hz: u32 = 38_000;
            let mut address: u32 = 0;
            let mut command: u32 = 0;
            let mut raw_count: usize = 0;
            let mut in_first_signal = false;
            let mut seen_signal = false;
            for line in content.lines() {
                preview.line_count = preview.line_count.saturating_add(1);
                let l = line.trim();
                if l.starts_with("name:") {
                    if seen_signal {
                        in_first_signal = false;
                    } else {
                        seen_signal = true;
                        in_first_signal = true;
                    }
                    continue;
                }
                if seen_signal && !in_first_signal {
                    continue;
                }
                if let Some(v) = l.strip_prefix("type:") {
                    is_raw = v.trim().eq_ignore_ascii_case("raw");
                } else if let Some(v) = l.strip_prefix("protocol:") {
                    if let Some(p) = IrProtocol::from_flipper_name(v.trim()) {
                        protocol = p;
                    }
                } else if let Some(v) = l.strip_prefix("frequency:") {
                    if let Ok(f) = v.trim().parse::<u32>() {
                        frequency_hz = f;
                    }
                } else if let Some(v) = l.strip_prefix("address:") {
                    let mut bytes = [0u8; 2];
                    for (i, tok) in v.split_whitespace().take(2).enumerate() {
                        if let Ok(b) = u8::from_str_radix(tok, 16) {
                            bytes[i] = b;
                        }
                    }
                    address = (bytes[0] as u32) | ((bytes[1] as u32) << 8);
                } else if let Some(v) = l.strip_prefix("command:") {
                    if let Some(tok) = v.split_whitespace().next()
                        && let Ok(b) = u8::from_str_radix(tok, 16)
                    {
                        command = b as u32;
                    }
                } else if let Some(v) = l.strip_prefix("data:") {
                    raw_count = raw_count.saturating_add(v.split_whitespace().count());
                }
            }
            let mut l1: String<44> = String::new();
            let _ = write!(l1, "Type : {}", if is_raw { "RAW" } else { "PARSED" });
            let mut l2: String<44> = String::new();
            let mut l3: String<44> = String::new();
            let mut l4: String<44> = String::new();
            if is_raw {
                let _ = write!(l2, "Freq : {} Hz", frequency_hz);
                let _ = write!(l3, "Pulses: {}", raw_count);
                let _ = write!(l4, "Preset: Ready to inspect");
            } else {
                let _ = write!(l2, "Proto: {}", protocol.flipper_name());
                let _ = write!(l3, "Addr : 0x{:04X}", address);
                let _ = write!(l4, "Cmd  : 0x{:02X}", command);
            }
            let _ = preview.lines.push(l1);
            let _ = preview.lines.push(l2);
            let _ = preview.lines.push(l3);
            let _ = preview.lines.push(l4);
        }
        EtherFolder::Nfc => {
            let mut device_type = NfcDeviceType::Iso14443a;
            let mut uid: Vec<u8, 10> = Vec::new();
            let mut atqa = [0u8; 2];
            let mut sak = 0u8;
            let mut blk_count: usize = 0;
            let mut pg_count: usize = 0;
            for line in content.lines() {
                preview.line_count = preview.line_count.saturating_add(1);
                let l = line.trim();
                if let Some(v) = l.strip_prefix("Device type:") {
                    device_type = NfcDeviceType::from_flipper_name(v.trim());
                } else if let Some(v) = l.strip_prefix("UID:") {
                    uid.clear();
                    for tok in v.split_whitespace() {
                        if let Ok(b) = u8::from_str_radix(tok, 16) {
                            let _ = uid.push(b);
                        }
                    }
                } else if let Some(v) = l.strip_prefix("ATQA:") {
                    let mut it = v.split_whitespace();
                    if let (Some(a), Some(b)) = (it.next(), it.next())
                        && let (Ok(x), Ok(y)) = (u8::from_str_radix(a, 16), u8::from_str_radix(b, 16))
                    {
                        atqa = [x, y];
                    }
                } else if let Some(v) = l.strip_prefix("SAK:") {
                    if let Ok(s) = u8::from_str_radix(v.trim(), 16) {
                        sak = s;
                    }
                } else if l.starts_with("Block ") {
                    blk_count = blk_count.saturating_add(1);
                } else if l.starts_with("Page ") {
                    pg_count = pg_count.saturating_add(1);
                }
            }
            let mut l1: String<44> = String::new();
            let _ = write!(l1, "Type : {}", device_type.flipper_name());
            let mut l2: String<44> = String::new();
            let _ = l2.push_str("UID  :");
            for &b in &uid {
                let _ = write!(l2, " {:02X}", b);
            }
            let mut l3: String<44> = String::new();
            let _ = write!(l3, "ATQA : {:02X} {:02X}  SAK: {:02X}", atqa[0], atqa[1], sak);
            let mut l4: String<44> = String::new();
            let _ = write!(l4, "Dump : {} blks, {} pgs", blk_count, pg_count);
            let _ = preview.lines.push(l1);
            let _ = preview.lines.push(l2);
            let _ = preview.lines.push(l3);
            let _ = preview.lines.push(l4);
        }
        EtherFolder::Scripts => {
            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                preview.line_count = preview.line_count.saturating_add(1);
                if preview.lines.len() < 4 {
                    let mut s: String<44> = String::new();
                    for ch in trimmed.chars().take(43) {
                        let _ = s.push(ch);
                    }
                    let _ = preview.lines.push(s);
                }
            }
        }
        EtherFolder::Audio => {
            if crate::storage::sd_browser::matches_ext(filename, "WAV") {
                preview.line_count = 4;
                let mut l1: String<44> = String::new();
                let _ = write!(l1, "Type : PCM RIFF/WAVE (.WAV)");
                let mut l2: String<44> = String::new();
                let _ = write!(l2, "Size : {} bytes", size_bytes);
                let mut l3: String<44> = String::new();
                let _ = write!(l3, "Bus  : I2S Speaker (GPIO7/46/40)");
                let mut l4: String<44> = String::new();
                let _ = write!(l4, "Play : Press SEL (LCD pauses)");
                let _ = preview.lines.push(l1);
                let _ = preview.lines.push(l2);
                let _ = preview.lines.push(l3);
                let _ = preview.lines.push(l4);
            } else if let Some(iter) = crate::modules::audio::rtttl::RtttlIter::parse(content) {
                preview.line_count = 4;
                let mut l1: String<44> = String::new();
                let _ = write!(l1, "Type : RTTTL Ringtone");
                let mut l2: String<44> = String::new();
                let _ = l2.push_str("Title: ");
                for ch in iter.header.title.chars().take(35) {
                    let _ = l2.push(ch);
                }
                let mut l3: String<44> = String::new();
                let _ = write!(
                    l3,
                    "BPM  : {}  Oct: {}  1/{}",
                    iter.header.bpm, iter.header.default_oct, iter.header.default_dur
                );
                let mut l4: String<44> = String::new();
                let _ = write!(l4, "Play : Press SEL to synthesize");
                let _ = preview.lines.push(l1);
                let _ = preview.lines.push(l2);
                let _ = preview.lines.push(l3);
                let _ = preview.lines.push(l4);
            } else {
                for line in content.lines() {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    preview.line_count = preview.line_count.saturating_add(1);
                    if preview.lines.len() < 4 {
                        let mut s: String<44> = String::new();
                        for ch in trimmed.chars().take(43) {
                            let _ = s.push(ch);
                        }
                        let _ = preview.lines.push(s);
                    }
                }
            }
        }
    }
}

#[cfg_attr(target_arch = "xtensa", allow(dead_code))]
pub fn build_preview_from_text(
    folder: EtherFolder,
    filename: &str,
    size_bytes: u32,
    content: &str,
) -> FilePreview {
    let mut preview = FilePreview::empty(folder, filename);
    build_preview_into(folder, filename, size_bytes, content, &mut preview);
    preview
}

#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub fn folder_for_path_and_name(path: &str, filename: &str) -> EtherFolder {
    if crate::storage::sd_browser::matches_ext(filename, "SUB") {
        EtherFolder::SubGhz
    } else if crate::storage::sd_browser::matches_ext(filename, "IR") {
        EtherFolder::Infrared
    } else if crate::storage::sd_browser::matches_ext(filename, "NFC") {
        EtherFolder::Nfc
    } else if crate::storage::sd_browser::matches_ext(filename, "WAV|RTTTL") {
        EtherFolder::Audio
    } else if path.contains("subghz") {
        EtherFolder::SubGhz
    } else if path.contains("infrared") {
        EtherFolder::Infrared
    } else if path.contains("nfc") {
        EtherFolder::Nfc
    } else if path.contains("audio") {
        EtherFolder::Audio
    } else {
        EtherFolder::Scripts
    }
}


pub const MAX_CUSTOM_MIFARE_KEYS: usize = 64;

/// Flipper-compatible MIFARE Classic key dictionary filenames checked in `/ether/nfc/`.
pub const MIFARE_DICT_FILENAMES: [&str; 3] = [
    "mf_classic_dict.nfc",
    "mf_classic_dict.dic",
    "KEYS.DIC",
];

/// Parses a single line from a Flipper `.nfc`/`.dic` MIFARE Classic key dictionary:
/// strips `#` comments and whitespace, accepts 12 contiguous hex chars (6 bytes).
pub fn parse_mifare_key_line(raw_line: &str) -> Option<[u8; 6]> {
    let line = raw_line.split('#').next().unwrap_or("").trim();
    if line.len() != 12 {
        return None;
    }
    let mut key = [0u8; 6];
    for (i, slot) in key.iter_mut().enumerate() {
        let byte_str = line.get(i * 2..i * 2 + 2)?;
        *slot = u8::from_str_radix(byte_str, 16).ok()?;
    }
    Some(key)
}

/// Parses a Flipper/Bruce MIFARE key dictionary (`mf_classic_dict.nfc` / `.dic` / `KEYS.DIC`):
/// one 12-hex-char (6-byte) key per line, ignoring `#` comments and blank lines, deduplicating.
pub fn parse_mifare_keys_dic(text: &str, out: &mut Vec<[u8; 6], MAX_CUSTOM_MIFARE_KEYS>) {
    for raw_line in text.lines() {
        if let Some(key) = parse_mifare_key_line(raw_line)
            && !out.contains(&key)
        {
            let _ = out.push(key);
        }
    }
}

#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub fn parse_seq_filename(name: &str, prefix: &str, ext: &str) -> Option<u16> {
    if name.len() <= prefix.len() + ext.len() {
        return None;
    }
    let head = name.get(..prefix.len())?;
    let tail = name.get(name.len() - ext.len()..)?;
    if !head.eq_ignore_ascii_case(prefix) || !tail.eq_ignore_ascii_case(ext) {
        return None;
    }
    let digits = name.get(prefix.len()..name.len() - ext.len())?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u16>().ok()
}

