use crate::board::{PN532_I2C_ADDR, Pn532Device, SharedI2cDevice};
use embassy_time::{Duration, Timer};
use embedded_hal_async::i2c::I2c as AsyncI2c;
use esp_hal::gpio::{Input, Output};
use heapless::Vec;

const PN532_PREAMBLE: u8 = 0x00;
const PN532_STARTCODE1: u8 = 0x00;
const PN532_STARTCODE2: u8 = 0xFF;
const PN532_POSTAMBLE: u8 = 0x00;
const PN532_HOSTTOPN532: u8 = 0xD4;
const PN532_PN532TOHOST: u8 = 0xD5;

const CMD_GETFIRMWAREVERSION: u8 = 0x02;
const CMD_SAMCONFIGURATION: u8 = 0x14;
const CMD_INLISTPASSIVETARGET: u8 = 0x4A;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FirmwareVersion {
    pub ic: u8,
    pub ver: u8,
    pub rev: u8,
    pub support: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Iso14443aTag {
    pub atqa: [u8; 2],
    pub sak: u8,
    pub uid: Vec<u8, 10>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pn532Error<E> {
    I2c(E),
    Timeout,
    Nack,
    InvalidFrame,
}

impl<E> From<E> for Pn532Error<E> {
    fn from(err: E) -> Self {
        Self::I2c(err)
    }
}

pub struct Pn532 {
    i2c: SharedI2cDevice,
    irq: Input<'static>,
    rst: Output<'static>,
}

impl Pn532 {
    pub fn new(dev: Pn532Device) -> Self {
        Self {
            i2c: dev.i2c,
            irq: dev.irq,
            rst: dev.rst,
        }
    }

    pub async fn reset(&mut self) {
        self.rst.set_low();
        Timer::after(Duration::from_millis(10)).await;
        self.rst.set_high();
        Timer::after(Duration::from_millis(50)).await;
    }

    pub async fn get_firmware_version(
        &mut self,
    ) -> Result<FirmwareVersion, Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>> {
        let mut resp = [0u8; 16];
        let len = self.command(&[CMD_GETFIRMWAREVERSION], &mut resp, 50).await?;
        if len < 4 {
            return Err(Pn532Error::InvalidFrame);
        }
        Ok(FirmwareVersion {
            ic: resp[0],
            ver: resp[1],
            rev: resp[2],
            support: resp[3],
        })
    }

    pub async fn sam_configuration(
        &mut self,
    ) -> Result<(), Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>> {
        let mut resp = [0u8; 8];
        let _ = self
            .command(&[CMD_SAMCONFIGURATION, 0x01, 0x14, 0x01], &mut resp, 50)
            .await?;
        Ok(())
    }

    pub async fn in_list_passive_target(
        &mut self,
    ) -> Result<Option<Iso14443aTag>, Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>> {
        let mut resp = [0u8; 32];
        let len = self
            .command(&[CMD_INLISTPASSIVETARGET, 0x01, 0x00], &mut resp, 150)
            .await?;
        if len == 0 || resp[0] == 0 {
            return Ok(None);
        }
        if len < 7 {
            return Err(Pn532Error::InvalidFrame);
        }
        let atqa = [resp[2], resp[3]];
        let sak = resp[4];
        let uid_len = (resp[5] as usize).min(10);
        if len < 6 + uid_len {
            return Err(Pn532Error::InvalidFrame);
        }
        let mut uid = Vec::new();
        let _ = uid.extend_from_slice(&resp[6..6 + uid_len]);
        Ok(Some(Iso14443aTag { atqa, sak, uid }))
    }

    async fn command(
        &mut self,
        payload: &[u8],
        out: &mut [u8],
        timeout_ms: u32,
    ) -> Result<usize, Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>> {
        self.write_frame(payload).await?;
        self.wait_ready(timeout_ms).await?;
        self.read_ack().await?;
        self.wait_ready(timeout_ms).await?;
        self.read_response(payload[0], out).await
    }

    async fn write_frame(
        &mut self,
        payload: &[u8],
    ) -> Result<(), Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>> {
        let mut frame: Vec<u8, 64> = Vec::new();
        let len = (payload.len() + 1) as u8;
        let lcs = (!len).wrapping_add(1);

        let _ = frame.push(PN532_PREAMBLE);
        let _ = frame.push(PN532_STARTCODE1);
        let _ = frame.push(PN532_STARTCODE2);
        let _ = frame.push(len);
        let _ = frame.push(lcs);
        let _ = frame.push(PN532_HOSTTOPN532);

        let mut sum = PN532_HOSTTOPN532;
        for &b in payload {
            let _ = frame.push(b);
            sum = sum.wrapping_add(b);
        }
        let dcs = (!sum).wrapping_add(1);
        let _ = frame.push(dcs);
        let _ = frame.push(PN532_POSTAMBLE);

        self.i2c.write(PN532_I2C_ADDR, &frame).await?;
        Ok(())
    }

    async fn wait_ready(
        &mut self,
        timeout_ms: u32,
    ) -> Result<(), Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>> {
        let mut elapsed = 0u32;
        let mut status = [0u8; 1];
        while elapsed < timeout_ms {
            if self.irq.is_low() {
                return Ok(());
            }
            if self.i2c.read(PN532_I2C_ADDR, &mut status).await.is_ok() && status[0] == 0x01 {
                return Ok(());
            }
            Timer::after(Duration::from_millis(2)).await;
            elapsed += 2;
        }
        Err(Pn532Error::Timeout)
    }

    async fn read_ack(
        &mut self,
    ) -> Result<(), Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>> {
        let mut buf = [0u8; 7];
        self.i2c.read(PN532_I2C_ADDR, &mut buf).await?;
        if buf[1..7] != [0x00, 0x00, 0xFF, 0x00, 0xFF, 0x00] {
            return Err(Pn532Error::Nack);
        }
        Ok(())
    }

    async fn read_response(
        &mut self,
        expected_cmd: u8,
        out: &mut [u8],
    ) -> Result<usize, Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>> {
        let mut buf = [0u8; 48];
        self.i2c.read(PN532_I2C_ADDR, &mut buf).await?;
        if buf[1] != 0x00 || buf[2] != 0x00 || buf[3] != 0xFF {
            return Err(Pn532Error::InvalidFrame);
        }
        let len = buf[4] as usize;
        let lcs = buf[5];
        if (len as u8).wrapping_add(lcs) != 0 || len < 2 || 6 + len > buf.len() {
            return Err(Pn532Error::InvalidFrame);
        }
        if buf[6] != PN532_PN532TOHOST || buf[7] != expected_cmd + 1 {
            return Err(Pn532Error::InvalidFrame);
        }
        let data_len = len - 2;
        let copy_len = data_len.min(out.len());
        out[..copy_len].copy_from_slice(&buf[8..8 + copy_len]);
        Ok(copy_len)
    }
}
