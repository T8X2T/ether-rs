use super::sd_browser::EtherFolder;
#[cfg(target_arch = "xtensa")]
use super::sd_browser::{DirPage, SdBrowser};
#[cfg(target_arch = "xtensa")]
use crate::hal::board::{SdCardDevice, SharedSpiDevice};
use crate::hal::{
    display::{DisplayBrightness, ScreenRotation},
    led::{LedBrightness, LedColor},
};
#[cfg(target_arch = "xtensa")]
use crate::modules::usb::ducky::{DuckyEvent, DuckyParser};
use crate::modules::{
    ir::{
        protocols::{IrFrame, IrProtocol},
        types::IrPinMode,
    },
    nfc::protocols::{NfcDeviceType, NfcDump},
    rf::protocols::{DecodedSubGhz, SubGhzProtocol},
};
use core::fmt::Write;
#[cfg(target_arch = "xtensa")]
use core::sync::atomic::{AtomicU32, Ordering};
#[cfg(target_arch = "xtensa")]
use embassy_time::{Delay, Duration, Instant};
#[cfg(target_arch = "xtensa")]
use embedded_hal::{
    delay::DelayNs,
    spi::{Error as BlockingSpiError, ErrorKind, ErrorType, Operation, SpiDevice as BlockingSpiDevice},
};
#[cfg(target_arch = "xtensa")]
use embedded_hal_async::spi::SpiDevice as AsyncSpiDevice;
#[cfg(target_arch = "xtensa")]
use embedded_sdmmc::{
    Block, BlockDevice, BlockIdx, Error as SdmmcError, LfnBuffer, Mode, RawFile, RawVolume, SdCard,
    SdCardError, ShortFileName, TimeSource, Timestamp, VolumeIdx, VolumeManager,
};
use heapless::{String, Vec};

#[cfg(target_arch = "xtensa")]
pub type SdSpiError = <SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error;
#[cfg(target_arch = "xtensa")]
pub type StorageError = SdmmcError<SdCardError>;

/// Returns `true` when `deadline_ms != 0` and `now_ms` has reached or passed `deadline_ms`
/// (using modular 32-bit arithmetic so 49-day millisecond wraparound is handled cleanly).
pub const fn sd_step_budget_expired(now_ms: u32, deadline_ms: u32) -> bool {
    deadline_ms != 0 && now_ms.wrapping_sub(deadline_ms) < 0x8000_0000
}

#[cfg(target_arch = "xtensa")]
static SD_STEP_DEADLINE_MS: AtomicU32 = AtomicU32::new(0);

#[cfg(target_arch = "xtensa")]
const SD_BRIDGE_TX_TIMEOUT_MS: u64 = 50;

/// RAII guard that enforces a hard wall-clock budget for a single synchronous
/// `embedded-sdmmc` step so a removed or stalled SD card cannot monopolize the
/// Thread-Mode executor or push `wdt0` toward reset.
#[cfg(target_arch = "xtensa")]
pub struct SdStepBudgetGuard;

#[cfg(target_arch = "xtensa")]
impl Drop for SdStepBudgetGuard {
    fn drop(&mut self) {
        SD_STEP_DEADLINE_MS.store(0, Ordering::Release);
    }
}

#[cfg(target_arch = "xtensa")]
pub fn begin_sd_step_budget(budget_ms: u32) -> SdStepBudgetGuard {
    let now_ms = Instant::now().as_millis() as u32;
    let mut deadline = now_ms.wrapping_add(budget_ms.max(1));
    if deadline == 0 {
        deadline = 1;
    }
    SD_STEP_DEADLINE_MS.store(deadline, Ordering::Release);
    SdStepBudgetGuard
}

#[cfg(target_arch = "xtensa")]
#[inline]
fn is_sd_step_expired() -> bool {
    let deadline = SD_STEP_DEADLINE_MS.load(Ordering::Acquire);
    sd_step_budget_expired(Instant::now().as_millis() as u32, deadline)
}

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Copy, Debug)]
pub enum AsyncSpiBridgeError {
    Spi(SdSpiError),
    Timeout,
}

#[cfg(target_arch = "xtensa")]
impl BlockingSpiError for AsyncSpiBridgeError {
    fn kind(&self) -> ErrorKind {
        match self {
            Self::Spi(err) => BlockingSpiError::kind(err),
            Self::Timeout => ErrorKind::Other,
        }
    }
}

#[cfg(target_arch = "xtensa")]
pub struct AsyncSpiBridge(pub SharedSpiDevice);

#[cfg(target_arch = "xtensa")]
impl ErrorType for AsyncSpiBridge {
    type Error = AsyncSpiBridgeError;
}

/// Polls `fut` to completion with a noop waker until `timeout` elapses, checking
/// `Instant::now()` directly so no `embassy_time::Timer` / executor waker is ever registered.
#[cfg(target_arch = "xtensa")]
fn block_on_with_deadline<F: core::future::Future>(
    fut: F,
    timeout: Duration,
) -> Result<F::Output, ()> {
    let deadline = Instant::now() + timeout;
    let mut fut = core::pin::pin!(fut);
    let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
    loop {
        match fut.as_mut().poll(&mut cx) {
            core::task::Poll::Ready(out) => return Ok(out),
            core::task::Poll::Pending => {
                if Instant::now() >= deadline {
                    return Err(());
                }
                core::hint::spin_loop();
            }
        }
    }
}

#[cfg(target_arch = "xtensa")]
impl BlockingSpiDevice for AsyncSpiBridge {
    fn transaction(&mut self, operations: &mut [Operation<'_, u8>]) -> Result<(), Self::Error> {
        if is_sd_step_expired() {
            return Err(AsyncSpiBridgeError::Timeout);
        }
        match block_on_with_deadline(
            self.0.transaction(operations),
            Duration::from_millis(SD_BRIDGE_TX_TIMEOUT_MS),
        ) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(AsyncSpiBridgeError::Spi(e)),
            Err(()) => Err(AsyncSpiBridgeError::Timeout),
        }
    }
}

/// Delay wrapper for `embedded-sdmmc` that short-circuits immediately once the
/// active `SdStepBudgetGuard` expires and caps individual blocking delays.
#[cfg(target_arch = "xtensa")]
pub struct BoundedSdDelay;

#[cfg(target_arch = "xtensa")]
impl DelayNs for BoundedSdDelay {
    fn delay_ns(&mut self, ns: u32) {
        if is_sd_step_expired() {
            return;
        }
        Delay.delay_ns(ns.min(20_000_000));
    }

    fn delay_us(&mut self, us: u32) {
        if is_sd_step_expired() {
            return;
        }
        Delay.delay_us(us.min(20_000));
    }

    fn delay_ms(&mut self, ms: u32) {
        let mut remaining = ms.min(200);
        while remaining > 0 {
            if is_sd_step_expired() {
                return;
            }
            let slice = remaining.min(10);
            Delay.delay_ms(slice);
            remaining -= slice;
        }
    }
}

#[cfg(target_arch = "xtensa")]
pub struct DummyTimeSource;

#[cfg(target_arch = "xtensa")]
impl TimeSource for DummyTimeSource {
    fn get_timestamp(&self) -> Timestamp {
        Timestamp {
            year_since_1970: 56,
            zero_indexed_month: 0,
            zero_indexed_day: 0,
            hours: 0,
            minutes: 0,
            seconds: 0,
        }
    }
}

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
            if super::sd_browser::matches_ext(filename, "WAV") {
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
    if super::sd_browser::matches_ext(filename, "SUB") {
        EtherFolder::SubGhz
    } else if super::sd_browser::matches_ext(filename, "IR") {
        EtherFolder::Infrared
    } else if super::sd_browser::matches_ext(filename, "NFC") {
        EtherFolder::Nfc
    } else if super::sd_browser::matches_ext(filename, "WAV|RTTTL") {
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

pub const VIEWER_WINDOW_BYTES: usize = 2048;

/// Bounded `.bss`-staged window of raw bytes for the scrollable Text & Hex File Viewer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileViewerWindow {
    pub path: String<128>,
    pub name: String<64>,
    pub window_offset: u32,
    pub total_size: u32,
    pub len: usize,
    pub buf: [u8; VIEWER_WINDOW_BYTES],
}

impl FileViewerWindow {
    pub fn empty() -> Self {
        Self {
            path: String::new(),
            name: String::new(),
            window_offset: 0,
            total_size: 0,
            len: 0,
            buf: [0u8; VIEWER_WINDOW_BYTES],
        }
    }

    pub fn slice(&self) -> &[u8] {
        &self.buf[..self.len.min(VIEWER_WINDOW_BYTES)]
    }
}

/// Formats a page of line-wrapped text rows (`cols` chars wide, up to `rows` visible lines)
/// from `data` starting at `line_offset`. Returns `(visible_lines, total_wrapped_lines)`.
pub fn format_viewer_text_page(
    data: &[u8],
    line_offset: usize,
    cols: usize,
    rows: usize,
) -> (Vec<String<52>, 8>, usize) {
    let width = cols.clamp(8, 52);
    let max_rows = rows.min(8);
    let mut visible: Vec<String<52>, 8> = Vec::new();
    let mut cur_line: String<52> = String::new();
    let mut cur_cols = 0usize;
    let mut line_idx = 0usize;

    let mut emit_line = |line: &mut String<52>, idx: &mut usize| {
        if *idx >= line_offset && visible.len() < max_rows {
            let _ = visible.push(line.clone());
        }
        line.clear();
        *idx += 1;
    };

    for &b in data {
        if b == b'\r' {
            continue;
        }
        if b == b'\n' {
            emit_line(&mut cur_line, &mut line_idx);
            cur_cols = 0;
            continue;
        }
        let ch = if (0x20..=0x7E).contains(&b) {
            b as char
        } else if b == b'\t' {
            ' '
        } else {
            '.'
        };
        if cur_cols >= width {
            emit_line(&mut cur_line, &mut line_idx);
            cur_cols = 0;
        }
        let _ = cur_line.push(ch);
        cur_cols += 1;
    }
    if !cur_line.is_empty() || line_idx == 0 {
        emit_line(&mut cur_line, &mut line_idx);
    }
    (visible, line_idx)
}

/// Formats a page of 8-byte Hex + ASCII inspector rows (`OOOO: XX .. |ASCII...`)
/// from `data` starting at `row_offset`. Returns `(visible_rows, total_hex_rows)`.
pub fn format_viewer_hex_page(
    data: &[u8],
    base_offset: u32,
    row_offset: usize,
    rows: usize,
) -> (Vec<String<52>, 8>, usize) {
    let max_rows = rows.min(8);
    let total_rows = data.len().div_ceil(8).max(1);
    let mut visible: Vec<String<52>, 8> = Vec::new();
    if data.is_empty() {
        if row_offset == 0 && max_rows > 0 {
            let mut s: String<52> = String::new();
            let _ = write!(s, "{:04X}: (empty)", base_offset & 0xFFFF);
            let _ = visible.push(s);
        }
        return (visible, 1);
    }

    for r in row_offset..total_rows.min(row_offset + max_rows) {
        let start = r * 8;
        let end = (start + 8).min(data.len());
        let chunk = &data[start..end];
        let addr = base_offset.saturating_add(start as u32) & 0xFFFF;
        let mut line: String<52> = String::new();
        let _ = write!(line, "{:04X}:", addr);
        for i in 0..8 {
            if let Some(&b) = chunk.get(i) {
                let _ = write!(line, " {:02X}", b);
            } else {
                let _ = line.push_str("   ");
            }
        }
        let _ = line.push_str(" |");
        for &b in chunk {
            let ch = if (0x20..=0x7E).contains(&b) {
                b as char
            } else {
                '.'
            };
            let _ = line.push(ch);
        }
        let _ = visible.push(line);
    }
    (visible, total_rows)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeymapLayout {
    Us,
    Tr,
    De,
    Uk,
}

impl KeymapLayout {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Us => "US",
            Self::Tr => "TR",
            Self::De => "DE",
            Self::Uk => "UK",
        }
    }

    pub fn from_label(s: &str) -> Option<Self> {
        let t = s.trim();
        if t.eq_ignore_ascii_case("US") {
            Some(Self::Us)
        } else if t.eq_ignore_ascii_case("TR") {
            Some(Self::Tr)
        } else if t.eq_ignore_ascii_case("DE") {
            Some(Self::De)
        } else if t.eq_ignore_ascii_case("UK") {
            Some(Self::Uk)
        } else {
            None
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Us => Self::Tr,
            Self::Tr => Self::De,
            Self::De => Self::Uk,
            Self::Uk => Self::Us,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootApp {
    Menu,
    WifiScan,
    SubGhz,
    Nfc,
    Ble,
    Ir,
}

impl BootApp {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Menu => "Menu",
            Self::WifiScan => "WifiScan",
            Self::SubGhz => "SubGhz",
            Self::Nfc => "Nfc",
            Self::Ble => "Ble",
            Self::Ir => "Ir",
        }
    }

    pub fn from_label(s: &str) -> Option<Self> {
        let t = s.trim();
        if t.eq_ignore_ascii_case("Menu") {
            Some(Self::Menu)
        } else if t.eq_ignore_ascii_case("WifiScan") {
            Some(Self::WifiScan)
        } else if t.eq_ignore_ascii_case("SubGhz") {
            Some(Self::SubGhz)
        } else if t.eq_ignore_ascii_case("Nfc") {
            Some(Self::Nfc)
        } else if t.eq_ignore_ascii_case("Ble") {
            Some(Self::Ble)
        } else if t.eq_ignore_ascii_case("Ir") {
            Some(Self::Ir)
        } else {
            None
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Menu => Self::WifiScan,
            Self::WifiScan => Self::SubGhz,
            Self::SubGhz => Self::Nfc,
            Self::Nfc => Self::Ble,
            Self::Ble => Self::Ir,
            Self::Ir => Self::Menu,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiTheme {
    DarkAmber,
    MatrixGreen,
    CyberCyan,
    ClassicMono,
}

pub type Rgb565Triplet = (u8, u8, u8);
pub type ThemePaletteRgb565 = (Rgb565Triplet, Rgb565Triplet, Rgb565Triplet);

impl UiTheme {
    pub const fn label(self) -> &'static str {
        match self {
            Self::DarkAmber => "DarkAmber",
            Self::MatrixGreen => "MatrixGreen",
            Self::CyberCyan => "CyberCyan",
            Self::ClassicMono => "ClassicMono",
        }
    }

    pub fn from_label(s: &str) -> Option<Self> {
        let t = s.trim();
        if t.eq_ignore_ascii_case("DarkAmber") {
            Some(Self::DarkAmber)
        } else if t.eq_ignore_ascii_case("MatrixGreen") {
            Some(Self::MatrixGreen)
        } else if t.eq_ignore_ascii_case("CyberCyan") {
            Some(Self::CyberCyan)
        } else if t.eq_ignore_ascii_case("ClassicMono") {
            Some(Self::ClassicMono)
        } else {
            None
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::CyberCyan => Self::MatrixGreen,
            Self::MatrixGreen => Self::DarkAmber,
            Self::DarkAmber => Self::ClassicMono,
            Self::ClassicMono => Self::CyberCyan,
        }
    }

    /// Returns `(primary_rgb565, dim_rgb565, accent_rgb565)` as `(r5, g6, b5)` tuples.
    pub const fn palette_rgb565(self) -> ThemePaletteRgb565 {
        match self {
            Self::CyberCyan => ((0x0F, 0x3E, 0x1F), (0x04, 0x12, 0x0C), (0x1F, 0x3F, 0x00)),
            Self::MatrixGreen => ((0x04, 0x3F, 0x06), (0x02, 0x12, 0x02), (0x16, 0x3F, 0x16)),
            Self::DarkAmber => ((0x1F, 0x2B, 0x00), (0x0C, 0x0E, 0x00), (0x1F, 0x38, 0x10)),
            Self::ClassicMono => ((0x1F, 0x3F, 0x1F), (0x08, 0x10, 0x08), (0x14, 0x2C, 0x1F)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenTimeout {
    Sec15,
    Sec30,
    Sec60,
    Never,
}

impl ScreenTimeout {
    pub const fn secs(self) -> u16 {
        match self {
            Self::Sec15 => 15,
            Self::Sec30 => 30,
            Self::Sec60 => 60,
            Self::Never => 0,
        }
    }

    pub const fn from_secs(s: u16) -> Option<Self> {
        match s {
            15 => Some(Self::Sec15),
            30 => Some(Self::Sec30),
            60 => Some(Self::Sec60),
            0 => Some(Self::Never),
            _ => None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Sec15 => "15s",
            Self::Sec30 => "30s",
            Self::Sec60 => "60s",
            Self::Never => "Never",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Sec15 => Self::Sec30,
            Self::Sec30 => Self::Sec60,
            Self::Sec60 => Self::Never,
            Self::Never => Self::Sec15,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct WifiStaProfile {
    pub ssid: String<32>,
    pub pass: String<64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FavoriteTool {
    TvBGone,
    FreqAnalyzer,
    WifiScan,
    NfcRead,
    PowerDiag,
    BleRadar,
    PowerOff,
}

impl FavoriteTool {
    pub const fn label(self) -> &'static str {
        match self {
            Self::TvBGone => "TV-B-Gone",
            Self::FreqAnalyzer => "Freq Analyzer",
            Self::WifiScan => "Wi-Fi Scan",
            Self::NfcRead => "NFC Read",
            Self::PowerDiag => "Power Diagnostics",
            Self::BleRadar => "Tracker Radar",
            Self::PowerOff => "Power Off",
        }
    }

    pub const fn cfg_key(self) -> &'static str {
        match self {
            Self::TvBGone => "tvbgone",
            Self::FreqAnalyzer => "freq_analyzer",
            Self::WifiScan => "wifi_scan",
            Self::NfcRead => "nfc_read",
            Self::PowerDiag => "power_diag",
            Self::BleRadar => "ble_radar",
            Self::PowerOff => "power_off",
        }
    }

    pub fn from_cfg_key(s: &str) -> Option<Self> {
        if s.eq_ignore_ascii_case("tvbgone") {
            Some(Self::TvBGone)
        } else if s.eq_ignore_ascii_case("freq_analyzer") {
            Some(Self::FreqAnalyzer)
        } else if s.eq_ignore_ascii_case("wifi_scan") {
            Some(Self::WifiScan)
        } else if s.eq_ignore_ascii_case("nfc_read") {
            Some(Self::NfcRead)
        } else if s.eq_ignore_ascii_case("power_diag") {
            Some(Self::PowerDiag)
        } else if s.eq_ignore_ascii_case("ble_radar") {
            Some(Self::BleRadar)
        } else if s.eq_ignore_ascii_case("power_off") {
            Some(Self::PowerOff)
        } else {
            None
        }
    }
}

pub const DEFAULT_FAVORITES: [FavoriteTool; 5] = [
    FavoriteTool::TvBGone,
    FavoriteTool::FreqAnalyzer,
    FavoriteTool::WifiScan,
    FavoriteTool::NfcRead,
    FavoriteTool::PowerDiag,
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceConfig {
    pub display_brightness: DisplayBrightness,
    pub led_color: LedColor,
    pub led_brightness: LedBrightness,
    /// Default RF frequency in 10 kHz units (e.g., `43392` = `433.92 MHz`).
    pub rf_freq_mhz_x100: u32,
    pub wifi_hop_all: bool,
    pub wifi_sta_ssid: String<32>,
    pub wifi_sta_pass: String<64>,
    pub wifi_sta_profiles: [WifiStaProfile; 2],
    pub keymap: KeymapLayout,
    pub volume: u8,
    pub boot_app: BootApp,
    pub theme: UiTheme,
    pub rotation: ScreenRotation,
    pub screen_timeout_s: ScreenTimeout,
    pub ir_pin_mode: IrPinMode,
    pub favorites: [FavoriteTool; 5],
}

impl Default for DeviceConfig {
    fn default() -> Self {
        Self {
            display_brightness: DisplayBrightness::Pct80,
            led_color: LedColor::Teal,
            led_brightness: LedBrightness::Pct25,
            rf_freq_mhz_x100: 43392,
            wifi_hop_all: false,
            wifi_sta_ssid: String::new(),
            wifi_sta_pass: String::new(),
            wifi_sta_profiles: [WifiStaProfile::default(), WifiStaProfile::default()],
            keymap: KeymapLayout::Us,
            volume: 70,
            boot_app: BootApp::Menu,
            theme: UiTheme::CyberCyan,
            rotation: ScreenRotation::Deg0,
            screen_timeout_s: ScreenTimeout::Sec60,
            ir_pin_mode: IrPinMode::Onboard,
            favorites: DEFAULT_FAVORITES,
        }
    }
}

fn sanitize_cfg_str<const N: usize>(val: &str, out: &mut String<N>) {
    out.clear();
    for ch in val.chars() {
        if ch == '\r' || ch == '\n' || ch.is_control() {
            continue;
        }
        if out.len() + ch.len_utf8() > N {
            break;
        }
        let _ = out.push(ch);
    }
}

pub fn format_config_text(cfg: &DeviceConfig) -> String<768> {
    let mut out: String<768> = String::new();
    let _ = writeln!(out, "display_brightness={}", cfg.display_brightness.pct());
    let _ = writeln!(out, "led_color={}", cfg.led_color.label());
    let _ = writeln!(out, "led_brightness={}", cfg.led_brightness.pct());
    let _ = writeln!(out, "rf_freq_x100={}", cfg.rf_freq_mhz_x100);
    let _ = writeln!(out, "wifi_hop_all={}", if cfg.wifi_hop_all { 1 } else { 0 });
    let _ = writeln!(out, "wifi_sta_ssid={}", cfg.wifi_sta_ssid.as_str());
    let _ = writeln!(out, "wifi_sta_pass={}", cfg.wifi_sta_pass.as_str());
    let _ = writeln!(
        out,
        "wifi_sta1_ssid={}",
        cfg.wifi_sta_profiles[0].ssid.as_str()
    );
    let _ = writeln!(
        out,
        "wifi_sta1_pass={}",
        cfg.wifi_sta_profiles[0].pass.as_str()
    );
    let _ = writeln!(
        out,
        "wifi_sta2_ssid={}",
        cfg.wifi_sta_profiles[1].ssid.as_str()
    );
    let _ = writeln!(
        out,
        "wifi_sta2_pass={}",
        cfg.wifi_sta_profiles[1].pass.as_str()
    );
    let _ = writeln!(out, "keymap={}", cfg.keymap.label());
    let _ = writeln!(out, "volume={}", cfg.volume.min(100));
    let _ = writeln!(out, "boot_app={}", cfg.boot_app.label());
    let _ = writeln!(out, "theme={}", cfg.theme.label());
    let _ = writeln!(out, "rotation={}", cfg.rotation.degrees());
    let _ = writeln!(out, "screen_timeout_s={}", cfg.screen_timeout_s.secs());
    let _ = writeln!(out, "ir_pin_mode={}", cfg.ir_pin_mode.label());
    let _ = writeln!(
        out,
        "favorites={},{},{},{},{}",
        cfg.favorites[0].cfg_key(),
        cfg.favorites[1].cfg_key(),
        cfg.favorites[2].cfg_key(),
        cfg.favorites[3].cfg_key(),
        cfg.favorites[4].cfg_key()
    );
    out
}

pub fn parse_config_text(text: &str) -> DeviceConfig {
    let mut cfg = DeviceConfig::default();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        match key {
            "display_brightness" => {
                if let Some(pct) = val.parse::<u8>().ok().and_then(DisplayBrightness::from_pct) {
                    cfg.display_brightness = pct;
                }
            }
            "led_color" => {
                if let Some(c) = LedColor::from_label(val) {
                    cfg.led_color = c;
                }
            }
            "led_brightness" => {
                if let Some(b) = val.parse::<u8>().ok().and_then(LedBrightness::from_pct) {
                    cfg.led_brightness = b;
                }
            }
            "rf_freq_x100" => {
                if let Ok(f) = val.parse::<u32>()
                    && ((30000..=35000).contains(&f)
                        || (38700..=46800).contains(&f)
                        || (77900..=92800).contains(&f))
                {
                    cfg.rf_freq_mhz_x100 = f;
                }
            }
            "wifi_hop_all" => {
                if val == "1" || val.eq_ignore_ascii_case("true") {
                    cfg.wifi_hop_all = true;
                } else if val == "0" || val.eq_ignore_ascii_case("false") {
                    cfg.wifi_hop_all = false;
                }
            }
            "wifi_sta_ssid" => sanitize_cfg_str(val, &mut cfg.wifi_sta_ssid),
            "wifi_sta_pass" => sanitize_cfg_str(val, &mut cfg.wifi_sta_pass),
            "wifi_sta1_ssid" => sanitize_cfg_str(val, &mut cfg.wifi_sta_profiles[0].ssid),
            "wifi_sta1_pass" => sanitize_cfg_str(val, &mut cfg.wifi_sta_profiles[0].pass),
            "wifi_sta2_ssid" => sanitize_cfg_str(val, &mut cfg.wifi_sta_profiles[1].ssid),
            "wifi_sta2_pass" => sanitize_cfg_str(val, &mut cfg.wifi_sta_profiles[1].pass),
            "keymap" => {
                if let Some(km) = KeymapLayout::from_label(val) {
                    cfg.keymap = km;
                }
            }
            "volume" => {
                if let Ok(v) = val.parse::<u8>()
                    && v <= 100
                {
                    cfg.volume = v;
                }
            }
            "boot_app" => {
                if let Some(app) = BootApp::from_label(val) {
                    cfg.boot_app = app;
                }
            }
            "theme" => {
                if let Some(th) = UiTheme::from_label(val) {
                    cfg.theme = th;
                }
            }
            "rotation" => {
                if let Some(rot) = val
                    .parse::<u16>()
                    .ok()
                    .and_then(ScreenRotation::from_degrees)
                {
                    cfg.rotation = rot;
                }
            }
            "screen_timeout_s" => {
                if let Some(to) = val.parse::<u16>().ok().and_then(ScreenTimeout::from_secs) {
                    cfg.screen_timeout_s = to;
                }
            }
            "ir_pin_mode" => {
                if let Some(pm) = IrPinMode::from_label(val) {
                    cfg.ir_pin_mode = pm;
                }
            }
            "favorites" => {
                for (i, tok) in val.split(',').take(5).enumerate() {
                    if let Some(tool) = FavoriteTool::from_cfg_key(tok.trim()) {
                        cfg.favorites[i] = tool;
                    }
                }
            }
            _ => {}
        }
    }
    cfg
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

pub const DEFAULT_AP_SSID: &str = "ETHER-AP";
pub const AP_CFG_FILENAME: &str = "AP_CFG.TXT";

/// Persistent SoftAP credentials stored in `/ether/AP_CFG.TXT`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApConfig {
    pub ssid: String<32>,
    pub pass: String<64>,
}

pub fn is_valid_ap_ssid(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && b.iter()
            .all(|&c| (0x20..=0x7E).contains(&c) && c != b'"' && c != b'\\')
}

pub fn is_valid_ap_pass(s: &str) -> bool {
    let b = s.as_bytes();
    (8..=63).contains(&b.len())
        && b.iter()
            .all(|&c| (0x20..=0x7E).contains(&c) && c != b'"' && c != b'\\')
}

pub fn format_ap_config(cfg: &ApConfig, out: &mut String<128>) {
    out.clear();
    let _ = writeln!(out, "ssid={}", cfg.ssid.as_str());
    let _ = writeln!(out, "pass={}", cfg.pass.as_str());
}

pub fn parse_ap_config(text: &str, fallback: &ApConfig) -> ApConfig {
    let mut cfg = fallback.clone();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        if key.eq_ignore_ascii_case("ssid") && is_valid_ap_ssid(val) {
            cfg.ssid.clear();
            let _ = cfg.ssid.push_str(val);
        } else if key.eq_ignore_ascii_case("pass") && is_valid_ap_pass(val) {
            cfg.pass.clear();
            let _ = cfg.pass.push_str(val);
        }
    }
    cfg
}

/// Validates that every segment of an SD directory path is a safe FAT 8.3 name
/// (rejecting `.`, `..`, control characters, quotes, backslashes, and oversized segments).
pub fn is_safe_sd_path(path: &str) -> bool {
    if path.is_empty() || !path.starts_with('/') {
        return false;
    }
    if path
        .bytes()
        .any(|b| b < 0x20 || b == 0x7F || b == b'\\' || b == b'"')
    {
        return false;
    }
    path.split('/')
        .filter(|s| !s.is_empty())
        .all(super::sd_browser::is_valid_fat_name)
}

#[cfg(target_arch = "xtensa")]
struct ActiveFileStream {
    vol: RawVolume,
    file: RawFile,
    writable: bool,
}

#[cfg(target_arch = "xtensa")]
pub struct StorageManager {
    vol_mgr: VolumeManager<SdCard<AsyncSpiBridge, BoundedSdDelay>, DummyTimeSource, 8, 4, 1>,
    active_stream: Option<ActiveFileStream>,
}

#[cfg(target_arch = "xtensa")]
#[allow(dead_code)]
impl StorageManager {
    pub fn new(dev: SdCardDevice) -> Self {
        let spi_dev = embassy_embedded_hal::shared_bus::asynch::spi::SpiDevice::new(
            dev.spi_bus,
            dev.cs,
        );
        let sdcard = SdCard::new(AsyncSpiBridge(spi_dev), BoundedSdDelay);
        let vol_mgr = VolumeManager::new_with_limits(sdcard, DummyTimeSource, 0x1000_0000);
        Self {
            vol_mgr,
            active_stream: None,
        }
    }

    /// Returns `true` if a persistent WebUI streaming file handle is currently open.
    pub fn has_active_stream(&self) -> bool {
        self.active_stream.is_some()
    }

    /// Flushes and closes any open streaming file handle and its raw volume.
    pub fn close_stream(&mut self) -> Result<(), StorageError> {
        let Some(stream) = self.active_stream.take() else {
            return Ok(());
        };
        let mut first_err: Option<StorageError> = None;
        if stream.writable
            && let Err(e) = self.vol_mgr.flush_file(stream.file)
        {
            first_err = Some(e);
        }
        if let Err(e) = self.vol_mgr.close_file(stream.file)
            && first_err.is_none()
        {
            first_err = Some(e);
        }
        if let Err(e) = self.vol_mgr.close_volume(stream.vol)
            && first_err.is_none()
        {
            first_err = Some(e);
        }
        match first_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// Opens `(path, filename)` for sequential streaming read (O(1) per chunk; supports 8.3 and LFN).
    pub fn open_stream_read(
        &mut self,
        path: &str,
        filename: &str,
    ) -> Result<u32, StorageError> {
        let is_short = super::sd_browser::is_valid_fat_name(filename);
        if !is_safe_sd_path(path) || (!is_short && !super::sd_browser::is_valid_lfn_name(filename))
        {
            return Err(SdmmcError::EndOfFile);
        }
        let _ = self.close_stream();
        let vol = self.vol_mgr.open_raw_volume(VolumeIdx(0))?;
        let mut dir = match self.vol_mgr.open_root_dir(vol) {
            Ok(d) => d,
            Err(e) => {
                let _ = self.vol_mgr.close_volume(vol);
                return Err(e);
            }
        };
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            match self.vol_mgr.open_dir(dir, seg) {
                Ok(next) => {
                    let _ = self.vol_mgr.close_dir(dir);
                    dir = next;
                }
                Err(e) => {
                    let _ = self.vol_mgr.close_dir(dir);
                    let _ = self.vol_mgr.close_volume(vol);
                    return Err(e);
                }
            }
        }
        let file_res = if is_short {
            match self.vol_mgr.open_file_in_dir(dir, filename, Mode::ReadOnly) {
                Ok(f) => Ok(f),
                Err(_) => self
                    .vol_mgr
                    .open_long_name_file_in_dir(dir, filename, Mode::ReadOnly),
            }
        } else {
            self.vol_mgr
                .open_long_name_file_in_dir(dir, filename, Mode::ReadOnly)
        };
        let _ = self.vol_mgr.close_dir(dir);
        let file = match file_res {
            Ok(f) => f,
            Err(e) => {
                let _ = self.vol_mgr.close_volume(vol);
                return Err(e);
            }
        };
        let len = match self.vol_mgr.file_length(file) {
            Ok(l) => l,
            Err(e) => {
                let _ = self.vol_mgr.close_file(file);
                let _ = self.vol_mgr.close_volume(vol);
                return Err(e);
            }
        };
        self.active_stream = Some(ActiveFileStream {
            vol,
            file,
            writable: false,
        });
        Ok(len)
    }

    /// Reads the next sequential chunk from the currently open read stream.
    pub fn read_stream_chunk(&mut self, buf: &mut [u8]) -> Result<(usize, bool), StorageError> {
        let Some(stream) = self.active_stream.as_ref() else {
            return Err(SdmmcError::EndOfFile);
        };
        if stream.writable {
            return Err(SdmmcError::ReadOnly);
        }
        let n = self.vol_mgr.read(stream.file, buf)?;
        let eof = self.vol_mgr.file_eof(stream.file).unwrap_or(true) || n == 0;
        Ok((n, eof))
    }

    /// Opens `(path, filename)` for sequential streaming write (O(1) per chunk; 8.3 filename).
    pub fn open_stream_write(
        &mut self,
        path: &str,
        filename: &str,
        truncate: bool,
    ) -> Result<(), StorageError> {
        if !is_safe_sd_path(path) || !super::sd_browser::is_valid_fat_name(filename) {
            return Err(SdmmcError::EndOfFile);
        }
        let _ = self.close_stream();
        let vol = self.vol_mgr.open_raw_volume(VolumeIdx(0))?;
        let mut dir = match self.vol_mgr.open_root_dir(vol) {
            Ok(d) => d,
            Err(e) => {
                let _ = self.vol_mgr.close_volume(vol);
                return Err(e);
            }
        };
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            match self.vol_mgr.open_dir(dir, seg) {
                Ok(next) => {
                    let _ = self.vol_mgr.close_dir(dir);
                    dir = next;
                }
                Err(e) => {
                    let _ = self.vol_mgr.close_dir(dir);
                    let _ = self.vol_mgr.close_volume(vol);
                    return Err(e);
                }
            }
        }
        let mode = if truncate {
            Mode::ReadWriteCreateOrTruncate
        } else {
            Mode::ReadWriteAppend
        };
        let file_res = self.vol_mgr.open_file_in_dir(dir, filename, mode);
        let _ = self.vol_mgr.close_dir(dir);
        let file = match file_res {
            Ok(f) => f,
            Err(e) => {
                let _ = self.vol_mgr.close_volume(vol);
                return Err(e);
            }
        };
        self.active_stream = Some(ActiveFileStream {
            vol,
            file,
            writable: true,
        });
        Ok(())
    }

    /// Writes the next sequential chunk to the currently open write stream.
    pub fn write_stream_chunk(&mut self, data: &[u8]) -> Result<(), StorageError> {
        let Some(stream) = self.active_stream.as_ref() else {
            return Err(SdmmcError::EndOfFile);
        };
        if !stream.writable {
            return Err(SdmmcError::ReadOnly);
        }
        if !data.is_empty() {
            self.vol_mgr.write(stream.file, data)?;
        }
        Ok(())
    }

    /// Resets `embedded-sdmmc`'s cached `CardType` so a removed and re-inserted SD card
    /// runs full `CMD0`/`CMD8`/`ACMD41` re-initialization on the next access.
    pub fn mark_uninit(&mut self) {
        self.vol_mgr.device(|d| {
            d.mark_card_uninit();
        });
    }

    pub fn query_capacity_bytes(&mut self) -> Result<u64, StorageError> {
        let cap = self
            .vol_mgr
            .device(|d| -> Result<u64, SdCardError> {
                // Ensure ACMD41 + initial block read complete before querying CMD9 CSD, keeping MBR as fallback.
                let mut mbr = Block::new();
                let _ = d.read(core::slice::from_mut(&mut mbr), BlockIdx(0));
                if let Ok(bytes) = d.num_bytes()
                    && bytes > 0
                {
                    return Ok(bytes);
                }
                if let Ok(blocks) = d.num_blocks()
                    && blocks.0 > 0
                {
                    return Ok((blocks.0 as u64) * 512);
                }
                if mbr.contents[510] == 0x55 && mbr.contents[511] == 0xAA {
                    let mut max_end_lba: u64 = 0;
                    for p in 0..4 {
                        let off = 446 + p * 16;
                        if mbr.contents[off + 4] != 0 {
                            let lba_start = u32::from_le_bytes([
                                mbr.contents[off + 8],
                                mbr.contents[off + 9],
                                mbr.contents[off + 10],
                                mbr.contents[off + 11],
                            ]) as u64;
                            let sectors = u32::from_le_bytes([
                                mbr.contents[off + 12],
                                mbr.contents[off + 13],
                                mbr.contents[off + 14],
                                mbr.contents[off + 15],
                            ]) as u64;
                            max_end_lba = max_end_lba.max(lba_start + sectors);
                        }
                    }
                    if max_end_lba > 0 {
                        return Ok(max_end_lba * 512);
                    }
                }
                Ok(0)
            })
            .map_err(SdmmcError::DeviceError)?;
        Ok(cap)
    }

    /// Returns total 512-byte sector count for USB Mass Storage `READ_CAPACITY(10)`.
    pub fn block_count(&mut self) -> Result<u32, StorageError> {
        let cap = self.query_capacity_bytes()?;
        Ok((cap / 512).min(u32::MAX as u64) as u32)
    }

    /// Reads one raw 512-byte sector at `lba` directly from the SD card (used by USB MSC).
    pub fn read_raw_sector(&mut self, lba: u32, out: &mut [u8; 512]) -> Result<(), StorageError> {
        self.vol_mgr
            .device(|d| -> Result<(), SdCardError> {
                let mut blk = Block::new();
                d.read(core::slice::from_mut(&mut blk), BlockIdx(lba))?;
                out.copy_from_slice(&blk.contents);
                Ok(())
            })
            .map_err(SdmmcError::DeviceError)
    }

    /// Reads multiple contiguous 512-byte sectors starting at `start_lba` using `CMD18` when `blocks.len() > 1`.
    pub fn read_raw_sectors(
        &mut self,
        start_lba: u32,
        blocks: &mut [Block],
    ) -> Result<(), StorageError> {
        self.vol_mgr
            .device(|d| d.read(blocks, BlockIdx(start_lba)))
            .map_err(SdmmcError::DeviceError)
    }

    /// Writes one raw 512-byte sector at `lba` directly to the SD card (used by USB MSC).
    pub fn write_raw_sector(&mut self, lba: u32, data: &[u8; 512]) -> Result<(), StorageError> {
        self.vol_mgr
            .device(|d| -> Result<(), SdCardError> {
                let mut blk = Block::new();
                blk.contents.copy_from_slice(data);
                d.write(core::slice::from_ref(&blk), BlockIdx(lba))?;
                Ok(())
            })
            .map_err(SdmmcError::DeviceError)
    }

    /// Writes multiple contiguous 512-byte sectors starting at `start_lba` using `CMD25` when `blocks.len() > 1`.
    pub fn write_raw_sectors(
        &mut self,
        start_lba: u32,
        blocks: &[Block],
    ) -> Result<(), StorageError> {
        self.vol_mgr
            .device(|d| d.write(blocks, BlockIdx(start_lba)))
            .map_err(SdmmcError::DeviceError)
    }

    pub fn ensure_ether_root(&mut self) -> Result<(), StorageError> {
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let root = volume.open_root_dir()?;
        Self::ensure_dir(&root, "ether")
    }

    pub fn ensure_ether_subdir(&mut self, name: &str) -> Result<(), StorageError> {
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let root = volume.open_root_dir()?;
        let ether = root.open_dir("ether")?;
        Self::ensure_dir(&ether, name)
    }

    pub fn init_dirs(&mut self) -> Result<(), StorageError> {
        self.ensure_ether_root()?;
        for dir in ["subghz", "infrared", "nfc", "scripts", "audio"] {
            self.ensure_ether_subdir(dir)?;
        }
        Ok(())
    }

    fn ensure_dir<
        D: embedded_sdmmc::BlockDevice,
        T: TimeSource,
        const MAX_D: usize,
        const MAX_F: usize,
        const MAX_V: usize,
    >(
        parent: &embedded_sdmmc::Directory<'_, D, T, MAX_D, MAX_F, MAX_V>,
        name: &str,
    ) -> Result<(), SdmmcError<D::Error>> {
        match parent.make_dir_in_dir(name) {
            Ok(()) | Err(SdmmcError::DirAlreadyExists) => Ok(()),
            Err(e) => Err(e),
        }
    }

    pub fn save_sub_raw(
        &mut self,
        filename: &str,
        freq_hz: u32,
        raw: &[i32],
    ) -> Result<(), StorageError> {
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let root = volume.open_root_dir()?;
        let ether = root.open_dir("ether")?;
        let subghz = ether.open_dir("subghz")?;
        let file = subghz.open_file_in_dir(filename, Mode::ReadWriteCreateOrTruncate)?;

        let mut line: String<128> = String::new();
        format_sub_raw_header(freq_hz, &mut line);
        file.write(line.as_bytes())?;

        for chunk in raw.chunks(16) {
            format_sub_raw_chunk(chunk, &mut line);
            file.write(line.as_bytes())?;
        }

        file.flush()?;
        Ok(())
    }

    pub fn save_sub_decoded(
        &mut self,
        filename: &str,
        freq_hz: u32,
        dec: &DecodedSubGhz,
    ) -> Result<(), StorageError> {
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let root = volume.open_root_dir()?;
        let ether = root.open_dir("ether")?;
        let subghz = ether.open_dir("subghz")?;
        let file = subghz.open_file_in_dir(filename, Mode::ReadWriteCreateOrTruncate)?;

        let mut text: String<256> = String::new();
        format_sub_decoded(freq_hz, dec, &mut text);
        file.write(text.as_bytes())?;
        file.flush()?;
        Ok(())
    }

    pub fn load_sub_raw(&mut self, filename: &str) -> Result<SubGhzRawFile, StorageError> {
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let root = volume.open_root_dir()?;
        let ether = root.open_dir("ether")?;
        let subghz = ether.open_dir("subghz")?;
        let file = subghz.open_file_in_dir(filename, Mode::ReadOnly)?;

        let mut out = SubGhzRawFile {
            frequency_hz: 433_920_000,
            preset: String::new(),
            protocol: None,
            bits: 0,
            key: 0,
            te_us: 0,
            serial: 0,
            btn: 0,
            cnt: 0,
            extra: 0,
            raw_data: Vec::new(),
        };

        let mut buf = [0u8; 128];
        let mut line: String<256> = String::new();

        while !file.is_eof() {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                if b == b'\n' {
                    parse_sub_line(line.trim(), &mut out);
                    line.clear();
                } else if b != b'\r' {
                    let _ = line.push(b as char);
                }
            }
        }
        if !line.is_empty() {
            parse_sub_line(line.trim(), &mut out);
        }

        Ok(out)
    }

    pub fn load_ir_signal_at_index(
        &mut self,
        path: &str,
        filename: &str,
        target_idx: usize,
    ) -> Result<IrSignalFile, StorageError> {
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let mut dir = volume.open_root_dir()?;
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            let next = dir.open_dir(seg)?;
            dir = next;
        }
        let file = dir.open_file_in_dir(filename, Mode::ReadOnly)?;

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
        let mut done = false;
        let mut buf = [0u8; 256];
        let mut line: String<256> = String::new();

        while !file.is_eof() && !done {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                if b == b'\n' {
                    let trimmed = line.trim();
                    if trimmed.starts_with("name:") {
                        cur_idx = Some(cur_idx.map_or(0, |i| i + 1));
                        if cur_idx == Some(target_idx) {
                            matched = true;
                        } else if matched {
                            done = true;
                            break;
                        }
                    } else if cur_idx == Some(target_idx) || (cur_idx.is_none() && target_idx == 0)
                    {
                        parse_ir_line(trimmed, &mut sig);
                    }
                    line.clear();
                } else if b != b'\r' {
                    let _ = line.push(b as char);
                }
            }
        }
        if !done && !line.is_empty() {
            let trimmed = line.trim();
            if !trimmed.starts_with("name:")
                && (cur_idx == Some(target_idx) || (cur_idx.is_none() && target_idx == 0))
            {
                parse_ir_line(trimmed, &mut sig);
            }
        }
        Ok(sig)
    }

    pub fn load_ir_at_path(
        &mut self,
        path: &str,
        filename: &str,
    ) -> Result<IrSignalFile, StorageError> {
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let mut dir = volume.open_root_dir()?;
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            let next = dir.open_dir(seg)?;
            dir = next;
        }
        let file = dir.open_file_in_dir(filename, Mode::ReadOnly)?;

        let mut out = IrSignalFile {
            is_raw: false,
            protocol: IrProtocol::Nec,
            frequency_hz: 38_000,
            address: 0,
            command: 0,
            raw_data: Vec::new(),
        };

        let mut buf = [0u8; 128];
        let mut line: String<256> = String::new();

        while !file.is_eof() {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                if b == b'\n' {
                    parse_ir_line(line.trim(), &mut out);
                    line.clear();
                } else if b != b'\r' {
                    let _ = line.push(b as char);
                }
            }
        }
        if !line.is_empty() {
            parse_ir_line(line.trim(), &mut out);
        }

        Ok(out)
    }

    pub fn save_ir_raw(
        &mut self,
        filename: &str,
        name: &str,
        freq_hz: u32,
        raw: &[i32],
    ) -> Result<(), StorageError> {
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let root = volume.open_root_dir()?;
        let ether = root.open_dir("ether")?;
        let ir_dir = ether.open_dir("infrared")?;
        let file = ir_dir.open_file_in_dir(filename, Mode::ReadWriteCreateOrTruncate)?;

        let mut line: String<160> = String::new();
        format_ir_raw_header(name, freq_hz, &mut line);
        file.write(line.as_bytes())?;

        for chunk in raw.chunks(16) {
            line.clear();
            for &v in chunk {
                let _ = write!(line, " {}", v.unsigned_abs());
            }
            file.write(line.as_bytes())?;
        }
        file.write(b"\n")?;
        file.flush()?;
        Ok(())
    }

    pub fn save_ir_parsed(
        &mut self,
        filename: &str,
        name: &str,
        frame: &IrFrame,
    ) -> Result<(), StorageError> {
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let root = volume.open_root_dir()?;
        let ether = root.open_dir("ether")?;
        let ir_dir = ether.open_dir("infrared")?;
        let file = ir_dir.open_file_in_dir(filename, Mode::ReadWriteCreateOrTruncate)?;

        let mut line: String<192> = String::new();
        format_ir_parsed(name, frame, &mut line);
        file.write(line.as_bytes())?;
        file.flush()?;
        Ok(())
    }

    pub fn load_ir_signal(&mut self, filename: &str) -> Result<IrSignalFile, StorageError> {
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let root = volume.open_root_dir()?;
        let ether = root.open_dir("ether")?;
        let ir_dir = ether.open_dir("infrared")?;
        let file = ir_dir.open_file_in_dir(filename, Mode::ReadOnly)?;

        let mut out = IrSignalFile {
            is_raw: false,
            protocol: IrProtocol::Nec,
            frequency_hz: 38_000,
            address: 0,
            command: 0,
            raw_data: Vec::new(),
        };

        let mut buf = [0u8; 128];
        let mut line: String<256> = String::new();

        while !file.is_eof() {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                if b == b'\n' {
                    parse_ir_line(line.trim(), &mut out);
                    line.clear();
                } else if b != b'\r' {
                    let _ = line.push(b as char);
                }
            }
        }
        if !line.is_empty() {
            parse_ir_line(line.trim(), &mut out);
        }

        Ok(out)
    }

    pub fn save_nfc_dump(&mut self, filename: &str, dump: &NfcDump) -> Result<(), StorageError> {
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let root = volume.open_root_dir()?;
        let ether = root.open_dir("ether")?;
        let nfc_dir = ether.open_dir("nfc")?;
        let file = nfc_dir.open_file_in_dir(filename, Mode::ReadWriteCreateOrTruncate)?;

        let mut hdr: String<320> = String::new();
        format_nfc_header(dump, &mut hdr);
        file.write(hdr.as_bytes())?;

        let mut blk_line: String<96> = String::new();
        for (idx, blk) in dump.blocks.iter().enumerate() {
            format_nfc_block(idx, blk, &mut blk_line);
            file.write(blk_line.as_bytes())?;
        }

        let mut pg_line: String<64> = String::new();
        for (idx, pg) in dump.pages.iter().enumerate() {
            format_nfc_page(idx, pg, &mut pg_line);
            file.write(pg_line.as_bytes())?;
        }

        file.flush()?;
        Ok(())
    }

    pub fn load_nfc_dump(&mut self, filename: &str) -> Result<NfcDump, StorageError> {
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let root = volume.open_root_dir()?;
        let ether = root.open_dir("ether")?;
        let nfc_dir = ether.open_dir("nfc")?;
        let file = nfc_dir.open_file_in_dir(filename, Mode::ReadOnly)?;

        let mut out = NfcDump::new(NfcDeviceType::Iso14443a, Vec::new(), [0, 0], 0);
        let mut buf = [0u8; 128];
        let mut line: String<256> = String::new();

        while !file.is_eof() {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                if b == b'\n' {
                    parse_nfc_line(line.trim(), &mut out);
                    line.clear();
                } else if b != b'\r' {
                    let _ = line.push(b as char);
                }
            }
        }
        if !line.is_empty() {
            parse_nfc_line(line.trim(), &mut out);
        }

        Ok(out)
    }

    pub fn list_ether_folder(
        &mut self,
        folder: EtherFolder,
        page: usize,
        page_size: usize,
    ) -> Result<DirPage, StorageError> {
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let root = volume.open_root_dir()?;
        let ether = root.open_dir("ether")?;
        let dir = ether.open_dir(folder.dir_name())?;

        let mut browser = SdBrowser::new(folder);
        let allowed = folder.default_ext();
        let mut name_buf: String<16> = String::new();
        let mut lfn_storage = [0u8; 128];
        let mut lfn_buf = LfnBuffer::new(&mut lfn_storage);
        dir.iterate_dir_lfn(&mut lfn_buf, |entry, lfn_opt| {
            name_buf.clear();
            let _ = write!(name_buf, "{}", entry.name);
            browser.push_filtered_lfn(
                name_buf.as_str(),
                lfn_opt,
                entry.attributes.is_directory(),
                entry.size,
                allowed,
            );
            core::ops::ControlFlow::Continue(())
        })?;
        browser.finalize_sorted();
        Ok(browser.page(page, page_size))
    }

    /// Reads a bounded chunk from `(path, filename)` starting at `offset` bytes.
    /// Supports both FAT 8.3 short names and VFAT Long File Names.
    pub fn read_file_chunk_at_offset(
        &mut self,
        path: &str,
        filename: &str,
        offset: u32,
        buf: &mut [u8],
    ) -> Result<(usize, bool), StorageError> {
        let is_short = super::sd_browser::is_valid_fat_name(filename);
        if !is_safe_sd_path(path) || (!is_short && !super::sd_browser::is_valid_lfn_name(filename))
        {
            return Err(SdmmcError::EndOfFile);
        }
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let mut dir = volume.open_root_dir()?;
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            let next = dir.open_dir(seg)?;
            dir = next;
        }
        let file = if is_short {
            match dir.open_file_in_dir(filename, Mode::ReadOnly) {
                Ok(f) => f,
                Err(_) => dir.open_long_name_file_in_dir(filename, Mode::ReadOnly)?,
            }
        } else {
            dir.open_long_name_file_in_dir(filename, Mode::ReadOnly)?
        };
        if offset >= file.length() {
            return Ok((0, true));
        }
        file.seek_from_start(offset)
            .map_err(|_| StorageError::EndOfFile)?;
        let n = file.read(buf)?;
        let eof = file.is_eof() || n == 0;
        Ok((n, eof))
    }

    /// Returns the length in bytes of `(path, filename)` (supports 8.3 and VFAT LFN).
    pub fn file_length_at_path(&mut self, path: &str, filename: &str) -> Result<u32, StorageError> {
        let is_short = super::sd_browser::is_valid_fat_name(filename);
        if !is_safe_sd_path(path) || (!is_short && !super::sd_browser::is_valid_lfn_name(filename))
        {
            return Err(SdmmcError::EndOfFile);
        }
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let mut dir = volume.open_root_dir()?;
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            let next = dir.open_dir(seg)?;
            dir = next;
        }
        let file = if is_short {
            match dir.open_file_in_dir(filename, Mode::ReadOnly) {
                Ok(f) => f,
                Err(_) => dir.open_long_name_file_in_dir(filename, Mode::ReadOnly)?,
            }
        } else {
            dir.open_long_name_file_in_dir(filename, Mode::ReadOnly)?
        };
        Ok(file.length())
    }

    /// Checks whether `name` exists inside `path`, returning `Some(is_dir)` if found.
    pub fn entry_kind_at_path(
        &mut self,
        path: &str,
        name: &str,
    ) -> Result<Option<bool>, StorageError> {
        if !is_safe_sd_path(path) {
            return Err(SdmmcError::EndOfFile);
        }
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let mut dir = volume.open_root_dir()?;
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            let next = dir.open_dir(seg)?;
            dir = next;
        }
        if super::sd_browser::is_valid_fat_name(name)
            && let Ok(de) = dir.find_directory_entry(name)
        {
            return Ok(Some(de.attributes.is_directory()));
        }
        let mut found: Option<bool> = None;
        let mut lfn_storage = [0u8; 128];
        let mut lfn_buf = LfnBuffer::new(&mut lfn_storage);
        dir.iterate_dir_lfn(&mut lfn_buf, |entry, lfn_opt| {
            if let Some(lfn) = lfn_opt
                && lfn.eq_ignore_ascii_case(name)
            {
                found = Some(entry.attributes.is_directory());
                return core::ops::ControlFlow::Break(());
            }
            core::ops::ControlFlow::Continue(())
        })?;
        Ok(found)
    }

    /// Lists up to 32 raw `(short_83_name, is_dir)` child entries starting at `skip`.
    /// Returns `Ok(true)` if more entries remain beyond this page, `Ok(false)` otherwise.
    /// `embedded-sdmmc` restarts `iterate_dir` at the beginning, so this bounds rescans to
    /// directories of at most 512 children; skipped entries are counted without formatting.
    pub fn list_raw_children_page(
        &mut self,
        path: &str,
        skip: usize,
        out: &mut Vec<(String<16>, bool), 32>,
    ) -> Result<bool, StorageError> {
        const MAX_CHILDREN: usize = 512;
        out.clear();
        if !is_safe_sd_path(path) || skip >= MAX_CHILDREN {
            return Err(SdmmcError::EndOfFile);
        }
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let mut dir = volume.open_root_dir()?;
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            let next = dir.open_dir(seg)?;
            dir = next;
        }
        let mut seen = 0usize;
        let mut more = false;
        dir.iterate_dir(|entry| {
            if entry.name == ShortFileName::this_dir() || entry.name == ShortFileName::parent_dir()
            {
                return core::ops::ControlFlow::Continue(());
            }
            if seen < skip {
                seen += 1;
                return core::ops::ControlFlow::Continue(());
            }
            let mut nm: String<16> = String::new();
            let _ = write!(nm, "{}", entry.name);
            if out.push((nm, entry.attributes.is_directory())).is_err() {
                more = true;
                return core::ops::ControlFlow::Break(());
            }
            core::ops::ControlFlow::Continue(())
        })?;
        let page_end = skip.saturating_add(out.len());
        if page_end > MAX_CHILDREN || (more && page_end >= MAX_CHILDREN) {
            return Err(SdmmcError::EndOfFile);
        }
        Ok(more)
    }

    /// Lists raw `(short_83_name, is_dir)` child entries inside `path`; errors if >32 entries.
    pub fn list_raw_children(
        &mut self,
        path: &str,
    ) -> Result<Vec<(String<16>, bool), 32>, StorageError> {
        let mut out: Vec<(String<16>, bool), 32> = Vec::new();
        if self.list_raw_children_page(path, 0, &mut out)? {
            return Err(SdmmcError::EndOfFile);
        }
        Ok(out)
    }

    /// Checks whether `name` exists inside `path` in a single bounded SD operation.
    pub fn entry_exists_at_path(&mut self, path: &str, name: &str) -> Result<bool, StorageError> {
        Ok(self.entry_kind_at_path(path, name)?.is_some())
    }

    /// Writes a bounded chunk to `(path, filename)`, truncating on the first chunk (`truncate = true`)
    /// or appending on subsequent chunks (`truncate = false`), so callers can release
    /// `SPI_TRANSACTION_GATE` and yield cooperatively between chunks.
    pub fn write_file_chunk_at_path(
        &mut self,
        path: &str,
        filename: &str,
        data: &[u8],
        truncate: bool,
    ) -> Result<(), StorageError> {
        if !is_safe_sd_path(path) || !super::sd_browser::is_valid_fat_name(filename) {
            return Err(SdmmcError::EndOfFile);
        }
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let mut dir = volume.open_root_dir()?;
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            let next = dir.open_dir(seg)?;
            dir = next;
        }
        let mode = if truncate {
            Mode::ReadWriteCreateOrTruncate
        } else {
            Mode::ReadWriteAppend
        };
        let file = dir.open_file_in_dir(filename, mode)?;
        if !data.is_empty() {
            file.write(data)?;
        }
        file.flush()?;
        Ok(())
    }

    /// Ensures `/ether/audio` exists and returns the next non-colliding `REC_XXXX.WAV` index.
    pub fn ensure_audio_dir_and_next_seq(&mut self) -> Result<u16, StorageError> {
        {
            let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
            let root = volume.open_root_dir()?;
            Self::ensure_dir(&root, "ether")?;
            let ether = root.open_dir("ether")?;
            Self::ensure_dir(&ether, "audio")?;
        }
        self.next_capture_seq(EtherFolder::Audio, "REC", ".WAV")
    }

    /// Overwrites the leading header bytes at offset `0` of an existing file without truncating data.
    pub fn patch_file_header_at_path(
        &mut self,
        path: &str,
        filename: &str,
        header: &[u8],
    ) -> Result<(), StorageError> {
        if !is_safe_sd_path(path) || !super::sd_browser::is_valid_fat_name(filename) {
            return Err(SdmmcError::EndOfFile);
        }
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let mut dir = volume.open_root_dir()?;
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            let next = dir.open_dir(seg)?;
            dir = next;
        }
        let file = dir.open_file_in_dir(filename, Mode::ReadWriteAppend)?;
        file.seek_from_start(0)?;
        file.write(header)?;
        file.flush()?;
        Ok(())
    }

    pub fn load_custom_mifare_keys(
        &mut self,
        out: &mut Vec<[u8; 6], MAX_CUSTOM_MIFARE_KEYS>,
    ) -> Result<usize, StorageError> {
        out.clear();
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let root = volume.open_root_dir()?;
        let ether = root.open_dir("ether")?;
        let dir = ether.open_dir(EtherFolder::Nfc.dir_name())?;
        let file = dir.open_file_in_dir("KEYS.DIC", Mode::ReadOnly)?;

        let mut buf = [0u8; 256];
        let mut line: String<64> = String::new();
        while !file.is_eof() && out.len() < MAX_CUSTOM_MIFARE_KEYS {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                if b == b'\n' {
                    parse_mifare_keys_dic(line.as_str(), out);
                    line.clear();
                } else if b != b'\r' {
                    let _ = line.push(b as char);
                }
            }
        }
        if !line.is_empty() {
            parse_mifare_keys_dic(line.as_str(), out);
        }
        Ok(out.len())
    }

    /// Streams a Flipper `.nfc` file at `(path, filename)` directly into `out` (zero stack copy).
    pub fn load_nfc_at_path_into(
        &mut self,
        path: &str,
        filename: &str,
        out: &mut NfcDump,
    ) -> Result<(), StorageError> {
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let mut dir = volume.open_root_dir()?;
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            let next = dir.open_dir(seg)?;
            dir = next;
        }
        let file = dir.open_file_in_dir(filename, Mode::ReadOnly)?;

        out.device_type = NfcDeviceType::Iso14443a;
        out.uid.clear();
        out.atqa = [0, 0];
        out.sak = 0;
        out.blocks.clear();
        out.pages.clear();

        let mut buf = [0u8; 256];
        let mut line: String<128> = String::new();
        while !file.is_eof() {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                if b == b'\n' {
                    parse_nfc_line(line.as_str(), out);
                    line.clear();
                } else if b != b'\r' {
                    let _ = line.push(b as char);
                }
            }
        }
        if !line.is_empty() {
            parse_nfc_line(line.as_str(), out);
        }
        Ok(())
    }

    pub fn load_config(&mut self) -> Result<DeviceConfig, StorageError> {
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let root = volume.open_root_dir()?;
        let ether = root.open_dir("ether")?;
        let file = ether.open_file_in_dir("CONFIG.CFG", Mode::ReadOnly)?;

        let mut buf = [0u8; 256];
        let mut text: String<768> = String::new();
        while !file.is_eof() && text.len() < 768 {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                if text.len() >= 768 {
                    break;
                }
                if b.is_ascii() {
                    let _ = text.push(b as char);
                }
            }
        }
        Ok(parse_config_text(text.as_str()))
    }

    pub fn save_config(&mut self, cfg: &DeviceConfig) -> Result<(), StorageError> {
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let root = volume.open_root_dir()?;
        let ether = root.open_dir("ether")?;
        let file = ether.open_file_in_dir("CONFIG.CFG", Mode::ReadWriteCreateOrTruncate)?;
        let text = format_config_text(cfg);
        file.write(text.as_bytes())?;
        file.flush()?;
        Ok(())
    }

    pub fn next_capture_seq(
        &mut self,
        folder: EtherFolder,
        prefix: &str,
        ext: &str,
    ) -> Result<u16, StorageError> {
        let mut max_seq: u16 = 0;
        let _ = self.next_capture_seq_chunk(folder, prefix, ext, 0, usize::MAX, &mut max_seq)?;
        Ok(max_seq.saturating_add(1).max(1))
    }

    /// Scans up to `limit` directory entries starting at `skip`, updating `max_seq`.
    /// Returns `Ok(true)` if more entries remain, `Ok(false)` when the directory is exhausted.
    pub fn next_capture_seq_chunk(
        &mut self,
        folder: EtherFolder,
        prefix: &str,
        ext: &str,
        skip: usize,
        limit: usize,
        max_seq: &mut u16,
    ) -> Result<bool, StorageError> {
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let root = volume.open_root_dir()?;
        let ether = root.open_dir("ether")?;
        let dir = ether.open_dir(folder.dir_name())?;

        let mut seen = 0usize;
        let mut taken = 0usize;
        let mut more = false;
        let mut name_buf: String<64> = String::new();
        dir.iterate_dir(|entry| {
            if seen < skip {
                seen += 1;
                return core::ops::ControlFlow::Continue(());
            }
            if taken >= limit {
                more = true;
                return core::ops::ControlFlow::Break(());
            }
            taken += 1;
            if !entry.attributes.is_directory() {
                name_buf.clear();
                let _ = write!(name_buf, "{}", entry.name);
                if let Some(n) = parse_seq_filename(name_buf.as_str(), prefix, ext)
                    && n > *max_seq
                {
                    *max_seq = n;
                }
            }
            core::ops::ControlFlow::Continue(())
        })?;
        Ok(more)
    }

    pub fn ensure_gps_dir_and_next_seq(&mut self) -> Result<u16, StorageError> {
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let root = volume.open_root_dir()?;
        Self::ensure_dir(&root, "ether")?;
        let ether = root.open_dir("ether")?;
        Self::ensure_dir(&ether, "gps")?;
        let dir = ether.open_dir("gps")?;
        let mut max_seq: u16 = 0;
        let mut name_buf: String<64> = String::new();
        dir.iterate_dir(|entry| {
            if !entry.attributes.is_directory() {
                name_buf.clear();
                let _ = write!(name_buf, "{}", entry.name);
                if let Some(n) = parse_seq_filename(name_buf.as_str(), "TRK_", ".GPX")
                    && n > max_seq
                {
                    max_seq = n;
                }
            }
            core::ops::ControlFlow::Continue(())
        })?;
        Ok(max_seq.saturating_add(1).max(1))
    }

    pub fn delete_entry(&mut self, path: &str, name: &str) -> Result<(), StorageError> {
        if !is_safe_sd_path(path) || !super::sd_browser::is_valid_fat_name(name) {
            return Err(SdmmcError::EndOfFile);
        }
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let mut dir = volume.open_root_dir()?;
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            let next = dir.open_dir(seg)?;
            dir = next;
        }
        dir.delete_entry_in_dir(name)?;
        Ok(())
    }

    pub fn make_dir(&mut self, path: &str, dirname: &str) -> Result<(), StorageError> {
        if !is_safe_sd_path(path) || !super::sd_browser::is_valid_dir_name(dirname) {
            return Err(SdmmcError::EndOfFile);
        }
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let mut dir = volume.open_root_dir()?;
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            let next = dir.open_dir(seg)?;
            dir = next;
        }
        dir.make_dir_in_dir(dirname)?;
        Ok(())
    }

    /// Renames a file within `path` by streaming a chunked copy to `new_name` and deleting `old_name`.
    pub fn rename_file(
        &mut self,
        path: &str,
        old_name: &str,
        new_name: &str,
    ) -> Result<(), StorageError> {
        if !super::sd_browser::is_valid_fat_name(new_name)
            || old_name.is_empty()
            || old_name.eq_ignore_ascii_case(new_name)
        {
            return Err(SdmmcError::EndOfFile);
        }
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let mut dir = volume.open_root_dir()?;
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            let next = dir.open_dir(seg)?;
            dir = next;
        }
        if dir.directory_entry_exists(new_name) {
            return Err(SdmmcError::FileAlreadyExists);
        }
        {
            let src = dir.open_file_in_dir(old_name, Mode::ReadOnly)?;
            let dst = dir.open_file_in_dir(new_name, Mode::ReadWriteCreateOrTruncate)?;
            let mut buf = [0u8; 256];
            while !src.is_eof() {
                let n = src.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                dst.write(&buf[..n])?;
            }
            dst.flush()?;
        }
        dir.delete_entry_in_dir(old_name)?;
        Ok(())
    }

    pub fn inspect_file(
        &mut self,
        folder: EtherFolder,
        filename: &str,
    ) -> Result<FilePreview, StorageError> {
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let root = volume.open_root_dir()?;
        let ether = root.open_dir("ether")?;
        let dir = ether.open_dir(folder.dir_name())?;
        let file = dir.open_file_in_dir(filename, Mode::ReadOnly)?;

        let size_bytes: u32 = file.length();
        let mut buf = [0u8; 256];
        let mut text: String<2048> = String::new();

        while !file.is_eof() && text.len() < 2048 {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                if text.len() >= 2048 {
                    break;
                }
                let ch = if b.is_ascii() { b as char } else { '?' };
                let _ = text.push(ch);
            }
        }

        Ok(build_preview_from_text(
            folder,
            filename,
            size_bytes,
            text.as_str(),
        ))
    }

    #[inline(never)]
    pub fn list_path_into(
        &mut self,
        path: &str,
        page: usize,
        page_size: usize,
        out: &mut DirPage,
    ) -> Result<(), StorageError> {
        if !is_safe_sd_path(path) {
            return Err(SdmmcError::EndOfFile);
        }
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let mut dir = volume.open_root_dir()?;
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            let next = dir.open_dir(seg)?;
            dir = next;
        }

        let folder = folder_for_path_and_name(path, "");
        let mut browser = SdBrowser::alloc_boxed(folder).ok_or(SdmmcError::NotEnoughSpace)?;
        let normalized = path.trim_end_matches('/');
        if !normalized.is_empty() {
            browser.push_filtered("..", true, 0, "*");
        }

        let mut name_buf: String<16> = String::new();
        let mut lfn_storage = [0u8; 128];
        let mut lfn_buf = LfnBuffer::new(&mut lfn_storage);
        dir.iterate_dir_lfn(&mut lfn_buf, |entry, lfn_opt| {
            name_buf.clear();
            let _ = write!(name_buf, "{}", entry.name);
            browser.push_filtered_lfn(
                name_buf.as_str(),
                lfn_opt,
                entry.attributes.is_directory(),
                entry.size,
                "*",
            );
            core::ops::ControlFlow::Continue(())
        })?;
        browser.finalize_sorted();
        browser.page_into(page, page_size, out);
        Ok(())
    }

    #[cfg_attr(target_arch = "xtensa", allow(dead_code))]
    pub fn list_path(
        &mut self,
        path: &str,
        page: usize,
        page_size: usize,
    ) -> Result<DirPage, StorageError> {
        let mut out = DirPage {
            folder: folder_for_path_and_name(path, ""),
            entries: Vec::new(),
            page: 0,
            page_size: 16,
            total_entries: 0,
            available_entries: 0,
            overflow: false,
        };
        self.list_path_into(path, page, page_size, &mut out)?;
        Ok(out)
    }

    pub fn inspect_path(
        &mut self,
        path: &str,
        filename: &str,
    ) -> Result<FilePreview, StorageError> {
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let mut dir = volume.open_root_dir()?;
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            let next = dir.open_dir(seg)?;
            dir = next;
        }
        let file = dir.open_file_in_dir(filename, Mode::ReadOnly)?;

        let size_bytes: u32 = file.length();
        let mut buf = [0u8; 256];
        let mut text: String<2048> = String::new();

        while !file.is_eof() && text.len() < 2048 {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                if text.len() >= 2048 {
                    break;
                }
                let ch = if b.is_ascii() { b as char } else { '?' };
                let _ = text.push(ch);
            }
        }

        let folder = folder_for_path_and_name(path, filename);
        Ok(build_preview_from_text(
            folder,
            filename,
            size_bytes,
            text.as_str(),
        ))
    }

    pub fn load_sub_at_path(
        &mut self,
        path: &str,
        filename: &str,
    ) -> Result<SubGhzRawFile, StorageError> {
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let mut dir = volume.open_root_dir()?;
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            let next = dir.open_dir(seg)?;
            dir = next;
        }
        let file = dir.open_file_in_dir(filename, Mode::ReadOnly)?;

        let mut out = SubGhzRawFile {
            frequency_hz: 433_920_000,
            preset: String::new(),
            protocol: None,
            bits: 0,
            key: 0,
            te_us: 0,
            serial: 0,
            btn: 0,
            cnt: 0,
            extra: 0,
            raw_data: Vec::new(),
        };

        let mut buf = [0u8; 128];
        let mut line: String<256> = String::new();

        while !file.is_eof() {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                if b == b'\n' {
                    parse_sub_line(line.trim(), &mut out);
                    line.clear();
                } else if b != b'\r' {
                    let _ = line.push(b as char);
                }
            }
        }
        if !line.is_empty() {
            parse_sub_line(line.trim(), &mut out);
        }

        Ok(out)
    }

    pub fn stream_ducky_at_path<F: FnMut(DuckyEvent)>(
        &mut self,
        path: &str,
        filename: &str,
        mut on_event: F,
    ) -> Result<u16, StorageError> {
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let mut dir = volume.open_root_dir()?;
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            let next = dir.open_dir(seg)?;
            dir = next;
        }
        let file = dir.open_file_in_dir(filename, Mode::ReadOnly)?;

        let mut parser = DuckyParser::new();
        let mut buf = [0u8; 128];
        let mut line: String<160> = String::new();
        let mut lines_executed: u16 = 0;

        while !file.is_eof() {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                if b == b'\n' {
                    if parser.parse_line_with(line.as_str(), &mut on_event).is_ok() {
                        lines_executed = lines_executed.saturating_add(1);
                    }
                    line.clear();
                } else if b != b'\r' {
                    let _ = line.push(b as char);
                }
            }
        }
        if !line.is_empty() && parser.parse_line_with(line.as_str(), &mut on_event).is_ok() {
            lines_executed = lines_executed.saturating_add(1);
        }

        Ok(lines_executed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flipper_sub_raw_roundtrip() {
        let mut hdr: String<128> = String::new();
        let mut chunk: String<128> = String::new();
        format_sub_raw_header(315_000_000, &mut hdr);
        format_sub_raw_chunk(&[500, -1000, 1000, -500], &mut chunk);

        let mut parsed = SubGhzRawFile {
            frequency_hz: 0,
            preset: String::new(),
            protocol: None,
            bits: 0,
            key: 0,
            te_us: 0,
            serial: 0,
            btn: 0,
            cnt: 0,
            extra: 0,
            raw_data: Vec::new(),
        };
        for l in hdr.lines().chain(chunk.lines()) {
            parse_sub_line(l.trim(), &mut parsed);
        }
        assert_eq!(parsed.frequency_hz, 315_000_000);
        assert_eq!(parsed.preset.as_str(), "FuriHalSubGhzPresetOok650Async");
        assert_eq!(parsed.raw_data.as_slice(), &[500, -1000, 1000, -500]);
    }

    #[test]
    fn flipper_sub_decoded_roundtrip() {
        let cases = [
            DecodedSubGhz::fixed(SubGhzProtocol::Princeton, 0x00A5_5A3C, 24, 350),
            DecodedSubGhz::fixed(SubGhzProtocol::Ev1527, 0x00F1_2345, 24, 250),
            DecodedSubGhz::fixed(SubGhzProtocol::Came, 0x0ABC, 12, 320),
            DecodedSubGhz::fixed(SubGhzProtocol::NiceFlo, 0x00D4_E5F6, 24, 700),
            DecodedSubGhz::keeloq(0xCAFE_BABE, 0x0123_4567, 0x05, true, false, 400),
            DecodedSubGhz::somfy_telis(0xA7, 0x2, 0x0142, 0x123456, 640),
        ];

        for dec in cases {
            let mut text: String<256> = String::new();
            format_sub_decoded(433_920_000, &dec, &mut text);
            let mut parsed = SubGhzRawFile {
                frequency_hz: 0,
                preset: String::new(),
                protocol: None,
                bits: 0,
                key: 0,
                te_us: 0,
                serial: 0,
                btn: 0,
                cnt: 0,
                extra: 0,
                raw_data: Vec::new(),
            };
            for l in text.lines() {
                parse_sub_line(l.trim(), &mut parsed);
            }
            assert_eq!(parsed.frequency_hz, 433_920_000);
            assert_eq!(parsed.protocol, Some(dec.protocol));
            assert_eq!(parsed.bits, dec.bits);
            assert_eq!(parsed.key, dec.key);
            assert_eq!(parsed.te_us, dec.te_us);
            assert_eq!(parsed.serial, dec.serial);
            assert_eq!(parsed.btn, dec.btn);
            assert_eq!(parsed.cnt, dec.cnt);
            assert_eq!(parsed.extra, dec.extra);
        }
    }

    #[test]
    fn flipper_ir_parsed_and_raw_roundtrip() {
        for proto in [
            IrProtocol::Nec,
            IrProtocol::NecExt,
            IrProtocol::Samsung32,
            IrProtocol::Sirc12,
            IrProtocol::Rc5,
            IrProtocol::Rc6,
        ] {
            let frame = IrFrame {
                protocol: proto,
                address: 0x1234,
                command: 0xAB,
                repeat: false,
            };
            let mut txt: String<192> = String::new();
            format_ir_parsed("TestBtn", &frame, &mut txt);
            let mut parsed = IrSignalFile {
                is_raw: true,
                protocol: IrProtocol::Nec,
                frequency_hz: 0,
                address: 0,
                command: 0,
                raw_data: Vec::new(),
            };
            for l in txt.lines() {
                parse_ir_line(l.trim(), &mut parsed);
            }
            assert!(!parsed.is_raw);
            assert_eq!(parsed.protocol, proto);
            assert_eq!(parsed.address, 0x1234);
            assert_eq!(parsed.command, 0xAB);
        }

        let mut raw_txt: String<160> = String::new();
        format_ir_raw_header("Mute", 38_000, &mut raw_txt);
        let _ = write!(raw_txt, " 9000 4500 562 562\n");
        let mut parsed_raw = IrSignalFile {
            is_raw: false,
            protocol: IrProtocol::Nec,
            frequency_hz: 0,
            address: 0,
            command: 0,
            raw_data: Vec::new(),
        };
        for l in raw_txt.lines() {
            parse_ir_line(l.trim(), &mut parsed_raw);
        }
        assert!(parsed_raw.is_raw);
        assert_eq!(parsed_raw.frequency_hz, 38_000);
        assert_eq!(parsed_raw.raw_data.as_slice(), &[9000, -4500, 562, -562]);
    }

    #[test]
    fn flipper_nfc_dump_roundtrip() {
        let mut uid = Vec::new();
        let _ = uid.extend_from_slice(&[0x04, 0xA1, 0xB2, 0xC3]);
        let mut dump = NfcDump::new(NfcDeviceType::MifareClassic1K, uid, [0x00, 0x04], 0x08);
        let _ = dump.blocks.push([0xAA; 16]);
        let _ = dump.pages.push([0x11, 0x22, 0x33, 0x44]);

        let mut hdr: String<320> = String::new();
        let mut blk: String<96> = String::new();
        let mut pg: String<64> = String::new();
        format_nfc_header(&dump, &mut hdr);
        format_nfc_block(0, &dump.blocks[0], &mut blk);
        format_nfc_page(0, &dump.pages[0], &mut pg);

        let mut parsed = NfcDump::new(NfcDeviceType::Iso14443a, Vec::new(), [0, 0], 0);
        for l in hdr.lines().chain(blk.lines()).chain(pg.lines()) {
            parse_nfc_line(l.trim(), &mut parsed);
        }
        assert_eq!(parsed, dump);
    }

    #[test]
    fn file_preview_summarizes_sub_ir_nfc_and_script_lines() {
        let sub = "Filetype: Flipper SubGhz Key File\nVersion: 1\nFrequency: 433920000\nProtocol: Princeton\nBit: 24\nKey: 0000000000A55A3C\nTE: 350\n";
        let sub_p = build_preview_from_text(EtherFolder::SubGhz, "GATE.SUB", sub.len() as u32, sub);
        assert_eq!(sub_p.line_count, 7);
        assert_eq!(sub_p.lines[0].as_str(), "Proto: Princeton");
        assert_eq!(sub_p.lines[1].as_str(), "Freq : 433.92 MHz");
        assert_eq!(sub_p.lines[2].as_str(), "Bits : 24   TE: 350 us");

        let ir = "Filetype: IR signals file\nVersion: 1\ntype: parsed\nprotocol: NEC\naddress: 04 00 00 00\ncommand: 08 00 00 00\n";
        let ir_p = build_preview_from_text(EtherFolder::Infrared, "TV.IR", ir.len() as u32, ir);
        assert_eq!(ir_p.lines[0].as_str(), "Type : PARSED");
        assert_eq!(ir_p.lines[1].as_str(), "Proto: NEC");
        assert_eq!(ir_p.lines[2].as_str(), "Addr : 0x0004");
        assert_eq!(ir_p.lines[3].as_str(), "Cmd  : 0x08");

        let nfc = "Filetype: Flipper NFC device\nDevice type: Mifare Classic\nUID: 04 A1 B2 C3\nATQA: 00 04\nSAK: 08\nBlock 0: AA AA AA AA AA AA AA AA AA AA AA AA AA AA AA AA\n";
        let nfc_p = build_preview_from_text(EtherFolder::Nfc, "BADGE.NFC", 120, nfc);
        assert_eq!(nfc_p.lines[0].as_str(), "Type : Mifare Classic 1K");
        assert_eq!(nfc_p.lines[1].as_str(), "UID  : 04 A1 B2 C3");

        let ducky = "REM demo\nGUI r\nDELAY 250\nSTRING calc\nENTER\n";
        let d_p =
            build_preview_from_text(EtherFolder::Scripts, "RUN.TXT", ducky.len() as u32, ducky);
        assert_eq!(d_p.line_count, 5);
        assert_eq!(d_p.lines.len(), 4);
        assert_eq!(d_p.lines[0].as_str(), "REM demo");
        assert_eq!(d_p.lines[3].as_str(), "STRING calc");
    }

    #[test]
    fn parse_seq_filename_extracts_capture_numbers() {
        assert_eq!(parse_seq_filename("CAP001.SUB", "CAP", ".SUB"), Some(1));
        assert_eq!(parse_seq_filename("cap042.sub", "CAP", ".SUB"), Some(42));
        assert_eq!(parse_seq_filename("IR007.IR", "IR", ".IR"), Some(7));
        assert_eq!(parse_seq_filename("NFC123.NFC", "NFC", ".NFC"), Some(123));
        assert_eq!(parse_seq_filename("GATE.SUB", "CAP", ".SUB"), None);
        assert_eq!(parse_seq_filename("CAP.SUB", "CAP", ".SUB"), None);
        assert_eq!(parse_seq_filename("CAP12A.SUB", "CAP", ".SUB"), None);
    }

    #[test]
    fn device_config_roundtrip_and_corrupt_fallback() {
        let mut cfg = DeviceConfig {
            display_brightness: DisplayBrightness::Pct40,
            led_color: LedColor::Amber,
            led_brightness: LedBrightness::Pct75,
            rf_freq_mhz_x100: 86835,
            wifi_hop_all: true,
            wifi_sta_ssid: String::try_from("HomeLab_5G").unwrap(),
            wifi_sta_pass: String::try_from("Hunter2Pass!").unwrap(),
            wifi_sta_profiles: [
                WifiStaProfile {
                    ssid: String::try_from("OfficeNet").unwrap(),
                    pass: String::try_from("OfficePass123").unwrap(),
                },
                WifiStaProfile {
                    ssid: String::try_from("HotspotPhone").unwrap(),
                    pass: String::try_from("MobileKey99").unwrap(),
                },
            ],
            keymap: KeymapLayout::Tr,
            volume: 85,
            boot_app: BootApp::WifiScan,
            theme: UiTheme::DarkAmber,
            rotation: ScreenRotation::Deg180,
            screen_timeout_s: ScreenTimeout::Sec30,
            ir_pin_mode: IrPinMode::Grove4344,
            favorites: DEFAULT_FAVORITES,
        };
        let text = format_config_text(&cfg);
        assert_eq!(parse_config_text(text.as_str()), cfg);

        // Verify Never (0s) timeout, DE keymap & Grove44/43 roundtrip
        cfg.screen_timeout_s = ScreenTimeout::Never;
        cfg.keymap = KeymapLayout::De;
        cfg.theme = UiTheme::MatrixGreen;
        cfg.ir_pin_mode = IrPinMode::Grove4443;
        assert_eq!(parse_config_text(format_config_text(&cfg).as_str()), cfg);

        // New finer low-light brightness steps round-trip cleanly alongside legacy percentages
        for b in [
            DisplayBrightness::Pct5,
            DisplayBrightness::Pct10,
            DisplayBrightness::Pct20,
            DisplayBrightness::Pct40,
            DisplayBrightness::Pct60,
            DisplayBrightness::Pct80,
            DisplayBrightness::Pct100,
        ] {
            let mut c = DeviceConfig::default();
            c.display_brightness = b;
            let txt = format_config_text(&c);
            assert_eq!(parse_config_text(txt.as_str()).display_brightness, b);
        }

        // Partial/corrupt file falls back cleanly to defaults for invalid fields
        let corrupt = "# comment\ndisplay_brightness=99\nled_color=Purple\nrf_freq_x100=12345\nwifi_hop_all=true\nrotation=90\nvolume=250\nscreen_timeout_s=999\n";
        let parsed = parse_config_text(corrupt);
        assert_eq!(parsed.display_brightness, DisplayBrightness::Pct80);
        assert_eq!(parsed.led_color, LedColor::Purple);
        assert_eq!(parsed.led_brightness, LedBrightness::Pct25);
        assert_eq!(parsed.rf_freq_mhz_x100, 43392);
        assert!(parsed.wifi_hop_all);
        assert_eq!(parsed.rotation, ScreenRotation::Deg0);
        assert_eq!(parsed.volume, 70);
        assert_eq!(parsed.screen_timeout_s, ScreenTimeout::Sec60);
        assert_eq!(parsed.keymap, KeymapLayout::Us);
        assert_eq!(parsed.boot_app, BootApp::Menu);
        assert_eq!(parsed.theme, UiTheme::CyberCyan);
    }

    #[test]
    fn viewer_text_wrap_and_hex_ascii_paging() {
        let sample = b"Hello World!\nSecond line that wraps across columns.\n\x00\xFFBin";
        // Wrap at 16 columns, 3 visible rows per page
        let (p0, total_lines) = format_viewer_text_page(sample, 0, 16, 3);
        assert_eq!(total_lines, 5);
        assert_eq!(p0.len(), 3);
        assert_eq!(p0[0].as_str(), "Hello World!");
        assert_eq!(p0[1].as_str(), "Second line that");
        assert_eq!(p0[2].as_str(), " wraps across co");

        let (p1, _) = format_viewer_text_page(sample, 3, 16, 3);
        assert_eq!(p1.len(), 2);
        assert_eq!(p1[0].as_str(), "lumns.");
        assert_eq!(p1[1].as_str(), "..Bin");

        // Hex + ASCII paging (8 bytes per row)
        let (h0, total_hex) = format_viewer_hex_page(b"ABCDEFGH\x01\x02Z", 0x0100, 0, 2);
        assert_eq!(total_hex, 2);
        assert_eq!(h0.len(), 2);
        assert_eq!(h0[0].as_str(), "0100: 41 42 43 44 45 46 47 48 |ABCDEFGH");
        assert_eq!(h0[1].as_str(), "0108: 01 02 5A                |..Z");
    }

    #[test]
    fn multi_button_ir_file_parses_index_and_individual_signals() {
        let ir = "\
Filetype: IR signals file
Version: 1
#
name: Power
type: parsed
protocol: NEC
address: 04 00 00 00
command: 08 00 00 00
#
name: Vol_Up
type: raw
frequency: 36000
duty_cycle: 0.33
data: 9000 4500 560 560
#
name: Mute
type: parsed
protocol: Samsung32
address: 07 00 00 00
command: 0F 00 00 00
";
        let idx = parse_ir_index(ir);
        assert_eq!(idx.len(), 3);
        assert_eq!(idx[0].name.as_str(), "Power");
        assert!(!idx[0].is_raw);
        assert_eq!(idx[1].name.as_str(), "Vol_Up");
        assert!(idx[1].is_raw);
        assert_eq!(idx[1].frequency_hz, 36_000);
        assert_eq!(idx[2].name.as_str(), "Mute");

        let s0 = parse_ir_signal_by_index(ir, 0).unwrap();
        assert_eq!(s0.protocol, IrProtocol::Nec);
        assert_eq!(s0.address, 0x0004);
        assert_eq!(s0.command, 0x08);

        let s1 = parse_ir_signal_by_index(ir, 1).unwrap();
        assert!(s1.is_raw);
        assert_eq!(s1.frequency_hz, 36_000);
        assert_eq!(s1.raw_data.as_slice(), &[9000, -4500, 560, -560]);

        let s2 = parse_ir_signal_by_index(ir, 2).unwrap();
        assert_eq!(s2.protocol, IrProtocol::Samsung32);
        assert_eq!(s2.address, 0x0007);
        assert_eq!(s2.command, 0x0F);

        assert!(parse_ir_signal_by_index(ir, 3).is_none());
    }

    #[test]
    fn mifare_keys_dic_and_full_4k_ntag216_dump_roundtrip() {
        let dic = "\
# Custom MIFARE keys
A0A1A2A3A4A5
ffffffffffff
deadbeef0102 # inline comment
invalid_key
A0A1A2A3A4A5
";
        let mut keys: Vec<[u8; 6], MAX_CUSTOM_MIFARE_KEYS> = Vec::new();
        parse_mifare_keys_dic(dic, &mut keys);
        assert_eq!(keys.len(), 3);
        assert_eq!(keys[0], [0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5]);
        assert_eq!(keys[1], [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
        assert_eq!(keys[2], [0xDE, 0xAD, 0xBE, 0xEF, 0x01, 0x02]);

        // Flipper mf_classic_dict.nfc / .dic format with comments, whitespace, invalid lines & dedup
        assert_eq!(MIFARE_DICT_FILENAMES[0], "mf_classic_dict.nfc");
        assert_eq!(MIFARE_DICT_FILENAMES[1], "mf_classic_dict.dic");
        let flipper_dict = "\
# Flipper Zero MIFARE Classic User Dictionary
   \t
a0a1a2a3a4a5   # lowercase MAD key
A0A1A2A3A4A5   # duplicate uppercase
D3F7D3F7D3F7
ZZZZZZZZZZZZ
123456
00112233445566
  010203040506  
";
        let mut fkeys: Vec<[u8; 6], MAX_CUSTOM_MIFARE_KEYS> = Vec::new();
        parse_mifare_keys_dic(flipper_dict, &mut fkeys);
        assert_eq!(fkeys.len(), 3);
        assert_eq!(fkeys[0], [0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5]);
        assert_eq!(fkeys[1], [0xD3, 0xF7, 0xD3, 0xF7, 0xD3, 0xF7]);
        assert_eq!(fkeys[2], [0x01, 0x02, 0x03, 0x04, 0x05, 0x06]);
        assert_eq!(parse_mifare_key_line("not-a-key"), None);

        // Favorites config roundtrip & backward-compatible defaults
        let mut fcfg = DeviceConfig::default();
        assert_eq!(fcfg.favorites, DEFAULT_FAVORITES);
        fcfg.favorites = [
            FavoriteTool::BleRadar,
            FavoriteTool::PowerOff,
            FavoriteTool::TvBGone,
            FavoriteTool::WifiScan,
            FavoriteTool::NfcRead,
        ];
        let text = format_config_text(&fcfg);
        assert!(text.contains("favorites=ble_radar,power_off,tvbgone,wifi_scan,nfc_read"));
        let parsed_fcfg = parse_config_text(text.as_str());
        assert_eq!(parsed_fcfg.favorites, fcfg.favorites);

        // Old config without favorites= falls back cleanly to DEFAULT_FAVORITES
        let legacy = parse_config_text("display_brightness=80\n");
        assert_eq!(legacy.favorites, DEFAULT_FAVORITES);

        // Partial/invalid entries preserve default for invalid slots
        let partial = parse_config_text("favorites=power_off,bogus_tool,ble_radar\n");
        assert_eq!(partial.favorites[0], FavoriteTool::PowerOff);
        assert_eq!(partial.favorites[1], DEFAULT_FAVORITES[1]);
        assert_eq!(partial.favorites[2], FavoriteTool::BleRadar);
        assert_eq!(partial.favorites[3], DEFAULT_FAVORITES[3]);
        assert_eq!(partial.favorites[4], DEFAULT_FAVORITES[4]);

        // Full 4K (256 blocks) serialize/parse roundtrip
        let mut uid: Vec<u8, 10> = Vec::new();
        let _ = uid.extend_from_slice(&[0x04, 0x11, 0x22, 0x33]);
        let mut dump4k = NfcDump::new(
            NfcDeviceType::MifareClassic4K,
            uid.clone(),
            [0x00, 0x02],
            0x18,
        );
        for i in 0..256usize {
            let _ = dump4k.blocks.push([i as u8; 16]);
        }
        let mut parsed4k = NfcDump::new(NfcDeviceType::Iso14443a, Vec::new(), [0, 0], 0);
        let mut hdr: String<320> = String::new();
        format_nfc_header(&dump4k, &mut hdr);
        for l in hdr.lines() {
            parse_nfc_line(l, &mut parsed4k);
        }
        let mut blk_line: String<96> = String::new();
        for (idx, blk) in dump4k.blocks.iter().enumerate() {
            format_nfc_block(idx, blk, &mut blk_line);
            parse_nfc_line(blk_line.trim(), &mut parsed4k);
        }
        assert_eq!(parsed4k.blocks.len(), 256);
        assert_eq!(parsed4k.blocks[255], [255u8; 16]);

        // Full NTAG216 (231 pages) roundtrip
        let mut dump216 = NfcDump::new(NfcDeviceType::Ntag216, uid, [0x00, 0x44], 0x00);
        for i in 0..231usize {
            let _ = dump216.pages.push([i as u8, 0xAA, 0x55, (230 - i) as u8]);
        }
        let mut parsed216 = NfcDump::new(NfcDeviceType::Iso14443a, Vec::new(), [0, 0], 0);
        format_nfc_header(&dump216, &mut hdr);
        for l in hdr.lines() {
            parse_nfc_line(l, &mut parsed216);
        }
        let mut pg_line: String<64> = String::new();
        for (idx, pg) in dump216.pages.iter().enumerate() {
            format_nfc_page(idx, pg, &mut pg_line);
            parse_nfc_line(pg_line.trim(), &mut parsed216);
        }
        assert_eq!(parsed216.pages.len(), 231);
        assert_eq!(parsed216.pages[230], [230, 0xAA, 0x55, 0]);
    }

    #[test]
    fn sd_path_sanitization_rejects_traversal_and_control_chars() {
        assert!(is_safe_sd_path("/"));
        assert!(is_safe_sd_path("/ether"));
        assert!(is_safe_sd_path("/ether/subghz"));
        assert!(is_safe_sd_path("/ether/pcaps/"));

        assert!(!is_safe_sd_path(""));
        assert!(!is_safe_sd_path("ether/subghz"));
        assert!(!is_safe_sd_path("/ether/../subghz"));
        assert!(!is_safe_sd_path("/ether/."));
        assert!(!is_safe_sd_path("/.."));
        assert!(!is_safe_sd_path("/ether/bad\"quote"));
        assert!(!is_safe_sd_path("/ether/bad\\slash"));
        assert!(!is_safe_sd_path("/ether/bad\r\nhdr"));
    }

    #[test]
    fn ap_config_roundtrip_and_validation() {
        let def = ApConfig {
            ssid: String::try_from(DEFAULT_AP_SSID).unwrap(),
            pass: String::try_from("test-pass-1234").unwrap(),
        };
        assert_eq!(def.ssid.as_str(), "ETHER-AP");
        assert!(is_valid_ap_ssid(def.ssid.as_str()));
        assert!(is_valid_ap_pass(def.pass.as_str()));

        let mut custom = def.clone();
        custom.ssid.clear();
        let _ = custom.ssid.push_str("Lab-AP_01");
        custom.pass.clear();
        let _ = custom.pass.push_str("MyPass2026!");
        let mut buf: String<128> = String::new();
        format_ap_config(&custom, &mut buf);
        assert_eq!(parse_ap_config(buf.as_str(), &def), custom);

        // Short password (<8) falls back to the per-boot password.
        let bad = parse_ap_config("ssid=GoodAP\npass=short\n", &def);
        assert_eq!(bad.ssid.as_str(), "GoodAP");
        assert_eq!(bad.pass.as_str(), def.pass.as_str());
    }

    #[test]
    fn flipper_srix4k_nfc_roundtrip() {
        let mut uid: Vec<u8, 10> = Vec::new();
        let _ = uid.extend_from_slice(&[0xD0, 0x02, 0x1A, 0x2B, 0x3C, 0x4D, 0x5E, 0x6F]);
        let mut srix = NfcDump::new(NfcDeviceType::Srix4k, uid.clone(), [0x00, 0x00], 0x00);
        for blk in 0..128u8 {
            let _ = srix.pages.push([blk, blk ^ 0x5A, 0xA5, 127 - blk]);
        }

        let mut hdr: String<320> = String::new();
        format_nfc_header(&srix, &mut hdr);
        assert!(hdr.as_str().contains("Device type: ST25TB"));

        let mut parsed = NfcDump::new(NfcDeviceType::Iso14443a, Vec::new(), [0, 0], 0);
        for l in hdr.lines() {
            parse_nfc_line(l.trim(), &mut parsed);
        }
        let mut line: String<64> = String::new();
        for (idx, blk) in srix.pages.iter().enumerate() {
            format_nfc_srix_block(idx, blk, &mut line);
            parse_nfc_line(line.trim(), &mut parsed);
        }
        assert_eq!(parsed.device_type, NfcDeviceType::Srix4k);
        assert_eq!(parsed.uid.as_slice(), uid.as_slice());
        assert_eq!(parsed.pages.len(), 128);
        assert_eq!(parsed.pages[0], [0, 0x5A, 0xA5, 127]);
        assert_eq!(parsed.pages[127], [127, 127 ^ 0x5A, 0xA5, 0]);
    }

    #[test]
    fn sd_step_budget_expiry_handles_zero_and_wraparound() {
        assert!(!sd_step_budget_expired(100, 0));
        assert!(!sd_step_budget_expired(100, 500));
        assert!(sd_step_budget_expired(500, 500));
        assert!(sd_step_budget_expired(650, 500));
        // Wraparound across u32::MAX -> 0
        assert!(!sd_step_budget_expired(u32::MAX - 50, 200));
        assert!(sd_step_budget_expired(200, 200));
        assert!(sd_step_budget_expired(250, 200));
    }

    #[test]
    fn format_capture_filename_formats_hex_sequence_83() {
        let mut name: String<16> = String::new();
        format_capture_filename("CAP", 0x001A, ".SUB", &mut name);
        assert_eq!(name.as_str(), "CAP001A.SUB");
        format_capture_filename("IR", 0xFFFF, ".IR", &mut name);
        assert_eq!(name.as_str(), "IRFFFF.IR");
        format_capture_filename("NFC", 0x0001, ".NFC", &mut name);
        assert_eq!(name.as_str(), "NFC0001.NFC");
    }
}
