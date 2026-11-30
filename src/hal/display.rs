use crate::hal::board::{
    DisplayDevice, SPI_FREQ_DISPLAY_KHZ, SPI_TRANSACTION_GATE, SharedSpiBus, SharedSpiDevice,
    set_spi_freq_khz,
};
use embassy_time::{Duration, Timer};
use embedded_graphics_core::{
    Pixel,
    draw_target::DrawTarget,
    geometry::{OriginDimensions, Size},
    pixelcolor::{Rgb565, raw::RawU16},
    prelude::*,
};
use embedded_hal_async::spi::SpiDevice;
use esp_hal::gpio::Output;

pub const SCREEN_WIDTH: u16 = 320;
pub const SCREEN_HEIGHT: u16 = 170;
pub const STRIP_HEIGHT: u16 = 10;
pub const STRIP_BUF_BYTES: usize = SCREEN_WIDTH as usize * STRIP_HEIGHT as usize * 2;
const X_OFFSET: u16 = 0;
const Y_OFFSET: u16 = 35;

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

pub struct St7789 {
    spi: SharedSpiDevice,
    spi_bus: &'static SharedSpiBus,
    dc: Output<'static>,
    bl: Output<'static>,
    strip_y: u16,
    strip_buf: &'static mut [u8; STRIP_BUF_BYTES],
}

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

    pub async fn init(&mut self) {
        self.write_cmd(cmd::SWRESET).await;
        Timer::after(Duration::from_millis(150)).await;

        self.write_cmd(cmd::SLPOUT).await;
        Timer::after(Duration::from_millis(120)).await;

        {
            let _gate = SPI_TRANSACTION_GATE.lock().await;
            set_spi_freq_khz(self.spi_bus, SPI_FREQ_DISPLAY_KHZ).await;
            self.write_cmd_locked(cmd::NORON).await;
            self.write_cmd_data_locked(cmd::MADCTL, &[0xA0]).await;
            self.write_cmd_data_locked(cmd::COLMOD, &[0x55]).await;
        }
        Timer::after(Duration::from_millis(10)).await;

        {
            let _gate = SPI_TRANSACTION_GATE.lock().await;
            set_spi_freq_khz(self.spi_bus, SPI_FREQ_DISPLAY_KHZ).await;
            self.write_cmd_locked(cmd::INVON).await;
            self.set_window_locked(0, 0, SCREEN_WIDTH - 1, SCREEN_HEIGHT - 1)
                .await;
        }
        Timer::after(Duration::from_millis(120)).await;

        self.write_cmd(cmd::DISPON).await;
        Timer::after(Duration::from_millis(120)).await;

        self.bl.set_high();
    }

    pub async fn sleep(&mut self) {
        self.bl.set_low();
        self.write_cmd(cmd::SLPIN).await;
        Timer::after(Duration::from_millis(120)).await;
    }

    pub fn begin_strip(&mut self, y_start: u16, bg: Rgb565) {
        self.strip_y = y_start;
        let raw = RawU16::from(bg).into_inner().to_be_bytes();
        for px in self.strip_buf.chunks_exact_mut(2) {
            px[0] = raw[0];
            px[1] = raw[1];
        }
    }

    pub async fn flush_strip(&mut self) {
        let y0 = self.strip_y.min(SCREEN_HEIGHT.saturating_sub(1));
        let rows = STRIP_HEIGHT.min(SCREEN_HEIGHT.saturating_sub(y0));
        if rows == 0 {
            return;
        }

        let _gate = SPI_TRANSACTION_GATE.lock().await;
        set_spi_freq_khz(self.spi_bus, SPI_FREQ_DISPLAY_KHZ).await;
        self.set_window_locked(0, y0, SCREEN_WIDTH - 1, y0 + rows - 1)
            .await;

        let byte_len = SCREEN_WIDTH as usize * rows as usize * 2;
        self.write_cmd_locked(cmd::RAMWR).await;
        self.dc.set_high();
        let _ = self.spi.write(&self.strip_buf[..byte_len]).await;
    }

    async fn set_window_locked(&mut self, x0: u16, y0: u16, x1: u16, y1: u16) {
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
        .await;
        self.write_cmd_data_locked(
            cmd::RASET,
            &[
                (ry0 >> 8) as u8,
                (ry0 & 0xFF) as u8,
                (ry1 >> 8) as u8,
                (ry1 & 0xFF) as u8,
            ],
        )
        .await;
    }

    async fn write_cmd(&mut self, c: u8) {
        let _gate = SPI_TRANSACTION_GATE.lock().await;
        set_spi_freq_khz(self.spi_bus, SPI_FREQ_DISPLAY_KHZ).await;
        self.write_cmd_locked(c).await;
    }

    async fn write_cmd_locked(&mut self, c: u8) {
        self.dc.set_low();
        let _ = self.spi.write(&[c]).await;
    }

    async fn write_cmd_data_locked(&mut self, c: u8, data: &[u8]) {
        self.dc.set_low();
        let _ = self.spi.write(&[c]).await;
        if !data.is_empty() {
            self.dc.set_high();
            let _ = self.spi.write(data).await;
        }
    }
}

impl OriginDimensions for St7789 {
    fn size(&self) -> Size {
        Size::new(SCREEN_WIDTH as u32, SCREEN_HEIGHT as u32)
    }
}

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
