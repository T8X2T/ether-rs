use crate::board::{Cc1101Device, RfBand, SharedSpiDevice};
use embassy_time::{Duration, Timer};
use embedded_hal_async::spi::{Operation, SpiDevice};
use esp_hal::gpio::{Input, Output};

const XOSC_MHZ: f64 = 26.0;

pub mod reg {
    pub const IOCFG2: u8 = 0x00;
    pub const IOCFG0: u8 = 0x02;
    pub const FIFOTHR: u8 = 0x03;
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
    pub const PATABLE: u8 = 0x3E;
}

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

const READ_SINGLE: u8 = 0x80;
const READ_BURST: u8 = 0xC0;
const WRITE_BURST: u8 = 0x40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModulationProfile {
    Ook650Khz,
    TwoFsk,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cc1101Error<E> {
    Spi(E),
    InvalidFrequency,
    Timeout,
}

impl<E> From<E> for Cc1101Error<E> {
    fn from(err: E) -> Self {
        Self::Spi(err)
    }
}

pub struct Cc1101 {
    spi: SharedSpiDevice,
    gdo2: Input<'static>,
    sw1: Output<'static>,
    sw0: Output<'static>,
    current_band: Option<RfBand>,
}

unsafe impl Send for Cc1101 {}

impl Cc1101 {
    pub fn from_board(dev: Cc1101Device) -> (Self, esp_hal::peripherals::GPIO3<'static>) {
        let driver = Self {
            spi: dev.spi,
            gdo2: dev.gdo2,
            sw1: dev.sw1,
            sw0: dev.sw0,
            current_band: None,
        };
        (driver, dev.gdo0_pin)
    }

    pub async fn reset(&mut self) -> Result<(), Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>> {
        self.strobe(strobe::SRES).await?;
        Timer::after(Duration::from_millis(2)).await;
        self.wait_idle().await
    }

    pub async fn strobe(&mut self, cmd: u8) -> Result<u8, Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>> {
        let mut buf = [cmd];
        self.spi.transfer_in_place(&mut buf).await?;
        Ok(buf[0])
    }

    pub async fn write_reg(&mut self, addr: u8, val: u8) -> Result<(), Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>> {
        let buf = [addr & 0x3F, val];
        self.spi.write(&buf).await?;
        Ok(())
    }

    pub async fn read_reg(&mut self, addr: u8) -> Result<u8, Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>> {
        let mut rx = [0u8; 1];
        let tx = [addr | READ_SINGLE];
        self.spi
            .transaction(&mut [Operation::Write(&tx), Operation::Read(&mut rx)])
            .await?;
        Ok(rx[0])
    }

    pub async fn read_status(&mut self, addr: u8) -> Result<u8, Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>> {
        let mut rx = [0u8; 1];
        let tx = [addr | READ_BURST];
        self.spi
            .transaction(&mut [Operation::Write(&tx), Operation::Read(&mut rx)])
            .await?;
        Ok(rx[0])
    }

    pub async fn write_burst(&mut self, addr: u8, data: &[u8]) -> Result<(), Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>> {
        let header = [addr | WRITE_BURST];
        self.spi
            .transaction(&mut [Operation::Write(&header), Operation::Write(data)])
            .await?;
        Ok(())
    }

    pub async fn read_part_version(&mut self) -> Result<(u8, u8), Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>> {
        let part = self.read_status(reg::PARTNUM).await?;
        let ver = self.read_status(reg::VERSION).await?;
        Ok((part, ver))
    }

    pub async fn marcstate(&mut self) -> Result<u8, Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>> {
        Ok(self.read_status(reg::MARCSTATE).await? & 0x1F)
    }

    pub async fn wait_idle(&mut self) -> Result<(), Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>> {
        for _ in 0..20 {
            if self.marcstate().await? == 0x01 {
                return Ok(());
            }
            Timer::after(Duration::from_millis(1)).await;
        }
        Err(Cc1101Error::Timeout)
    }

    pub async fn set_idle(&mut self) -> Result<(), Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>> {
        self.strobe(strobe::SIDLE).await?;
        self.wait_idle().await
    }

    pub async fn rssi_dbm(&mut self) -> Result<i16, Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>> {
        let raw = self.read_status(reg::RSSI).await?;
        let signed = raw as i8 as i16;
        Ok((signed / 2) - 74)
    }

    pub fn gdo2_is_high(&self) -> bool {
        self.gdo2.is_high()
    }

    pub async fn set_frequency_mhz(&mut self, freq_mhz: f64) -> Result<(), Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>> {
        let band = if (300.0..=348.0).contains(&freq_mhz) {
            RfBand::Mhz315
        } else if (387.0..=464.0).contains(&freq_mhz) {
            RfBand::Mhz433
        } else if (779.0..=928.0).contains(&freq_mhz) {
            RfBand::Mhz868Or915
        } else {
            return Err(Cc1101Error::InvalidFrequency);
        };

        if self.current_band != Some(band) {
            match band {
                RfBand::Mhz315 => {
                    self.sw1.set_high();
                    self.sw0.set_low();
                }
                RfBand::Mhz433 => {
                    self.sw1.set_high();
                    self.sw0.set_high();
                }
                RfBand::Mhz868Or915 => {
                    self.sw1.set_low();
                    self.sw0.set_high();
                }
            }
            self.current_band = Some(band);
            Timer::after(Duration::from_millis(10)).await;
        }

        self.set_idle().await?;
        let freq_word = ((freq_mhz * 65536.0) / XOSC_MHZ) as u32;
        self.write_reg(reg::FREQ2, ((freq_word >> 16) & 0xFF) as u8).await?;
        self.write_reg(reg::FREQ1, ((freq_word >> 8) & 0xFF) as u8).await?;
        self.write_reg(reg::FREQ0, (freq_word & 0xFF) as u8).await?;
        Ok(())
    }

    pub async fn configure_profile(&mut self, profile: ModulationProfile) -> Result<(), Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>> {
        self.set_idle().await?;
        match profile {
            ModulationProfile::Ook650Khz => {
                // Async serial mode (PKTCTRL0=0x32), 650 kHz RX BW (MDMCFG4=0x17), ASK/OOK (MDMCFG2=0x30)
                let cfg: &[(u8, u8)] = &[
                    (reg::FSCTRL1, 0x06),
                    (reg::FSCTRL0, 0x00),
                    (reg::MDMCFG4, 0x17),
                    (reg::MDMCFG3, 0x32),
                    (reg::MDMCFG2, 0x30),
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
                ];
                for &(r, v) in cfg {
                    self.write_reg(r, v).await?;
                }
                self.write_burst(reg::PATABLE, &[0x00, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00])
                    .await?;
            }
            ModulationProfile::TwoFsk => {
                // Async serial mode (PKTCTRL0=0x32), 2-FSK (MDMCFG2=0x00)
                let cfg: &[(u8, u8)] = &[
                    (reg::FSCTRL1, 0x06),
                    (reg::FSCTRL0, 0x00),
                    (reg::MDMCFG4, 0xCA),
                    (reg::MDMCFG3, 0x83),
                    (reg::MDMCFG2, 0x00),
                    (reg::MDMCFG1, 0x22),
                    (reg::MDMCFG0, 0xF8),
                    (reg::DEVIATN, 0x35),
                    (reg::MCSM0, 0x18),
                    (reg::FOCCFG, 0x16),
                    (reg::AGCCTRL2, 0x43),
                    (reg::AGCCTRL1, 0x40),
                    (reg::AGCCTRL0, 0x91),
                    (reg::FREND1, 0x56),
                    (reg::FREND0, 0x10),
                    (reg::FSCAL3, 0xE9),
                    (reg::FSCAL2, 0x2A),
                    (reg::FSCAL1, 0x00),
                    (reg::FSCAL0, 0x1F),
                    (reg::TEST2, 0x81),
                    (reg::TEST1, 0x35),
                    (reg::TEST0, 0x09),
                    (reg::PKTCTRL1, 0x00),
                    (reg::PKTCTRL0, 0x32),
                ];
                for &(r, v) in cfg {
                    self.write_reg(r, v).await?;
                }
                self.write_burst(reg::PATABLE, &[0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00])
                    .await?;
            }
        }
        Ok(())
    }

    pub async fn enter_rx(&mut self) -> Result<(), Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>> {
        self.set_idle().await?;
        self.write_reg(reg::PKTCTRL0, 0x32).await?;
        self.write_reg(reg::IOCFG0, 0x0D).await?;
        self.strobe(strobe::SFRX).await?;
        self.strobe(strobe::SCAL).await?;
        self.wait_idle().await?;
        self.strobe(strobe::SRX).await?;
        Ok(())
    }

    pub async fn enter_tx(&mut self) -> Result<(), Cc1101Error<<SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error>> {
        self.set_idle().await?;
        self.write_reg(reg::PKTCTRL0, 0x32).await?;
        self.write_reg(reg::IOCFG0, 0x2D).await?;
        self.strobe(strobe::SFTX).await?;
        self.strobe(strobe::SCAL).await?;
        self.wait_idle().await?;
        self.strobe(strobe::STX).await?;
        Ok(())
    }
}
