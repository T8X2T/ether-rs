use embassy_time::{Duration, Timer};
use esp_hal::gpio::Output;

pub const LED_COUNT: usize = 8;

// 240 MHz CPU clock = 4.167 ns/cycle
const T0H_CYCLES: u32 = 96;  // 400 ns
const T0L_CYCLES: u32 = 204; // 850 ns
const T1H_CYCLES: u32 = 192; // 800 ns
const T1L_CYCLES: u32 = 108; // 450 ns

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LedStatus {
    Idle,
    RxActive,
    TxActive,
    NfcSuccess,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

pub struct Ws2812Ring {
    pin: Output<'static>,
    brightness: u8,
}

impl Ws2812Ring {
    pub fn new(pin: Output<'static>) -> Self {
        Self {
            pin,
            brightness: 32,
        }
    }

    pub fn set_brightness(&mut self, level: u8) {
        self.brightness = level;
    }

    pub async fn set_status(&mut self, status: LedStatus) {
        let color = match status {
            LedStatus::Idle => Rgb { r: 0, g: 10, b: 14 },
            LedStatus::RxActive => Rgb { r: 0, g: 24, b: 40 },
            LedStatus::TxActive => Rgb { r: 48, g: 0, b: 0 },
            LedStatus::NfcSuccess => Rgb { r: 0, g: 40, b: 8 },
            LedStatus::Off => Rgb { r: 0, g: 0, b: 0 },
        };
        let scaled = Rgb {
            r: ((color.r as u16 * self.brightness as u16) / 255) as u8,
            g: ((color.g as u16 * self.brightness as u16) / 255) as u8,
            b: ((color.b as u16 * self.brightness as u16) / 255) as u8,
        };
        self.write_all([scaled; LED_COUNT]).await;
    }

    pub async fn write_all(&mut self, leds: [Rgb; LED_COUNT]) {
        critical_section::with(|_| {
            for led in leds {
                let grb = [led.g, led.r, led.b];
                for byte in grb {
                    for bit in (0..8).rev() {
                        let is_one = (byte >> bit) & 1 == 1;
                        let (hi, lo) = if is_one {
                            (T1H_CYCLES, T1L_CYCLES)
                        } else {
                            (T0H_CYCLES, T0L_CYCLES)
                        };
                        self.pin.set_high();
                        delay_cycles(hi);
                        self.pin.set_low();
                        delay_cycles(lo);
                    }
                }
            }
        });
        Timer::after(Duration::from_micros(60)).await;
    }
}

#[inline(always)]
fn delay_cycles(cycles: u32) {
    let start = xtensa_lx::timer::get_cycle_count();
    while xtensa_lx::timer::get_cycle_count().wrapping_sub(start) < cycles {}
}
