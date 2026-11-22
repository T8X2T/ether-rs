use crate::board::{DisplayDevice, SharedSpiDevice};
use embassy_time::{Duration, Timer};
use embedded_graphics_core::{
    Pixel,
    draw_target::DrawTarget,
    geometry::{OriginDimensions, Size},
    pixelcolor::{Rgb565, raw::RawU16},
    prelude::*,
};
use embedded_hal_async::spi::SpiDevice;
use esp_hal::{
    gpio::Output,
    ledc::{
        LSGlobalClkSource, Ledc, LowSpeed,
        channel::{self, Channel as LedcChannel, ChannelIFace},
        timer::{self, Timer as LedcTimer, TimerIFace},
    },
    time::Rate,
};
use static_cell::StaticCell;

pub const SCREEN_WIDTH: u16 = 320;
pub const SCREEN_HEIGHT: u16 = 170;
pub const STRIP_HEIGHT: u16 = 10;
const X_OFFSET: u16 = 0;
const Y_OFFSET: u16 = 35;

static LEDC_TIMER: StaticCell<LedcTimer<'static, LowSpeed>> = StaticCell::new();

mod cmd {
    pub const SWRESET: u8 = 0x01;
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
    dc: Output<'static>,
    rst: Output<'static>,
    bl_ch: LedcChannel<'static, LowSpeed>,
    strip_y: u16,
    strip_buf: [u8; SCREEN_WIDTH as usize * STRIP_HEIGHT as usize * 2],
}

impl St7789 {
    pub fn new(dev: DisplayDevice) -> Self {
        let mut ledc = Ledc::new(dev.ledc);
        ledc.set_global_slow_clock(LSGlobalClkSource::APBClk);

        let mut timer = ledc.timer::<LowSpeed>(timer::Number::Timer0);
        timer
            .configure(timer::config::Config {
                duty: timer::config::Duty::Duty8Bit,
                clock_source: timer::LSClockSource::APBClk,
                frequency: Rate::from_khz(1),
            })
            .expect("LEDC timer config");
        let timer_ref = LEDC_TIMER.init(timer);

        let mut bl_ch = ledc.channel(channel::Number::Channel0, dev.bl);
        bl_ch
            .configure(channel::config::Config {
                timer: timer_ref,
                duty_pct: 0,
                pin_config: channel::config::PinConfig::PushPull,
            })
            .expect("LEDC channel config");

        Self {
            spi: dev.spi,
            dc: dev.dc,
            rst: dev.rst,
            bl_ch,
            strip_y: 0,
            strip_buf: [0u8; SCREEN_WIDTH as usize * STRIP_HEIGHT as usize * 2],
        }
    }

    pub fn set_brightness(&mut self, percent: u8) {
        let pct = percent.min(100);
        let _ = self.bl_ch.set_duty(pct);
    }

    pub async fn init(&mut self) {
        self.rst.set_low();
        Timer::after(Duration::from_millis(20)).await;
        self.rst.set_high();
        Timer::after(Duration::from_millis(120)).await;

        self.write_cmd(cmd::SWRESET).await;
        Timer::after(Duration::from_millis(120)).await;

        self.write_cmd(cmd::SLPOUT).await;
        Timer::after(Duration::from_millis(120)).await;

        self.write_cmd_data(cmd::COLMOD, &[0x55]).await;
        self.write_cmd_data(cmd::MADCTL, &[0xA0]).await;
        self.write_cmd(cmd::INVON).await;
        self.write_cmd(cmd::NORON).await;
        Timer::after(Duration::from_millis(10)).await;
        self.write_cmd(cmd::DISPON).await;
        Timer::after(Duration::from_millis(20)).await;

        self.set_brightness(85);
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
        let x0 = X_OFFSET;
        let x1 = X_OFFSET + SCREEN_WIDTH - 1;
        let ry0 = Y_OFFSET + y0;
        let ry1 = Y_OFFSET + y0 + rows - 1;

        self.write_cmd_data(
            cmd::CASET,
            &[
                (x0 >> 8) as u8,
                (x0 & 0xFF) as u8,
                (x1 >> 8) as u8,
                (x1 & 0xFF) as u8,
            ],
        )
        .await;
        self.write_cmd_data(
            cmd::RASET,
            &[
                (ry0 >> 8) as u8,
                (ry0 & 0xFF) as u8,
                (ry1 >> 8) as u8,
                (ry1 & 0xFF) as u8,
            ],
        )
        .await;

        let byte_len = SCREEN_WIDTH as usize * rows as usize * 2;
        self.write_cmd(cmd::RAMWR).await;
        self.dc.set_high();
        let _ = self.spi.write(&self.strip_buf[..byte_len]).await;
    }

    async fn write_cmd(&mut self, c: u8) {
        self.dc.set_low();
        let _ = self.spi.write(&[c]).await;
    }

    async fn write_cmd_data(&mut self, c: u8, data: &[u8]) {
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
