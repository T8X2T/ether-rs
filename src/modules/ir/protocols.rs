use heapless::Vec;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrProtocol {
    Nec,
    NecExt,
    Samsung32,
    Sirc12,
    Sirc15,
    Sirc20,
    Rc5,
    Rc6,
}

impl IrProtocol {
    #[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
    pub const fn carrier_hz(self) -> u32 {
        match self {
            Self::Rc5 | Self::Rc6 => 36_000,
            Self::Nec | Self::NecExt | Self::Samsung32 => 38_000,
            Self::Sirc12 | Self::Sirc15 | Self::Sirc20 => 40_000,
        }
    }

    pub const fn flipper_name(self) -> &'static str {
        match self {
            Self::Nec => "NEC",
            Self::NecExt => "NECext",
            Self::Samsung32 => "Samsung32",
            Self::Sirc12 => "SIRC",
            Self::Sirc15 => "SIRC15",
            Self::Sirc20 => "SIRC20",
            Self::Rc5 => "RC5",
            Self::Rc6 => "RC6",
        }
    }

    pub fn from_flipper_name(s: &str) -> Option<Self> {
        match s.trim() {
            "NEC" => Some(Self::Nec),
            "NECext" => Some(Self::NecExt),
            "Samsung32" => Some(Self::Samsung32),
            "SIRC" => Some(Self::Sirc12),
            "SIRC15" => Some(Self::Sirc15),
            "SIRC20" => Some(Self::Sirc20),
            "RC5" => Some(Self::Rc5),
            "RC6" => Some(Self::Rc6),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IrFrame {
    pub protocol: IrProtocol,
    pub address: u16,
    pub command: u8,
    pub repeat: bool,
}

/// Universal TV-B-Gone power-off sweep covering major North America / EU / Asia brands.
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const TVBGONE_CODES: &[IrFrame] = &[
    // LG / Vizio / Roku / Insignia / Generic NEC & NECext
    IrFrame { protocol: IrProtocol::Nec, address: 0x0004, command: 0x08, repeat: false },
    IrFrame { protocol: IrProtocol::Nec, address: 0x0004, command: 0xC4, repeat: false },
    IrFrame { protocol: IrProtocol::Nec, address: 0x0004, command: 0xC5, repeat: false },
    IrFrame { protocol: IrProtocol::NecExt, address: 0x20DF, command: 0x10, repeat: false },
    IrFrame { protocol: IrProtocol::NecExt, address: 0x20DF, command: 0xA3, repeat: false },
    IrFrame { protocol: IrProtocol::Nec, address: 0x0000, command: 0x0C, repeat: false },
    IrFrame { protocol: IrProtocol::Nec, address: 0x0000, command: 0x12, repeat: false },
    IrFrame { protocol: IrProtocol::Nec, address: 0x0002, command: 0x12, repeat: false },
    IrFrame { protocol: IrProtocol::NecExt, address: 0x61A0, command: 0xF0, repeat: false },
    IrFrame { protocol: IrProtocol::NecExt, address: 0x40BF, command: 0x12, repeat: false },
    IrFrame { protocol: IrProtocol::NecExt, address: 0xE0E0, command: 0x40, repeat: false },
    IrFrame { protocol: IrProtocol::NecExt, address: 0x7070, command: 0x40, repeat: false },
    IrFrame { protocol: IrProtocol::NecExt, address: 0xEA15, command: 0x10, repeat: false },
    IrFrame { protocol: IrProtocol::NecExt, address: 0x5743, command: 0xC0, repeat: false },
    IrFrame { protocol: IrProtocol::Nec, address: 0x00BF, command: 0x12, repeat: false },
    // Samsung
    IrFrame { protocol: IrProtocol::Samsung32, address: 0x0007, command: 0x02, repeat: false },
    IrFrame { protocol: IrProtocol::Samsung32, address: 0x0007, command: 0x98, repeat: false },
    IrFrame { protocol: IrProtocol::Samsung32, address: 0x0007, command: 0xE0, repeat: false },
    IrFrame { protocol: IrProtocol::Samsung32, address: 0x000E, command: 0x02, repeat: false },
    // Sony SIRC (12 / 15 / 20 bit)
    IrFrame { protocol: IrProtocol::Sirc12, address: 0x0001, command: 0x15, repeat: false },
    IrFrame { protocol: IrProtocol::Sirc12, address: 0x0001, command: 0x2F, repeat: false },
    IrFrame { protocol: IrProtocol::Sirc15, address: 0x00A4, command: 0x15, repeat: false },
    IrFrame { protocol: IrProtocol::Sirc15, address: 0x0001, command: 0x15, repeat: false },
    IrFrame { protocol: IrProtocol::Sirc20, address: 0x1A01, command: 0x15, repeat: false },
    // Philips / Magnavox RC5 & RC6
    IrFrame { protocol: IrProtocol::Rc5, address: 0x0000, command: 0x0C, repeat: false },
    IrFrame { protocol: IrProtocol::Rc5, address: 0x0003, command: 0x0C, repeat: false },
    IrFrame { protocol: IrProtocol::Rc6, address: 0x0000, command: 0x0C, repeat: false },
    IrFrame { protocol: IrProtocol::Rc6, address: 0x0004, command: 0x0C, repeat: false },
];

fn push_coalesced(out: &mut Vec<i32, 128>, dur: i32) {
    if let Some(last) = out.last_mut()
        && ((*last > 0 && dur > 0) || (*last < 0 && dur < 0))
    {
        *last += dur;
        return;
    }
    let _ = out.push(dur);
}

pub fn encode_ir(frame: &IrFrame) -> Vec<i32, 128> {
    let mut out: Vec<i32, 128> = Vec::new();
    match frame.protocol {
        IrProtocol::Nec | IrProtocol::NecExt => {
            if frame.repeat {
                let _ = out.push(9000);
                let _ = out.push(-2250);
                let _ = out.push(562);
                return out;
            }
            let _ = out.push(9000);
            let _ = out.push(-4500);
            let word: u32 = if frame.protocol == IrProtocol::Nec {
                let a = (frame.address & 0xFF) as u32;
                let a_inv = (!a) & 0xFF;
                let c = frame.command as u32;
                let c_inv = (!c) & 0xFF;
                a | (a_inv << 8) | (c << 16) | (c_inv << 24)
            } else {
                let a = frame.address as u32;
                let c = frame.command as u32;
                let c_inv = (!c) & 0xFF;
                a | (c << 16) | (c_inv << 24)
            };
            for bit in 0..32 {
                let _ = out.push(562);
                let _ = out.push(if (word >> bit) & 1 == 1 { -1687 } else { -562 });
            }
            let _ = out.push(562);
        }
        IrProtocol::Samsung32 => {
            let _ = out.push(4500);
            let _ = out.push(-4500);
            let a = (frame.address & 0xFF) as u32;
            let c = frame.command as u32;
            let c_inv = (!c) & 0xFF;
            let word = a | (a << 8) | (c << 16) | (c_inv << 24);
            for bit in 0..32 {
                let _ = out.push(560);
                let _ = out.push(if (word >> bit) & 1 == 1 { -1690 } else { -560 });
            }
            let _ = out.push(560);
        }
        IrProtocol::Sirc12 | IrProtocol::Sirc15 | IrProtocol::Sirc20 => {
            let _ = out.push(2400);
            let _ = out.push(-600);
            let bits = match frame.protocol {
                IrProtocol::Sirc12 => 12,
                IrProtocol::Sirc15 => 15,
                _ => 20,
            };
            let word = ((frame.command as u32) & 0x7F) | ((frame.address as u32) << 7);
            for bit in 0..bits {
                let _ = out.push(if (word >> bit) & 1 == 1 { 1200 } else { 600 });
                let _ = out.push(-600);
            }
        }
        IrProtocol::Rc5 => {
            // 14 bits MSB-first: start1=1, start2=1, toggle=0, 5b addr, 6b cmd
            let word: u16 =
                (0b110 << 11) | ((frame.address & 0x1F) << 6) | ((frame.command as u16) & 0x3F);
            for bit in (0..14).rev() {
                let is_one = ((word >> bit) & 1) == 1;
                if is_one {
                    push_coalesced(&mut out, -889);
                    push_coalesced(&mut out, 889);
                } else {
                    push_coalesced(&mut out, 889);
                    push_coalesced(&mut out, -889);
                }
            }
            // Trim leading idle low so pulse stream starts with mark
            if out.first().copied().unwrap_or(0) < 0 {
                let _ = out.remove(0);
            }
        }
        IrProtocol::Rc6 => {
            // Leader + start bit (1) + 3 mode bits (0) + trailer (0, 2T) + 16 payload bits
            let _ = out.push(2666);
            let _ = out.push(-889);
            // Start bit = 1 (H then L, 444us)
            push_coalesced(&mut out, 444);
            push_coalesced(&mut out, -444);
            // 3 mode bits = 0 (L then H, 444us)
            for _ in 0..3 {
                push_coalesced(&mut out, -444);
                push_coalesced(&mut out, 444);
            }
            // Trailer bit = 0 (L 889, H 889)
            push_coalesced(&mut out, -889);
            push_coalesced(&mut out, 889);
            // 16 bits MSB-first: 8-bit address + 8-bit command
            let payload = ((frame.address & 0xFF) << 8) | (frame.command as u16);
            for bit in (0..16).rev() {
                if ((payload >> bit) & 1) == 1 {
                    push_coalesced(&mut out, 444);
                    push_coalesced(&mut out, -444);
                } else {
                    push_coalesced(&mut out, -444);
                    push_coalesced(&mut out, 444);
                }
            }
        }
    }
    out
}

pub fn decode_ir(timings: &[i32]) -> Option<IrFrame> {
    decode_nec_or_samsung(timings)
        .or_else(|| decode_sirc(timings))
        .or_else(|| decode_rc6(timings))
        .or_else(|| decode_rc5(timings))
}

fn decode_nec_or_samsung(timings: &[i32]) -> Option<IrFrame> {
    if timings.len() < 3 {
        return None;
    }
    let m0 = timings[0].saturating_abs();
    let s0 = timings[1].saturating_abs();

    if (8000..=10_000).contains(&m0) {
        if (1800..=2700).contains(&s0) {
            return Some(IrFrame {
                protocol: IrProtocol::Nec,
                address: 0,
                command: 0,
                repeat: true,
            });
        }
        if !(3800..=5200).contains(&s0) || timings.len() < 67 {
            return None;
        }
        let word = decode_pulse_distance_32(timings, 2)?;
        let b0 = (word & 0xFF) as u8;
        let b1 = ((word >> 8) & 0xFF) as u8;
        let b2 = ((word >> 16) & 0xFF) as u8;
        let b3 = ((word >> 24) & 0xFF) as u8;
        if b2 ^ b3 != 0xFF {
            return None;
        }
        if b0 ^ b1 == 0xFF {
            return Some(IrFrame {
                protocol: IrProtocol::Nec,
                address: b0 as u16,
                command: b2,
                repeat: false,
            });
        }
        return Some(IrFrame {
            protocol: IrProtocol::NecExt,
            address: (b0 as u16) | ((b1 as u16) << 8),
            command: b2,
            repeat: false,
        });
    }

    if (4000..=5000).contains(&m0) && (4000..=5000).contains(&s0) && timings.len() >= 67 {
        let word = decode_pulse_distance_32(timings, 2)?;
        let b0 = (word & 0xFF) as u8;
        let b1 = ((word >> 8) & 0xFF) as u8;
        let b2 = ((word >> 16) & 0xFF) as u8;
        let b3 = ((word >> 24) & 0xFF) as u8;
        if b0 == b1 && (b2 ^ b3 == 0xFF) {
            return Some(IrFrame {
                protocol: IrProtocol::Samsung32,
                address: b0 as u16,
                command: b2,
                repeat: false,
            });
        }
    }

    None
}

fn decode_pulse_distance_32(timings: &[i32], start: usize) -> Option<u32> {
    let mut word: u32 = 0;
    for bit in 0..32 {
        let mark = timings[start + bit * 2].saturating_abs();
        let space = timings[start + bit * 2 + 1].saturating_abs();
        if !(350..=800).contains(&mark) {
            return None;
        }
        if (1300..=2000).contains(&space) {
            word |= 1 << bit;
        } else if !(350..=800).contains(&space) {
            return None;
        }
    }
    Some(word)
}

fn decode_sirc(timings: &[i32]) -> Option<IrFrame> {
    if timings.len() < 26 {
        return None;
    }
    let m0 = timings[0].saturating_abs();
    let s0 = timings[1].saturating_abs();
    if !(2000..=2800).contains(&m0) || !(400..=800).contains(&s0) {
        return None;
    }

    let pairs = (timings.len() - 2) / 2;
    let bits = if pairs >= 20 {
        20
    } else if pairs >= 15 {
        15
    } else if pairs >= 12 {
        12
    } else {
        return None;
    };

    let mut word: u32 = 0;
    for bit in 0..bits {
        let mark = timings[2 + bit * 2].saturating_abs();
        let space = timings[3 + bit * 2].saturating_abs();
        if !(400..=800).contains(&space) {
            return None;
        }
        if (1000..=1450).contains(&mark) {
            word |= 1 << bit;
        } else if !(400..=800).contains(&mark) {
            return None;
        }
    }

    let command = (word & 0x7F) as u8;
    let address = (word >> 7) as u16;
    let protocol = match bits {
        12 => IrProtocol::Sirc12,
        15 => IrProtocol::Sirc15,
        _ => IrProtocol::Sirc20,
    };
    Some(IrFrame {
        protocol,
        address,
        command,
        repeat: false,
    })
}

fn decode_rc5(timings: &[i32]) -> Option<IrFrame> {
    if timings.len() < 12 || timings.len() > 30 {
        return None;
    }
    // Expand into 889us half-bits; first active edge is second half of start bit 1 (High)
    let mut half_bits: Vec<bool, 32> = Vec::new();
    let _ = half_bits.push(false);
    for (i, &raw) in timings.iter().enumerate() {
        let mag = raw.saturating_abs();
        let high = if raw != 0 { raw > 0 } else { i % 2 == 0 };
        let count = if (650..=1150).contains(&mag) {
            1
        } else if (1450..=2100).contains(&mag) {
            2
        } else {
            return None;
        };
        for _ in 0..count {
            let _ = half_bits.push(high);
        }
    }
    if half_bits.len() == 27 {
        let _ = half_bits.push(false);
    }
    if half_bits.len() != 28 {
        return None;
    }

    let mut word: u16 = 0;
    for bit in 0..14 {
        let a = half_bits[bit * 2];
        let b = half_bits[bit * 2 + 1];
        if a == b {
            return None;
        }
        word = (word << 1) | ((!a && b) as u16);
    }

    if (word >> 12) != 0b11 {
        return None;
    }
    let address = (word >> 6) & 0x1F;
    let command = (word & 0x3F) as u8;
    Some(IrFrame {
        protocol: IrProtocol::Rc5,
        address,
        command,
        repeat: false,
    })
}

fn decode_rc6(timings: &[i32]) -> Option<IrFrame> {
    if timings.len() < 14 {
        return None;
    }
    let m0 = timings[0].saturating_abs();
    let s0 = timings[1].saturating_abs();
    if !(2300..=3000).contains(&m0) || !(650..=1150).contains(&s0) {
        return None;
    }

    let mut half_bits: Vec<bool, 48> = Vec::new();
    for &raw in &timings[2..] {
        let mag = raw.saturating_abs();
        let high = raw > 0;
        let count = if (280..=620).contains(&mag) {
            1
        } else if (680..=1120).contains(&mag) {
            2
        } else if (1150..=1600).contains(&mag) {
            3
        } else {
            return None;
        };
        for _ in 0..count {
            if half_bits.push(high).is_err() {
                return None;
            }
        }
    }
    // 1 start + 3 mode (8 half-bits) + 1 trailer (4 half-bits) + 16 payload (32 half-bits) = 44
    if half_bits.len() == 43 {
        let _ = half_bits.push(false);
    }
    if half_bits.len() != 44 {
        return None;
    }

    // Start bit must be 1 (H, L)
    if !half_bits[0] || half_bits[1] {
        return None;
    }
    // Trailer occupies indices 8..12 (2T each)
    let mut payload: u16 = 0;
    for bit in 0..16 {
        let a = half_bits[12 + bit * 2];
        let b = half_bits[12 + bit * 2 + 1];
        if a == b {
            return None;
        }
        payload = (payload << 1) | ((a && !b) as u16);
    }

    Some(IrFrame {
        protocol: IrProtocol::Rc6,
        address: payload >> 8,
        command: (payload & 0xFF) as u8,
        repeat: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ir_codecs_roundtrip() {
        let cases = [
            IrFrame {
                protocol: IrProtocol::Nec,
                address: 0x0004,
                command: 0x08,
                repeat: false,
            },
            IrFrame {
                protocol: IrProtocol::NecExt,
                address: 0x1234,
                command: 0xAB,
                repeat: false,
            },
            IrFrame {
                protocol: IrProtocol::Samsung32,
                address: 0x0007,
                command: 0xE0,
                repeat: false,
            },
            IrFrame {
                protocol: IrProtocol::Sirc12,
                address: 0x0001,
                command: 0x15,
                repeat: false,
            },
            IrFrame {
                protocol: IrProtocol::Sirc15,
                address: 0x0090,
                command: 0x22,
                repeat: false,
            },
            IrFrame {
                protocol: IrProtocol::Sirc20,
                address: 0x1A2B,
                command: 0x3C,
                repeat: false,
            },
            IrFrame {
                protocol: IrProtocol::Rc5,
                address: 0x0013,
                command: 0x2A,
                repeat: false,
            },
            IrFrame {
                protocol: IrProtocol::Rc6,
                address: 0x0004,
                command: 0x5C,
                repeat: false,
            },
        ];

        for frame in cases {
            let enc = encode_ir(&frame);
            assert_eq!(decode_ir(&enc), Some(frame));
        }

        let rep = encode_ir(&IrFrame {
            protocol: IrProtocol::Nec,
            address: 0,
            command: 0,
            repeat: true,
        });
        assert_eq!(
            decode_ir(&rep),
            Some(IrFrame {
                protocol: IrProtocol::Nec,
                address: 0,
                command: 0,
                repeat: true,
            })
        );
    }
}
