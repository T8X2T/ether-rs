use crate::hal::led::{LedBrightness, LedColor, LedStatus, Rgb};
use embassy_time::{Duration, Timer};
use esp_hal::{
    Async,
    gpio::{Level, Output, OutputConfig},
    rmt::{
        Channel, DynChannelAccess, PulseCode, Tx, TxChannelAsync, TxChannelConfig, TxChannelCreator,
    },
};
use esp_println::println;

use super::{LED_COUNT, LedPin, LedTxChannel};

const WS2812_BITS_PER_LED: usize = 24;
const WS2812_FRAME_BITS: usize = LED_COUNT * WS2812_BITS_PER_LED;
const T0H_TICKS: u16 = 16;
const T0L_TICKS: u16 = 34;
const T1H_TICKS: u16 = 32;
const T1L_TICKS: u16 = 18;

const fn pack_pulse_code(lvl1_high: bool, len1: u16, lvl2_high: bool, len2: u16) -> u32 {
    let p1 = ((lvl1_high as u32) << 15) | (len1 as u32 & 0x7FFF);
    let p2 = ((lvl2_high as u32) << 15) | (len2 as u32 & 0x7FFF);
    p1 | (p2 << 16)
}

const fn encode_bit(bit_one: bool) -> u32 {
    if bit_one {
        pack_pulse_code(true, T1H_TICKS, false, T1L_TICKS)
    } else {
        pack_pulse_code(true, T0H_TICKS, false, T0L_TICKS)
    }
}

const fn encode_last_bit(bit_one: bool) -> u32 {
    if bit_one {
        pack_pulse_code(true, T1H_TICKS, false, 0)
    } else {
        pack_pulse_code(true, T0H_TICKS, false, 0)
    }
}

fn encode_frame(leds: &[Rgb; LED_COUNT]) -> [u32; WS2812_FRAME_BITS] {
    let mut codes = [0u32; WS2812_FRAME_BITS];
    let mut idx = 0usize;
    for led in leds {
        for byte in [led.g, led.r, led.b] {
            for bit in (0..8).rev() {
                codes[idx] = encode_bit((byte >> bit) & 1 == 1);
                idx += 1;
            }
        }
    }
    codes
}

pub struct Ws2812Ring {
    pin: LedPin,
    tx: Option<Channel<Async, DynChannelAccess<Tx>>>,
    brightness: u8,
}

impl Ws2812Ring {
    pub fn new(mut pin: LedPin, tx_creator: LedTxChannel) -> Self {
        // Hold IO14 (LED_DI) LOW before RMT attaches so VCC3V3 power-up cannot latch a glitch bit.
        let _ = Output::new(pin.reborrow(), Level::Low, OutputConfig::default());
        let mut ring = Self {
            pin,
            tx: None,
            brightness: 64,
        };
        ring.reattach(tx_creator);
        ring
    }

    pub fn release_channel(&mut self) -> Option<LedTxChannel> {
        self.tx.take()?;
        let _ = Output::new(self.pin.reborrow(), Level::Low, OutputConfig::default());
        // SAFETY: the TX channel has been dropped, returning its blocks to Unconfigured.
        Some(unsafe { LedTxChannel::steal() })
    }

    pub fn reattach(&mut self, tx_creator: LedTxChannel) {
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
        self.write_all(crate::hal::led::render_strip::<LED_COUNT>(rgb, brightness))
            .await
    }

    #[allow(dead_code)]
    pub async fn set_color(&mut self, color: LedColor, brightness: LedBrightness) -> bool {
        self.set_rgb(color.base_color(), brightness).await
    }

    pub async fn write_all(&mut self, leds: [Rgb; LED_COUNT]) -> bool {
        let Some(tx) = &mut self.tx else {
            return false;
        };
        let mut tx_buf = encode_frame(&leds);
        let last_bit_one = (leds[LED_COUNT - 1].b & 1) == 1;
        tx_buf[WS2812_FRAME_BITS - 1] = encode_last_bit(last_bit_one);

        let ok = if tx.transmit(&tx_buf).await.is_ok() {
            true
        } else {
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
