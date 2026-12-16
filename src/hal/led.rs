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
            Self::Idle => Rgb {
                r: 0,
                g: 96,
                b: 128,
            },
            Self::RxActive => Rgb {
                r: 0,
                g: 140,
                b: 220,
            },
            Self::TxActive => Rgb {
                r: 220,
                g: 24,
                b: 0,
            },
            Self::NfcSuccess => Rgb {
                r: 0,
                g: 200,
                b: 48,
            },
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
            Self::Amber => Rgb {
                r: 255,
                g: 128,
                b: 0,
            },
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

#[cfg(test)]
mod tests {
    use super::*;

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
