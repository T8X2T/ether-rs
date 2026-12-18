//! Pure-async, continuous-CS SD card SPI block driver (SD v1/v2, SDSC/SDHC/SDXC).
//!
//! Designed for maximum throughput and strict SD SPI protocol compliance on shared SPI buses:
//! - Holds `SD_CS` continuously LOW across each `CMD17`/`CMD18`/`CMD24`/`CMD25` frame.
//! - Uses 16-byte chunked `0xFE` / busy polling with monotonic `ms` deadlines (200 ms read,
//!   500 ms write) instead of fixed-size speculative probes or 1-byte DMA spin loops.
//! - Captures trailing payload bytes directly from the `0xFE` poll burst and DMA-reads the
//!   remainder in a single full-duplex transfer with MOSI held HIGH (`0xFF`).
//! - Always raises `SD_CS` HIGH and emits 8 trailing `0xFF` clocks after every transaction
//!   so the SD card tri-states MISO cleanly on shared SPI2 buses.
//! - Generic over [`AsyncSdTransport`] for 100% deterministic host unit testing.

pub const SD_BLOCK_SIZE: usize = 512;
const READ_TOKEN_TIMEOUT_MS: u64 = 200;
const WRITE_BUSY_TIMEOUT_MS: u64 = 500;
const POLL_CHUNK_LEN: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SdSpiError {
    Bus,
    NoResponse,
    BadR1(u8),
    Timeout,
    BadDataToken(u8),
    WriteRejected(u8),
    UnsupportedCsd(u8),
    AddressOverflow,
}

#[allow(async_fn_in_trait)]
pub trait AsyncSdTransport {
    /// Drives `SD_CS` LOW (`true`) or HIGH (`false`).
    async fn set_cs(&mut self, low: bool);
    /// Configures the SPI bus clock frequency in kHz (Mode 0).
    async fn set_freq_khz(&mut self, khz: u32) -> Result<(), ()>;
    /// Full-duplex SPI transfer (`rx.len() == tx.len()`).
    async fn transfer(&mut self, rx: &mut [u8], tx: &[u8]) -> Result<(), ()>;
    /// In-place full-duplex SPI transfer (avoids allocating a separate 512B TX buffer in async state).
    async fn transfer_in_place(&mut self, words: &mut [u8]) -> Result<(), ()>;
    /// Transmit-only SPI write.
    async fn write(&mut self, tx: &[u8]) -> Result<(), ()>;
    /// Cooperatively yield to the async executor.
    async fn yield_now(&mut self);
    /// Sleep asynchronously for `ms` milliseconds.
    async fn delay_ms(&mut self, ms: u32);
    /// Monotonic clock in milliseconds.
    fn now_ms(&self) -> u64;
}

/// Parses a 16-byte CSD register (v1.0 SDSC or v2.0 SDHC/SDXC) into total 512-byte sectors.
pub fn parse_csd_block_count(csd: &[u8; 16]) -> Result<u32, SdSpiError> {
    let csd_ver = csd[0] >> 6;
    match csd_ver {
        1 => {
            // CSD v2.0 (SDHC / SDXC): capacity = (C_SIZE + 1) * 512 KiB = (C_SIZE + 1) * 1024 blocks
            let c_size =
                (((csd[7] & 0x3F) as u32) << 16) | ((csd[8] as u32) << 8) | (csd[9] as u32);
            Ok(c_size.saturating_add(1).saturating_mul(1024))
        }
        0 => {
            // CSD v1.0 (SDSC): blocks = (C_SIZE + 1) * 2^(C_SIZE_MULT + 2 + READ_BL_LEN - 9)
            let read_bl_len = (csd[5] & 0x0F) as u32;
            let c_size = (((csd[6] & 0x03) as u32) << 10)
                | ((csd[7] as u32) << 2)
                | ((csd[8] >> 6) as u32);
            let c_size_mult = (((csd[9] & 0x03) as u32) << 1) | (((csd[10] >> 7) & 0x01) as u32);
            let shift = (c_size_mult + 2 + read_bl_len).saturating_sub(9);
            Ok(c_size
                .saturating_add(1)
                .checked_shl(shift)
                .unwrap_or(u32::MAX))
        }
        other => Err(SdSpiError::UnsupportedCsd(other)),
    }
}

/// Core SD SPI protocol state machine (transport-agnostic, host-testable).
pub struct SdSpiCore {
    is_sdhc: bool,
}

impl SdSpiCore {
    pub const fn new() -> Self {
        Self { is_sdhc: true }
    }

    #[cfg(test)]
    pub const fn is_sdhc(&self) -> bool {
        self.is_sdhc
    }

    fn block_address(&self, lba: u32) -> Result<u32, SdSpiError> {
        if self.is_sdhc {
            Ok(lba)
        } else {
            lba.checked_mul(SD_BLOCK_SIZE as u32)
                .ok_or(SdSpiError::AddressOverflow)
        }
    }

    /// Raises `SD_CS` HIGH and emits 8 trailing `0xFF` clocks so the SD card releases MISO.
    pub async fn deselect<T: AsyncSdTransport>(&self, tx: &mut T) {
        tx.set_cs(false).await;
        let _ = tx.write(&[0xFF]).await;
    }

    /// Drives `SD_CS` LOW and waits until the SD card outputs `0xFF` (not busy).
    async fn select_and_wait_ready<T: AsyncSdTransport>(
        &self,
        tx: &mut T,
        timeout_ms: u64,
    ) -> Result<(), SdSpiError> {
        tx.set_cs(true).await;
        self.wait_not_busy(tx, timeout_ms).await
    }

    async fn wait_not_busy<T: AsyncSdTransport>(
        &self,
        tx: &mut T,
        timeout_ms: u64,
    ) -> Result<(), SdSpiError> {
        let start = tx.now_ms();
        let ff16 = [0xFFu8; POLL_CHUNK_LEN];
        let mut buf = [0u8; POLL_CHUNK_LEN];
        let mut iters: u32 = 0;
        loop {
            tx.transfer(&mut buf, &ff16)
                .await
                .map_err(|_| SdSpiError::Bus)?;
            if buf.contains(&0xFF) {
                return Ok(());
            }
            if tx.now_ms().saturating_sub(start) >= timeout_ms {
                return Err(SdSpiError::Timeout);
            }
            iters = iters.wrapping_add(1);
            if (iters & 7) == 7 {
                tx.yield_now().await;
            }
        }
    }

    /// Sends a 6-byte SD command while `SD_CS` is already LOW and returns `(R1, extra_4_bytes)`.
    /// For `CMD12` (`STOP_TRANSMISSION`), automatically clocks 1 mandatory stuff byte (`0xFF`).
    async fn send_cmd_selected<T: AsyncSdTransport>(
        &self,
        tx: &mut T,
        cmd: u8,
        arg: u32,
        crc: u8,
        extra_bytes: usize,
    ) -> Result<(u8, [u8; 4]), SdSpiError> {
        let packet = [
            0x40 | (cmd & 0x3F),
            (arg >> 24) as u8,
            (arg >> 16) as u8,
            (arg >> 8) as u8,
            arg as u8,
            crc,
            0xFF, // Stuff byte used only for CMD12
        ];
        let pkt_len = if cmd == 12 { 7 } else { 6 };
        tx.write(&packet[..pkt_len])
            .await
            .map_err(|_| SdSpiError::Bus)?;

        // Poll up to 16 bytes for R1 (MSB == 0), reading 1 byte at a time via small 1-byte
        // transfers only if extra_bytes == 0? No: for commands with no trailing data token
        // (CMD0/8/16/41/55/58/59) or CMD12, a single 16-byte burst is safe; for CMD9/17/18/24/25,
        // we MUST NOT accidentally consume the 0xFE data token or extra bytes!
        // Therefore, poll R1 byte-by-byte (typically 1-2 iterations) so the stream stays aligned!
        let ff4 = [0xFFu8; 4];
        let mut rx1 = [0xFFu8; 1];
        let mut r1 = 0xFFu8;
        for _ in 0..16 {
            tx.transfer(&mut rx1, &ff4[..1])
                .await
                .map_err(|_| SdSpiError::Bus)?;
            if (rx1[0] & 0x80) == 0 {
                r1 = rx1[0];
                break;
            }
        }
        if (r1 & 0x80) != 0 {
            return Err(SdSpiError::NoResponse);
        }

        let mut extra = [0u8; 4];
        if extra_bytes > 0 {
            let n = extra_bytes.min(4);
            tx.transfer(&mut extra[..n], &ff4[..n])
                .await
                .map_err(|_| SdSpiError::Bus)?;
        }
        Ok((r1, extra))
    }

    async fn send_standalone_cmd<T: AsyncSdTransport>(
        &self,
        tx: &mut T,
        cmd: u8,
        arg: u32,
        crc: u8,
        extra_bytes: usize,
        wait_ready: bool,
    ) -> Result<(u8, [u8; 4]), SdSpiError> {
        let res = async {
            if wait_ready {
                self.select_and_wait_ready(tx, READ_TOKEN_TIMEOUT_MS)
                    .await?;
            } else {
                tx.set_cs(true).await;
                tx.write(&[0xFF]).await.map_err(|_| SdSpiError::Bus)?;
            }
            self.send_cmd_selected(tx, cmd, arg, crc, extra_bytes).await
        }
        .await;
        self.deselect(tx).await;
        res
    }

    /// Reads a data packet (`0xFE` token + `out.len()` payload bytes + 2 CRC bytes) with `SD_CS` LOW.
    async fn read_data_packet<T: AsyncSdTransport>(
        &self,
        tx: &mut T,
        out: &mut [u8],
        timeout_ms: u64,
    ) -> Result<(), SdSpiError> {
        let start = tx.now_ms();
        // Keep TX dummy buffers in RAM/stack (never .rodata Flash) for ESP32-S3 GDMA safety.
        let ff16 = [0xFFu8; POLL_CHUNK_LEN];
        let mut poll = [0xFFu8; POLL_CHUNK_LEN];
        let mut iters: u32 = 0;

        let (tok, tok_idx) = loop {
            tx.transfer(&mut poll, &ff16)
                .await
                .map_err(|_| SdSpiError::Bus)?;
            if let Some(k) = poll.iter().position(|&b| b != 0xFF) {
                break (poll[k], k);
            }
            if tx.now_ms().saturating_sub(start) >= timeout_ms {
                return Err(SdSpiError::Timeout);
            }
            iters = iters.wrapping_add(1);
            if (iters & 7) == 7 {
                tx.yield_now().await;
            }
        };

        if tok != 0xFE {
            return Err(SdSpiError::BadDataToken(tok));
        }

        // Bytes after `0xFE` inside `poll` are ALREADY the leading bytes of the payload (and possibly CRC).
        let trailing = &poll[tok_idx + 1..];
        let payload_from_poll = trailing.len().min(out.len());
        out[..payload_from_poll].copy_from_slice(&trailing[..payload_from_poll]);

        let crc_from_poll = trailing.len().saturating_sub(out.len()).min(2);

        if payload_from_poll < out.len() {
            // Read remaining payload in-place with MOSI=0xFF (zero 512B stack allocation in async state!).
            let rem_slice = &mut out[payload_from_poll..];
            rem_slice.fill(0xFF);
            tx.transfer_in_place(rem_slice)
                .await
                .map_err(|_| SdSpiError::Bus)?;
        }

        let rem_crc = 2 - crc_from_poll;
        if rem_crc > 0 {
            let mut crc_buf = [0u8; 2];
            tx.transfer(&mut crc_buf[..rem_crc], &ff16[..rem_crc])
                .await
                .map_err(|_| SdSpiError::Bus)?;
        }

        Ok(())
    }

    /// Initializes the SD card at `init_khz` (400 kHz), switches SPI to `data_khz`,
    /// and returns total 512-byte sector count from `CMD9` CSD.
    pub async fn init_and_query_blocks<T: AsyncSdTransport>(
        &mut self,
        tx: &mut T,
        init_khz: u32,
        data_khz: u32,
    ) -> Result<u32, SdSpiError> {
        // >= 74 dummy clocks (96 clocks = 12 x 0xFF in stack RAM) with CS HIGH at 400 kHz.
        tx.set_cs(false).await;
        tx.set_freq_khz(init_khz)
            .await
            .map_err(|_| SdSpiError::Bus)?;
        let dummy = [0xFFu8; 12];
        tx.write(&dummy)
            .await
            .map_err(|_| SdSpiError::Bus)?;

        // CMD0: GO_IDLE_STATE
        let mut idle_ok = false;
        for _ in 0..10 {
            if let Ok((0x01, _)) = self
                .send_standalone_cmd(tx, 0, 0, 0x95, 0, false)
                .await
            {
                idle_ok = true;
                break;
            }
            tx.delay_ms(5).await;
        }
        if !idle_ok {
            return Err(SdSpiError::NoResponse);
        }

        // CMD8: SEND_IF_COND (0x1AA)
        let is_v2 = match self
            .send_standalone_cmd(tx, 8, 0x0000_01AA, 0x87, 4, false)
            .await
        {
            Ok((0x01, r7)) if r7[2] == 0x01 && r7[3] == 0xAA => true,
            Ok((0x05, _)) => false,
            _ => false,
        };

        // CMD59: CRC OFF (SPI default; avoids per-sector software CRC16)
        let _ = self.send_standalone_cmd(tx, 59, 0, 0x91, 0, false).await;

        // ACMD41: SD_SEND_OP_COND
        let acmd_arg = if is_v2 { 0x4000_0000 } else { 0 };
        let acmd_crc = if is_v2 { 0x77 } else { 0xE5 };
        let mut ready = false;
        for _ in 0..200 {
            let _ = self.send_standalone_cmd(tx, 55, 0, 0x65, 0, false).await;
            if let Ok((0x00, _)) = self
                .send_standalone_cmd(tx, 41, acmd_arg, acmd_crc, 0, false)
                .await
            {
                ready = true;
                break;
            }
            tx.delay_ms(5).await;
        }
        if !ready {
            return Err(SdSpiError::Timeout);
        }

        // CMD58: READ_OCR -> detect SDHC/SDXC block addressing (CCS bit 30 = ocr[0] & 0x40)
        self.is_sdhc = false;
        if is_v2 {
            if let Ok((0x00, ocr)) = self.send_standalone_cmd(tx, 58, 0, 0xFD, 4, false).await {
                self.is_sdhc = (ocr[0] & 0x40) != 0;
            }
        }
        if !self.is_sdhc {
            // CMD16: SET_BLOCKLEN = 512 for SDSC
            let (r1, _) = self.send_standalone_cmd(tx, 16, 512, 0xFF, 0, true).await?;
            if r1 != 0x00 {
                return Err(SdSpiError::BadR1(r1));
            }
        }

        // Read CMD9 CSD at 400 kHz before switching to fast clock.
        let blocks = self.read_csd_blocks(tx).await?;
        tx.set_freq_khz(data_khz)
            .await
            .map_err(|_| SdSpiError::Bus)?;
        Ok(blocks)
    }

    async fn read_csd_blocks<T: AsyncSdTransport>(&self, tx: &mut T) -> Result<u32, SdSpiError> {
        let mut csd = [0u8; 16];
        let res = async {
            self.select_and_wait_ready(tx, READ_TOKEN_TIMEOUT_MS)
                .await?;
            let (r1, _) = self.send_cmd_selected(tx, 9, 0, 0xAF, 0).await?;
            if r1 != 0x00 {
                return Err(SdSpiError::BadR1(r1));
            }
            self.read_data_packet(tx, &mut csd, READ_TOKEN_TIMEOUT_MS)
                .await
        }
        .await;
        self.deselect(tx).await;
        res?;
        parse_csd_block_count(&csd)
    }

    /// Reads 1 sector (`CMD17`) or `N > 1` sequential sectors (`CMD18` + `CMD12`) with continuous `SD_CS`.
    pub async fn read_blocks<T: AsyncSdTransport>(
        &self,
        tx: &mut T,
        start_lba: u32,
        blocks: &mut [[u8; SD_BLOCK_SIZE]],
    ) -> Result<(), SdSpiError> {
        if blocks.is_empty() {
            return Ok(());
        }
        let addr = self.block_address(start_lba)?;
        let res = if blocks.len() == 1 {
            async {
                self.select_and_wait_ready(tx, READ_TOKEN_TIMEOUT_MS)
                    .await?;
                let (r1, _) = self.send_cmd_selected(tx, 17, addr, 0xFF, 0).await?;
                if r1 != 0x00 {
                    return Err(SdSpiError::BadR1(r1));
                }
                self.read_data_packet(tx, &mut blocks[0], READ_TOKEN_TIMEOUT_MS)
                    .await
            }
            .await
        } else {
            async {
                self.select_and_wait_ready(tx, READ_TOKEN_TIMEOUT_MS)
                    .await?;
                let (r1, _) = self.send_cmd_selected(tx, 18, addr, 0xFF, 0).await?;
                if r1 != 0x00 {
                    return Err(SdSpiError::BadR1(r1));
                }
                for block in blocks.iter_mut() {
                    if let Err(e) = self
                        .read_data_packet(tx, block, READ_TOKEN_TIMEOUT_MS)
                        .await
                    {
                        // Always attempt CMD12 to exit multi-block read cleanly.
                        let _ = self.send_cmd_selected(tx, 12, 0, 0x61, 0).await;
                        let _ = self.wait_not_busy(tx, READ_TOKEN_TIMEOUT_MS).await;
                        return Err(e);
                    }
                }
                let _ = self.send_cmd_selected(tx, 12, 0, 0x61, 0).await?;
                self.wait_not_busy(tx, READ_TOKEN_TIMEOUT_MS).await
            }
            .await
        };
        self.deselect(tx).await;
        res
    }

    /// Writes 1 sector (`CMD24`) or `N > 1` sequential sectors (`CMD25` + `0xFD`) with continuous `SD_CS`.
    pub async fn write_blocks<T: AsyncSdTransport>(
        &self,
        tx: &mut T,
        start_lba: u32,
        blocks: &[[u8; SD_BLOCK_SIZE]],
    ) -> Result<(), SdSpiError> {
        if blocks.is_empty() {
            return Ok(());
        }
        let addr = self.block_address(start_lba)?;
        let res = if blocks.len() == 1 {
            async {
                self.select_and_wait_ready(tx, WRITE_BUSY_TIMEOUT_MS)
                    .await?;
                let (r1, _) = self.send_cmd_selected(tx, 24, addr, 0xFF, 0).await?;
                if r1 != 0x00 {
                    return Err(SdSpiError::BadR1(r1));
                }
                tx.write(&[0xFF, 0xFE])
                    .await
                    .map_err(|_| SdSpiError::Bus)?;
                tx.write(&blocks[0]).await.map_err(|_| SdSpiError::Bus)?;
                tx.write(&[0xFF, 0xFF])
                    .await
                    .map_err(|_| SdSpiError::Bus)?;
                let ff8 = [0xFFu8; 8];
                let mut resp = [0xFFu8; 8];
                tx.transfer(&mut resp, &ff8)
                    .await
                    .map_err(|_| SdSpiError::Bus)?;
                let tok = resp.iter().copied().find(|&b| b != 0xFF).unwrap_or(0xFF);
                if (tok & 0x1F) != 0x05 {
                    return Err(SdSpiError::WriteRejected(tok));
                }
                self.wait_not_busy(tx, WRITE_BUSY_TIMEOUT_MS).await
            }
            .await
        } else {
            async {
                self.select_and_wait_ready(tx, WRITE_BUSY_TIMEOUT_MS)
                    .await?;
                let (r1, _) = self.send_cmd_selected(tx, 25, addr, 0xFF, 0).await?;
                if r1 != 0x00 {
                    return Err(SdSpiError::BadR1(r1));
                }
                for block in blocks.iter() {
                    self.wait_not_busy(tx, WRITE_BUSY_TIMEOUT_MS).await?;
                    tx.write(&[0xFF, 0xFC])
                        .await
                        .map_err(|_| SdSpiError::Bus)?;
                    tx.write(block).await.map_err(|_| SdSpiError::Bus)?;
                    tx.write(&[0xFF, 0xFF])
                        .await
                        .map_err(|_| SdSpiError::Bus)?;
                    let ff8 = [0xFFu8; 8];
                    let mut resp = [0xFFu8; 8];
                    tx.transfer(&mut resp, &ff8)
                        .await
                        .map_err(|_| SdSpiError::Bus)?;
                    let tok = resp.iter().copied().find(|&b| b != 0xFF).unwrap_or(0xFF);
                    if (tok & 0x1F) != 0x05 {
                        let _ = tx.write(&[0xFD, 0xFF]).await;
                        let _ = self.wait_not_busy(tx, WRITE_BUSY_TIMEOUT_MS).await;
                        return Err(SdSpiError::WriteRejected(tok));
                    }
                }
                self.wait_not_busy(tx, WRITE_BUSY_TIMEOUT_MS).await?;
                tx.write(&[0xFD, 0xFF])
                    .await
                    .map_err(|_| SdSpiError::Bus)?;
                self.wait_not_busy(tx, WRITE_BUSY_TIMEOUT_MS).await
            }
            .await
        };
        self.deselect(tx).await;
        res
    }
}

#[cfg(target_arch = "xtensa")]
mod xtensa_impl {
    use super::*;
    use crate::hal::board::SdCardDevice;
    use crate::hal::bus::{SPI_TRANSACTION_GATE, SharedSpiBus, set_spi_freq_khz};
    use embassy_time::{Duration, Instant, Timer};
    use embedded_hal_async::spi::SpiBus;
    use esp_hal::Async;
    use esp_hal::gpio::Output;
    use esp_hal::spi::master::SpiDmaBus;

    struct EspSdTransport<'a> {
        bus: &'a mut SpiDmaBus<'static, Async>,
        spi_bus: &'static SharedSpiBus,
        cs: &'a mut Output<'static>,
        freq_khz: u32,
    }

    impl AsyncSdTransport for EspSdTransport<'_> {
        async fn set_cs(&mut self, low: bool) {
            if low {
                self.cs.set_low();
            } else {
                self.cs.set_high();
            }
        }

        async fn set_freq_khz(&mut self, khz: u32) -> Result<(), ()> {
            if self.freq_khz == khz {
                return Ok(());
            }
            use esp_hal::spi::{Mode as SpiMode, master::Config as SpiConfig};
            use esp_hal::time::Rate;
            let cfg = SpiConfig::default()
                .with_frequency(Rate::from_khz(khz))
                .with_mode(SpiMode::_0);
            self.bus.apply_config(&cfg).map_err(|_| ())?;
            crate::hal::bus::init_spi_freq_cache(khz);
            self.freq_khz = khz;
            Ok(())
        }

        async fn transfer(&mut self, rx: &mut [u8], tx: &[u8]) -> Result<(), ()> {
            SpiBus::transfer(self.bus, rx, tx).await.map_err(|_| ())
        }

        async fn transfer_in_place(&mut self, words: &mut [u8]) -> Result<(), ()> {
            SpiBus::transfer_in_place(self.bus, words)
                .await
                .map_err(|_| ())
        }

        async fn write(&mut self, tx: &[u8]) -> Result<(), ()> {
            SpiBus::write(self.bus, tx).await.map_err(|_| ())
        }

        async fn yield_now(&mut self) {
            let _ = self.spi_bus;
            embassy_futures::yield_now().await;
        }

        async fn delay_ms(&mut self, ms: u32) {
            Timer::after(Duration::from_millis(ms as u64)).await;
        }

        fn now_ms(&self) -> u64 {
            Instant::now().as_millis()
        }
    }

    /// ESP32-S3 shared-SPI2 SD card block driver for Dedicated USB Storage Mode.
    pub struct EspSdCard {
        cs: Output<'static>,
        spi_bus: &'static SharedSpiBus,
        init_khz: u32,
        data_khz: u32,
        core: SdSpiCore,
    }

    impl EspSdCard {
        pub fn new(dev: SdCardDevice, data_khz: u32) -> Self {
            Self {
                cs: dev.cs,
                spi_bus: dev.spi_bus,
                init_khz: dev.spi_profile.init_khz,
                data_khz,
                core: SdSpiCore::new(),
            }
        }

        pub fn set_data_khz(&mut self, khz: u32) {
            self.data_khz = khz;
        }

        pub fn data_khz(&self) -> u32 {
            self.data_khz
        }

        pub fn spi_bus(&self) -> &'static SharedSpiBus {
            self.spi_bus
        }

        pub async fn init_and_query_blocks(&mut self) -> Result<u32, SdSpiError> {
            let _gate = SPI_TRANSACTION_GATE.lock().await;
            let mut bus_guard = self.spi_bus.lock().await;
            let mut tx = EspSdTransport {
                bus: &mut *bus_guard,
                spi_bus: self.spi_bus,
                cs: &mut self.cs,
                freq_khz: 0,
            };
            self.core
                .init_and_query_blocks(&mut tx, self.init_khz, self.data_khz)
                .await
        }

        pub async fn read_blocks(
            &mut self,
            start_lba: u32,
            blocks: &mut [[u8; SD_BLOCK_SIZE]],
        ) -> Result<(), SdSpiError> {
            let _gate = SPI_TRANSACTION_GATE.lock().await;
            set_spi_freq_khz(self.spi_bus, self.data_khz)
                .await
                .map_err(|_| SdSpiError::Bus)?;
            let mut bus_guard = self.spi_bus.lock().await;
            let mut tx = EspSdTransport {
                bus: &mut *bus_guard,
                spi_bus: self.spi_bus,
                cs: &mut self.cs,
                freq_khz: self.data_khz,
            };
            self.core.read_blocks(&mut tx, start_lba, blocks).await
        }

        pub async fn write_blocks(
            &mut self,
            start_lba: u32,
            blocks: &[[u8; SD_BLOCK_SIZE]],
        ) -> Result<(), SdSpiError> {
            let _gate = SPI_TRANSACTION_GATE.lock().await;
            set_spi_freq_khz(self.spi_bus, self.data_khz)
                .await
                .map_err(|_| SdSpiError::Bus)?;
            let mut bus_guard = self.spi_bus.lock().await;
            let mut tx = EspSdTransport {
                bus: &mut *bus_guard,
                spi_bus: self.spi_bus,
                cs: &mut self.cs,
                freq_khz: self.data_khz,
            };
            self.core.write_blocks(&mut tx, start_lba, blocks).await
        }

        /// Immediately drives `SD_CS` HIGH without touching async SPI DMA (100% hang-proof on EXIT).
        pub fn force_cs_high(&mut self) {
            self.cs.set_high();
        }
    }
}

#[cfg(target_arch = "xtensa")]
pub use xtensa_impl::EspSdCard;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
    use std::vec;
    use std::vec::Vec;

    fn block_on_host<F: Future>(fut: F) -> F::Output {
        fn no_op(_: *const ()) {}
        fn clone(p: *const ()) -> RawWaker {
            RawWaker::new(p, &VTABLE)
        }
        static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, no_op, no_op, no_op);
        let waker = unsafe { Waker::from_raw(RawWaker::new(core::ptr::null(), &VTABLE)) };
        let mut cx = Context::from_waker(&waker);
        let mut fut = Box::pin(fut);
        loop {
            if let Poll::Ready(val) = Pin::as_mut(&mut fut).poll(&mut cx) {
                return val;
            }
        }
    }

    struct MockSdCard {
        cs_low: bool,
        freq_khz: u32,
        now_ms: u64,
        is_sdhc: bool,
        sectors: Vec<[u8; 512]>,
        /// Extra `0xFF` bytes inserted before `0xFE` data token (tests delayed `Nac`).
        read_delay_ff: usize,
        /// Extra `0x00` busy bytes inserted after write before `0xFF`.
        write_busy_zeros: usize,
        rx_queue: VecDeque<u8>,
        cmd_buf: Vec<u8>,
        expecting_write_lba: Option<u32>,
        multi_write: bool,
        write_state: WriteState,
        write_accum: Vec<u8>,
        saw_init_clocks_cs_high: usize,
        trailing_clocks_after_cs_high: usize,
        last_cs_transition_to_high: bool,
        seen_cmds: Vec<(u8, u32)>,
        fail_next_cmd: bool,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum WriteState {
        Idle,
        WaitToken,
        Data,
        Crc(usize),
    }

    impl MockSdCard {
        fn new(is_sdhc: bool, num_sectors: usize) -> Self {
            let mut sectors = vec![[0u8; 512]; num_sectors];
            for (i, sec) in sectors.iter_mut().enumerate() {
                for (j, b) in sec.iter_mut().enumerate() {
                    *b = ((i * 31 + j) & 0xFF) as u8;
                }
            }
            sectors[0][510] = 0x55;
            sectors[0][511] = 0xAA;
            Self {
                cs_low: false,
                freq_khz: 0,
                now_ms: 0,
                is_sdhc,
                sectors,
                read_delay_ff: 0,
                write_busy_zeros: 0,
                rx_queue: VecDeque::new(),
                cmd_buf: Vec::new(),
                expecting_write_lba: None,
                multi_write: false,
                write_state: WriteState::Idle,
                write_accum: Vec::new(),
                saw_init_clocks_cs_high: 0,
                trailing_clocks_after_cs_high: 0,
                last_cs_transition_to_high: false,
                seen_cmds: Vec::new(),
                fail_next_cmd: false,
            }
        }

        fn build_csd(&self) -> [u8; 16] {
            let mut csd = [0u8; 16];
            if self.is_sdhc {
                // CSD v2.0: (c_size + 1) * 1024 blocks -> c_size = 0 => 1024 blocks
                csd[0] = 0x40;
                let c_size = (self.sectors.len() as u32 / 1024).saturating_sub(1);
                csd[7] = ((c_size >> 16) & 0x3F) as u8;
                csd[8] = ((c_size >> 8) & 0xFF) as u8;
                csd[9] = (c_size & 0xFF) as u8;
            } else {
                // CSD v1.0: READ_BL_LEN=9 (512B), C_SIZE_MULT=0 (mult=4), C_SIZE = (sectors/4) - 1
                csd[0] = 0x00;
                csd[5] = 9;
                let c_size = (self.sectors.len() as u32 / 4).saturating_sub(1);
                csd[6] = ((c_size >> 10) & 0x03) as u8;
                csd[7] = ((c_size >> 2) & 0xFF) as u8;
                csd[8] = ((c_size & 0x03) << 6) as u8;
                csd[9] = 0;
                csd[10] = 0;
            }
            csd
        }

        fn process_tx_byte(&mut self, b: u8) -> u8 {
            if !self.cs_low {
                if self.freq_khz == 400 && b == 0xFF {
                    self.saw_init_clocks_cs_high += 1;
                }
                if self.last_cs_transition_to_high && b == 0xFF {
                    self.trailing_clocks_after_cs_high += 1;
                    self.last_cs_transition_to_high = false;
                }
                return 0xFF;
            }

            if self.write_state != WriteState::Idle {
                match self.write_state {
                    WriteState::WaitToken => {
                        if b == 0xFE || b == 0xFC {
                            self.write_accum.clear();
                            self.write_state = WriteState::Data;
                        } else if b == 0xFD && self.multi_write {
                            self.write_state = WriteState::Idle;
                            self.expecting_write_lba = None;
                            self.multi_write = false;
                            for _ in 0..self.write_busy_zeros {
                                self.rx_queue.push_back(0x00);
                            }
                            self.rx_queue.push_back(0xFF);
                        }
                        return self.rx_queue.pop_front().unwrap_or(0xFF);
                    }
                    WriteState::Data => {
                        self.write_accum.push(b);
                        if self.write_accum.len() == 512 {
                            if let Some(lba) = self.expecting_write_lba {
                                if (lba as usize) < self.sectors.len() {
                                    self.sectors[lba as usize].copy_from_slice(&self.write_accum);
                                }
                                if self.multi_write {
                                    self.expecting_write_lba = Some(lba + 1);
                                }
                            }
                            self.write_state = WriteState::Crc(0);
                        }
                        return 0xFF;
                    }
                    WriteState::Crc(n) => {
                        if n == 0 {
                            self.write_state = WriteState::Crc(1);
                        } else {
                            // Data accepted token 0x05 + optional busy zeros + 0xFF
                            self.rx_queue.push_back(0x05);
                            for _ in 0..self.write_busy_zeros {
                                self.rx_queue.push_back(0x00);
                            }
                            self.rx_queue.push_back(0xFF);
                            if self.multi_write {
                                self.write_state = WriteState::WaitToken;
                            } else {
                                self.write_state = WriteState::Idle;
                                self.expecting_write_lba = None;
                            }
                        }
                        return 0xFF;
                    }
                    WriteState::Idle => {}
                }
            }

            if self.cmd_buf.is_empty() && (b & 0xC0) == 0x40 {
                self.cmd_buf.push(b);
                return self.rx_queue.pop_front().unwrap_or(0xFF);
            } else if !self.cmd_buf.is_empty() {
                self.cmd_buf.push(b);
                if self.cmd_buf.len() == 6 {
                    let cmd = self.cmd_buf[0] & 0x3F;
                    let arg = u32::from_be_bytes([
                        self.cmd_buf[1],
                        self.cmd_buf[2],
                        self.cmd_buf[3],
                        self.cmd_buf[4],
                    ]);
                    self.cmd_buf.clear();
                    self.handle_cmd(cmd, arg);
                    return 0xFF;
                }
                return self.rx_queue.pop_front().unwrap_or(0xFF);
            }

            self.rx_queue.pop_front().unwrap_or(0xFF)
        }

        fn handle_cmd(&mut self, cmd: u8, arg: u32) {
            self.seen_cmds.push((cmd, arg));
            if self.fail_next_cmd {
                self.fail_next_cmd = false;
                self.rx_queue.clear();
                self.rx_queue.push_back(0x04); // Illegal command error
                return;
            }
            match cmd {
                0 => {
                    self.rx_queue.push_back(0xFF);
                    self.rx_queue.push_back(0x01);
                }
                8 => {
                    self.rx_queue.push_back(0x01);
                    self.rx_queue.extend([0x00, 0x00, 0x01, 0xAA]);
                }
                59 | 55 | 41 | 16 => {
                    self.rx_queue.push_back(0x00);
                }
                58 => {
                    self.rx_queue.push_back(0x00);
                    let ocr0 = if self.is_sdhc { 0xC0 } else { 0x80 };
                    self.rx_queue.extend([ocr0, 0xFF, 0x80, 0x00]);
                }
                9 => {
                    self.rx_queue.push_back(0x00);
                    for _ in 0..self.read_delay_ff {
                        self.rx_queue.push_back(0xFF);
                    }
                    self.rx_queue.push_back(0xFE);
                    self.rx_queue.extend(self.build_csd());
                    self.rx_queue.extend([0xAA, 0x55]); // CRC
                }
                17 => {
                    let lba = if self.is_sdhc { arg } else { arg / 512 } as usize;
                    self.rx_queue.push_back(0x00);
                    for _ in 0..self.read_delay_ff {
                        self.rx_queue.push_back(0xFF);
                    }
                    self.rx_queue.push_back(0xFE);
                    self.rx_queue.extend(self.sectors[lba]);
                    self.rx_queue.extend([0x12, 0x34]);
                }
                18 => {
                    let start = if self.is_sdhc { arg } else { arg / 512 } as usize;
                    self.rx_queue.push_back(0x00);
                    for lba in start..self.sectors.len().min(start + 16) {
                        for _ in 0..self.read_delay_ff {
                            self.rx_queue.push_back(0xFF);
                        }
                        self.rx_queue.push_back(0xFE);
                        self.rx_queue.extend(self.sectors[lba]);
                        self.rx_queue.extend([0x12, 0x34]);
                    }
                }
                12 => {
                    self.rx_queue.clear();
                    self.rx_queue.push_back(0xFF); // stuff byte response
                    self.rx_queue.push_back(0x00); // R1
                    self.rx_queue.push_back(0x00); // busy
                    self.rx_queue.push_back(0xFF); // ready
                }
                24 => {
                    let lba = if self.is_sdhc { arg } else { arg / 512 };
                    self.rx_queue.push_back(0x00);
                    self.expecting_write_lba = Some(lba);
                    self.multi_write = false;
                    self.write_state = WriteState::WaitToken;
                }
                25 => {
                    let lba = if self.is_sdhc { arg } else { arg / 512 };
                    self.rx_queue.push_back(0x00);
                    self.expecting_write_lba = Some(lba);
                    self.multi_write = true;
                    self.write_state = WriteState::WaitToken;
                }
                _ => {
                    self.rx_queue.push_back(0x04);
                }
            }
        }
    }

    impl AsyncSdTransport for MockSdCard {
        async fn set_cs(&mut self, low: bool) {
            if self.cs_low && !low {
                self.last_cs_transition_to_high = true;
                self.cmd_buf.clear();
                self.rx_queue.clear();
                self.write_state = WriteState::Idle;
            }
            self.cs_low = low;
        }

        async fn set_freq_khz(&mut self, khz: u32) -> Result<(), ()> {
            self.freq_khz = khz;
            Ok(())
        }

        async fn transfer(&mut self, rx: &mut [u8], tx: &[u8]) -> Result<(), ()> {
            assert_eq!(rx.len(), tx.len());
            for (r, &t) in rx.iter_mut().zip(tx.iter()) {
                *r = self.process_tx_byte(t);
            }
            Ok(())
        }

        async fn transfer_in_place(&mut self, words: &mut [u8]) -> Result<(), ()> {
            for w in words.iter_mut() {
                *w = self.process_tx_byte(*w);
            }
            Ok(())
        }

        async fn write(&mut self, tx: &[u8]) -> Result<(), ()> {
            for &t in tx {
                let _ = self.process_tx_byte(t);
            }
            Ok(())
        }

        async fn yield_now(&mut self) {
            self.now_ms += 1;
        }

        async fn delay_ms(&mut self, ms: u32) {
            self.now_ms += ms as u64;
        }

        fn now_ms(&self) -> u64 {
            self.now_ms
        }
    }

    #[test]
    fn sd_spi_init_sdhc_and_sdsc_addressing() {
        // SDHC (CSD v2.0, 2048 blocks)
        let mut mock = MockSdCard::new(true, 2048);
        let mut core = SdSpiCore::new();
        let blocks = block_on_host(core.init_and_query_blocks(&mut mock, 400, 16_000))
            .expect("SDHC init ok");
        assert_eq!(blocks, 2048);
        assert!(core.is_sdhc());
        assert!(mock.saw_init_clocks_cs_high >= 10); // >= 80 clocks
        assert_eq!(mock.freq_khz, 16_000);
        assert!(!mock.cs_low);
        assert!(mock.trailing_clocks_after_cs_high > 0);

        // SDSC (CSD v1.0, 64 blocks) -> must send CMD16 and byte-address LBAs
        let mut sdsc = MockSdCard::new(false, 64);
        let mut sdsc_core = SdSpiCore::new();
        let sdsc_blocks = block_on_host(sdsc_core.init_and_query_blocks(&mut sdsc, 400, 16_000))
            .expect("SDSC init ok");
        assert_eq!(sdsc_blocks, 64);
        assert!(!sdsc_core.is_sdhc());
        assert!(sdsc.seen_cmds.iter().any(|&(c, a)| c == 16 && a == 512));

        let mut buf = [[0u8; 512]; 1];
        block_on_host(sdsc_core.read_blocks(&mut sdsc, 3, &mut buf)).expect("SDSC read LBA 3");
        assert!(sdsc.seen_cmds.iter().any(|&(c, a)| c == 17 && a == 3 * 512));
        assert_eq!(buf[0], sdsc.sectors[3]);
    }

    #[test]
    fn sd_spi_read_single_and_multi_with_delayed_fe_token() {
        let mut mock = MockSdCard::new(true, 2048);
        // Simulate a 400-byte Nac delay (25 x 16B poll chunks) before 0xFE arrives!
        mock.read_delay_ff = 400;
        let mut core = SdSpiCore::new();
        block_on_host(core.init_and_query_blocks(&mut mock, 400, 16_000)).unwrap();

        // Single-sector CMD17
        let mut one = [[0u8; 512]; 1];
        block_on_host(core.read_blocks(&mut mock, 0, &mut one)).expect("CMD17 with delayed 0xFE");
        assert_eq!(one[0][510], 0x55);
        assert_eq!(one[0][511], 0xAA);
        assert_eq!(one[0], mock.sectors[0]);
        assert!(!mock.cs_low);

        // Multi-sector CMD18 (8 sectors) + CMD12 stop
        let mut eight = [[0u8; 512]; 8];
        block_on_host(core.read_blocks(&mut mock, 5, &mut eight)).expect("CMD18 8 sectors");
        for i in 0..8 {
            assert_eq!(eight[i], mock.sectors[5 + i]);
        }
        assert!(mock.seen_cmds.iter().any(|&(c, a)| c == 18 && a == 5));
        assert!(mock.seen_cmds.iter().any(|&(c, _)| c == 12));
        assert!(!mock.cs_low);
    }

    #[test]
    fn sd_spi_write_single_and_multi_with_busy_wait_and_error_recovery() {
        let mut mock = MockSdCard::new(true, 2048);
        mock.write_busy_zeros = 48; // 3 full 16B busy poll chunks before 0xFF
        let mut core = SdSpiCore::new();
        block_on_host(core.init_and_query_blocks(&mut mock, 400, 16_000)).unwrap();

        // Single-sector CMD24
        let payload = [0xA5u8; 512];
        block_on_host(core.write_blocks(&mut mock, 10, &[payload])).expect("CMD24 ok");
        assert_eq!(mock.sectors[10], payload);
        assert!(!mock.cs_low);

        // Multi-sector CMD25 (4 sectors) + 0xFD stop
        let mut batch = [[0u8; 512]; 4];
        for (i, blk) in batch.iter_mut().enumerate() {
            blk.fill(0x30 + i as u8);
        }
        block_on_host(core.write_blocks(&mut mock, 20, &batch)).expect("CMD25 ok");
        for i in 0..4 {
            assert_eq!(mock.sectors[20 + i], batch[i]);
        }
        assert!(mock.seen_cmds.iter().any(|&(c, a)| c == 25 && a == 20));
        assert!(!mock.cs_low);

        // Error recovery: CMD17 returns bad R1 -> CS MUST be deasserted and next read succeeds
        mock.fail_next_cmd = true;
        let mut out = [[0u8; 512]; 1];
        assert!(block_on_host(core.read_blocks(&mut mock, 20, &mut out)).is_err());
        assert!(!mock.cs_low);
        block_on_host(core.read_blocks(&mut mock, 20, &mut out)).expect("recovery read ok");
        assert_eq!(out[0], batch[0]);
    }
}
