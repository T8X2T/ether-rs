//! Zero-heap nRF24L01+ 2.4 GHz transceiver driver:
//! - Hardware probe (`STATUS`/`SETUP_AW`/`RF_CH`) with graceful "NOT DETECTED" fallback
//! - 126-channel (`0..=125`, `2400–2525 MHz`) RPD spectrum scanner
//! - Passive promiscuous Enhanced ShockBurst (ESB) frame sniffer & protocol classifier
//!
//! All SPI2 transactions acquire `SPI_TRANSACTION_GATE`, switch SPI2 to `<= 8 MHz` (`4 MHz`),
//! and park its board-leased chip-select/enable pins safely when idle.

use heapless::Vec;

// nRF24L01+ SPI Commands
pub const CMD_R_REGISTER: u8 = 0x00;
pub const CMD_W_REGISTER: u8 = 0x20;
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const CMD_R_RX_PAYLOAD: u8 = 0x61;
#[allow(dead_code)]
pub const CMD_W_TX_PAYLOAD: u8 = 0xA0;
#[allow(dead_code)]
pub const CMD_FLUSH_TX: u8 = 0xE1;
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const CMD_FLUSH_RX: u8 = 0xE2;
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const CMD_NOP: u8 = 0xFF;

// nRF24L01+ Register Map
pub const REG_CONFIG: u8 = 0x00;
pub const REG_EN_AA: u8 = 0x01;
pub const REG_EN_RXADDR: u8 = 0x02;
pub const REG_SETUP_AW: u8 = 0x03;
#[allow(dead_code)]
pub const REG_SETUP_RETR: u8 = 0x04;
pub const REG_RF_CH: u8 = 0x05;
pub const REG_RF_SETUP: u8 = 0x06;
pub const REG_STATUS: u8 = 0x07;
pub const REG_RPD: u8 = 0x09;
pub const REG_RX_ADDR_P0: u8 = 0x0A;
#[allow(dead_code)]
pub const REG_TX_ADDR: u8 = 0x10;
pub const REG_RX_PW_P0: u8 = 0x11;
pub const REG_FIFO_STATUS: u8 = 0x17;
pub const REG_DYNPD: u8 = 0x1C;
pub const REG_FEATURE: u8 = 0x1D;

pub const NRF24_CHANNELS: usize = 126; // 0..=125 -> 2400..=2525 MHz
pub const NRF24_MAX_SNIFF_ENTRIES: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nrf24DataRate {
    Rate250Kbps,
    Rate1Mbps,
    Rate2Mbps,
}

impl Nrf24DataRate {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Rate250Kbps => "250k",
            Self::Rate1Mbps => "1M",
            Self::Rate2Mbps => "2M",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Rate250Kbps => Self::Rate1Mbps,
            Self::Rate1Mbps => Self::Rate2Mbps,
            Self::Rate2Mbps => Self::Rate250Kbps,
        }
    }

    /// Encodes the `RF_SETUP` register byte (`RF_DR_LOW` bit 5, `RF_DR_HIGH` bit 3, `RF_PWR` bits 2:1).
    pub const fn rf_setup_byte(self, pa_level: u8) -> u8 {
        let pwr = (pa_level & 0x03) << 1;
        match self {
            Self::Rate250Kbps => 0x20 | pwr,
            Self::Rate1Mbps => pwr,
            Self::Rate2Mbps => 0x08 | pwr,
        }
    }
}

pub const fn reg_read_cmd(reg: u8) -> u8 {
    CMD_R_REGISTER | (reg & 0x1F)
}

pub const fn reg_write_cmd(reg: u8) -> u8 {
    CMD_W_REGISTER | (reg & 0x1F)
}

/// 126-channel (`2400–2525 MHz`) RPD activity spectrum with exponential decay.
#[derive(Clone, Debug)]
pub struct Nrf24Spectrum {
    pub levels: [u8; NRF24_CHANNELS],
    pub sweeps: u32,
}

impl Nrf24Spectrum {
    pub const fn new() -> Self {
        Self {
            levels: [0u8; NRF24_CHANNELS],
            sweeps: 0,
        }
    }

    pub fn update_channel(&mut self, ch: usize, rpd_hit: bool) {
        if ch >= NRF24_CHANNELS {
            return;
        }
        let cur = self.levels[ch];
        self.levels[ch] = if rpd_hit {
            cur.saturating_add(48)
        } else {
            cur.saturating_sub(12)
        };
    }

    pub fn peak_channel(&self) -> (u8, u8) {
        let mut best_ch = 0usize;
        let mut best_val = 0u8;
        for (i, &v) in self.levels.iter().enumerate() {
            if v > best_val {
                best_val = v;
                best_ch = i;
            }
        }
        (best_ch as u8, best_val)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nrf24Vendor {
    Logitech,
    Microsoft,
    NordicEsb,
}

impl Nrf24Vendor {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Logitech => "Logitech",
            Self::Microsoft => "MSFT",
            Self::NordicEsb => "Nordic",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Nrf24SniffedDevice {
    pub addr: [u8; 5],
    pub channel: u8,
    pub vendor: Nrf24Vendor,
    pub payload_len: u8,
    pub sample: [u8; 8],
    pub packets: u32,
}

/// Zero-heap table of passively observed 2.4 GHz Enhanced ShockBurst (ESB) devices.
#[derive(Clone, Debug)]
pub struct Nrf24SniffTable {
    pub items: Vec<Nrf24SniffedDevice, NRF24_MAX_SNIFF_ENTRIES>,
}

impl Nrf24SniffTable {
    pub const fn new() -> Self {
        Self { items: Vec::new() }
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn record(&mut self, dev: Nrf24SniffedDevice) {
        if let Some(existing) = self.items.iter_mut().find(|d| d.addr == dev.addr) {
            existing.channel = dev.channel;
            existing.payload_len = dev.payload_len;
            existing.sample = dev.sample;
            existing.packets = existing.packets.saturating_add(1);
            return;
        }
        if self.items.is_full() {
            // Evict lowest-packet entry if full
            if let Some((min_idx, _)) = self.items.iter().enumerate().min_by_key(|(_, d)| d.packets)
            {
                self.items[min_idx] = dev;
            }
        } else {
            let _ = self.items.push(dev);
        }
    }
}

/// Computes CRC-16/CCITT-FALSE (poly `0x1021`, init `0xFFFF`) over `bits` MSB-first bits of `buf`.
pub fn crc16_ccitt_bits(buf: &[u8], total_bits: usize) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for bit_idx in 0..total_bits {
        let byte = buf[bit_idx / 8];
        let bit = ((byte >> (7 - (bit_idx % 8))) & 1) as u16;
        let msb = (crc >> 15) & 1;
        crc <<= 1;
        if (msb ^ bit) != 0 {
            crc ^= 0x1021;
        }
    }
    crc
}

/// Extracts `bit_count` (<= 16) bits starting at MSB-first `bit_offset` from `buf`.
fn extract_bits(buf: &[u8], bit_offset: usize, bit_count: usize) -> u16 {
    let mut val = 0u16;
    for i in 0..bit_count {
        let pos = bit_offset + i;
        let b = (buf[pos / 8] >> (7 - (pos % 8))) & 1;
        val = (val << 1) | (b as u16);
    }
    val
}

/// Classifies a passively captured ESB payload by common wireless peripheral header signatures.
pub fn classify_esb_vendor(payload: &[u8]) -> Nrf24Vendor {
    if payload.len() >= 10 {
        // Logitech Unifying / Lightspeed keep-alive / report framing markers
        if matches!(payload[1], 0x40 | 0x4F | 0x51 | 0xC1 | 0xC2 | 0xD3) {
            return Nrf24Vendor::Logitech;
        }
        // Microsoft 2.4 GHz wireless desktop framing markers
        if matches!(payload[0], 0x08 | 0x0A) && matches!(payload[1], 0x90 | 0x78 | 0x38) {
            return Nrf24Vendor::Microsoft;
        }
    }
    Nrf24Vendor::NordicEsb
}

/// Parses a raw 32-byte promiscuous capture (2-byte preamble `0xAA`/`0x55` matched by nRF24)
/// into a validated Enhanced ShockBurst frame (`5B addr + 9-bit PCF + payload + 16-bit CRC`).
/// Strictly passive/read-only for RF diagnostics.
pub fn parse_promiscuous_esb_frame(channel: u8, raw: &[u8; 32]) -> Option<Nrf24SniffedDevice> {
    // Reject trivial all-0x00 / all-0xFF / noise addresses
    let addr = [raw[0], raw[1], raw[2], raw[3], raw[4]];
    if addr == [0; 5] || addr == [0xFF; 5] || addr == [0xAA; 5] || addr == [0x55; 5] {
        return None;
    }

    // 9-bit Packet Control Field starts at bit 40: [6-bit len][2-bit PID][1-bit NO_ACK]
    let pcf = extract_bits(raw, 40, 9);
    let payload_len = (pcf >> 3) as usize;
    if payload_len == 0 || payload_len > 22 {
        return None;
    }

    let payload_start_bit = 49;
    let crc_start_bit = payload_start_bit + payload_len * 8;
    if crc_start_bit + 16 > 256 {
        return None;
    }

    let calc_crc = crc16_ccitt_bits(raw, crc_start_bit);
    let rx_crc = extract_bits(raw, crc_start_bit, 16);
    if calc_crc != rx_crc {
        return None;
    }

    let mut payload = [0u8; 22];
    for (i, slot) in payload[..payload_len].iter_mut().enumerate() {
        *slot = extract_bits(raw, payload_start_bit + i * 8, 8) as u8;
    }
    let mut sample = [0u8; 8];
    let copy_n = payload_len.min(8);
    sample[..copy_n].copy_from_slice(&payload[..copy_n]);

    Some(Nrf24SniffedDevice {
        addr,
        channel,
        vendor: classify_esb_vendor(&payload[..payload_len]),
        payload_len: payload_len as u8,
        sample,
        packets: 1,
    })
}

/// Helper to build a synthetic raw 32-byte ESB frame for host unit tests.
#[cfg(test)]
pub fn build_test_esb_raw(addr: [u8; 5], pid: u8, no_ack: bool, payload: &[u8]) -> [u8; 32] {
    fn put_bits(out: &mut [u8; 32], bit_pos: &mut usize, val: u16, n: usize) {
        for i in (0..n).rev() {
            if ((val >> i) & 1) != 0 {
                out[*bit_pos / 8] |= 1 << (7 - (*bit_pos % 8));
            }
            *bit_pos += 1;
        }
    }
    let mut out = [0u8; 32];
    out[0..5].copy_from_slice(&addr);
    let pcf: u16 = ((payload.len() as u16) << 3) | (((pid & 0x03) as u16) << 1) | (no_ack as u16);
    let mut bit_pos = 40usize;
    put_bits(&mut out, &mut bit_pos, pcf, 9);
    for &b in payload {
        put_bits(&mut out, &mut bit_pos, b as u16, 8);
    }
    let crc = crc16_ccitt_bits(&out, bit_pos);
    put_bits(&mut out, &mut bit_pos, crc, 16);
    out
}

#[cfg(all(target_arch = "xtensa", feature = "has-nrf24"))]
mod xtensa_impl {
    use super::*;
    use crate::{
        boards::{api::SpiFrequencyProfile, board::GrovePinLease},
        hal::bus::{SPI_TRANSACTION_GATE, SharedSpiBus, set_spi_freq_khz},
    };
    use embassy_futures::yield_now;
    use embassy_time::{Duration, Timer};
    use embedded_hal_async::spi::SpiBus;
    use esp_hal::gpio::{Level, Output, OutputConfig};

    /// nRF24L01+ driver operating on shared SPI2.
    /// Must only be instantiated while `GROVE_PINS_LOCK` is held and alternate IR pins are idle.
    pub struct Nrf24Radio {
        spi_bus: &'static SharedSpiBus,
        cs: Output<'static>,
        ce: Output<'static>,
        spi_profile: SpiFrequencyProfile,
    }

    impl Nrf24Radio {
        /// Acquires the board's nRF24 pin lease (CS HIGH, CE LOW).
        /// SAFETY: Caller must hold `GROVE_PINS_LOCK` and verify alternate IR pins are idle.
        pub unsafe fn acquire(
            spi_bus: &'static SharedSpiBus,
            pins: &GrovePinLease,
            spi_profile: SpiFrequencyProfile,
        ) -> Self {
            let (cs_pin, ce_pin) = unsafe { pins.nrf24_pins() };
            let cs = Output::new(cs_pin, Level::High, OutputConfig::default());
            let ce = Output::new(ce_pin, Level::Low, OutputConfig::default());
            Self {
                spi_bus,
                cs,
                ce,
                spi_profile,
            }
        }

        async fn spi_transfer(&mut self, tx: &[u8], rx: &mut [u8]) -> bool {
            struct CsGuard<'a>(&'a mut Output<'static>);
            impl Drop for CsGuard<'_> {
                fn drop(&mut self) {
                    self.0.set_high();
                }
            }

            let _gate = SPI_TRANSACTION_GATE.lock().await;
            if set_spi_freq_khz(self.spi_bus, self.spi_profile.khz)
                .await
                .is_err()
            {
                return false;
            }
            let mut bus = self.spi_bus.lock().await;
            let cs = CsGuard(&mut self.cs);
            cs.0.set_low();
            let res = SpiBus::transfer(&mut *bus, rx, tx).await;
            drop(cs);
            res.is_ok()
        }

        pub async fn read_reg(&mut self, reg: u8) -> Option<u8> {
            let tx = [reg_read_cmd(reg), 0xFF];
            let mut rx = [0u8; 2];
            if self.spi_transfer(&tx, &mut rx).await {
                Some(rx[1])
            } else {
                None
            }
        }

        pub async fn write_reg(&mut self, reg: u8, val: u8) -> bool {
            let tx = [reg_write_cmd(reg), val];
            let mut rx = [0u8; 2];
            self.spi_transfer(&tx, &mut rx).await
        }

        pub async fn write_reg_multi(&mut self, reg: u8, data: &[u8]) -> bool {
            let mut tx = [0u8; 6];
            let mut rx = [0u8; 6];
            let n = data.len().min(5);
            tx[0] = reg_write_cmd(reg);
            tx[1..1 + n].copy_from_slice(&data[..n]);
            self.spi_transfer(&tx[..1 + n], &mut rx[..1 + n]).await
        }

        pub async fn send_cmd(&mut self, cmd: u8) -> Option<u8> {
            let tx = [cmd];
            let mut rx = [0u8; 1];
            if self.spi_transfer(&tx, &mut rx).await {
                Some(rx[0])
            } else {
                None
            }
        }

        /// Probes `STATUS`, `SETUP_AW`, and `RF_CH` read-back to verify nRF24L01+ presence.
        pub async fn probe(&mut self) -> bool {
            self.ce.set_low();
            let Some(status) = self.send_cmd(CMD_NOP).await else {
                return false;
            };
            if status == 0x00 || status == 0xFF {
                return false;
            }
            // Write test RF_CH = 0x4C (76) and verify read-back
            let orig_ch = self.read_reg(REG_RF_CH).await.unwrap_or(0x02);
            if !self.write_reg(REG_RF_CH, 0x4C).await {
                return false;
            }
            let readback = self.read_reg(REG_RF_CH).await.unwrap_or(0xFF);
            let _ = self.write_reg(REG_RF_CH, orig_ch).await;
            readback == 0x4C
        }

        /// Configures nRF24L01+ for 2.4 GHz RPD spectrum scanning.
        pub async fn init_scanner(&mut self) {
            self.ce.set_low();
            let _ = self.write_reg(REG_CONFIG, 0x03).await; // PWR_UP=1, PRIM_RX=1, CRC off
            let _ = self.write_reg(REG_EN_AA, 0x00).await;
            let _ = self
                .write_reg(REG_RF_SETUP, Nrf24DataRate::Rate1Mbps.rf_setup_byte(3))
                .await;
            let _ = self.send_cmd(CMD_FLUSH_RX).await;
            Timer::after(Duration::from_millis(2)).await;
        }

        /// Sweeps all 126 channels (`0..=125`) and updates `spectrum` using RPD (`0x09`).
        pub async fn sweep_once(&mut self, spectrum: &mut Nrf24Spectrum) {
            for ch in 0..NRF24_CHANNELS {
                let _ = self.write_reg(REG_RF_CH, ch as u8).await;
                self.ce.set_high();
                Timer::after(Duration::from_micros(170)).await;
                self.ce.set_low();
                let rpd = self.read_reg(REG_RPD).await.unwrap_or(0) & 0x01;
                spectrum.update_channel(ch, rpd != 0);
                if (ch & 0x0F) == 0x0F {
                    yield_now().await;
                }
            }
            spectrum.sweeps = spectrum.sweeps.saturating_add(1);
        }

        /// Configures passive promiscuous 2-byte preamble (`0xAA`) RX mode on `channel`.
        pub async fn init_promiscuous_rx(&mut self, channel: u8, rate: Nrf24DataRate) {
            self.ce.set_low();
            let _ = self.write_reg(REG_CONFIG, 0x03).await; // PWR_UP=1, PRIM_RX=1, CRC disabled
            let _ = self.write_reg(REG_EN_AA, 0x00).await;
            let _ = self.write_reg(REG_EN_RXADDR, 0x01).await; // Pipe 0 only
            let _ = self.write_reg(REG_SETUP_AW, 0x00).await; // Illegal 2-byte address trick for promiscuous preamble match
            let _ = self.write_reg(REG_DYNPD, 0x00).await;
            let _ = self.write_reg(REG_FEATURE, 0x00).await;
            let _ = self.write_reg(REG_RF_SETUP, rate.rf_setup_byte(3)).await;
            let _ = self.write_reg(REG_RF_CH, channel.min(125)).await;
            let _ = self.write_reg_multi(REG_RX_ADDR_P0, &[0xAA, 0x00]).await;
            let _ = self.write_reg(REG_RX_PW_P0, 32).await;
            let _ = self.write_reg(REG_STATUS, 0x70).await; // Clear IRQs
            let _ = self.send_cmd(CMD_FLUSH_RX).await;
            self.ce.set_high();
        }

        pub async fn set_channel(&mut self, channel: u8) {
            self.ce.set_low();
            let _ = self.write_reg(REG_RF_CH, channel.min(125)).await;
            let _ = self.send_cmd(CMD_FLUSH_RX).await;
            self.ce.set_high();
        }

        /// Polls RX FIFO for a raw 32-byte promiscuous capture without blocking.
        pub async fn poll_raw_rx(&mut self, out: &mut [u8; 32]) -> bool {
            let fifo = self.read_reg(REG_FIFO_STATUS).await.unwrap_or(0x01);
            if (fifo & 0x01) != 0 {
                return false; // RX_EMPTY
            }
            let mut tx = [0xFFu8; 33];
            let mut rx = [0u8; 33];
            tx[0] = CMD_R_RX_PAYLOAD;
            if self.spi_transfer(&tx, &mut rx).await {
                out.copy_from_slice(&rx[1..33]);
                let _ = self.write_reg(REG_STATUS, 0x40).await; // Clear RX_DR
                true
            } else {
                false
            }
        }

        /// Powers down nRF24 (if present) and parks `CE=LOW, CS=HIGH` for SPI2 safety.
        pub async fn park_idle(&mut self) {
            self.ce.set_low();
            self.cs.set_high();
            let _ = self.write_reg(REG_CONFIG, 0x00).await;
            self.cs.set_high();
        }

        /// Configures nRF24L01+ for Enhanced ShockBurst (ESB) TX to 5-byte `addr` on `channel`.
        #[allow(dead_code)]
        pub async fn init_esb_tx(&mut self, addr: &[u8; 5], channel: u8, rate: Nrf24DataRate) {
            self.ce.set_low();
            let _ = self.write_reg(REG_CONFIG, 0x0E).await; // EN_CRC=1, CRCO=2B, PWR_UP=1, PRIM_RX=0
            let _ = self.write_reg(REG_EN_AA, 0x01).await; // Auto-ACK on Pipe 0
            let _ = self.write_reg(REG_EN_RXADDR, 0x01).await; // Pipe 0 enabled for Auto-ACK RX
            let _ = self.write_reg(REG_SETUP_AW, 0x03).await; // 5-byte address width
            let _ = self.write_reg(REG_SETUP_RETR, 0x15).await; // 500 us delay, 5 retries
            let _ = self.write_reg(REG_DYNPD, 0x01).await; // Dynamic payload on Pipe 0
            let _ = self.write_reg(REG_FEATURE, 0x04).await; // EN_DPL
            let _ = self.write_reg(REG_RF_SETUP, rate.rf_setup_byte(3)).await;
            let _ = self.write_reg(REG_RF_CH, channel.min(125)).await;
            // ESB requires RX_ADDR_P0 == TX_ADDR to receive hardware Auto-ACK packets.
            let _ = self.write_reg_multi(REG_TX_ADDR, addr).await;
            let _ = self.write_reg_multi(REG_RX_ADDR_P0, addr).await;
            let _ = self.write_reg(REG_STATUS, 0x70).await; // Clear RX_DR/TX_DS/MAX_RT
            let _ = self.send_cmd(CMD_FLUSH_TX).await;
            let _ = self.send_cmd(CMD_FLUSH_RX).await;
            Timer::after(Duration::from_millis(2)).await;
        }

        /// Transmits a bounded ESB payload (`1..=32` bytes), pulses `CE`, and polls `STATUS`
        /// with a hard 10 ms upper bound so missing ACKs never hang. Returns `true` on `TX_DS`.
        #[allow(dead_code)]
        pub async fn send_esb_payload(&mut self, payload: &[u8]) -> bool {
            if !super::super::tx::is_valid_esb_payload_len(payload.len()) {
                return false;
            }
            self.ce.set_low();
            let _ = self.send_cmd(CMD_FLUSH_TX).await;
            let _ = self.write_reg(REG_STATUS, 0x30).await; // Clear TX_DS | MAX_RT

            let mut tx = [0u8; 33];
            let mut rx = [0u8; 33];
            tx[0] = CMD_W_TX_PAYLOAD;
            tx[1..1 + payload.len()].copy_from_slice(payload);
            if !self
                .spi_transfer(&tx[..1 + payload.len()], &mut rx[..1 + payload.len()])
                .await
            {
                return false;
            }

            // Pulse CE >= 10 us to trigger ESB TX
            self.ce.set_high();
            Timer::after(Duration::from_micros(15)).await;
            self.ce.set_low();

            let mut tx_ok = false;
            for _ in 0..10 {
                let status = self.send_cmd(CMD_NOP).await.unwrap_or(0);
                if (status & 0x20) != 0 {
                    tx_ok = true;
                    break;
                }
                if (status & 0x10) != 0 {
                    // MAX_RT asserted: no ACK received
                    break;
                }
                Timer::after(Duration::from_millis(1)).await;
            }
            let _ = self.write_reg(REG_STATUS, 0x30).await; // Clear TX_DS | MAX_RT
            if !tx_ok {
                let _ = self.send_cmd(CMD_FLUSH_TX).await;
            }
            tx_ok
        }
    }

    impl Drop for Nrf24Radio {
        fn drop(&mut self) {
            self.ce.set_low();
            self.cs.set_high();
        }
    }
}

#[cfg(all(target_arch = "xtensa", feature = "has-nrf24"))]
pub use xtensa_impl::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nrf24_register_commands_and_rf_setup_encoding() {
        assert_eq!(reg_read_cmd(REG_STATUS), 0x07);
        assert_eq!(reg_write_cmd(REG_RF_CH), 0x25);
        assert_eq!(Nrf24DataRate::Rate250Kbps.rf_setup_byte(3), 0x26);
        assert_eq!(Nrf24DataRate::Rate1Mbps.rf_setup_byte(3), 0x06);
        assert_eq!(Nrf24DataRate::Rate2Mbps.rf_setup_byte(3), 0x0E);
    }

    #[test]
    fn nrf24_spectrum_decay_and_peak_tracking() {
        let mut spec = Nrf24Spectrum::new();
        spec.update_channel(42, true);
        spec.update_channel(42, true);
        spec.update_channel(10, true);
        assert_eq!(spec.peak_channel(), (42, 96));
        spec.update_channel(42, false);
        assert_eq!(spec.levels[42], 84);
    }

    #[test]
    fn nrf24_promiscuous_esb_crc16_and_vendor_classification() {
        let addr = [0xA1, 0xB2, 0xC3, 0xD4, 0x07];
        let payload = [0x00, 0xC1, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00, 0x3B];
        let raw = build_test_esb_raw(addr, 2, true, &payload);

        let parsed = parse_promiscuous_esb_frame(38, &raw).expect("valid ESB frame");
        assert_eq!(parsed.addr, addr);
        assert_eq!(parsed.channel, 38);
        assert_eq!(parsed.vendor, Nrf24Vendor::Logitech);
        assert_eq!(parsed.payload_len, 10);
        assert_eq!(parsed.sample[1], 0xC1);

        // Corrupt 1 bit -> CRC-16 must reject
        let mut bad = raw;
        bad[8] ^= 0x01;
        assert_eq!(parse_promiscuous_esb_frame(38, &bad), None);
    }
}
