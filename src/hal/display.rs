use crate::boards::api::AudioDisplayMuxContract;
use embedded_graphics_core::{
    Pixel,
    draw_target::DrawTarget,
    geometry::{OriginDimensions, Size},
    pixelcolor::{Rgb565, raw::RawU16},
    prelude::*,
};

pub use crate::boards::board::{SCREEN_HEIGHT, SCREEN_WIDTH, STRIP_HEIGHT};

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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayBrightness {
    Pct20,
    Pct40,
    Pct60,
    Pct80,
    Pct100,
}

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

pub struct StripCanvas {
    y: u16,
    buffer: &'static mut [u8],
}

impl StripCanvas {
    pub const fn new(buffer: &'static mut [u8]) -> Self {
        Self { y: 0, buffer }
    }

    pub fn begin_strip(&mut self, y: u16, bg: Rgb565) {
        self.y = y;
        let raw_u16 = RawU16::from(bg).into_inner();
        if raw_u16 == 0 {
            self.buffer.fill(0);
        } else {
            let raw = raw_u16.to_be_bytes();
            if raw[0] == raw[1] {
                self.buffer.fill(raw[0]);
            } else {
                for px in self.buffer.chunks_exact_mut(2) {
                    px[0] = raw[0];
                    px[1] = raw[1];
                }
            }
        }
    }

    pub fn y(&self) -> u16 {
        self.y
    }

    pub fn bytes(&self) -> &[u8] {
        self.buffer
    }
}

impl OriginDimensions for StripCanvas {
    fn size(&self) -> Size {
        Size::new(SCREEN_WIDTH as u32, SCREEN_HEIGHT as u32)
    }
}

impl DrawTarget for StripCanvas {
    type Color = Rgb565;
    type Error = core::convert::Infallible;

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Pixel<Self::Color>>,
    {
        let y_min = self.y as i32;
        let y_max = y_min + STRIP_HEIGHT as i32;
        for Pixel(coord, color) in pixels {
            if coord.x < 0 || coord.x >= SCREEN_WIDTH as i32 || coord.y < y_min || coord.y >= y_max
            {
                continue;
            }
            let local_y = (coord.y - y_min) as usize;
            let idx = (local_y * SCREEN_WIDTH as usize + coord.x as usize) * 2;
            let raw = RawU16::from(color).into_inner().to_be_bytes();
            self.buffer[idx] = raw[0];
            self.buffer[idx + 1] = raw[1];
        }
        Ok(())
    }
}

pub trait DisplayPort:
    DrawTarget<Color = Rgb565, Error = core::convert::Infallible> + OriginDimensions
{
    type AudioMux: AudioDisplayMuxContract;

    fn begin_strip(&mut self, y: u16, bg: Rgb565);
    async fn flush_strip(&mut self) -> Result<(), ()>;
    #[allow(dead_code)]
    async fn init(&mut self);
    async fn set_rotation(&mut self, rotation: ScreenRotation);
    fn set_brightness(&mut self, brightness: DisplayBrightness);
    fn set_backlight_dim(&mut self);
    fn set_backlight_off(&mut self);
    async fn sleep(&mut self);
    async fn reinit_after_audio(&mut self, rotation: ScreenRotation, brightness: DisplayBrightness);
    fn audio_mux(&self) -> &Self::AudioMux;
}
