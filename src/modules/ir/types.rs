/// Selects IR TX/RX routing between onboard components and the board's alternate pin pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrPinMode {
    Onboard,
    Grove4344,
    Grove4443,
}

impl IrPinMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Onboard => "Onboard",
            Self::Grove4344 => "Grove43/44",
            Self::Grove4443 => "Grove44/43",
        }
    }

    pub const fn short_pins(self) -> &'static str {
        match self {
            Self::Onboard => "TX2/RX1",
            Self::Grove4344 => "TX43/RX44",
            Self::Grove4443 => "TX44/RX43",
        }
    }

    pub fn from_label(s: &str) -> Option<Self> {
        let t = s.trim();
        if t.eq_ignore_ascii_case("Onboard") {
            Some(Self::Onboard)
        } else if t.eq_ignore_ascii_case("Grove43/44") || t.eq_ignore_ascii_case("Grove") {
            Some(Self::Grove4344)
        } else if t.eq_ignore_ascii_case("Grove44/43") {
            Some(Self::Grove4443)
        } else {
            None
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Onboard => Self::Grove4344,
            Self::Grove4344 => Self::Grove4443,
            Self::Grove4443 => Self::Onboard,
        }
    }
}

pub const MAX_IR_TIMINGS: usize = 256;
