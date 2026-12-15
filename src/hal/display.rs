#[cfg(target_arch = "xtensa")]
use crate::hal::board::{
    DisplayDevice, SPI_FREQ_DISPLAY_KHZ, SPI_TRANSACTION_GATE, SharedSpiBus, SharedSpiDevice,
    set_spi_freq_khz,
};
#[cfg(target_arch = "xtensa")]
use embassy_time::{Duration, Timer};
#[cfg(target_arch = "xtensa")]
use embedded_graphics_core::{
    Pixel,
    draw_target::DrawTarget,
    geometry::{OriginDimensions, Size},
    pixelcolor::{Rgb565, raw::RawU16},
    prelude::*,
};
#[cfg(target_arch = "xtensa")]
use embedded_hal_async::spi::SpiDevice;
#[cfg(target_arch = "xtensa")]
use esp_hal::{
    gpio::Output,
    ledc::{LowSpeed, channel::{self as ledc_channel, ChannelHW as _}},
};

#[cfg_attr(not(target_arch = "xtensa"), allow(unused_imports))]
pub use crate::boards::active::{SCREEN_HEIGHT, SCREEN_WIDTH, STRIP_HEIGHT};
#[cfg(target_arch = "xtensa")]
use crate::boards::active::{DISPLAY_X_OFFSET as X_OFFSET, DISPLAY_Y_OFFSET as Y_OFFSET};
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const STRIP_BUF_BYTES: usize = SCREEN_WIDTH as usize * STRIP_HEIGHT as usize * 2;

/// Landscape screen orientation (`0°` normal or `180°` flipped).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenRotation {
    Deg0,
    Deg180,
}

impl ScreenRotation {
    pub const fn degrees(self) -> u16 {
        match self {
            Self::Deg0 => 0,
            Self::Deg180 => 180,
        }
    }

    pub const fn from_degrees(deg: u16) -> Option<Self> {
        match deg {
            0 => Some(Self::Deg0),
            180 => Some(Self::Deg180),
            _ => None,
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Deg0 => Self::Deg180,
            Self::Deg180 => Self::Deg0,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Deg0 => "0 deg",
            Self::Deg180 => "180 deg",
        }
    }

    /// ST7789 `MADCTL (0x36)` value: `0xA0` (`MY|MV`) for 0°, `0x60` (`MX|MV`) for 180°.
    pub const fn madctl_byte(self) -> u8 {
        match self {
            Self::Deg0 => 0xA0,
            Self::Deg180 => 0x60,
        }
    }
}

/// Discrete display backlight brightness levels mapped with a gamma ~2.2 curve (8-bit LEDC PWM).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayBrightness {
    Pct20,
    Pct40,
    Pct60,
    Pct80,
    Pct100,
}

#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
impl DisplayBrightness {
    pub const fn pct(self) -> u8 {
        match self {
            Self::Pct20 => 20,
            Self::Pct40 => 40,
            Self::Pct60 => 60,
            Self::Pct80 => 80,
            Self::Pct100 => 100,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Pct20 => "20%",
            Self::Pct40 => "40%",
            Self::Pct60 => "60%",
            Self::Pct80 => "80%",
            Self::Pct100 => "100%",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Pct20 => Self::Pct40,
            Self::Pct40 => Self::Pct60,
            Self::Pct60 => Self::Pct80,
            Self::Pct80 => Self::Pct100,
            Self::Pct100 => Self::Pct20,
        }
    }

    pub const fn from_pct(pct: u8) -> Option<Self> {
        match pct {
            20 => Some(Self::Pct20),
            40 => Some(Self::Pct40),
            60 => Some(Self::Pct60),
            80 => Some(Self::Pct80),
            100 => Some(Self::Pct100),
            _ => None,
        }
    }

    /// Gamma ~2.2 8-bit PWM duty (0..=255) with a legible 40/255 floor matching Bruce `pwm_min=40`.
    pub const fn gamma_duty_8bit(self) -> u32 {
        match self {
            Self::Pct20 => 40,
            Self::Pct40 => 72,
            Self::Pct60 => 118,
            Self::Pct80 => 178,
            Self::Pct100 => 255,
        }
    }
}

#[cfg(target_arch = "xtensa")]
const IDLE_DIM_DUTY_8BIT: u32 = 18;

#[cfg(target_arch = "xtensa")]
mod cmd {
    pub const SWRESET: u8 = 0x01;
    pub const SLPIN: u8 = 0x10;
    pub const SLPOUT: u8 = 0x11;
    pub const NORON: u8 = 0x13;
    pub const INVON: u8 = 0x21;
    pub const DISPON: u8 = 0x29;
    pub const CASET: u8 = 0x2A;
    pub const RASET: u8 = 0x2B;
    pub const RAMWR: u8 = 0x2C;
    pub const MADCTL: u8 = 0x36;
    pub const COLMOD: u8 = 0x3A;
}

#[cfg(target_arch = "xtensa")]
pub struct St7789 {
    spi: SharedSpiDevice,
    spi_bus: &'static SharedSpiBus,
    dc: Output<'static>,
    bl: ledc_channel::Channel<'static, LowSpeed>,
    strip_y: u16,
    strip_buf: &'static mut [u8; STRIP_BUF_BYTES],
}

#[cfg(target_arch = "xtensa")]
impl St7789 {
    pub fn new(dev: DisplayDevice, strip_buf: &'static mut [u8; STRIP_BUF_BYTES]) -> Self {
        Self {
            spi: dev.spi,
            spi_bus: dev.spi_bus,
            dc: dev.dc,
            bl: dev.bl,
            strip_y: 0,
            strip_buf,
        }
    }

    pub async fn set_rotation(&mut self, rotation: ScreenRotation) {
        let _gate = SPI_TRANSACTION_GATE.lock().await;
        if set_spi_freq_khz(self.spi_bus, SPI_FREQ_DISPLAY_KHZ)
            .await
            .is_err()
        {
            return;
        }
        let _ = self
            .write_cmd_data_locked(cmd::MADCTL, &[rotation.madctl_byte()])
            .await;
    }

    pub fn set_brightness(&mut self, level: DisplayBrightness) {
        self.bl.set_duty_hw(level.gamma_duty_8bit());
    }

    pub fn set_backlight_dim(&mut self) {
        self.bl.set_duty_hw(IDLE_DIM_DUTY_8BIT);
    }

    pub fn set_backlight_off(&mut self) {
        self.bl.set_duty_hw(0);
    }

    pub async fn init(&mut self) {
        self.set_backlight_off();
        let _ = self.write_cmd(cmd::SWRESET).await;
        Timer::after(Duration::from_millis(150)).await;

        let _ = self.write_cmd(cmd::SLPOUT).await;
        Timer::after(Duration::from_millis(120)).await;

        {
            let _gate = SPI_TRANSACTION_GATE.lock().await;
            if set_spi_freq_khz(self.spi_bus, SPI_FREQ_DISPLAY_KHZ)
                .await
                .is_ok()
            {
                let _ = self.write_cmd_locked(cmd::NORON).await;
                let _ = self.write_cmd_data_locked(cmd::MADCTL, &[0xA0]).await;
                let _ = self.write_cmd_data_locked(cmd::COLMOD, &[0x55]).await;
            }
        }
        Timer::after(Duration::from_millis(10)).await;

        {
            let _gate = SPI_TRANSACTION_GATE.lock().await;
            if set_spi_freq_khz(self.spi_bus, SPI_FREQ_DISPLAY_KHZ)
                .await
                .is_ok()
            {
                let _ = self.write_cmd_locked(cmd::INVON).await;
                let _ = self
                    .set_window_locked(0, 0, SCREEN_WIDTH - 1, SCREEN_HEIGHT - 1)
                    .await;
            }
        }
        Timer::after(Duration::from_millis(120)).await;

        let _ = self.write_cmd(cmd::DISPON).await;
        Timer::after(Duration::from_millis(120)).await;
    }

    /// Re-initializes ST7789 registers and orientation after I2S Speaker `WS` toggled `GPIO40` (`TFT_RST`).
    pub async fn reinit_after_gpio40(
        &mut self,
        rotation: ScreenRotation,
        brightness: DisplayBrightness,
    ) {
        let _ = self.write_cmd(cmd::SWRESET).await;
        Timer::after(Duration::from_millis(120)).await;

        let _ = self.write_cmd(cmd::SLPOUT).await;
        Timer::after(Duration::from_millis(120)).await;

        {
            let _gate = SPI_TRANSACTION_GATE.lock().await;
            if set_spi_freq_khz(self.spi_bus, SPI_FREQ_DISPLAY_KHZ)
                .await
                .is_ok()
            {
                let _ = self.write_cmd_locked(cmd::NORON).await;
                let _ = self
                    .write_cmd_data_locked(cmd::MADCTL, &[rotation.madctl_byte()])
                    .await;
                let _ = self.write_cmd_data_locked(cmd::COLMOD, &[0x55]).await;
            }
        }
        Timer::after(Duration::from_millis(10)).await;

        {
            let _gate = SPI_TRANSACTION_GATE.lock().await;
            if set_spi_freq_khz(self.spi_bus, SPI_FREQ_DISPLAY_KHZ)
                .await
                .is_ok()
            {
                let _ = self.write_cmd_locked(cmd::INVON).await;
                let _ = self
                    .set_window_locked(0, 0, SCREEN_WIDTH - 1, SCREEN_HEIGHT - 1)
                    .await;
            }
        }
        Timer::after(Duration::from_millis(60)).await;

        let _ = self.write_cmd(cmd::DISPON).await;
        Timer::after(Duration::from_millis(60)).await;
        self.set_brightness(brightness);
    }

    pub async fn sleep(&mut self) {
        self.set_backlight_off();
        let _ = self.write_cmd(cmd::SLPIN).await;
        Timer::after(Duration::from_millis(120)).await;
    }

    pub fn begin_strip(&mut self, y_start: u16, bg: Rgb565) {
        self.strip_y = y_start;
        let raw_u16 = RawU16::from(bg).into_inner();
        if raw_u16 == 0 {
            self.strip_buf.fill(0);
        } else {
            let raw = raw_u16.to_be_bytes();
            if raw[0] == raw[1] {
                self.strip_buf.fill(raw[0]);
            } else {
                for px in self.strip_buf.chunks_exact_mut(2) {
                    px[0] = raw[0];
                    px[1] = raw[1];
                }
            }
        }
    }

    pub async fn flush_strip(&mut self) -> Result<(), ()> {
        let y0 = self.strip_y.min(SCREEN_HEIGHT.saturating_sub(1));
        let rows = STRIP_HEIGHT.min(SCREEN_HEIGHT.saturating_sub(y0));
        if rows == 0 {
            return Ok(());
        }

        let _gate = SPI_TRANSACTION_GATE.lock().await;
        if crate::sys::bus::AUDIO_SPEAKER_ACTIVE.load(core::sync::atomic::Ordering::Acquire) {
            return Err(());
        }
        set_spi_freq_khz(self.spi_bus, SPI_FREQ_DISPLAY_KHZ)
            .await
            .map_err(|_| ())?;
        self.set_window_locked(0, y0, SCREEN_WIDTH - 1, y0 + rows - 1)
            .await?;

        let byte_len = SCREEN_WIDTH as usize * rows as usize * 2;
        self.write_cmd_locked(cmd::RAMWR).await?;
        self.dc.set_high();
        self.spi
            .write(&self.strip_buf[..byte_len])
            .await
            .map_err(|_| ())
    }

    async fn set_window_locked(&mut self, x0: u16, y0: u16, x1: u16, y1: u16) -> Result<(), ()> {
        let cx0 = X_OFFSET + x0;
        let cx1 = X_OFFSET + x1;
        let ry0 = Y_OFFSET + y0;
        let ry1 = Y_OFFSET + y1;

        self.write_cmd_data_locked(
            cmd::CASET,
            &[
                (cx0 >> 8) as u8,
                (cx0 & 0xFF) as u8,
                (cx1 >> 8) as u8,
                (cx1 & 0xFF) as u8,
            ],
        )
        .await?;
        self.write_cmd_data_locked(
            cmd::RASET,
            &[
                (ry0 >> 8) as u8,
                (ry0 & 0xFF) as u8,
                (ry1 >> 8) as u8,
                (ry1 & 0xFF) as u8,
            ],
        )
        .await
    }

    async fn write_cmd(&mut self, c: u8) -> Result<(), ()> {
        let _gate = SPI_TRANSACTION_GATE.lock().await;
        if crate::sys::bus::AUDIO_SPEAKER_ACTIVE.load(core::sync::atomic::Ordering::Acquire) {
            return Err(());
        }
        set_spi_freq_khz(self.spi_bus, SPI_FREQ_DISPLAY_KHZ)
            .await
            .map_err(|_| ())?;
        self.write_cmd_locked(c).await
    }

    async fn write_cmd_locked(&mut self, c: u8) -> Result<(), ()> {
        self.dc.set_low();
        self.spi.write(&[c]).await.map_err(|_| ())
    }

    async fn write_cmd_data_locked(&mut self, c: u8, data: &[u8]) -> Result<(), ()> {
        self.dc.set_low();
        self.spi.write(&[c]).await.map_err(|_| ())?;
        if !data.is_empty() {
            self.dc.set_high();
            self.spi.write(data).await.map_err(|_| ())?;
        }
        Ok(())
    }
}

#[cfg(target_arch = "xtensa")]
impl OriginDimensions for St7789 {
    fn size(&self) -> Size {
        Size::new(SCREEN_WIDTH as u32, SCREEN_HEIGHT as u32)
    }
}

#[cfg(target_arch = "xtensa")]
impl DrawTarget for St7789 {
    type Color = Rgb565;
    type Error = core::convert::Infallible;

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Pixel<Self::Color>>,
    {
        let y_min = self.strip_y as i32;
        let y_max = y_min + STRIP_HEIGHT as i32;

        for Pixel(coord, color) in pixels {
            if coord.x < 0 || coord.x >= SCREEN_WIDTH as i32 {
                continue;
            }
            if coord.y < y_min || coord.y >= y_max {
                continue;
            }
            let local_y = (coord.y - y_min) as usize;
            let idx = (local_y * SCREEN_WIDTH as usize + coord.x as usize) * 2;
            let raw = RawU16::from(color).into_inner().to_be_bytes();
            self.strip_buf[idx] = raw[0];
            self.strip_buf[idx + 1] = raw[1];
        }
        Ok(())
    }
}
