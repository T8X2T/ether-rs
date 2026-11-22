use core::fmt::Write;
#[cfg(target_arch = "xtensa")]
use super::sd_browser::{DirPage, EtherFolder, SdBrowser};
#[cfg(target_arch = "xtensa")]
use crate::hal::board::{SdCardDevice, SharedSpiDevice};
use crate::modules::{
    ir::protocols::{IrFrame, IrProtocol},
    nfc::protocols::{NfcDeviceType, NfcDump},
    rf::protocols::{DecodedSubGhz, SubGhzProtocol},
};
#[cfg(target_arch = "xtensa")]
use crate::modules::usb::ducky::{DuckyEvent, DuckyParser};
#[cfg(target_arch = "xtensa")]
use embassy_futures::block_on;
#[cfg(target_arch = "xtensa")]
use embassy_time::Delay;
#[cfg(target_arch = "xtensa")]
use embedded_hal::spi::{ErrorType, Operation, SpiDevice as BlockingSpiDevice};
#[cfg(target_arch = "xtensa")]
use embedded_hal_async::spi::SpiDevice as AsyncSpiDevice;
#[cfg(target_arch = "xtensa")]
use embedded_sdmmc::{
    Error as SdmmcError, Mode, SdCard, SdCardError, TimeSource, Timestamp, VolumeIdx,
    VolumeManager,
};
use heapless::{String, Vec};

#[cfg(target_arch = "xtensa")]
pub type SdSpiError = <SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error;
#[cfg(target_arch = "xtensa")]
pub type StorageError = SdmmcError<SdCardError>;

#[cfg(target_arch = "xtensa")]
pub struct AsyncSpiBridge(pub SharedSpiDevice);

#[cfg(target_arch = "xtensa")]
impl ErrorType for AsyncSpiBridge {
    type Error = SdSpiError;
}

#[cfg(target_arch = "xtensa")]
impl BlockingSpiDevice for AsyncSpiBridge {
    fn transaction(&mut self, operations: &mut [Operation<'_, u8>]) -> Result<(), Self::Error> {
        block_on(self.0.transaction(operations))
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
    pub preset: String<40>,
    pub protocol: Option<SubGhzProtocol>,
    pub bits: u8,
    pub key: u64,
    pub te_us: u16,
    pub raw_data: Vec<i32, 512>,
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

pub fn format_sub_raw_header(freq_hz: u32, out: &mut String<128>) {
    out.clear();
    let _ = write!(
        out,
        "Filetype: Flipper SubGhz RAW File\nVersion: 1\nFrequency: {}\nPreset: FuriHalSubGhzPresetOok650Async\nProtocol: RAW\n",
        freq_hz
    );
}

pub fn format_sub_raw_chunk(chunk: &[i32], out: &mut String<128>) {
    out.clear();
    let _ = out.push_str("RAW_Data:");
    for &v in chunk {
        let _ = write!(out, " {}", v);
    }
    let _ = out.push('\n');
}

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
    } else if let Some(val) = line.strip_prefix("RAW_Data:") {
        for tok in val.split_whitespace() {
            if let Ok(dur) = tok.parse::<i32>() {
                let _ = out.raw_data.push(dur);
            }
        }
    }
}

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

pub fn format_nfc_header(dump: &NfcDump, out: &mut String<192>) {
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
}

pub fn format_nfc_block(idx: usize, block: &[u8; 16], out: &mut String<96>) {
    out.clear();
    let _ = write!(out, "Block {}:", idx);
    for &b in block {
        let _ = write!(out, " {:02X}", b);
    }
    let _ = out.push('\n');
}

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

#[cfg(target_arch = "xtensa")]
pub struct StorageManager {
    vol_mgr: VolumeManager<SdCard<AsyncSpiBridge, Delay>, DummyTimeSource, 4, 4, 1>,
}

#[cfg(target_arch = "xtensa")]
impl StorageManager {
    pub fn new(dev: SdCardDevice) -> Self {
        let sdcard = SdCard::new(AsyncSpiBridge(dev.spi), Delay);
        let vol_mgr = VolumeManager::new_with_limits(sdcard, DummyTimeSource, 0x1000_0000);
        Self { vol_mgr }
    }

    pub fn init_dirs(&mut self) -> Result<(), StorageError> {
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let root = volume.open_root_dir()?;
        Self::ensure_dir(&root, "ether")?;
        let ether = root.open_dir("ether")?;
        Self::ensure_dir(&ether, "subghz")?;
        Self::ensure_dir(&ether, "infrared")?;
        Self::ensure_dir(&ether, "nfc")?;
        Self::ensure_dir(&ether, "scripts")?;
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

        let mut hdr: String<192> = String::new();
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
        let mut name_buf: String<64> = String::new();
        dir.iterate_dir(|entry| {
            name_buf.clear();
            let _ = write!(name_buf, "{}", entry.name);
            browser.push_filtered(
                name_buf.as_str(),
                entry.attributes.is_directory(),
                entry.size,
                allowed,
            );
            core::ops::ControlFlow::Continue(())
        })?;
        browser.finalize_sorted();
        Ok(browser.page(page, page_size))
    }

    pub fn stream_ducky_script<F: FnMut(DuckyEvent)>(
        &mut self,
        filename: &str,
        mut on_event: F,
    ) -> Result<u16, StorageError> {
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let root = volume.open_root_dir()?;
        let ether = root.open_dir("ether")?;
        let scripts = ether.open_dir("scripts")?;
        let file = scripts.open_file_in_dir(filename, Mode::ReadOnly)?;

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
            DecodedSubGhz {
                protocol: SubGhzProtocol::Princeton,
                key: 0x00A5_5A3C,
                bits: 24,
                te_us: 350,
            },
            DecodedSubGhz {
                protocol: SubGhzProtocol::Ev1527,
                key: 0x00F1_2345,
                bits: 24,
                te_us: 250,
            },
            DecodedSubGhz {
                protocol: SubGhzProtocol::Came,
                key: 0x0ABC,
                bits: 12,
                te_us: 320,
            },
            DecodedSubGhz {
                protocol: SubGhzProtocol::NiceFlo,
                key: 0x00D4_E5F6,
                bits: 24,
                te_us: 700,
            },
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

        let mut hdr: String<192> = String::new();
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
}
