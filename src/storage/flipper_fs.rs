use core::fmt::Write;
use crate::board::{SdCardDevice, SharedSpiDevice};
use embassy_futures::block_on;
use embassy_time::Delay;
use embedded_hal::spi::{ErrorType, Operation, SpiDevice as BlockingSpiDevice};
use embedded_hal_async::spi::SpiDevice as AsyncSpiDevice;
use embedded_sdmmc::{
    Error as SdmmcError, Mode, SdCard, SdCardError, TimeSource, Timestamp, VolumeIdx,
    VolumeManager,
};
use heapless::{String, Vec};

pub type SdSpiError = <SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error;
pub type StorageError = SdmmcError<SdCardError>;

pub struct AsyncSpiBridge(pub SharedSpiDevice);

impl ErrorType for AsyncSpiBridge {
    type Error = SdSpiError;
}

impl BlockingSpiDevice for AsyncSpiBridge {
    fn transaction(&mut self, operations: &mut [Operation<'_, u8>]) -> Result<(), Self::Error> {
        block_on(self.0.transaction(operations))
    }
}

pub struct DummyTimeSource;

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

#[derive(Clone, Debug)]
pub struct SubGhzRawFile {
    pub frequency_hz: u32,
    pub preset: String<40>,
    pub raw_data: Vec<i32, 512>,
}

#[derive(Clone, Debug)]
pub struct IrSignalFile {
    pub is_raw: bool,
    pub frequency_hz: u32,
    pub address: u16,
    pub command: u8,
    pub raw_data: Vec<i32, 256>,
}

pub struct StorageManager {
    vol_mgr: VolumeManager<SdCard<AsyncSpiBridge, Delay>, DummyTimeSource, 4, 4, 1>,
}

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
        Self::ensure_dir(&ether, "ir")?;
        Ok(())
    }

    fn ensure_dir<D: embedded_sdmmc::BlockDevice, T: TimeSource, const MAX_D: usize, const MAX_F: usize, const MAX_V: usize>(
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
        let _ = write!(
            line,
            "Filetype: Flipper SubGhz RAW File\nVersion: 1\nFrequency: {}\nPreset: FuriHalSubGhzPresetOok650Async\nProtocol: RAW\n",
            freq_hz
        );
        file.write(line.as_bytes())?;

        for chunk in raw.chunks(16) {
            line.clear();
            let _ = line.push_str("RAW_Data:");
            for &v in chunk {
                let _ = write!(line, " {}", v);
            }
            let _ = line.push('\n');
            file.write(line.as_bytes())?;
        }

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
                    Self::parse_sub_line(line.trim(), &mut out);
                    line.clear();
                } else if b != b'\r' {
                    let _ = line.push(b as char);
                }
            }
        }
        if !line.is_empty() {
            Self::parse_sub_line(line.trim(), &mut out);
        }

        Ok(out)
    }

    fn parse_sub_line(line: &str, out: &mut SubGhzRawFile) {
        if let Some(val) = line.strip_prefix("Frequency:") {
            if let Ok(hz) = val.trim().parse::<u32>() {
                out.frequency_hz = hz;
            }
        } else if let Some(val) = line.strip_prefix("Preset:") {
            out.preset.clear();
            let _ = out.preset.push_str(val.trim());
        } else if let Some(val) = line.strip_prefix("RAW_Data:") {
            for tok in val.split_whitespace() {
                if let Ok(dur) = tok.parse::<i32>() {
                    let _ = out.raw_data.push(dur);
                }
            }
        }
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
        let ir_dir = ether.open_dir("ir")?;
        let file = ir_dir.open_file_in_dir(filename, Mode::ReadWriteCreateOrTruncate)?;

        let mut line: String<160> = String::new();
        let _ = write!(
            line,
            "Filetype: IR signals file\nVersion: 1\nname: {}\ntype: raw\nfrequency: {}\nduty_cycle: 0.330000\ndata:",
            name, freq_hz
        );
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

    pub fn save_ir_nec(
        &mut self,
        filename: &str,
        name: &str,
        address: u16,
        command: u8,
    ) -> Result<(), StorageError> {
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let root = volume.open_root_dir()?;
        let ether = root.open_dir("ether")?;
        let ir_dir = ether.open_dir("ir")?;
        let file = ir_dir.open_file_in_dir(filename, Mode::ReadWriteCreateOrTruncate)?;

        let mut line: String<160> = String::new();
        let proto = if address <= 0xFF { "NEC" } else { "NECext" };
        let _ = write!(
            line,
            "Filetype: IR signals file\nVersion: 1\nname: {}\ntype: parsed\nprotocol: {}\naddress: {:02X} {:02X} 00 00\ncommand: {:02X} 00 00 00\n",
            name,
            proto,
            address & 0xFF,
            (address >> 8) & 0xFF,
            command
        );
        file.write(line.as_bytes())?;
        file.flush()?;
        Ok(())
    }

    pub fn load_ir_signal(&mut self, filename: &str) -> Result<IrSignalFile, StorageError> {
        let volume = self.vol_mgr.open_volume(VolumeIdx(0))?;
        let root = volume.open_root_dir()?;
        let ether = root.open_dir("ether")?;
        let ir_dir = ether.open_dir("ir")?;
        let file = ir_dir.open_file_in_dir(filename, Mode::ReadOnly)?;

        let mut out = IrSignalFile {
            is_raw: false,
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
                    Self::parse_ir_line(line.trim(), &mut out);
                    line.clear();
                } else if b != b'\r' {
                    let _ = line.push(b as char);
                }
            }
        }
        if !line.is_empty() {
            Self::parse_ir_line(line.trim(), &mut out);
        }

        Ok(out)
    }

    fn parse_ir_line(line: &str, out: &mut IrSignalFile) {
        if let Some(val) = line.strip_prefix("type:") {
            out.is_raw = val.trim() == "raw";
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
            if let Some(tok) = val.split_whitespace().next() {
                if let Ok(b) = u8::from_str_radix(tok, 16) {
                    out.command = b;
                }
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
}
