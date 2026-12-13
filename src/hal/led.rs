#[cfg(target_arch = "xtensa")]
use embassy_time::{Duration, Timer};
#[cfg(target_arch = "xtensa")]
use esp_hal::{
    Async,
    gpio::{Level, Output, OutputConfig},
    peripherals::GPIO14,
    rmt::{
        Channel, ChannelCreator, DynChannelAccess, PulseCode, Tx, TxChannelAsync, TxChannelConfig,
        TxChannelCreator,
    },
};
#[cfg(target_arch = "xtensa")]
use esp_println::println;

pub use crate::boards::active::LED_COUNT;
pub const WS2812_BITS_PER_LED: usize = 24;
pub const WS2812_FRAME_BITS: usize = LED_COUNT * WS2812_BITS_PER_LED;

// 80 MHz RMT source clock with clk_divider = 2 -> 40 MHz (25 ns per tick), matching Bruce rmt_tx.clk_div = 2.
pub const T0H_TICKS: u16 = 16; // 400 ns
pub const T0L_TICKS: u16 = 34; // 850 ns
pub const T1H_TICKS: u16 = 32; // 800 ns
pub const T1L_TICKS: u16 = 18; // 450 ns

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LedStatus {
    Idle,
    RxActive,
    TxActive,
    NfcSuccess,
    Off,
}

#[allow(dead_code)]
impl LedStatus {
    pub const fn base_color(self) -> Rgb {
        match self {
            Self::Idle => Rgb { r: 0, g: 96, b: 128 },
            Self::RxActive => Rgb {
                r: 0,
                g: 140,
                b: 220,
            },
            Self::TxActive => Rgb { r: 220, g: 24, b: 0 },
            Self::NfcSuccess => Rgb { r: 0, g: 200, b: 48 },
            Self::Off => Rgb { r: 0, g: 0, b: 0 },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LedColor {
    Teal,
    Purple,
    Amber,
    Red,
    Green,
    White,
}

impl LedColor {
    #[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Teal => "Teal",
            Self::Purple => "Purple",
            Self::Amber => "Amber",
            Self::Red => "Red",
            Self::Green => "Green",
            Self::White => "White",
        }
    }

    pub const fn base_color(self) -> Rgb {
        match self {
            Self::Teal => Rgb {
                r: 0,
                g: 192,
                b: 255,
            },
            Self::Purple => Rgb {
                r: 160,
                g: 0,
                b: 255,
            },
            Self::Amber => Rgb { r: 255, g: 128, b: 0 },
            Self::Red => Rgb { r: 255, g: 0, b: 0 },
            Self::Green => Rgb { r: 0, g: 255, b: 0 },
            Self::White => Rgb {
                r: 255,
                g: 255,
                b: 255,
            },
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Teal => Self::Purple,
            Self::Purple => Self::Amber,
            Self::Amber => Self::Red,
            Self::Red => Self::Green,
            Self::Green => Self::White,
            Self::White => Self::Teal,
        }
    }

    pub fn from_label(s: &str) -> Option<Self> {
        if s.eq_ignore_ascii_case("teal") {
            Some(Self::Teal)
        } else if s.eq_ignore_ascii_case("purple") {
            Some(Self::Purple)
        } else if s.eq_ignore_ascii_case("amber") {
            Some(Self::Amber)
        } else if s.eq_ignore_ascii_case("red") {
            Some(Self::Red)
        } else if s.eq_ignore_ascii_case("green") {
            Some(Self::Green)
        } else if s.eq_ignore_ascii_case("white") {
            Some(Self::White)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LedBrightness {
    Pct0,
    Pct10,
    Pct25,
    Pct50,
    Pct75,
    Pct100,
}

impl LedBrightness {
    pub const fn pct(self) -> u8 {
        match self {
            Self::Pct0 => 0,
            Self::Pct10 => 10,
            Self::Pct25 => 25,
            Self::Pct50 => 50,
            Self::Pct75 => 75,
            Self::Pct100 => 100,
        }
    }

    #[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Pct0 => "0%",
            Self::Pct10 => "10%",
            Self::Pct25 => "25%",
            Self::Pct50 => "50%",
            Self::Pct75 => "75%",
            Self::Pct100 => "100%",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Pct0 => Self::Pct10,
            Self::Pct10 => Self::Pct25,
            Self::Pct25 => Self::Pct50,
            Self::Pct50 => Self::Pct75,
            Self::Pct75 => Self::Pct100,
            Self::Pct100 => Self::Pct0,
        }
    }

    pub const fn from_pct(pct: u8) -> Option<Self> {
        match pct {
            0 => Some(Self::Pct0),
            10 => Some(Self::Pct10),
            25 => Some(Self::Pct25),
            50 => Some(Self::Pct50),
            75 => Some(Self::Pct75),
            100 => Some(Self::Pct100),
            _ => None,
        }
    }

    /// Quadratic perceptual gamma (~2.0) mapped from 0..=100% into 0..=255.
    #[inline]
    pub const fn gamma_scale(self) -> u8 {
        let p = self.pct() as u32;
        if p == 0 {
            0
        } else if p >= 100 {
            255
        } else {
            ((p * p * 255 + 5_000) / 10_000) as u8
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    #[inline]
    pub const fn scaled(self, brightness: u8) -> Self {
        Self {
            r: ((self.r as u16 * brightness as u16) / 255) as u8,
            g: ((self.g as u16 * brightness as u16) / 255) as u8,
            b: ((self.b as u16 * brightness as u16) / 255) as u8,
        }
    }

    #[inline]
    pub const fn scaled_brightness(self, brightness: LedBrightness) -> Self {
        let scale = brightness.gamma_scale();
        if scale == 0 {
            return Rgb { r: 0, g: 0, b: 0 };
        }
        let mut out = self.scaled(scale);
        if self.r > 0 && out.r == 0 {
            out.r = 1;
        }
        if self.g > 0 && out.g == 0 {
            out.g = 1;
        }
        if self.b > 0 && out.b == 0 {
            out.b = 1;
        }
        out
    }
}

pub const fn pack_pulse_code(lvl1_high: bool, len1: u16, lvl2_high: bool, len2: u16) -> u32 {
    let p1 = ((lvl1_high as u32) << 15) | (len1 as u32 & 0x7FFF);
    let p2 = ((lvl2_high as u32) << 15) | (len2 as u32 & 0x7FFF);
    p1 | (p2 << 16)
}

pub const fn encode_ws2812_bit(bit_one: bool) -> u32 {
    if bit_one {
        pack_pulse_code(true, T1H_TICKS, false, T1L_TICKS)
    } else {
        pack_pulse_code(true, T0H_TICKS, false, T0L_TICKS)
    }
}

pub const fn encode_ws2812_last_bit(bit_one: bool) -> u32 {
    // Setting len2 = 0 produces the hardware RMT TX stop marker within the 192-word limit;
    // idle_output_level(Level::Low) + the 80 us latch wait completes the final low period.
    if bit_one {
        pack_pulse_code(true, T1H_TICKS, false, 0)
    } else {
        pack_pulse_code(true, T0H_TICKS, false, 0)
    }
}

pub fn encode_ws2812_frame(leds: &[Rgb; LED_COUNT]) -> [u32; WS2812_FRAME_BITS] {
    let mut codes = [0u32; WS2812_FRAME_BITS];
    let mut idx = 0usize;
    for led in leds {
        // WS2812B expects GRB byte order, MSB-first per channel.
        for byte in [led.g, led.r, led.b] {
            for bit in (0..8).rev() {
                codes[idx] = encode_ws2812_bit((byte >> bit) & 1 == 1);
                idx += 1;
            }
        }
    }
    codes
}

#[cfg(target_arch = "xtensa")]
pub struct Ws2812Ring {
    pin: GPIO14<'static>,
    tx: Option<Channel<Async, DynChannelAccess<Tx>>>,
    #[allow(dead_code)]
    brightness: u8,
}

#[cfg(target_arch = "xtensa")]
impl Ws2812Ring {
    pub fn new(pin: GPIO14<'static>, tx_creator: ChannelCreator<Async, 0>) -> Self {
        let mut ring = Self {
            pin,
            tx: None,
            brightness: 64,
        };
        ring.reattach(tx_creator);
        ring
    }

    pub fn release_channel(&mut self) -> Option<ChannelCreator<Async, 0>> {
        self.tx.take()?;
        // Keep GPIO14 explicitly LOW while RMT CH0 is borrowed so WS2812B latches stay stable.
        let _ = Output::new(self.pin.reborrow(), Level::Low, OutputConfig::default());
        // SAFETY: `self.tx` was just dropped, returning CH0 blocks 0..4 to Unconfigured.
        Some(unsafe { ChannelCreator::<Async, 0>::steal() })
    }

    pub fn reattach(&mut self, tx_creator: ChannelCreator<Async, 0>) {
        let tx_cfg = TxChannelConfig::default()
            .with_clk_divider(2)
            .with_carrier_modulation(false)
            .with_idle_output(true)
            .with_idle_output_level(Level::Low)
            .with_memsize(4);

        match tx_creator.configure_tx(self.pin.reborrow(), tx_cfg) {
            Ok(ch) => self.tx = Some(ch.degrade()),
            Err(_) => {
                self.tx = None;
                println!("[led] rmt reattach err");
            }
        }
    }

    #[allow(dead_code)]
    pub fn set_brightness(&mut self, level: u8) {
        self.brightness = level;
    }

    #[allow(dead_code)]
    pub async fn set_status(&mut self, status: LedStatus) -> bool {
        let scaled = status.base_color().scaled(self.brightness);
        self.write_all([scaled; LED_COUNT]).await
    }

    pub async fn set_rgb(&mut self, rgb: Rgb, brightness: LedBrightness) -> bool {
        let scaled = rgb.scaled_brightness(brightness);
        self.write_all([scaled; LED_COUNT]).await
    }

    pub async fn set_color(&mut self, color: LedColor, brightness: LedBrightness) -> bool {
        self.set_rgb(color.base_color(), brightness).await
    }

    pub async fn write_all(&mut self, leds: [Rgb; LED_COUNT]) -> bool {
        let Some(tx) = &mut self.tx else {
            return false;
        };
        let mut tx_buf = encode_ws2812_frame(&leds);
        let last_bit_one = (leds[LED_COUNT - 1].b & 1) == 1;
        tx_buf[WS2812_FRAME_BITS - 1] = encode_ws2812_last_bit(last_bit_one);

        let ok = if tx.transmit(&tx_buf).await.is_ok() {
            true
        } else {
            // Fallback if esp-hal requires literal PulseCode::empty() (0) as end marker.
            tx_buf[WS2812_FRAME_BITS - 1] = PulseCode::empty();
            if tx.transmit(&tx_buf).await.is_ok() {
                true
            } else {
                println!("[led] rmt tx err");
                false
            }
        };
        Timer::after(Duration::from_micros(80)).await;
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ws2812_grb_encoding_and_timings() {
        assert_eq!(T0H_TICKS + T0L_TICKS, 50);
        assert_eq!(T1H_TICKS + T1L_TICKS, 50);

        let t0 = encode_ws2812_bit(false);
        let t1 = encode_ws2812_bit(true);
        assert_eq!(t0, pack_pulse_code(true, 16, false, 34));
        assert_eq!(t1, pack_pulse_code(true, 32, false, 18));
        assert_eq!(
            encode_ws2812_last_bit(false),
            pack_pulse_code(true, 16, false, 0)
        );
        assert_eq!(
            encode_ws2812_last_bit(true),
            pack_pulse_code(true, 32, false, 0)
        );

        let mut leds = [Rgb { r: 0, g: 0, b: 0 }; LED_COUNT];
        leds[0] = Rgb { r: 255, g: 0, b: 0 };
        leds[7] = Rgb {
            r: 0x12,
            g: 0x34,
            b: 0x56,
        };

        let frame = encode_ws2812_frame(&leds);
        assert_eq!(frame.len(), 192);

        // LED 0: Red (255, 0, 0) -> GRB = (0x00, 0xFF, 0x00)
        assert_eq!(&frame[0..8], &[t0; 8]);
        assert_eq!(&frame[8..16], &[t1; 8]);
        assert_eq!(&frame[16..24], &[t0; 8]);

        // LED 7: GRB = (0x34, 0x12, 0x56), MSB-first
        let expected_g = [t0, t0, t1, t1, t0, t1, t0, t0]; // 0x34 = 0011_0100
        let expected_r = [t0, t0, t0, t1, t0, t0, t1, t0]; // 0x12 = 0001_0010
        let expected_b = [t0, t1, t0, t1, t0, t1, t1, t0]; // 0x56 = 0101_0110
        let base = 7 * 24;
        assert_eq!(&frame[base..base + 8], &expected_g);
        assert_eq!(&frame[base + 8..base + 16], &expected_r);
        assert_eq!(&frame[base + 16..base + 24], &expected_b);

        assert_eq!(
            LedStatus::TxActive.base_color().scaled(64),
            Rgb { r: 55, g: 6, b: 0 }
        );
    }

    #[test]
    fn led_color_and_brightness_scaling() {
        let colors = [
            LedColor::Teal,
            LedColor::Purple,
            LedColor::Amber,
            LedColor::Red,
            LedColor::Green,
            LedColor::White,
        ];
        let steps = [
            LedBrightness::Pct0,
            LedBrightness::Pct10,
            LedBrightness::Pct25,
            LedBrightness::Pct50,
            LedBrightness::Pct75,
            LedBrightness::Pct100,
        ];

        assert_eq!(LedColor::Teal.next(), LedColor::Purple);
        assert_eq!(LedColor::White.next(), LedColor::Teal);
        assert_eq!(LedBrightness::Pct0.next(), LedBrightness::Pct10);
        assert_eq!(LedBrightness::Pct100.next(), LedBrightness::Pct0);

        for color in colors {
            let base = color.base_color();
            assert_eq!(
                base.scaled_brightness(LedBrightness::Pct0),
                Rgb { r: 0, g: 0, b: 0 }
            );
            assert_eq!(base.scaled_brightness(LedBrightness::Pct100), base);

            let mut prev_sum = 0u16;
            for step in steps {
                let c = base.scaled_brightness(step);
                let sum = c.r as u16 + c.g as u16 + c.b as u16;
                assert!(sum >= prev_sum);
                if step.pct() > 0 {
                    assert!(sum > 0);
                    if base.r > 0 {
                        assert!(c.r > 0);
                    }
                    if base.g > 0 {
                        assert!(c.g > 0);
                    }
                    if base.b > 0 {
                        assert!(c.b > 0);
                    }
                }
                prev_sum = sum;
            }
        }
    }
}
