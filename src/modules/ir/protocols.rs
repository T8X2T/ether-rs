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
    Rc5x,
    Rc6,
    Kaseikyo,
}

impl IrProtocol {
    #[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
    pub const fn carrier_hz(self) -> u32 {
        match self {
            Self::Rc5 | Self::Rc5x | Self::Rc6 => 36_000,
            Self::Kaseikyo => 37_000,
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
            Self::Rc5x => "RC5X",
            Self::Rc6 => "RC6",
            Self::Kaseikyo => "Kaseikyo",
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
            "RC5X" => Some(Self::Rc5x),
            "RC6" => Some(Self::Rc6),
            "Kaseikyo" => Some(Self::Kaseikyo),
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

const fn ir_f(protocol: IrProtocol, address: u16, command: u8) -> IrFrame {
    IrFrame {
        protocol,
        address,
        command,
        repeat: false,
    }
}

/// Expanded NA/EU/Asia universal TV-B-Gone power-off sweep (104 codes, stored in flash).
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const TVBGONE_CODES: &[IrFrame] = &[
    // --- LG / Goldstar / Zenith / Insignia / Vizio / Hisense / TCL / Roku (NEC & NECext) ---
    ir_f(IrProtocol::Nec, 0x0004, 0x08),    // LG Power Toggle
    ir_f(IrProtocol::Nec, 0x0004, 0xC4),    // LG Discrete Power On
    ir_f(IrProtocol::Nec, 0x0004, 0xC5),    // LG Discrete Power Off
    ir_f(IrProtocol::NecExt, 0x20DF, 0x10), // LG/Vizio NECext
    ir_f(IrProtocol::NecExt, 0x20DF, 0xA3), // LG Discrete Off Alt
    ir_f(IrProtocol::Nec, 0x0004, 0x09),    // LG Projector
    ir_f(IrProtocol::Nec, 0x0000, 0x0C),    // Generic NEC TV
    ir_f(IrProtocol::Nec, 0x0000, 0x12),    // Toshiba / Vestel
    ir_f(IrProtocol::Nec, 0x0002, 0x12),    // Toshiba Alt
    ir_f(IrProtocol::Nec, 0x0040, 0x12),    // Toshiba / Hisense
    ir_f(IrProtocol::Nec, 0x00BF, 0x12),    // Hisense / Sharp Aquos NEC
    ir_f(IrProtocol::Nec, 0x00BF, 0x0D),    // Hisense Power Off
    ir_f(IrProtocol::Nec, 0x0008, 0x0C),    // Vizio / Element
    ir_f(IrProtocol::Nec, 0x0008, 0x08),    // Vizio Power
    ir_f(IrProtocol::Nec, 0x000E, 0x0C),    // Hitachi / Funai
    ir_f(IrProtocol::Nec, 0x0010, 0x0C),    // NEC Monitor / Projector
    ir_f(IrProtocol::Nec, 0x0018, 0x08),    // NEC Display
    ir_f(IrProtocol::Nec, 0x0020, 0x08),    // Sanyo / Haier
    ir_f(IrProtocol::Nec, 0x0030, 0x0C),    // Sanyo Alt
    ir_f(IrProtocol::Nec, 0x0050, 0x0C),    // Hitachi Alt
    ir_f(IrProtocol::Nec, 0x0060, 0x0C),    // Pioneer NEC
    ir_f(IrProtocol::Nec, 0x0080, 0x12),    // Insignia / Dynex
    ir_f(IrProtocol::Nec, 0x0084, 0x0C),    // Funai / Emerson
    ir_f(IrProtocol::Nec, 0x0090, 0x0C),    // Westinghouse
    ir_f(IrProtocol::Nec, 0x00A0, 0x10),    // Polaroid / Onn
    ir_f(IrProtocol::Nec, 0x00C0, 0x0C),    // JVC / Bush
    ir_f(IrProtocol::Nec, 0x00DF, 0x12),    // Medion / Tevion
    ir_f(IrProtocol::Nec, 0x00E0, 0x40),    // Generic Smart TV
    ir_f(IrProtocol::Nec, 0x00EE, 0x12),    // Smartboard / Signage
    ir_f(IrProtocol::Nec, 0x00F0, 0x0C),    // Generic EU DVB/TV
    ir_f(IrProtocol::NecExt, 0x61A0, 0xF0), // Insignia / Dynex
    ir_f(IrProtocol::NecExt, 0x40BF, 0x12), // Toshiba / Hisense
    ir_f(IrProtocol::NecExt, 0xE0E0, 0x40), // Samsung NEC-compat
    ir_f(IrProtocol::NecExt, 0x7070, 0x40), // Generic Android TV
    ir_f(IrProtocol::NecExt, 0xEA15, 0x10), // Roku / TCL
    ir_f(IrProtocol::NecExt, 0x5743, 0xC0), // Roku TV Power
    ir_f(IrProtocol::NecExt, 0x5743, 0xE8), // Roku TV Power Off
    ir_f(IrProtocol::NecExt, 0xC7EA, 0x17), // TCL Roku TV
    ir_f(IrProtocol::NecExt, 0xC7EA, 0x18), // TCL Roku TV Off
    ir_f(IrProtocol::NecExt, 0x04FB, 0x08), // LG Extended
    ir_f(IrProtocol::NecExt, 0x04FB, 0x12), // LG Signage
    ir_f(IrProtocol::NecExt, 0x0707, 0x02), // Samsung Alt NECext
    ir_f(IrProtocol::NecExt, 0x08F7, 0x08), // Vizio Alt
    ir_f(IrProtocol::NecExt, 0x10EF, 0x08), // Element / Sceptre
    ir_f(IrProtocol::NecExt, 0x1CE3, 0x48), // Amazon FireTV / Toshiba
    ir_f(IrProtocol::NecExt, 0x2FD0, 0x48), // Toshiba FireTV
    ir_f(IrProtocol::NecExt, 0x4004, 0x01), // Panasonic Alt
    ir_f(IrProtocol::NecExt, 0x49B6, 0x02), // Oppo / Media
    ir_f(IrProtocol::NecExt, 0x7F00, 0x12), // Telefunken / Vestel
    ir_f(IrProtocol::NecExt, 0x807F, 0x12), // Grundig / Bush
    ir_f(IrProtocol::NecExt, 0x866B, 0x00), // Medion / Denver
    ir_f(IrProtocol::NecExt, 0x9966, 0x0C), // Fetch / Set-top
    ir_f(IrProtocol::NecExt, 0xA55A, 0x38), // Pioneer Plasma/LCD
    ir_f(IrProtocol::NecExt, 0xAF50, 0x12), // Hitachi EU
    ir_f(IrProtocol::NecExt, 0xB44B, 0x0C), // BenQ / Optoma Projector
    ir_f(IrProtocol::NecExt, 0xC13E, 0x00), // Epson / Projector
    ir_f(IrProtocol::NecExt, 0xD880, 0x00), // Xbox Media Remote
    ir_f(IrProtocol::NecExt, 0xFD02, 0x01), // Szxlcom / Signage
    // --- Samsung (Samsung32) ---
    ir_f(IrProtocol::Samsung32, 0x0007, 0x02), // Samsung TV Power Toggle
    ir_f(IrProtocol::Samsung32, 0x0007, 0x98), // Samsung Discrete Power Off
    ir_f(IrProtocol::Samsung32, 0x0007, 0x99), // Samsung Discrete Power On
    ir_f(IrProtocol::Samsung32, 0x0007, 0xE0), // Samsung Smart Monitor
    ir_f(IrProtocol::Samsung32, 0x000E, 0x02), // Samsung Alt Address
    ir_f(IrProtocol::Samsung32, 0x0007, 0x00), // Samsung Legacy
    ir_f(IrProtocol::Samsung32, 0x000B, 0x02), // Samsung Signage
    ir_f(IrProtocol::Samsung32, 0x0070, 0x02), // Samsung Projector
    // --- Sony (SIRC 12 / 15 / 20-bit) ---
    ir_f(IrProtocol::Sirc12, 0x0001, 0x15), // Sony TV Power Toggle
    ir_f(IrProtocol::Sirc12, 0x0001, 0x2F), // Sony TV Discrete Off
    ir_f(IrProtocol::Sirc12, 0x0001, 0x2E), // Sony TV Discrete On
    ir_f(IrProtocol::Sirc12, 0x0002, 0x15), // Sony VCR/Monitor
    ir_f(IrProtocol::Sirc12, 0x0010, 0x15), // Sony Audio/Display
    ir_f(IrProtocol::Sirc15, 0x00A4, 0x15), // Sony Bravia Alt
    ir_f(IrProtocol::Sirc15, 0x0001, 0x15), // Sony 15-bit TV
    ir_f(IrProtocol::Sirc15, 0x0054, 0x15), // Sony Projector
    ir_f(IrProtocol::Sirc15, 0x0077, 0x15), // Sony Signage
    ir_f(IrProtocol::Sirc20, 0x1A01, 0x15), // Sony 20-bit Bravia
    ir_f(IrProtocol::Sirc20, 0x1A01, 0x2F), // Sony 20-bit Discrete Off
    ir_f(IrProtocol::Sirc20, 0x0A1A, 0x15), // Sony 20-bit Alt
    // --- Philips / Magnavox / Grundig / Vestel / Telefunken / Bush (RC5, RC5X, RC6) ---
    ir_f(IrProtocol::Rc5, 0x0000, 0x0C),  // Philips TV Power
    ir_f(IrProtocol::Rc5, 0x0003, 0x0C),  // Philips TV2 / Magnavox
    ir_f(IrProtocol::Rc5, 0x0000, 0x3D),  // Philips Standby
    ir_f(IrProtocol::Rc5, 0x0007, 0x0C),  // Grundig / Telefunken
    ir_f(IrProtocol::Rc5, 0x0005, 0x0C),  // Bush / Vestel EU
    ir_f(IrProtocol::Rc5, 0x0010, 0x0C),  // Philips Audio/TV
    ir_f(IrProtocol::Rc5x, 0x0000, 0x4C), // Philips RC5X Standby
    ir_f(IrProtocol::Rc5x, 0x0003, 0x4C), // Philips RC5X Alt
    ir_f(IrProtocol::Rc6, 0x0000, 0x0C),  // Philips RC6 TV Power
    ir_f(IrProtocol::Rc6, 0x0004, 0x0C),  // Philips RC6 Discrete
    ir_f(IrProtocol::Rc6, 0x0000, 0x3D),  // Philips RC6 Standby
    ir_f(IrProtocol::Rc6, 0x000F, 0x0C),  // Xbox / MCE RC6
    ir_f(IrProtocol::Rc6, 0x0046, 0x0C),  // EU Set-Top / TV RC6
    // --- Panasonic / Viera / Technics / Sharp / Denon (Kaseikyo 48-bit) ---
    ir_f(IrProtocol::Kaseikyo, 0x0000, 0x3D), // Panasonic Viera Power Toggle
    ir_f(IrProtocol::Kaseikyo, 0x0000, 0x3F), // Panasonic Viera Discrete Off
    ir_f(IrProtocol::Kaseikyo, 0x0000, 0x3E), // Panasonic Viera Discrete On
    ir_f(IrProtocol::Kaseikyo, 0x0004, 0x3D), // Panasonic Plasma / Commercial
    ir_f(IrProtocol::Kaseikyo, 0x0008, 0x3D), // Panasonic Projector
    ir_f(IrProtocol::Kaseikyo, 0x0001, 0x3D), // Panasonic Alt 1
    ir_f(IrProtocol::Kaseikyo, 0x0002, 0x3D), // Panasonic Alt 2
    ir_f(IrProtocol::Kaseikyo, 0x0010, 0x3D), // Panasonic Monitor
    ir_f(IrProtocol::Kaseikyo, 0x0080, 0x3D), // Panasonic EU TV
    ir_f(IrProtocol::Kaseikyo, 0x0000, 0x0C), // Kaseikyo Generic Power
    ir_f(IrProtocol::Kaseikyo, 0x0000, 0x16), // Sharp Kaseikyo
    ir_f(IrProtocol::Kaseikyo, 0x0009, 0x3D), // JVC / Panasonic Signage
    ir_f(IrProtocol::Kaseikyo, 0x0020, 0x3D), // Panasonic Hotel Mode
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
        IrProtocol::Rc5 | IrProtocol::Rc5x => {
            // 14 bits MSB-first: start1=1, field(S2)=1 (RC5) or 0 (RC5X cmd>=64), toggle=0, 5b addr, 6b cmd
            let field_bit: u16 = if frame.protocol == IrProtocol::Rc5x && (frame.command & 0x40) != 0
            {
                0
            } else {
                1
            };
            let word: u16 = (1u16 << 13)
                | (field_bit << 12)
                | ((frame.address & 0x1F) << 6)
                | ((frame.command as u16) & 0x3F);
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
        IrProtocol::Kaseikyo => {
            // Panasonic/Kaseikyo 48-bit (T = 432 us): header 8T/4T + 6 bytes LSB-first + 1T stop.
            let _ = out.push(3456);
            let _ = out.push(-1728);
            let a_lo = (frame.address & 0xFF) as u8;
            let a_hi = (frame.address >> 8) as u8;
            let cmd = frame.command;
            let bytes = [0x02u8, 0x20u8, a_lo, a_hi, cmd, a_lo ^ a_hi ^ cmd];
            for byte in bytes {
                for bit in 0..8 {
                    let _ = out.push(432);
                    let _ = out.push(if ((byte >> bit) & 1) == 1 {
                        -1296
                    } else {
                        -432
                    });
                }
            }
            let _ = out.push(432);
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
        .or_else(|| decode_kaseikyo(timings))
        .or_else(|| decode_sirc(timings))
        .or_else(|| decode_rc6(timings))
        .or_else(|| decode_rc5(timings))
}

fn decode_kaseikyo(timings: &[i32]) -> Option<IrFrame> {
    // 2 header + 48*2 data + 1 stop = 99 pulses
    if timings.len() < 99 {
        return None;
    }
    let m0 = timings[0].saturating_abs();
    let s0 = timings[1].saturating_abs();
    if !(2900..=4000).contains(&m0) || !(1300..=2200).contains(&s0) {
        return None;
    }
    let mut bytes = [0u8; 6];
    for (byte_idx, byte_slot) in bytes.iter_mut().enumerate() {
        let mut b = 0u8;
        for bit in 0..8 {
            let idx = 2 + (byte_idx * 8 + bit) * 2;
            let mark = timings.get(idx)?.saturating_abs();
            let space = timings.get(idx + 1)?.saturating_abs();
            if !(250..=700).contains(&mark) {
                return None;
            }
            if (950..=1700).contains(&space) {
                b |= 1 << bit;
            } else if !(250..=700).contains(&space) {
                return None;
            }
        }
        *byte_slot = b;
    }
    let address = u16::from_le_bytes([bytes[2], bytes[3]]);
    let command = bytes[4];
    if (bytes[2] ^ bytes[3] ^ bytes[4]) != bytes[5] {
        return None;
    }
    Some(IrFrame {
        protocol: IrProtocol::Kaseikyo,
        address,
        command,
        repeat: false,
    })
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

    if (word >> 13) != 1 {
        return None;
    }
    let field_bit = (word >> 12) & 1;
    let address = (word >> 6) & 0x1F;
    let (protocol, command) = if field_bit == 1 {
        (IrProtocol::Rc5, (word & 0x3F) as u8)
    } else {
        (IrProtocol::Rc5x, ((word & 0x3F) as u8) | 0x40)
    };
    Some(IrFrame {
        protocol,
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
                protocol: IrProtocol::Rc5x,
                address: 0x0013,
                command: 0x6A,
                repeat: false,
            },
            IrFrame {
                protocol: IrProtocol::Rc6,
                address: 0x0004,
                command: 0x5C,
                repeat: false,
            },
            IrFrame {
                protocol: IrProtocol::Kaseikyo,
                address: 0x0004,
                command: 0x3D,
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
