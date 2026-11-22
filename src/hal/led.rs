#[cfg(target_arch = "xtensa")]
use embassy_time::{Duration, Timer};
#[cfg(target_arch = "xtensa")]
use esp_hal::{
    Async,
    gpio::Level,
    peripherals::GPIO14,
    rmt::{
        Channel, ChannelCreator, DynChannelAccess, PulseCode, Tx, TxChannelAsync, TxChannelConfig,
        TxChannelCreator,
    },
};
#[cfg(target_arch = "xtensa")]
use esp_println::println;

pub const LED_COUNT: usize = 8;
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
pub enum LedPreset {
    Off,
    Teal25,
    Purple25,
    Amber25,
    White25,
}

impl LedPreset {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Teal25 => "Teal 25%",
            Self::Purple25 => "Purple 25%",
            Self::Amber25 => "Amber 25%",
            Self::White25 => "White 25%",
        }
    }

    pub const fn color(self) -> Rgb {
        match self {
            Self::Off => Rgb { r: 0, g: 0, b: 0 },
            Self::Teal25 => Rgb { r: 0, g: 64, b: 64 },
            Self::Purple25 => Rgb { r: 48, g: 0, b: 64 },
            Self::Amber25 => Rgb { r: 64, g: 36, b: 0 },
            Self::White25 => Rgb {
                r: 64,
                g: 64,
                b: 64,
            },
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Teal25 => Self::Purple25,
            Self::Purple25 => Self::Amber25,
            Self::Amber25 => Self::White25,
            Self::White25 => Self::Off,
            Self::Off => Self::Teal25,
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
    #[allow(dead_code)]
    pub const fn scaled(self, brightness: u8) -> Self {
        Self {
            r: ((self.r as u16 * brightness as u16) / 255) as u8,
            g: ((self.g as u16 * brightness as u16) / 255) as u8,
            b: ((self.b as u16 * brightness as u16) / 255) as u8,
        }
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
    tx: Channel<Async, DynChannelAccess<Tx>>,
    #[allow(dead_code)]
    brightness: u8,
}

#[cfg(target_arch = "xtensa")]
unsafe impl Send for Ws2812Ring {}

#[cfg(target_arch = "xtensa")]
impl Ws2812Ring {
    pub fn new(pin: GPIO14<'static>, tx_creator: ChannelCreator<Async, 0>) -> Self {
        // Phase 1 Baseline: RF/IR TX are paused, so RMT CH0 gets memsize = 4 (4 * 48 = 192 words),
        // matching all 8 LEDs * 24 bits = 192 PulseCodes in a single hardware DMA-free frame.
        let tx_cfg = TxChannelConfig::default()
            .with_clk_divider(2)
            .with_carrier_modulation(false)
            .with_idle_output(true)
            .with_idle_output_level(Level::Low)
            .with_memsize(4);

        let tx = tx_creator
            .configure_tx(pin, tx_cfg)
            .expect("WS2812B RMT TX config")
            .degrade();

        Self { tx, brightness: 64 }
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

    pub async fn set_preset(&mut self, preset: LedPreset) -> bool {
        self.write_all([preset.color(); LED_COUNT]).await
    }

    pub async fn write_all(&mut self, leds: [Rgb; LED_COUNT]) -> bool {
        let mut tx_buf = encode_ws2812_frame(&leds);
        let last_bit_one = (leds[LED_COUNT - 1].b & 1) == 1;
        tx_buf[WS2812_FRAME_BITS - 1] = encode_ws2812_last_bit(last_bit_one);

        let ok = if self.tx.transmit(&tx_buf).await.is_ok() {
            true
        } else {
            // Fallback if esp-hal requires literal PulseCode::empty() (0) as end marker.
            tx_buf[WS2812_FRAME_BITS - 1] = PulseCode::empty();
            if self.tx.transmit(&tx_buf).await.is_ok() {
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
        assert_eq!(LedPreset::Teal25.next(), LedPreset::Purple25);
        assert_eq!(LedPreset::Off.next(), LedPreset::Teal25);
    }
}
