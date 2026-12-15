//! Zero-heap built-in Universal IR remote code libraries (TV, AC, Projector, Audio/AV).
//!
//! All tables are stored in flash (`const` slices) and reuse the existing NEC, NECext,
//! Samsung32, Sony SIRC12/15/20, RC5, RC6, and Kaseikyo encoders in `protocols.rs`.

use super::protocols::{IrFrame, IrProtocol};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrUniversalCategory {
    Tv,
    Ac,
    Projector,
    Audio,
}

impl IrUniversalCategory {
    #[allow(dead_code)]
    pub const ALL: [Self; 4] = [Self::Tv, Self::Ac, Self::Projector, Self::Audio];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Tv => "TVs",
            Self::Ac => "Air Cond (AC)",
            Self::Projector => "Projectors",
            Self::Audio => "Audio / AV",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Tv => "TV",
            Self::Ac => "AC",
            Self::Projector => "PROJ",
            Self::Audio => "AUDIO",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Tv => Self::Ac,
            Self::Ac => Self::Projector,
            Self::Projector => Self::Audio,
            Self::Audio => Self::Tv,
        }
    }

    #[allow(dead_code)]
    pub const fn prev(self) -> Self {
        match self {
            Self::Tv => Self::Audio,
            Self::Ac => Self::Tv,
            Self::Projector => Self::Ac,
            Self::Audio => Self::Projector,
        }
    }

    pub const fn codes(self) -> &'static [IrUniversalCode] {
        match self {
            Self::Tv => UNIVERSAL_TV_CODES,
            Self::Ac => UNIVERSAL_AC_CODES,
            Self::Projector => UNIVERSAL_PROJECTOR_CODES,
            Self::Audio => UNIVERSAL_AUDIO_CODES,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IrUniversalCode {
    pub brand: &'static str,
    pub action: &'static str,
    pub frame: IrFrame,
}

const fn code(
    brand: &'static str,
    action: &'static str,
    protocol: IrProtocol,
    address: u16,
    command: u8,
) -> IrUniversalCode {
    IrUniversalCode {
        brand,
        action,
        frame: IrFrame {
            protocol,
            address,
            command,
            repeat: false,
        },
    }
}

/// Universal TV codes: Samsung, LG, Sony, Philips, Panasonic, TCL/Hisense.
pub const UNIVERSAL_TV_CODES: &[IrUniversalCode] = &[
    // Samsung (Samsung32, addr 0x07)
    code("Samsung", "Power", IrProtocol::Samsung32, 0x0007, 0x02),
    code("Samsung", "Vol+", IrProtocol::Samsung32, 0x0007, 0x07),
    code("Samsung", "Vol-", IrProtocol::Samsung32, 0x0007, 0x0B),
    code("Samsung", "Mute", IrProtocol::Samsung32, 0x0007, 0x0F),
    code("Samsung", "Source", IrProtocol::Samsung32, 0x0007, 0x01),
    // LG (NEC, addr 0x04)
    code("LG", "Power", IrProtocol::Nec, 0x0004, 0x08),
    code("LG", "Vol+", IrProtocol::Nec, 0x0004, 0x02),
    code("LG", "Vol-", IrProtocol::Nec, 0x0004, 0x03),
    code("LG", "Mute", IrProtocol::Nec, 0x0004, 0x09),
    code("LG", "Input", IrProtocol::Nec, 0x0004, 0x0B),
    // Sony (SIRC12, addr 0x01)
    code("Sony", "Power", IrProtocol::Sirc12, 0x0001, 0x15),
    code("Sony", "Vol+", IrProtocol::Sirc12, 0x0001, 0x12),
    code("Sony", "Vol-", IrProtocol::Sirc12, 0x0001, 0x13),
    code("Sony", "Mute", IrProtocol::Sirc12, 0x0001, 0x14),
    code("Sony", "Input", IrProtocol::Sirc12, 0x0001, 0x25),
    // Philips (RC5 & RC6, addr 0x00)
    code("Philips", "Power", IrProtocol::Rc5, 0x0000, 0x0C),
    code("Philips", "Power RC6", IrProtocol::Rc6, 0x0000, 0x0C),
    code("Philips", "Vol+", IrProtocol::Rc5, 0x0000, 0x10),
    code("Philips", "Vol-", IrProtocol::Rc5, 0x0000, 0x11),
    code("Philips", "Mute", IrProtocol::Rc5, 0x0000, 0x0D),
    // Panasonic (Kaseikyo, addr 0x0000)
    code("Panasonic", "Power", IrProtocol::Kaseikyo, 0x0000, 0x3D),
    code("Panasonic", "Vol+", IrProtocol::Kaseikyo, 0x0000, 0x20),
    code("Panasonic", "Vol-", IrProtocol::Kaseikyo, 0x0000, 0x21),
    code("Panasonic", "Mute", IrProtocol::Kaseikyo, 0x0000, 0x32),
    code("Panasonic", "Input", IrProtocol::Kaseikyo, 0x0000, 0x05),
    // TCL / Hisense (NECext / NEC)
    code("TCL", "Power", IrProtocol::NecExt, 0xC7EA, 0x17),
    code("TCL", "Vol+", IrProtocol::NecExt, 0xC7EA, 0x0F),
    code("TCL", "Vol-", IrProtocol::NecExt, 0xC7EA, 0x10),
    code("Hisense", "Power", IrProtocol::Nec, 0x00BF, 0x12),
    code("Hisense", "Mute", IrProtocol::Nec, 0x00BF, 0x0E),
];

/// Universal Air Conditioner (AC) codes: Daikin, Mitsubishi, LG, Gree, Midea.
pub const UNIVERSAL_AC_CODES: &[IrUniversalCode] = &[
    // Daikin (NECext / Kaseikyo universal AC triggers)
    code("Daikin", "Power ON", IrProtocol::Kaseikyo, 0x0011, 0x09),
    code("Daikin", "Power OFF", IrProtocol::Kaseikyo, 0x0011, 0x08),
    code("Daikin", "Cool 22C", IrProtocol::Kaseikyo, 0x0011, 0x22),
    code("Daikin", "Fan", IrProtocol::Kaseikyo, 0x0011, 0x61),
    // Mitsubishi (Kaseikyo / NECext)
    code("Mitsubishi", "Power ON", IrProtocol::Kaseikyo, 0x0023, 0x20),
    code("Mitsubishi", "Power OFF", IrProtocol::Kaseikyo, 0x0023, 0x00),
    code("Mitsubishi", "Cool 22C", IrProtocol::Kaseikyo, 0x0023, 0x18),
    code("Mitsubishi", "Fan", IrProtocol::Kaseikyo, 0x0023, 0x38),
    // LG AC (NEC / NECext)
    code("LG AC", "Power ON", IrProtocol::NecExt, 0x8800, 0x04),
    code("LG AC", "Power OFF", IrProtocol::NecExt, 0x88C0, 0x05),
    code("LG AC", "Cool 22C", IrProtocol::NecExt, 0x8808, 0x74),
    code("LG AC", "Fan", IrProtocol::NecExt, 0x880A, 0x04),
    // Gree AC (NECext)
    code("Gree", "Power ON", IrProtocol::NecExt, 0x0906, 0x20),
    code("Gree", "Power OFF", IrProtocol::NecExt, 0x0106, 0x20),
    code("Gree", "Cool 22C", IrProtocol::NecExt, 0x0960, 0x50),
    code("Gree", "Fan", IrProtocol::NecExt, 0x0920, 0x30),
    // Midea / Carrier / Toshiba OEM (NEC, addr 0x4D / ~0x4D = 0xB2)
    code("Midea", "Power ON", IrProtocol::Nec, 0x004D, 0xBF),
    code("Midea", "Power OFF", IrProtocol::Nec, 0x004D, 0x7B),
    code("Midea", "Cool 22C", IrProtocol::Nec, 0x004D, 0x3F),
    code("Midea", "Fan", IrProtocol::Nec, 0x004D, 0x1F),
];

/// Universal Projector codes: Epson, BenQ, Optoma, NEC.
pub const UNIVERSAL_PROJECTOR_CODES: &[IrUniversalCode] = &[
    // Epson (NECext 0x8355 / NEC 0x3E)
    code("Epson", "Power", IrProtocol::NecExt, 0x8355, 0x90),
    code("Epson", "Source/HDMI", IrProtocol::NecExt, 0x8355, 0x92),
    code("Epson", "Freeze", IrProtocol::NecExt, 0x8355, 0x97),
    code("Epson Alt", "Power", IrProtocol::Nec, 0x003E, 0x00),
    // BenQ (NECext 0x0030 / NEC 0x4B)
    code("BenQ", "Power", IrProtocol::NecExt, 0x0030, 0x02),
    code("BenQ", "Source/HDMI", IrProtocol::NecExt, 0x0030, 0x04),
    code("BenQ", "Freeze", IrProtocol::NecExt, 0x0030, 0x03),
    code("BenQ Alt", "Power", IrProtocol::Nec, 0x004B, 0x0C),
    // Optoma (NEC 0x32 / NEC 0xB3)
    code("Optoma", "Power", IrProtocol::Nec, 0x0032, 0x02),
    code("Optoma", "Source/HDMI", IrProtocol::Nec, 0x0032, 0x18),
    code("Optoma", "Freeze", IrProtocol::Nec, 0x0032, 0x06),
    code("Optoma Alt", "Power", IrProtocol::Nec, 0x00B3, 0x81),
    // NEC Projector (NEC 0x18 / 0x10)
    code("NEC Proj", "Power", IrProtocol::Nec, 0x0018, 0x08),
    code("NEC Proj", "Power Off", IrProtocol::Nec, 0x0018, 0x14),
    code("NEC Proj", "Source/HDMI", IrProtocol::Nec, 0x0018, 0x05),
    code("NEC Proj", "Freeze", IrProtocol::Nec, 0x0018, 0x1E),
];

/// Universal Audio / AV Receiver codes: Yamaha, Denon, Sony, Bose.
pub const UNIVERSAL_AUDIO_CODES: &[IrUniversalCode] = &[
    // Yamaha (NEC 0x7A / 0x7E)
    code("Yamaha", "Power", IrProtocol::Nec, 0x007A, 0x1F),
    code("Yamaha", "Vol+", IrProtocol::Nec, 0x007A, 0x1A),
    code("Yamaha", "Vol-", IrProtocol::Nec, 0x007A, 0x1B),
    code("Yamaha", "Mute", IrProtocol::Nec, 0x007A, 0x1C),
    // Denon (Kaseikyo / NECext)
    code("Denon", "Power", IrProtocol::Kaseikyo, 0x0002, 0x10),
    code("Denon", "Vol+", IrProtocol::Kaseikyo, 0x0002, 0x12),
    code("Denon", "Vol-", IrProtocol::Kaseikyo, 0x0002, 0x13),
    code("Denon", "Mute", IrProtocol::Kaseikyo, 0x0002, 0x14),
    // Sony Audio / Receiver (SIRC12 / SIRC15, addr 0x10)
    code("Sony AV", "Power", IrProtocol::Sirc12, 0x0010, 0x15),
    code("Sony AV", "Vol+", IrProtocol::Sirc12, 0x0010, 0x12),
    code("Sony AV", "Vol-", IrProtocol::Sirc12, 0x0010, 0x13),
    code("Sony AV", "Mute", IrProtocol::Sirc12, 0x0010, 0x14),
    // Bose Soundbar / Wave (NEC 0xBA / NECext 0xBA45)
    code("Bose", "Power", IrProtocol::Nec, 0x00BA, 0x4C),
    code("Bose", "Vol+", IrProtocol::Nec, 0x00BA, 0x03),
    code("Bose", "Vol-", IrProtocol::Nec, 0x00BA, 0x02),
    code("Bose", "Mute", IrProtocol::Nec, 0x00BA, 0x01),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::ir::protocols::{decode_ir, encode_ir};

    #[test]
    fn universal_ir_tables_encode_and_decode_cleanly() {
        for cat in IrUniversalCategory::ALL {
            let table = cat.codes();
            assert!(!table.is_empty(), "category {:?} must not be empty", cat);
            for entry in table {
                let pulses = encode_ir(&entry.frame);
                assert!(
                    pulses.len() >= 12,
                    "encoded frame too short for {} {}",
                    entry.brand,
                    entry.action
                );
                let decoded = decode_ir(&pulses);
                assert_eq!(
                    decoded,
                    Some(entry.frame),
                    "roundtrip mismatch for {} {}",
                    entry.brand,
                    entry.action
                );
            }
        }
        assert!(UNIVERSAL_TV_CODES.len() >= 25);
        assert!(UNIVERSAL_AC_CODES.len() >= 20);
        assert!(UNIVERSAL_PROJECTOR_CODES.len() >= 15);
        assert!(UNIVERSAL_AUDIO_CODES.len() >= 16);
    }
}
