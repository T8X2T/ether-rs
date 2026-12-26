use super::bridge::{AsyncSpiBridge, BoundedSdDelay, DummyTimeSource, StorageError};
use super::config::{DeviceConfig, format_config_text, parse_config_text};
use super::formats::{
    FilePreview, IrSignalFile, MAX_CUSTOM_MIFARE_KEYS, SubGhzRawFile, build_preview_from_text,
    folder_for_path_and_name, format_ir_parsed, format_ir_raw_header, format_nfc_block,
    format_nfc_header, format_nfc_page, format_sub_decoded, format_sub_raw_chunk,
    format_sub_raw_header, parse_ir_line, parse_mifare_keys_dic, parse_nfc_line,
    parse_seq_filename, parse_sub_line,
};
use super::is_safe_sd_path;
use crate::hal::board::SdCardDevice;
use crate::modules::{
    ir::protocols::{IrFrame, IrProtocol},
    nfc::protocols::{NfcDeviceType, NfcDump},
    rf::protocols::DecodedSubGhz,
    usb::ducky::{DuckyEvent, DuckyParser},
};
use crate::storage::sd_browser::{DirPage, EtherFolder, SdBrowser};
use core::fmt::Write;
use embedded_sdmmc::{
    Block, BlockDevice, BlockIdx, Error as SdmmcError, LfnBuffer, Mode, RawFile, RawVolume, SdCard,
    SdCardError, ShortFileName, TimeSource, VolumeIdx, VolumeManager,
};
use heapless::{String, Vec};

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
        let is_short = crate::storage::sd_browser::is_valid_fat_name(filename);
        if !is_safe_sd_path(path) || (!is_short && !crate::storage::sd_browser::is_valid_lfn_name(filename))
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
        if !is_safe_sd_path(path) || !crate::storage::sd_browser::is_valid_fat_name(filename) {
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
        let is_short = crate::storage::sd_browser::is_valid_fat_name(filename);
        if !is_safe_sd_path(path) || (!is_short && !crate::storage::sd_browser::is_valid_lfn_name(filename))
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
        let is_short = crate::storage::sd_browser::is_valid_fat_name(filename);
        if !is_safe_sd_path(path) || (!is_short && !crate::storage::sd_browser::is_valid_lfn_name(filename))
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
        if crate::storage::sd_browser::is_valid_fat_name(name)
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
        if !is_safe_sd_path(path) || !crate::storage::sd_browser::is_valid_fat_name(filename) {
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
        if !is_safe_sd_path(path) || !crate::storage::sd_browser::is_valid_fat_name(filename) {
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
        if !is_safe_sd_path(path) || !crate::storage::sd_browser::is_valid_fat_name(name) {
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
        if !is_safe_sd_path(path) || !crate::storage::sd_browser::is_valid_dir_name(dirname) {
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
        if !crate::storage::sd_browser::is_valid_fat_name(new_name)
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

