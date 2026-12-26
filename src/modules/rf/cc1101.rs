#[cfg(target_arch = "xtensa")]
use crate::{
    boards::{
        api::SpiFrequencyProfile,
        board::{Cc1101Device, RfGdoPin},
    },
    hal::bus::{RfBand, SPI_TRANSACTION_GATE, SharedSpiBus, SharedSpiDevice, set_spi_freq_khz},
};
#[cfg(not(target_arch = "xtensa"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RfBand {
    Mhz315,
    Mhz433,
    Mhz868Or915,
}

#[cfg(target_arch = "xtensa")]
use embassy_time::{Duration, Timer};
#[cfg(target_arch = "xtensa")]
use embedded_hal_async::spi::{Operation, SpiDevice};
#[cfg(target_arch = "xtensa")]
use esp_hal::gpio::{Input, Output};

const XOSC_MHZ: f64 = 26.0;

/// Bruce 57-frequency Sub-GHz scan table, stored in flash.
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const ISM_SCAN_FREQS_MHZ: [f64; 57] = [
    // 0..=23 (300 - 348/350 MHz)
    300.000, 302.757, 303.875, 303.900, 304.250, 307.000, 307.500, 307.800, 309.000, 310.000,
    312.000, 312.100, 312.200, 313.000, 313.850, 314.000, 314.350, 314.980, 315.000, 318.000,
    330.000, 345.000, 348.000, 350.000, // 24..=47 (387 - 464/468 MHz)
    387.000, 390.000, 418.000, 430.000, 430.500, 431.000, 431.500, 433.075, 433.220, 433.420,
    433.657, 433.889, 433.920, 434.075, 434.177, 434.190, 434.390, 434.420, 434.620, 434.775,
    438.900, 440.175, 464.000, 467.750, // 48..=56 (779 - 928 MHz)
    779.000, 868.350, 868.400, 868.800, 868.950, 906.400, 915.000, 925.000, 928.000,
];
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const PEAK_RSSI_THRESHOLD_DBM: i16 = -75;

/// Tracks peak-hold RSSI and locked frequency across CC1101 Frequency Analyzer sweeps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnalyzerPeakHold {
    pub hold_idx: usize,
    pub hold_dbm: i16,
    pub locked: bool,
}

impl AnalyzerPeakHold {
    pub const fn new() -> Self {
        Self {
            hold_idx: 36, // 433.920 MHz default
            hold_dbm: -120,
            locked: false,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Updates peak-hold state when a sweep exceeds the current held peak and
    /// meets `PEAK_RSSI_THRESHOLD_DBM`.
    pub fn update(&mut self, idx: usize, dbm: i16) {
        if idx < ISM_SCAN_FREQS_MHZ.len() && dbm > PEAK_RSSI_THRESHOLD_DBM && dbm >= self.hold_dbm {
            self.hold_idx = idx;
            self.hold_dbm = dbm;
            self.locked = true;
        }
    }

    /// Returns the locked peak frequency (or fallback frequency for `current_idx`).
    pub fn target_freq_mhz(&self, current_idx: usize) -> f64 {
        let idx = if self.locked {
            self.hold_idx
        } else {
            current_idx
        };
        ISM_SCAN_FREQS_MHZ
            .get(idx)
            .copied()
            .unwrap_or(433.92)
    }
}

impl Default for AnalyzerPeakHold {
    fn default() -> Self {
        Self::new()
    }
}

/// Maps any frequency in `ISM_SCAN_FREQS_MHZ` to one of the 7 UI analyzer bars
/// (`300 / 304 / 315 / 390 / 434 / 868 / 915`).
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub fn analyzer_bar_for_freq(freq_mhz: f64) -> usize {
    if freq_mhz < 303.0 {
        0
    } else if freq_mhz < 310.0 {
        1
    } else if freq_mhz < 360.0 {
        2
    } else if freq_mhz < 425.0 {
        3
    } else if freq_mhz < 700.0 {
        4
    } else if freq_mhz < 890.0 {
        5
    } else {
        6
    }
}

pub fn band_for_freq(freq_mhz: f64) -> Option<RfBand> {
    if (300.0..=350.0).contains(&freq_mhz) {
        Some(RfBand::Mhz315)
    } else if (387.0..=468.0).contains(&freq_mhz) {
        Some(RfBand::Mhz433)
    } else if (779.0..=928.0).contains(&freq_mhz) {
        Some(RfBand::Mhz868Or915)
    } else {
        None
    }
}

pub fn compute_freq_regs(freq_mhz: f64) -> (u8, u8, u8) {
    let freq_word = (((freq_mhz * 65536.0) / XOSC_MHZ) + 0.5) as u32;
    (
        ((freq_word >> 16) & 0xFF) as u8,
        ((freq_word >> 8) & 0xFF) as u8,
        (freq_word & 0xFF) as u8,
    )
}

/// SKY13373-460LF RF switch truth table `(SW_1 = GPIO47, SW_0 = GPIO48)`:
/// - `315 MHz`: `(HIGH, LOW)`
/// - `433.92 MHz`: `(HIGH, HIGH)`
/// - `868/915 MHz`: `(LOW, HIGH)`
pub const fn sw_pins_for_band(band: RfBand) -> (bool, bool) {
    match band {
        RfBand::Mhz315 => (true, false),
        RfBand::Mhz433 => (true, true),
        RfBand::Mhz868Or915 => (false, true),
    }
}

/// SKY13373-460LF sleep/isolation state: both `SW_1` and `SW_0` parked LOW.
pub const fn sw_pins_for_sleep() -> (bool, bool) {
    (false, false)
}

/// Builds an `IOCFG2` (`0x00`) register value from a 6-bit GDO signal code and optional polarity inversion.
#[allow(dead_code)]
pub const fn iocfg2_value(signal: u8, invert: bool) -> u8 {
    let base = signal & 0x3F;
    if invert {
        base | gdo_cfg::INVERT_MASK
    } else {
        base
    }
}

/// Bruce / SmartRC VCO calibration registers (TEST0, FSCAL2) and FSCTRL0 offset per ISM band.
pub fn vco_cal_for_freq(freq_mhz: f64) -> (u8, u8, u8) {
    let low_vco = (300.0..=322.8).contains(&freq_mhz)
        || (378.0..=430.5).contains(&freq_mhz)
        || (779.0..=861.0).contains(&freq_mhz);
    if low_vco {
        (0x0B, 0x0A, 0x00)
    } else {
        (0x09, 0x2A, 0x00)
    }
}

/// Builds the 4-byte CC1101 burst-write frame for `FREQ2..FREQ0` (`0x0D..=0x0F`),
/// returning `None` if `freq_mhz` is outside the supported CC1101 ISM bands.
pub fn fast_tune_freq_burst(freq_mhz: f64) -> Option<[u8; 4]> {
    band_for_freq(freq_mhz)?;
    let (f2, f1, f0) = compute_freq_regs(freq_mhz);
    Some([reg::FREQ2 | WRITE_BURST, f2, f1, f0])
}

#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub mod reg {
    pub const IOCFG2: u8 = 0x00;
    pub const IOCFG0: u8 = 0x02;
    pub const SYNC1: u8 = 0x04;
    pub const SYNC0: u8 = 0x05;
    pub const PKTLEN: u8 = 0x06;
    pub const PKTCTRL1: u8 = 0x07;
    pub const PKTCTRL0: u8 = 0x08;
    pub const FSCTRL1: u8 = 0x0B;
    pub const FSCTRL0: u8 = 0x0C;
    pub const FREQ2: u8 = 0x0D;
    pub const FREQ1: u8 = 0x0E;
    pub const FREQ0: u8 = 0x0F;
    pub const MDMCFG4: u8 = 0x10;
    pub const MDMCFG3: u8 = 0x11;
    pub const MDMCFG2: u8 = 0x12;
    pub const MDMCFG1: u8 = 0x13;
    pub const MDMCFG0: u8 = 0x14;
    pub const DEVIATN: u8 = 0x15;
    pub const MCSM0: u8 = 0x18;
    pub const FOCCFG: u8 = 0x19;
    pub const AGCCTRL2: u8 = 0x1B;
    pub const AGCCTRL1: u8 = 0x1C;
    pub const AGCCTRL0: u8 = 0x1D;
    pub const WORCTRL: u8 = 0x20;
    pub const FREND1: u8 = 0x21;
    pub const FREND0: u8 = 0x22;
    pub const FSCAL3: u8 = 0x23;
    pub const FSCAL2: u8 = 0x24;
    pub const FSCAL1: u8 = 0x25;
    pub const FSCAL0: u8 = 0x26;
    pub const TEST2: u8 = 0x2C;
    pub const TEST1: u8 = 0x2D;
    pub const TEST0: u8 = 0x2E;

    pub const PARTNUM: u8 = 0x30;
    pub const VERSION: u8 = 0x31;
    pub const RSSI: u8 = 0x34;
    pub const MARCSTATE: u8 = 0x35;
    pub const RXBYTES: u8 = 0x3B;
    pub const PATABLE: u8 = 0x3E;
    pub const RXFIFO: u8 = 0x3F;
}

#[allow(dead_code)]
pub mod gdo_cfg {
    /// Asserts when sync word has been sent/received, de-asserts at end of packet.
    pub const SYNC_WORD: u8 = 0x06;
    /// Asynchronous serial data output (used on `GDO0` for OOK RX).
    pub const ASYNC_SERIAL_OUT: u8 = 0x0D;
    /// Carrier sense: HIGH when RSSI exceeds the programmed threshold.
    pub const CARRIER_SENSE: u8 = 0x0E;
    /// `GDO0_Z_EN_N` / asynchronous TX input configuration.
    pub const PA_PD_INVERTED: u8 = 0x2D;
    /// High impedance (3-state).
    pub const HIGH_IMPEDANCE: u8 = 0x2E;
    /// Bit 6 (`GDOx_INV`): inverts output polarity (active-low).
    pub const INVERT_MASK: u8 = 0x40;
}

#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub mod strobe {
    pub const SRES: u8 = 0x30;
    pub const SCAL: u8 = 0x33;
    pub const SRX: u8 = 0x34;
    pub const STX: u8 = 0x35;
    pub const SIDLE: u8 = 0x36;
    pub const SPWD: u8 = 0x39;
    pub const SFRX: u8 = 0x3A;
    pub const SFTX: u8 = 0x3B;
}

#[cfg(target_arch = "xtensa")]
const READ_BURST: u8 = 0xC0;
const WRITE_BURST: u8 = 0x40;

#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
// Hardware RF modulation preset names include physical kHz bandwidth/deviation units.
#[allow(clippy::enum_variant_names)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModulationProfile {
    Ook270Khz,
    Ook650Khz,
    Fsk2Dev2_38Khz,
    Gfsk2Dev47_6Khz,
}

#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
impl ModulationProfile {
    /// Maps Flipper `.sub` / Bruce `Preset:` names to a CC1101 modulation profile.
    pub fn from_flipper_preset(preset: &str) -> Self {
        let p = preset.trim();
        if p.eq_ignore_ascii_case("FuriHalSubGhzPresetOok270Async")
            || p.eq_ignore_ascii_case("Ook270Async")
        {
            Self::Ook270Khz
        } else if p.eq_ignore_ascii_case("FuriHalSubGhzPreset2FSKDev238Async")
            || p.eq_ignore_ascii_case("2FSKDev238Async")
        {
            Self::Fsk2Dev2_38Khz
        } else if p.eq_ignore_ascii_case("FuriHalSubGhzPreset2FSKDev476Async")
            || p.eq_ignore_ascii_case("2FSKDev476Async")
            || p.eq_ignore_ascii_case("FuriHalSubGhzPresetGFSK9_99KbAsync")
            || p.eq_ignore_ascii_case("GFSK9_99KbAsync")
        {
            Self::Gfsk2Dev47_6Khz
        } else {
            Self::Ook650Khz
        }
    }
}

#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cc1101Error<E> {
    Spi(E),
    Config,
    InvalidFrequency,
    Timeout,
}

impl<E> From<E> for Cc1101Error<E> {
    fn from(err: E) -> Self {
        Self::Spi(err)
    }
}

#[cfg(target_arch = "xtensa")]
pub struct Cc1101 {
    spi: SharedSpiDevice,
    spi_bus: &'static SharedSpiBus,
    spi_profile: SpiFrequencyProfile,
    gdo2: Input<'static>,
    sw1: Output<'static>,
    sw0: Output<'static>,
    current_band: Option<RfBand>,
}

// SAFETY: `Cc1101` exclusively owns its SPI device and RF switch GPIOs and is moved once
// into `rf_task` (Priority2) at boot; shared SPI2 access is serialized by `SPI_TRANSACTION_GATE`.
#[cfg(target_arch = "xtensa")]
unsafe impl Send for Cc1101 {}

#[cfg(target_arch = "xtensa")]
impl Cc1101 {
    pub fn from_board(dev: Cc1101Device) -> (Self, RfGdoPin) {
        let driver = Self {
            spi: dev.spi,
            spi_bus: dev.spi_bus,
            spi_profile: dev.spi_profile,
            gdo2: dev.gdo2,
            sw1: dev.sw1,
            sw0: dev.sw0,
            current_band: None,
        };
        (driver, dev.gdo0_pin)
    }

    /// Programs CC1101 `IOCFG2` (`0x00`) to route a hardware status/event signal onto `GDO2` (`GPIO38`),
    /// leaving `GDO0` (`GPIO3`, RMT OOK capture) untouched.
    #[allow(dead_code)]
    pub async fn configure_gdo2(
        &mut self,
        cfg: u8,
    ) -> Result<(), Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>>
    {
        self.write_reg(reg::IOCFG2, cfg).await
    }

    /// Samples the live digital logic level of `GDO2` (`GPIO38`).
    #[allow(dead_code)]
    pub fn gdo2_is_high(&self) -> bool {
        self.gdo2.is_high()
    }

    /// Suspends asynchronously until `GDO2` (`GPIO38`) asserts HIGH (e.g., Carrier Sense or Sync Word).
    #[allow(dead_code)]
    pub async fn wait_gdo2_high(&mut self) {
        self.gdo2.wait_for_high().await;
    }

    /// Reads up to `buf.len()` available bytes from the CC1101 hardware RX FIFO (`0x3F`).
    ///
    /// If RX FIFO overflow (bit 7 of `RXBYTES`) is detected, flushes the FIFO (`SIDLE` + `SFRX`)
    /// and returns `Ok(0)`.
    #[allow(dead_code)]
    pub async fn read_rx_fifo(
        &mut self,
        buf: &mut [u8],
    ) -> Result<usize, Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>>
    {
        if buf.is_empty() {
            return Ok(0);
        }
        let rxbytes = self.read_status(reg::RXBYTES).await?;
        if (rxbytes & 0x80) != 0 {
            let _ = self.set_idle().await;
            let _ = self.strobe(strobe::SFRX).await;
            return Ok(0);
        }
        let avail = (rxbytes & 0x7F) as usize;
        let to_read = avail.min(buf.len());
        if to_read == 0 {
            return Ok(0);
        }
        let _gate = SPI_TRANSACTION_GATE.lock().await;
        set_spi_freq_khz(self.spi_bus, self.spi_profile.khz)
            .await
            .map_err(|_| Cc1101Error::Config)?;
        let header = [reg::RXFIFO | READ_BURST];
        self.spi
            .transaction(&mut [
                Operation::Write(&header),
                Operation::Read(&mut buf[..to_read]),
            ])
            .await?;
        Ok(to_read)
    }

    /// Configures CC1101 hardware 2-FSK fixed-length packet RX with `GDO2` (`GPIO38`) mapped to
    /// `SYNC_WORD` (`0x06`), without altering `GDO0` (`GPIO3`) async OOK/RMT capture paths.
    #[allow(dead_code)]
    pub async fn configure_fsk_packet_rx(
        &mut self,
        freq_mhz: f64,
        sync_word: u16,
        pkt_len: u8,
    ) -> Result<(), Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>>
    {
        self.configure_profile(ModulationProfile::Fsk2Dev2_38Khz)
            .await?;
        self.set_frequency_mhz(freq_mhz).await?;
        self.write_reg(reg::SYNC1, (sync_word >> 8) as u8).await?;
        self.write_reg(reg::SYNC0, (sync_word & 0xFF) as u8).await?;
        self.write_reg(reg::PKTLEN, pkt_len).await?;
        // Fixed packet length, FIFO mode, CRC disabled (protocol decoders validate their own checksum)
        self.write_reg(reg::PKTCTRL0, 0x00).await?;
        // 2-FSK, 16/16 sync word bits detected
        self.write_reg(reg::MDMCFG2, 0x02).await?;
        self.configure_gdo2(gdo_cfg::SYNC_WORD).await?;
        self.strobe(strobe::SFRX).await?;
        self.strobe(strobe::SCAL).await?;
        self.wait_idle().await?;
        self.strobe(strobe::SRX).await?;
        Ok(())
    }

    pub async fn reset(
        &mut self,
    ) -> Result<(), Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>>
    {
        self.strobe(strobe::SRES).await?;
        Timer::after(Duration::from_millis(2)).await;
        self.wait_idle().await
    }

    pub async fn strobe(
        &mut self,
        cmd: u8,
    ) -> Result<u8, Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>>
    {
        let _gate = SPI_TRANSACTION_GATE.lock().await;
        set_spi_freq_khz(self.spi_bus, self.spi_profile.khz)
            .await
            .map_err(|_| Cc1101Error::Config)?;
        let mut buf = [cmd];
        self.spi.transfer_in_place(&mut buf).await?;
        Ok(buf[0])
    }

    pub async fn write_reg(
        &mut self,
        addr: u8,
        val: u8,
    ) -> Result<(), Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>>
    {
        let _gate = SPI_TRANSACTION_GATE.lock().await;
        set_spi_freq_khz(self.spi_bus, self.spi_profile.khz)
            .await
            .map_err(|_| Cc1101Error::Config)?;
        let buf = [addr & 0x3F, val];
        self.spi.write(&buf).await?;
        Ok(())
    }

    pub async fn read_status(
        &mut self,
        addr: u8,
    ) -> Result<u8, Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>>
    {
        let _gate = SPI_TRANSACTION_GATE.lock().await;
        set_spi_freq_khz(self.spi_bus, self.spi_profile.khz)
            .await
            .map_err(|_| Cc1101Error::Config)?;
        let mut rx = [0u8; 1];
        let tx = [addr | READ_BURST];
        self.spi
            .transaction(&mut [Operation::Write(&tx), Operation::Read(&mut rx)])
            .await?;
        Ok(rx[0])
    }

    pub async fn write_burst(
        &mut self,
        addr: u8,
        data: &[u8],
    ) -> Result<(), Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>>
    {
        let _gate = SPI_TRANSACTION_GATE.lock().await;
        set_spi_freq_khz(self.spi_bus, self.spi_profile.khz)
            .await
            .map_err(|_| Cc1101Error::Config)?;
        let header = [addr | WRITE_BURST];
        self.spi
            .transaction(&mut [Operation::Write(&header), Operation::Write(data)])
            .await?;
        Ok(())
    }

    pub async fn read_part_version(
        &mut self,
    ) -> Result<(u8, u8), Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>>
    {
        let part = self.read_status(reg::PARTNUM).await?;
        let ver = self.read_status(reg::VERSION).await?;
        Ok((part, ver))
    }

    pub async fn marcstate(
        &mut self,
    ) -> Result<u8, Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>>
    {
        Ok(self.read_status(reg::MARCSTATE).await? & 0x1F)
    }

    pub async fn wait_idle(
        &mut self,
    ) -> Result<(), Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>>
    {
        for _ in 0..20 {
            if self.marcstate().await? == 0x01 {
                return Ok(());
            }
            Timer::after(Duration::from_millis(1)).await;
        }
        Err(Cc1101Error::Timeout)
    }

    pub async fn set_idle(
        &mut self,
    ) -> Result<(), Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>>
    {
        self.strobe(strobe::SIDLE).await?;
        self.wait_idle().await
    }

    pub async fn rssi_dbm(
        &mut self,
    ) -> Result<i16, Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>>
    {
        let raw = self.read_status(reg::RSSI).await?;
        let signed = raw as i8 as i16;
        Ok((signed / 2) - 74)
    }

    pub async fn set_frequency_mhz(
        &mut self,
        freq_mhz: f64,
    ) -> Result<(), Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>>
    {
        let band = band_for_freq(freq_mhz).ok_or(Cc1101Error::InvalidFrequency)?;

        self.set_idle().await?;
        if self.current_band != Some(band) {
            let (sw1_hi, sw0_hi) = sw_pins_for_band(band);
            if sw1_hi {
                self.sw1.set_high();
            } else {
                self.sw1.set_low();
            }
            if sw0_hi {
                self.sw0.set_high();
            } else {
                self.sw0.set_low();
            }
            self.current_band = Some(band);
            Timer::after(Duration::from_millis(10)).await;
        }
        let (test0, fscal2, fsctrl0) = vco_cal_for_freq(freq_mhz);
        let (f2, f1, f0) = compute_freq_regs(freq_mhz);
        self.write_reg(reg::FSCTRL0, fsctrl0).await?;
        self.write_reg(reg::FREQ2, f2).await?;
        self.write_reg(reg::FREQ1, f1).await?;
        self.write_reg(reg::FREQ0, f0).await?;
        self.write_reg(reg::TEST0, test0).await?;
        self.write_reg(reg::FSCAL2, fscal2).await?;
        self.strobe(strobe::SCAL).await?;
        self.wait_idle().await?;
        Ok(())
    }

    pub async fn configure_profile(
        &mut self,
        profile: ModulationProfile,
    ) -> Result<(), Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>>
    {
        self.set_idle().await?;
        let (cfg, patable): (&[(u8, u8)], &[u8; 8]) = match profile {
            ModulationProfile::Ook270Khz => (
                &[
                    (reg::FSCTRL1, 0x06),
                    (reg::FSCTRL0, 0x00),
                    (reg::MDMCFG4, 0x67), // 270.833 kHz RX BW
                    (reg::MDMCFG3, 0x32),
                    (reg::MDMCFG2, 0x30), // ASK/OOK
                    (reg::MDMCFG1, 0x00),
                    (reg::MDMCFG0, 0x00),
                    (reg::MCSM0, 0x18),
                    (reg::FOCCFG, 0x18),
                    (reg::AGCCTRL2, 0xC7),
                    (reg::AGCCTRL1, 0x01),
                    (reg::AGCCTRL0, 0x40),
                    (reg::FREND1, 0xB6),
                    (reg::FREND0, 0x11),
                    (reg::FSCAL3, 0xE9),
                    (reg::FSCAL2, 0x2A),
                    (reg::FSCAL1, 0x00),
                    (reg::FSCAL0, 0x1F),
                    (reg::TEST2, 0x81),
                    (reg::TEST1, 0x35),
                    (reg::TEST0, 0x09),
                    (reg::PKTCTRL1, 0x00),
                    (reg::PKTCTRL0, 0x32),
                ],
                &[0x00, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
            ),
            ModulationProfile::Ook650Khz => (
                &[
                    (reg::FSCTRL1, 0x06),
                    (reg::FSCTRL0, 0x00),
                    (reg::MDMCFG4, 0x17), // 650 kHz RX BW
                    (reg::MDMCFG3, 0x32),
                    (reg::MDMCFG2, 0x30), // ASK/OOK
                    (reg::MDMCFG1, 0x00),
                    (reg::MDMCFG0, 0xF8),
                    (reg::MCSM0, 0x18),
                    (reg::FOCCFG, 0x18),
                    (reg::AGCCTRL2, 0x07),
                    (reg::AGCCTRL1, 0x00),
                    (reg::AGCCTRL0, 0x91),
                    (reg::FREND1, 0xB6),
                    (reg::FREND0, 0x11),
                    (reg::FSCAL3, 0xE9),
                    (reg::FSCAL2, 0x2A),
                    (reg::FSCAL1, 0x00),
                    (reg::FSCAL0, 0x1F),
                    (reg::TEST2, 0x81),
                    (reg::TEST1, 0x35),
                    (reg::TEST0, 0x09),
                    (reg::PKTCTRL1, 0x00),
                    (reg::PKTCTRL0, 0x32),
                ],
                &[0x00, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
            ),
            ModulationProfile::Fsk2Dev2_38Khz => (
                &[
                    (reg::PKTCTRL1, 0x04),
                    (reg::PKTCTRL0, 0x32),
                    (reg::FSCTRL1, 0x06),
                    (reg::FSCTRL0, 0x00),
                    (reg::MDMCFG4, 0x67), // 270.833 kHz RX BW
                    (reg::MDMCFG3, 0x83), // 4.79794 kBaud
                    (reg::MDMCFG2, 0x04), // 2-FSK
                    (reg::MDMCFG1, 0x02),
                    (reg::MDMCFG0, 0x00),
                    (reg::DEVIATN, 0x04), // 2.380371 kHz deviation
                    (reg::MCSM0, 0x18),
                    (reg::FOCCFG, 0x16),
                    (reg::AGCCTRL2, 0x07),
                    (reg::AGCCTRL1, 0x00),
                    (reg::AGCCTRL0, 0x91),
                    (reg::WORCTRL, 0xFB),
                    (reg::FREND1, 0x56),
                    (reg::FREND0, 0x10),
                    (reg::FSCAL3, 0xE9),
                    (reg::FSCAL2, 0x2A),
                    (reg::FSCAL1, 0x00),
                    (reg::FSCAL0, 0x1F),
                    (reg::TEST2, 0x81),
                    (reg::TEST1, 0x35),
                    (reg::TEST0, 0x09),
                ],
                &[0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
            ),
            ModulationProfile::Gfsk2Dev47_6Khz => (
                &[
                    (reg::PKTCTRL1, 0x04),
                    (reg::PKTCTRL0, 0x32),
                    (reg::FSCTRL1, 0x06),
                    (reg::FSCTRL0, 0x00),
                    (reg::MDMCFG4, 0x67), // 270.833 kHz RX BW
                    (reg::MDMCFG3, 0x83),
                    (reg::MDMCFG2, 0x14), // GFSK
                    (reg::MDMCFG1, 0x02),
                    (reg::MDMCFG0, 0x00),
                    (reg::DEVIATN, 0x47), // 47.60742 kHz deviation
                    (reg::MCSM0, 0x18),
                    (reg::FOCCFG, 0x16),
                    (reg::AGCCTRL2, 0x07),
                    (reg::AGCCTRL1, 0x00),
                    (reg::AGCCTRL0, 0x91),
                    (reg::WORCTRL, 0xFB),
                    (reg::FREND1, 0x56),
                    (reg::FREND0, 0x10),
                    (reg::FSCAL3, 0xE9),
                    (reg::FSCAL2, 0x2A),
                    (reg::FSCAL1, 0x00),
                    (reg::FSCAL0, 0x1F),
                    (reg::TEST2, 0x81),
                    (reg::TEST1, 0x35),
                    (reg::TEST0, 0x09),
                ],
                &[0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
            ),
        };
        for &(r, v) in cfg {
            self.write_reg(r, v).await?;
        }
        self.write_burst(reg::PATABLE, patable).await?;
        Ok(())
    }

    /// Single-lock fast tune + enter RX for Analyzer/Waterfall frequency sweeps.
    ///
    /// Relies on `MCSM0 = 0x18` (`FS_AUTOCAL = 01`: auto-calibrate on IDLE -> RX)
    /// to avoid two redundant manual `SCAL` calibrations and ~18 separate
    /// `SPI_TRANSACTION_GATE` locks per frequency bin.
    pub async fn tune_and_rx_fast(
        &mut self,
        freq_mhz: f64,
    ) -> Result<(), Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>>
    {
        let band = band_for_freq(freq_mhz).ok_or(Cc1101Error::InvalidFrequency)?;
        let freq_burst = fast_tune_freq_burst(freq_mhz).ok_or(Cc1101Error::InvalidFrequency)?;
        let (test0, fscal2, fsctrl0) = vco_cal_for_freq(freq_mhz);

        if self.current_band != Some(band) {
            let (sw1_hi, sw0_hi) = sw_pins_for_band(band);
            if sw1_hi {
                self.sw1.set_high();
            } else {
                self.sw1.set_low();
            }
            if sw0_hi {
                self.sw0.set_high();
            } else {
                self.sw0.set_low();
            }
            self.current_band = Some(band);
            Timer::after(Duration::from_millis(10)).await;
        }

        let _gate = SPI_TRANSACTION_GATE.lock().await;
        set_spi_freq_khz(self.spi_bus, self.spi_profile.khz)
            .await
            .map_err(|_| Cc1101Error::Config)?;
        self.spi.write(&[strobe::SIDLE]).await?;
        self.spi.write(&[reg::FSCTRL0 & 0x3F, fsctrl0]).await?;
        self.spi.write(&freq_burst).await?;
        self.spi.write(&[reg::TEST0 & 0x3F, test0]).await?;
        self.spi.write(&[reg::FSCAL2 & 0x3F, fscal2]).await?;
        self.spi.write(&[strobe::SFRX]).await?;
        self.spi.write(&[strobe::SRX]).await?;
        Ok(())
    }

    pub async fn enter_rx(
        &mut self,
    ) -> Result<(), Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>>
    {
        self.set_idle().await?;
        self.write_reg(reg::PKTCTRL0, 0x32).await?;
        self.write_reg(reg::IOCFG0, 0x0D).await?;
        self.strobe(strobe::SFRX).await?;
        self.strobe(strobe::SCAL).await?;
        self.wait_idle().await?;
        self.strobe(strobe::SRX).await?;
        Ok(())
    }

    pub async fn enter_tx(
        &mut self,
    ) -> Result<(), Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>>
    {
        self.set_idle().await?;
        self.write_reg(reg::PKTCTRL0, 0x32).await?;
        self.write_reg(reg::IOCFG0, 0x2D).await?;
        self.strobe(strobe::SFTX).await?;
        self.strobe(strobe::SCAL).await?;
        self.wait_idle().await?;
        self.strobe(strobe::STX).await?;
        Ok(())
    }

    /// Enters CC1101 ~0.2 uA hardware power-down (`SIDLE` 0x36 followed by `SPWD` 0x39) and parks
    /// antenna-switch control GPIOs (`SW1`/`SW0`) LOW so VDD3V3 sleep current is minimized.
    pub async fn sleep(
        &mut self,
    ) -> Result<(), Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>>
    {
        // Best-effort SIDLE + idle settle so a transient MARCSTATE timeout never skips SPWD.
        let _ = self.set_idle().await;
        let res = self.strobe(strobe::SPWD).await.map(|_| ());
        let (sw1_hi, sw0_hi) = sw_pins_for_sleep();
        if sw1_hi {
            self.sw1.set_high();
        } else {
            self.sw1.set_low();
        }
        if sw0_hi {
            self.sw0.set_high();
        } else {
            self.sw0.set_low();
        }
        self.current_band = None;
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn freq_register_synthesis() {
        assert_eq!(compute_freq_regs(315.0), (0x0C, 0x1D, 0x8A));
        assert_eq!(compute_freq_regs(433.92), (0x10, 0xB0, 0x71));
        assert_eq!(compute_freq_regs(868.35), (0x21, 0x65, 0xE8));
    }

    #[test]
    fn band_and_antenna_switch_selection() {
        assert_eq!(band_for_freq(315.0), Some(RfBand::Mhz315));
        assert_eq!(band_for_freq(433.92), Some(RfBand::Mhz433));
        assert_eq!(band_for_freq(868.35), Some(RfBand::Mhz868Or915));
        assert_eq!(band_for_freq(250.0), None);
        assert_eq!(band_for_freq(500.0), None);

        assert_eq!(sw_pins_for_band(RfBand::Mhz315), (true, false));
        assert_eq!(sw_pins_for_band(RfBand::Mhz433), (true, true));
        assert_eq!(sw_pins_for_band(RfBand::Mhz868Or915), (false, true));
        assert_eq!(sw_pins_for_sleep(), (false, false));

        assert_eq!(vco_cal_for_freq(315.0), (0x0B, 0x0A, 0x00));
        assert_eq!(vco_cal_for_freq(433.92), (0x09, 0x2A, 0x00));
        assert_eq!(vco_cal_for_freq(868.35), (0x09, 0x2A, 0x00));
    }

    #[test]
    fn iocfg2_register_and_gdo2_config_helpers() {
        assert_eq!(reg::IOCFG2, 0x00);
        assert_eq!(gdo_cfg::SYNC_WORD, 0x06);
        assert_eq!(gdo_cfg::CARRIER_SENSE, 0x0E);
        assert_eq!(gdo_cfg::HIGH_IMPEDANCE, 0x2E);

        assert_eq!(iocfg2_value(gdo_cfg::CARRIER_SENSE, false), 0x0E);
        assert_eq!(iocfg2_value(gdo_cfg::CARRIER_SENSE, true), 0x4E);
        assert_eq!(iocfg2_value(gdo_cfg::SYNC_WORD, false), 0x06);
        assert_eq!(iocfg2_value(gdo_cfg::SYNC_WORD, true), 0x46);
        // Upper reserved bits (7..6) in signal are masked cleanly before applying invert bit
        assert_eq!(iocfg2_value(0xFF, false), 0x3F);
        assert_eq!(iocfg2_value(0xFF, true), 0x7F);
    }

    #[test]
    fn fast_tune_freq_burst_encodes_contiguous_freq_regs() {
        assert_eq!(
            fast_tune_freq_burst(433.92),
            Some([reg::FREQ2 | WRITE_BURST, 0x10, 0xB0, 0x71])
        );
        assert_eq!(fast_tune_freq_burst(500.0), None);
    }

    #[test]
    fn analyzer_freq_table_and_peak_hold_tracking() {
        // Verify key ISM frequencies exist in the scan table and map to expected bars.
        assert!(ISM_SCAN_FREQS_MHZ.contains(&315.000));
        assert!(ISM_SCAN_FREQS_MHZ.contains(&433.920));
        assert!(ISM_SCAN_FREQS_MHZ.contains(&868.350));
        assert!(ISM_SCAN_FREQS_MHZ.contains(&915.000));
        assert_eq!(analyzer_bar_for_freq(315.000), 2);
        assert_eq!(analyzer_bar_for_freq(433.920), 4);
        assert_eq!(analyzer_bar_for_freq(868.350), 5);
        assert_eq!(analyzer_bar_for_freq(915.000), 6);

        let mut hold = AnalyzerPeakHold::new();
        assert!(!hold.locked);
        // Below threshold (-75 dBm) does not lock.
        hold.update(18, -80);
        assert!(!hold.locked);
        assert_eq!(hold.target_freq_mhz(18), 315.000);

        // Above threshold locks onto 433.920 MHz (index 36).
        hold.update(36, -52);
        assert!(hold.locked);
        assert_eq!(hold.hold_dbm, -52);
        assert_eq!(hold.target_freq_mhz(0), 433.920);

        // Weaker signal does not overwrite peak hold.
        hold.update(49, -65);
        assert_eq!(hold.hold_idx, 36);
        assert_eq!(hold.hold_dbm, -52);

        // Stronger signal updates peak hold to 868.350 MHz (index 49).
        hold.update(49, -41);
        assert_eq!(hold.hold_idx, 49);
        assert_eq!(hold.hold_dbm, -41);
        assert_eq!(hold.target_freq_mhz(0), 868.350);

        hold.reset();
        assert!(!hold.locked);
    }
}
