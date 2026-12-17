use heapless::Vec;

pub const MAX_PULSE_TIMINGS: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubGhzProtocol {
    Princeton,
    Ev1527,
    Came,
    NiceFlo,
    Linear,
    GateTx,
    Holtek,
    KeeLoq,
    SomfyTelis,
    FaacSlh,
    NiceFlorS,
    Chamberlain,
}

impl SubGhzProtocol {
    pub const fn flipper_name(self) -> &'static str {
        match self {
            Self::Princeton => "Princeton",
            Self::Ev1527 => "EV1527",
            Self::Came => "CAME",
            Self::NiceFlo => "Nice FLO",
            Self::Linear => "Linear",
            Self::GateTx => "GateTX",
            Self::Holtek => "Holtek",
            Self::KeeLoq => "KeeLoq",
            Self::SomfyTelis => "Somfy Telis",
            Self::FaacSlh => "FaacSLH",
            Self::NiceFlorS => "NiceFlorS",
            Self::Chamberlain => "Chamberlain",
        }
    }

    pub fn from_flipper_name(s: &str) -> Option<Self> {
        match s.trim() {
            "Princeton" => Some(Self::Princeton),
            "EV1527" => Some(Self::Ev1527),
            "CAME" => Some(Self::Came),
            "Nice FLO" => Some(Self::NiceFlo),
            "Linear" => Some(Self::Linear),
            "GateTX" => Some(Self::GateTx),
            "Holtek" | "Holtek 12bit" | "Holtek_HT12X" => Some(Self::Holtek),
            "KeeLoq" | "KeeLoq 64bit" => Some(Self::KeeLoq),
            "Somfy Telis" | "Somfy RTS" => Some(Self::SomfyTelis),
            "FAAC SLH" | "FaacSLH" => Some(Self::FaacSlh),
            "Nice Flor S" | "NiceFlorS" => Some(Self::NiceFlorS),
            "Chamberlain" | "SecPlus_v1" => Some(Self::Chamberlain),
            _ => None,
        }
    }
}

pub const fn somfy_cmd_name(btn: u8) -> &'static str {
    match btn & 0x0F {
        0x1 => "My",
        0x2 => "Up",
        0x3 => "My+Up",
        0x4 => "Down",
        0x5 => "My+Down",
        0x6 => "Up+Down",
        0x8 => "Prog",
        0x9 => "Sun+Flag",
        0xA => "Flag",
        _ => "Cmd",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodedSubGhz {
    pub protocol: SubGhzProtocol,
    pub key: u64,
    pub bits: u8,
    pub te_us: u16,
    /// Protocol-specific serial or address (KeeLoq 28-bit serial, Somfy 24-bit address).
    pub serial: u32,
    /// Button nibble or command (KeeLoq 4-bit btn, Somfy 4-bit ctrl).
    pub btn: u8,
    /// Rolling counter (Somfy 16-bit rolling code; 0 for fixed-code/KeeLoq).
    pub cnt: u16,
    /// Protocol-specific flags: KeeLoq bit0=VLOW, bit1=RPT; Somfy=key byte (0xA0..=0xAF).
    pub extra: u8,
}

impl DecodedSubGhz {
    pub const fn fixed(protocol: SubGhzProtocol, key: u64, bits: u8, te_us: u16) -> Self {
        Self {
            protocol,
            key,
            bits,
            te_us,
            serial: 0,
            btn: 0,
            cnt: 0,
            extra: 0,
        }
    }

    pub const fn keeloq(
        hop: u32,
        serial: u32,
        btn: u8,
        vlow: bool,
        repeat: bool,
        te_us: u16,
    ) -> Self {
        let ser = serial & 0x0FFF_FFFF;
        let b = btn & 0x0F;
        let key = ((hop as u64) << 32) | ((b as u64) << 28) | (ser as u64);
        let extra = (vlow as u8) | ((repeat as u8) << 1);
        Self {
            protocol: SubGhzProtocol::KeeLoq,
            key,
            bits: 66,
            te_us,
            serial: ser,
            btn: b,
            cnt: 0,
            extra,
        }
    }

    pub const fn somfy_telis(key_byte: u8, btn: u8, cnt: u16, addr: u32, te_us: u16) -> Self {
        let a = addr & 0x00FF_FFFF;
        let b = btn & 0x0F;
        let raw0 = key_byte;
        let raw1_hi = b << 4;
        let raw2 = (cnt >> 8) as u8;
        let raw3 = (cnt & 0xFF) as u8;
        let raw4 = ((a >> 16) & 0xFF) as u8;
        let raw5 = ((a >> 8) & 0xFF) as u8;
        let raw6 = (a & 0xFF) as u8;
        let mut cksum = 0u8;
        cksum ^= raw0 ^ (raw0 >> 4);
        cksum ^= raw1_hi ^ (raw1_hi >> 4);
        cksum ^= raw2 ^ (raw2 >> 4);
        cksum ^= raw3 ^ (raw3 >> 4);
        cksum ^= raw4 ^ (raw4 >> 4);
        cksum ^= raw5 ^ (raw5 >> 4);
        cksum ^= raw6 ^ (raw6 >> 4);
        let raw1 = raw1_hi | (cksum & 0x0F);
        let key = ((raw0 as u64) << 48)
            | ((raw1 as u64) << 40)
            | ((raw2 as u64) << 32)
            | ((raw3 as u64) << 24)
            | ((raw4 as u64) << 16)
            | ((raw5 as u64) << 8)
            | (raw6 as u64);
        Self {
            protocol: SubGhzProtocol::SomfyTelis,
            key,
            bits: 56,
            te_us,
            serial: a,
            btn: b,
            cnt,
            extra: raw0,
        }
    }

    pub const fn keeloq_hop(&self) -> u32 {
        (self.key >> 32) as u32
    }

    pub const fn keeloq_vlow(&self) -> bool {
        (self.extra & 0x01) != 0
    }

    pub const fn keeloq_repeat(&self) -> bool {
        (self.extra & 0x02) != 0
    }
}

fn push_merged_pulse<const N: usize>(out: &mut Vec<i32, N>, pulse: i32) {
    if pulse == 0 {
        return;
    }
    if let Some(last) = out.last_mut() {
        if (*last > 0 && pulse > 0) || (*last < 0 && pulse < 0) {
            *last = last.saturating_add(pulse);
            return;
        }
    }
    let _ = out.push(pulse);
}

pub fn encode_ook(decoded: &DecodedSubGhz) -> Vec<i32, 256> {
    let mut out: Vec<i32, 256> = Vec::new();
    let te = decoded.te_us.max(100) as i32;
    let bits = decoded.bits.min(40);

    match decoded.protocol {
        SubGhzProtocol::Princeton | SubGhzProtocol::Ev1527 => {
            for i in (0..bits).rev() {
                let is_one = ((decoded.key >> i) & 1) == 1;
                if is_one {
                    let _ = out.push(3 * te);
                    let _ = out.push(-te);
                } else {
                    let _ = out.push(te);
                    let _ = out.push(-(3 * te));
                }
            }
            let _ = out.push(te);
            let _ = out.push(-(31 * te));
        }
        SubGhzProtocol::Linear => {
            for i in (0..bits).rev() {
                let is_one = ((decoded.key >> i) & 1) == 1;
                if is_one {
                    let _ = out.push(3 * te);
                    let _ = out.push(-te);
                } else {
                    let _ = out.push(te);
                    let _ = out.push(-(3 * te));
                }
            }
            let _ = out.push(3 * te);
            let _ = out.push(-(42 * te));
        }
        SubGhzProtocol::GateTx => {
            let _ = out.push(-(49 * te));
            let _ = out.push(2 * te);
            for i in (0..bits).rev() {
                let is_one = ((decoded.key >> i) & 1) == 1;
                if is_one {
                    let _ = out.push(-(2 * te));
                    let _ = out.push(te);
                } else {
                    let _ = out.push(-te);
                    let _ = out.push(2 * te);
                }
            }
        }
        SubGhzProtocol::Came | SubGhzProtocol::NiceFlo | SubGhzProtocol::Holtek => {
            let _ = out.push(-(36 * te));
            let _ = out.push(te);
            for i in (0..bits).rev() {
                let is_one = ((decoded.key >> i) & 1) == 1;
                if is_one {
                    let _ = out.push(-(2 * te));
                    let _ = out.push(te);
                } else {
                    let _ = out.push(-te);
                    let _ = out.push(2 * te);
                }
            }
        }
        SubGhzProtocol::KeeLoq => {
            let te_k = decoded.te_us.clamp(250, 550) as i32;
            // 11 preamble pairs + final preamble HIGH + 10*TE header gap
            for _ in 0..11 {
                let _ = out.push(te_k);
                let _ = out.push(-te_k);
            }
            let _ = out.push(te_k);
            let _ = out.push(-(10 * te_k));

            let hop = decoded.keeloq_hop();
            let serial = if decoded.serial != 0 {
                decoded.serial & 0x0FFF_FFFF
            } else {
                (decoded.key as u32) & 0x0FFF_FFFF
            };
            let btn = if decoded.btn != 0 {
                decoded.btn & 0x0F
            } else {
                ((decoded.key >> 28) as u8) & 0x0F
            };
            let fixed32 = ((btn as u32) << 28) | serial;
            for bit_idx in 0..66u8 {
                let is_one = if bit_idx < 32 {
                    ((hop >> bit_idx) & 1) == 1
                } else if bit_idx < 64 {
                    ((fixed32 >> (bit_idx - 32)) & 1) == 1
                } else if bit_idx == 64 {
                    decoded.keeloq_vlow()
                } else {
                    decoded.keeloq_repeat()
                };
                if is_one {
                    let _ = out.push(te_k);
                    let _ = out.push(-(2 * te_k));
                } else {
                    let _ = out.push(2 * te_k);
                    let _ = out.push(-te_k);
                }
            }
        }
        SubGhzProtocol::SomfyTelis => {
            let te_s = decoded.te_us.clamp(450, 850) as i32;
            let key_byte = if decoded.extra != 0 {
                decoded.extra
            } else {
                0xA7
            };
            let built = DecodedSubGhz::somfy_telis(
                key_byte,
                decoded.btn,
                decoded.cnt,
                decoded.serial,
                te_s as u16,
            );
            let mut frame = [
                ((built.key >> 48) & 0xFF) as u8,
                ((built.key >> 40) & 0xFF) as u8,
                ((built.key >> 32) & 0xFF) as u8,
                ((built.key >> 24) & 0xFF) as u8,
                ((built.key >> 16) & 0xFF) as u8,
                ((built.key >> 8) & 0xFF) as u8,
                (built.key & 0xFF) as u8,
            ];
            for i in 1..7 {
                frame[i] ^= frame[i - 1];
            }
            for _ in 0..2 {
                push_merged_pulse(&mut out, 4 * te_s);
                push_merged_pulse(&mut out, -(4 * te_s));
            }
            push_merged_pulse(&mut out, (te_s * 71) / 10);
            push_merged_pulse(&mut out, -te_s);

            for &byte in &frame {
                for bit in (0..8).rev() {
                    if ((byte >> bit) & 1) == 1 {
                        push_merged_pulse(&mut out, -te_s);
                        push_merged_pulse(&mut out, te_s);
                    } else {
                        push_merged_pulse(&mut out, te_s);
                        push_merged_pulse(&mut out, -te_s);
                    }
                }
            }
        }
        SubGhzProtocol::Chamberlain => {
            let te_c = decoded.te_us.clamp(750, 1400) as i32;
            let bit_count = if decoded.bits == 9 { 9 } else { 10 };
            for i in (0..bit_count).rev() {
                let is_one = ((decoded.key >> i) & 1) == 1;
                if is_one {
                    let _ = out.push(3 * te_c);
                    let _ = out.push(-te_c);
                } else {
                    let _ = out.push(te_c);
                    let _ = out.push(-(3 * te_c));
                }
            }
            let _ = out.push(te_c);
            let _ = out.push(-(39 * te_c));
        }
        SubGhzProtocol::NiceFlorS => {
            let te_n = decoded.te_us.clamp(350, 700) as i32;
            let _ = out.push(3 * te_n);
            let _ = out.push(-(3 * te_n));
            for i in (0..52u8).rev() {
                let is_one = ((decoded.key >> i) & 1) == 1;
                if is_one {
                    let _ = out.push(2 * te_n);
                    let _ = out.push(-te_n);
                } else {
                    let _ = out.push(te_n);
                    let _ = out.push(-(2 * te_n));
                }
            }
            let _ = out.push(3 * te_n);
            let _ = out.push(-(38 * te_n));
        }
        SubGhzProtocol::FaacSlh => {
            let te_f = decoded.te_us.clamp(180, 350) as i32;
            // Preamble pulse + sync gap (~1000us-1250us)
            let _ = out.push(4 * te_f);
            let _ = out.push(-(4 * te_f));
            for i in (0..64u8).rev() {
                let is_one = ((decoded.key >> i) & 1) == 1;
                if is_one {
                    let _ = out.push(2 * te_f);
                    let _ = out.push(-te_f);
                } else {
                    let _ = out.push(te_f);
                    let _ = out.push(-(2 * te_f));
                }
            }
            let _ = out.push(te_f);
            let _ = out.push(-(30 * te_f));
        }
    }
    out
}

pub fn decode_ook(timings: &[i32]) -> Option<DecodedSubGhz> {
    decode_keeloq(timings)
        .or_else(|| decode_somfy_telis(timings))
        .or_else(|| decode_faac_slh(timings))
        .or_else(|| decode_nice_flor_s(timings))
        .or_else(|| decode_linear(timings))
        .or_else(|| decode_chamberlain(timings))
        .or_else(|| decode_princeton_or_ev1527(timings))
        .or_else(|| decode_gatetx(timings))
        .or_else(|| decode_holtek(timings))
        .or_else(|| decode_came_or_nice(timings))
}

/// Decodes Microchip KeeLoq (HCS301/HCS200) 66-bit PWM frames (TE ~400 us).
fn decode_keeloq(timings: &[i32]) -> Option<DecodedSubGhz> {
    if timings.len() < 137 {
        return None;
    }

    for hdr_idx in 4..timings.len().saturating_sub(132) {
        let gap = timings[hdr_idx];
        if gap >= 0 {
            continue;
        }
        let gap_abs = gap.saturating_abs();
        if !(2400..=6400).contains(&gap_abs) {
            continue;
        }
        let pre_hi = timings[hdr_idx - 1];
        let pre_lo = timings[hdr_idx - 2];
        if pre_hi <= 0 || pre_lo >= 0 {
            continue;
        }
        let pre_te = (pre_hi.saturating_add(pre_lo.saturating_abs())) / 2;
        if !(220..=600).contains(&pre_te) {
            continue;
        }
        if gap_abs < pre_te.saturating_mul(6) || gap_abs > pre_te.saturating_mul(16) {
            continue;
        }

        let data_start = hdr_idx + 1;
        let mut hop: u32 = 0;
        let mut fixed32: u32 = 0;
        let mut vlow = false;
        let mut repeat = false;
        let mut te_sum: i32 = 0;
        let mut valid = true;

        for bit in 0..66usize {
            let Some(&hi) = timings.get(data_start + bit * 2) else {
                valid = false;
                break;
            };
            let Some(&lo) = timings.get(data_start + bit * 2 + 1) else {
                valid = false;
                break;
            };
            if hi <= 0 || lo >= 0 {
                valid = false;
                break;
            }
            let lo_abs = lo.saturating_abs();
            let is_one = if bit == 65 && lo_abs > pre_te.saturating_mul(4) {
                te_sum = te_sum.saturating_add(pre_te);
                hi < (pre_te * 3) / 2
            } else {
                let unit = hi.saturating_add(lo_abs) / 3;
                if !(220..=600).contains(&unit) {
                    valid = false;
                    break;
                }
                te_sum = te_sum.saturating_add(unit);
                if hi > lo_abs.saturating_mul(3) / 2 {
                    false
                } else if lo_abs > hi.saturating_mul(3) / 2 {
                    true
                } else {
                    valid = false;
                    break;
                }
            };

            if is_one {
                if bit < 32 {
                    hop |= 1u32 << bit;
                } else if bit < 64 {
                    fixed32 |= 1u32 << (bit - 32);
                } else if bit == 64 {
                    vlow = true;
                } else {
                    repeat = true;
                }
            }
        }

        if !valid {
            continue;
        }

        let te = (te_sum / 66) as u16;
        let serial = fixed32 & 0x0FFF_FFFF;
        let btn = ((fixed32 >> 28) & 0x0F) as u8;
        return Some(DecodedSubGhz::keeloq(hop, serial, btn, vlow, repeat, te));
    }
    None
}

/// Decodes Somfy Telis RTS 56-bit (or 80-bit) Manchester frames (TE ~640 us) with checksum check.
fn decode_somfy_telis(timings: &[i32]) -> Option<DecodedSubGhz> {
    if timings.len() < 60 {
        return None;
    }

    for sync_idx in 2..timings.len().saturating_sub(56) {
        let sw_hi = timings[sync_idx];
        if !(3400..=5800).contains(&sw_hi) {
            continue;
        }
        let hw_lo = timings[sync_idx - 1];
        let hw_hi = timings[sync_idx - 2];
        if hw_hi <= 0 || hw_lo >= 0 {
            continue;
        }
        let hw_lo_abs = hw_lo.saturating_abs();
        if !(1800..=3400).contains(&hw_hi) || !(1800..=3400).contains(&hw_lo_abs) {
            continue;
        }
        let te = ((hw_hi + hw_lo_abs) / 8).clamp(450, 850);
        let lo_min = te / 2;
        let lo_mid = (te * 3) / 2;
        let lo_max = (te * 5) / 2;

        let first_lo = timings[sync_idx + 1];
        if first_lo >= 0 {
            continue;
        }
        let first_lo_abs = first_lo.saturating_abs();
        let mut half_bits: Vec<bool, 168> = Vec::new();
        if (lo_min..=lo_mid).contains(&first_lo_abs) {
            // Software sync -1*TE only
        } else if (lo_mid + 1..=lo_max).contains(&first_lo_abs) {
            let _ = half_bits.push(false);
        } else {
            continue;
        }

        let mut pulse_ok = true;
        for &p in &timings[sync_idx + 2..] {
            if half_bits.len() >= 160 {
                break;
            }
            let mag = p.saturating_abs();
            let lvl = p > 0;
            if (lo_min..=lo_mid).contains(&mag) {
                let _ = half_bits.push(lvl);
            } else if (lo_mid + 1..=lo_max).contains(&mag) {
                let _ = half_bits.push(lvl);
                let _ = half_bits.push(lvl);
            } else {
                if !lvl && (half_bits.len() == 111 || half_bits.len() == 159) && mag > lo_max {
                    let _ = half_bits.push(false);
                } else if half_bits.len() < 112 {
                    pulse_ok = false;
                }
                break;
            }
        }

        if !pulse_ok || half_bits.len() < 112 {
            continue;
        }

        let total_bits = if half_bits.len() >= 160 {
            80usize
        } else {
            56usize
        };
        let mut frame = [0u8; 7];
        let mut manchester_ok = true;
        for bit_idx in 0..total_bits {
            let h0 = half_bits[bit_idx * 2];
            let h1 = half_bits[bit_idx * 2 + 1];
            if h0 == h1 {
                manchester_ok = false;
                break;
            }
            let bit_val = if !h0 && h1 { 1u8 } else { 0u8 };
            if bit_idx < 56 {
                let byte_i = bit_idx / 8;
                let shift = 7 - (bit_idx % 8);
                frame[byte_i] |= bit_val << shift;
            }
        }
        if !manchester_ok {
            continue;
        }

        let mut raw = [0u8; 7];
        raw[0] = frame[0];
        for i in 1..7 {
            raw[i] = frame[i] ^ frame[i - 1];
        }

        let mut cksum = 0u8;
        for &b in &raw {
            cksum ^= b ^ (b >> 4);
        }
        if (cksum & 0x0F) != 0 {
            continue;
        }

        let key_byte = raw[0];
        let btn = raw[1] >> 4;
        let cnt = u16::from_be_bytes([raw[2], raw[3]]);
        let serial = ((raw[4] as u32) << 16) | ((raw[5] as u32) << 8) | (raw[6] as u32);
        let key = ((raw[0] as u64) << 48)
            | ((raw[1] as u64) << 40)
            | ((raw[2] as u64) << 32)
            | ((raw[3] as u64) << 24)
            | ((raw[4] as u64) << 16)
            | ((raw[5] as u64) << 8)
            | (raw[6] as u64);

        return Some(DecodedSubGhz {
            protocol: SubGhzProtocol::SomfyTelis,
            key,
            bits: total_bits as u8,
            te_us: te as u16,
            serial,
            btn,
            cnt,
            extra: key_byte,
        });
    }
    None
}

fn decode_linear(timings: &[i32]) -> Option<DecodedSubGhz> {
    // 10 bits (20 edges) + trailing sync (+3Te, -42Te) = 22 edges
    if timings.len() < 22 {
        return None;
    }

    for start in 0..=timings.len().saturating_sub(22) {
        if timings.get(start).copied().unwrap_or(0) <= 0 {
            continue;
        }
        let mut te_sum: i32 = 0;
        let mut key: u64 = 0;
        let mut valid = true;

        for bit in 0..10 {
            let Some(&hi) = timings.get(start + bit * 2) else {
                valid = false;
                break;
            };
            let Some(&lo) = timings.get(start + bit * 2 + 1) else {
                valid = false;
                break;
            };
            if hi <= 0 || lo >= 0 {
                valid = false;
                break;
            }
            let lo_abs = lo.saturating_abs();
            let unit = hi.saturating_add(lo_abs) / 4;
            if !(350..=700).contains(&unit) {
                valid = false;
                break;
            }
            te_sum = te_sum.saturating_add(unit);
            if hi > lo_abs.saturating_mul(2) {
                key = (key << 1) | 1;
            } else if lo_abs > hi.saturating_mul(2) {
                key <<= 1;
            } else {
                valid = false;
                break;
            }
        }

        if !valid {
            continue;
        }

        let te = (te_sum / 10) as u16;
        let (Some(&sync_h), Some(&sync_l_raw)) = (timings.get(start + 20), timings.get(start + 21))
        else {
            continue;
        };
        let sync_l = sync_l_raw.saturating_abs();
        let te_i = te as i32;
        if sync_h < te_i.saturating_mul(2)
            || sync_h > te_i.saturating_mul(5)
            || sync_l_raw >= 0
            || sync_l < te_i.saturating_mul(30)
        {
            continue;
        }

        return Some(DecodedSubGhz::fixed(SubGhzProtocol::Linear, key, 10, te));
    }
    None
}

/// Decodes Chamberlain 9-bit / 10-bit fixed-code OOK frames (TE ~1000 us, 1:3 ratio).
fn decode_chamberlain(timings: &[i32]) -> Option<DecodedSubGhz> {
    for bit_count in [10usize, 9usize] {
        let needed = bit_count * 2 + 2;
        if timings.len() < needed {
            continue;
        }
        for start in 0..=timings.len().saturating_sub(needed) {
            if timings.get(start).copied().unwrap_or(0) <= 0 {
                continue;
            }
            let mut te_sum: i32 = 0;
            let mut key: u64 = 0;
            let mut valid = true;

            for bit in 0..bit_count {
                let Some(&hi) = timings.get(start + bit * 2) else {
                    valid = false;
                    break;
                };
                let Some(&lo) = timings.get(start + bit * 2 + 1) else {
                    valid = false;
                    break;
                };
                if hi <= 0 || lo >= 0 {
                    valid = false;
                    break;
                }
                let lo_abs = lo.saturating_abs();
                let unit = hi.saturating_add(lo_abs) / 4;
                if !(750..=1400).contains(&unit) {
                    valid = false;
                    break;
                }
                te_sum = te_sum.saturating_add(unit);
                if hi > lo_abs.saturating_mul(2) {
                    key = (key << 1) | 1;
                } else if lo_abs > hi.saturating_mul(2) {
                    key <<= 1;
                } else {
                    valid = false;
                    break;
                }
            }

            if !valid {
                continue;
            }

            let te = (te_sum / bit_count as i32) as u16;
            let (Some(&sync_h), Some(&sync_l_raw)) = (
                timings.get(start + bit_count * 2),
                timings.get(start + bit_count * 2 + 1),
            ) else {
                continue;
            };
            let sync_l = sync_l_raw.saturating_abs();
            let te_i = te as i32;
            if sync_h < te_i / 2
                || sync_h > (te_i.saturating_mul(3)) / 2
                || sync_l_raw >= 0
                || sync_l < te_i.saturating_mul(25)
            {
                continue;
            }

            return Some(DecodedSubGhz::fixed(
                SubGhzProtocol::Chamberlain,
                key,
                bit_count as u8,
                te,
            ));
        }
    }
    None
}

/// Decodes Nice Flor-S 52-bit OOK frames (TE ~500 us, 1:2 ratio, ~1500 us header pulse/gap).
fn decode_nice_flor_s(timings: &[i32]) -> Option<DecodedSubGhz> {
    if timings.len() < 106 {
        return None;
    }

    for start in 0..=timings.len().saturating_sub(106) {
        let (Some(&hdr_h), Some(&hdr_l_raw)) = (timings.get(start), timings.get(start + 1)) else {
            break;
        };
        if hdr_h <= 0 || hdr_l_raw >= 0 {
            continue;
        }
        let hdr_l = hdr_l_raw.saturating_abs();
        if !(1000..=2200).contains(&hdr_h) || !(1000..=2200).contains(&hdr_l) {
            continue;
        }
        let hdr_te = hdr_h.saturating_add(hdr_l) / 6;
        if !(350..=700).contains(&hdr_te) {
            continue;
        }

        let mut te_sum: i32 = 0;
        let mut key: u64 = 0;
        let mut valid = true;

        for bit in 0..52usize {
            let (Some(&hi), Some(&lo)) = (
                timings.get(start + 2 + bit * 2),
                timings.get(start + 2 + bit * 2 + 1),
            ) else {
                valid = false;
                break;
            };
            if hi <= 0 || lo >= 0 {
                valid = false;
                break;
            }
            let lo_abs = lo.saturating_abs();
            let unit = hi.saturating_add(lo_abs) / 3;
            if !(350..=700).contains(&unit) {
                valid = false;
                break;
            }
            te_sum = te_sum.saturating_add(unit);
            if hi > lo_abs.saturating_mul(3) / 2 {
                key = (key << 1) | 1;
            } else if lo_abs > hi.saturating_mul(3) / 2 {
                key <<= 1;
            } else {
                valid = false;
                break;
            }
        }

        if !valid {
            continue;
        }

        let te = (te_sum / 52) as u16;
        return Some(DecodedSubGhz::fixed(SubGhzProtocol::NiceFlorS, key, 52, te));
    }
    None
}

/// Decodes FAAC SLH 64-bit OOK frames (TE ~255 us, 1:2 ratio, ~1000-1250 us header/sync).
fn decode_faac_slh(timings: &[i32]) -> Option<DecodedSubGhz> {
    if timings.len() < 130 {
        return None;
    }

    for start in 0..=timings.len().saturating_sub(130) {
        let (Some(&hdr_h), Some(&hdr_l_raw)) = (timings.get(start), timings.get(start + 1)) else {
            break;
        };
        if hdr_h <= 0 || hdr_l_raw >= 0 {
            continue;
        }
        let hdr_l = hdr_l_raw.saturating_abs();
        if !(800..=1500).contains(&hdr_h) || !(800..=1500).contains(&hdr_l) {
            continue;
        }

        let mut te_sum: i32 = 0;
        let mut key: u64 = 0;
        let mut valid = true;

        for bit in 0..64usize {
            let (Some(&hi), Some(&lo)) = (
                timings.get(start + 2 + bit * 2),
                timings.get(start + 2 + bit * 2 + 1),
            ) else {
                valid = false;
                break;
            };
            if hi <= 0 || lo >= 0 {
                valid = false;
                break;
            }
            let lo_abs = lo.saturating_abs();
            let unit = hi.saturating_add(lo_abs) / 3;
            if !(180..=350).contains(&unit) {
                valid = false;
                break;
            }
            te_sum = te_sum.saturating_add(unit);
            if hi > lo_abs.saturating_mul(3) / 2 {
                key = (key << 1) | 1;
            } else if lo_abs > hi.saturating_mul(3) / 2 {
                key <<= 1;
            } else {
                valid = false;
                break;
            }
        }

        if !valid {
            continue;
        }

        let te = (te_sum / 64) as u16;
        return Some(DecodedSubGhz::fixed(SubGhzProtocol::FaacSlh, key, 64, te));
    }
    None
}

fn decode_gatetx(timings: &[i32]) -> Option<DecodedSubGhz> {
    // Header: -49Te LOW, +2Te HIGH, followed by 24 bits (LOW, HIGH) = 50 edges
    if timings.len() < 50 {
        return None;
    }

    for start in 0..=timings.len().saturating_sub(50) {
        let (Some(&hdr_l_raw), Some(&hdr_h)) = (timings.get(start), timings.get(start + 1)) else {
            break;
        };
        if hdr_l_raw >= 0 || hdr_h <= 0 {
            continue;
        }
        let hdr_l = hdr_l_raw.saturating_abs();
        let hdr_te = hdr_h / 2;
        if !(220..=500).contains(&hdr_te) || hdr_l < hdr_te.saturating_mul(38) {
            continue;
        }

        let mut te_sum: i32 = 0;
        let mut key: u64 = 0;
        let mut valid = true;

        for bit in 0..24 {
            let (Some(&lo), Some(&hi)) = (
                timings.get(start + 2 + bit * 2),
                timings.get(start + 2 + bit * 2 + 1),
            ) else {
                valid = false;
                break;
            };
            if lo >= 0 || hi <= 0 {
                valid = false;
                break;
            }
            let lo_abs = lo.saturating_abs();
            let unit = lo_abs.saturating_add(hi) / 3;
            if !(220..=500).contains(&unit) {
                valid = false;
                break;
            }
            te_sum = te_sum.saturating_add(unit);
            if lo_abs > hi.saturating_mul(3) / 2 {
                key = (key << 1) | 1;
            } else if hi > lo_abs.saturating_mul(3) / 2 {
                key <<= 1;
            } else {
                valid = false;
                break;
            }
        }

        if !valid {
            continue;
        }

        let te = (te_sum / 24) as u16;
        // Verify preamble HIGH is ~2*Te (distinguishes GateTX from CAME/NiceFlo 1*Te preamble).
        if hdr_h < (te as i32 * 3) / 2 {
            continue;
        }
        return Some(DecodedSubGhz::fixed(SubGhzProtocol::GateTx, key, 24, te));
    }
    None
}

fn decode_holtek(timings: &[i32]) -> Option<DecodedSubGhz> {
    // Header: -36Te LOW, +1Te HIGH, followed by 40 bits (LOW, HIGH) = 82 edges
    if timings.len() < 82 {
        return None;
    }

    for start in 0..=timings.len().saturating_sub(82) {
        let (Some(&hdr_l_raw), Some(&hdr_h)) = (timings.get(start), timings.get(start + 1)) else {
            break;
        };
        if hdr_l_raw >= 0 || hdr_h <= 0 {
            continue;
        }
        let hdr_l = hdr_l_raw.saturating_abs();
        if !(280..=600).contains(&hdr_h) || hdr_l < hdr_h.saturating_mul(24) {
            continue;
        }

        let mut te_sum: i32 = hdr_h;
        let mut key: u64 = 0;
        let mut valid = true;

        for bit in 0..40 {
            let (Some(&lo), Some(&hi)) = (
                timings.get(start + 2 + bit * 2),
                timings.get(start + 2 + bit * 2 + 1),
            ) else {
                valid = false;
                break;
            };
            if lo >= 0 || hi <= 0 {
                valid = false;
                break;
            }
            let lo_abs = lo.saturating_abs();
            let unit = lo_abs.saturating_add(hi) / 3;
            if !(280..=600).contains(&unit) {
                valid = false;
                break;
            }
            te_sum = te_sum.saturating_add(unit);
            if lo_abs > hi.saturating_mul(3) / 2 {
                key = (key << 1) | 1;
            } else if hi > lo_abs.saturating_mul(3) / 2 {
                key <<= 1;
            } else {
                valid = false;
                break;
            }
        }

        if !valid {
            continue;
        }

        let te = (te_sum / 41) as u16;
        return Some(DecodedSubGhz::fixed(SubGhzProtocol::Holtek, key, 40, te));
    }
    None
}

fn decode_princeton_or_ev1527(timings: &[i32]) -> Option<DecodedSubGhz> {
    // Expect 24 bits (48 edges) + optional sync pulse (1Te H, ~31Te L)
    if timings.len() < 48 {
        return None;
    }

    for start in 0..=timings.len().saturating_sub(48) {
        if timings.get(start).copied().unwrap_or(0) <= 0 {
            continue;
        }
        let mut te_sum: i32 = 0;
        let mut key: u64 = 0;
        let mut valid = true;

        for bit in 0..24 {
            let Some(&hi) = timings.get(start + bit * 2) else {
                valid = false;
                break;
            };
            let Some(&lo) = timings.get(start + bit * 2 + 1) else {
                valid = false;
                break;
            };
            if hi <= 0 || lo >= 0 {
                valid = false;
                break;
            }
            let lo_abs = lo.saturating_abs();
            let unit = hi.saturating_add(lo_abs) / 4;
            if !(150..=600).contains(&unit) {
                valid = false;
                break;
            }
            te_sum = te_sum.saturating_add(unit);
            if hi > lo_abs.saturating_mul(2) {
                key = (key << 1) | 1;
            } else if lo_abs > hi.saturating_mul(2) {
                key <<= 1;
            } else {
                valid = false;
                break;
            }
        }

        if !valid {
            continue;
        }

        let te = (te_sum / 24) as u16;
        // Check trailing sync if present
        if let (Some(&sync_h), Some(&sync_l_raw)) =
            (timings.get(start + 48), timings.get(start + 49))
        {
            let sync_l = sync_l_raw.saturating_abs();
            if sync_h <= 0 || sync_l_raw >= 0 || sync_l < (te as i32 * 20) {
                continue;
            }
        }

        let protocol = if te < 300 {
            SubGhzProtocol::Ev1527
        } else {
            SubGhzProtocol::Princeton
        };
        return Some(DecodedSubGhz::fixed(protocol, key, 24, te));
    }
    None
}

fn decode_came_or_nice(timings: &[i32]) -> Option<DecodedSubGhz> {
    if timings.len() < 26 {
        return None;
    }

    // Header: ~36Te LOW, 1Te HIGH, followed by 12 or 24 bits (LOW, HIGH)
    for start in 0..=timings.len().saturating_sub(26) {
        let Some(&hdr_l_raw) = timings.get(start) else {
            break;
        };
        let Some(&hdr_h) = timings.get(start + 1) else {
            break;
        };
        if hdr_l_raw >= 0 || hdr_h <= 0 {
            continue;
        }
        let hdr_l = hdr_l_raw.saturating_abs();
        if !(200..=1600).contains(&hdr_h) || hdr_l < hdr_h.saturating_mul(20) {
            continue;
        }

        let rem_pairs = (timings.len() - (start + 2)) / 2;
        let bits = if rem_pairs >= 24 {
            24
        } else if rem_pairs >= 12 {
            12
        } else {
            continue;
        };

        let mut te_sum: i32 = hdr_h;
        let mut key: u64 = 0;
        let mut valid = true;

        for bit in 0..bits {
            let Some(&lo) = timings.get(start + 2 + bit * 2) else {
                valid = false;
                break;
            };
            let Some(&hi) = timings.get(start + 2 + bit * 2 + 1) else {
                valid = false;
                break;
            };
            if lo >= 0 || hi <= 0 {
                valid = false;
                break;
            }
            let lo_abs = lo.saturating_abs();
            let unit = lo_abs.saturating_add(hi) / 3;
            if !(200..=1600).contains(&unit) {
                valid = false;
                break;
            }
            te_sum = te_sum.saturating_add(unit);
            if lo_abs > hi.saturating_mul(3) / 2 {
                key = (key << 1) | 1;
            } else if hi > lo_abs.saturating_mul(3) / 2 {
                key <<= 1;
            } else {
                valid = false;
                break;
            }
        }

        if !valid {
            continue;
        }

        let te = (te_sum / (bits as i32 + 1)) as u16;
        let protocol = if te < 550 {
            SubGhzProtocol::Came
        } else {
            SubGhzProtocol::NiceFlo
        };
        return Some(DecodedSubGhz::fixed(protocol, key, bits as u8, te));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn princeton_and_ev1527_roundtrip() {
        let princeton = DecodedSubGhz::fixed(SubGhzProtocol::Princeton, 0x00A5_5A3C, 24, 350);
        let enc = encode_ook(&princeton);
        assert_eq!(decode_ook(&enc), Some(princeton));

        let ev = DecodedSubGhz::fixed(SubGhzProtocol::Ev1527, 0x00F1_2345, 24, 250);
        let enc_ev = encode_ook(&ev);
        assert_eq!(decode_ook(&enc_ev), Some(ev));
    }

    #[test]
    fn came_and_nice_flo_12_and_24_roundtrip() {
        let came12 = DecodedSubGhz::fixed(SubGhzProtocol::Came, 0x0ABC, 12, 320);
        assert_eq!(decode_ook(&encode_ook(&came12)), Some(came12));

        let nice12 = DecodedSubGhz::fixed(SubGhzProtocol::NiceFlo, 0x05A3, 12, 700);
        assert_eq!(decode_ook(&encode_ook(&nice12)), Some(nice12));

        let nice24 = DecodedSubGhz::fixed(SubGhzProtocol::NiceFlo, 0x00D4_E5F6, 24, 700);
        assert_eq!(decode_ook(&encode_ook(&nice24)), Some(nice24));
    }

    #[test]
    fn decode_ook_handles_short_and_extreme_timings_without_panic() {
        assert_eq!(decode_ook(&[]), None);
        assert_eq!(decode_ook(&[-100]), None);
        assert_eq!(decode_ook(&[i32::MIN, i32::MAX, -1, 1]), None);
        let extreme = [i32::MIN; 52];
        assert_eq!(decode_ook(&extreme), None);
    }

    #[test]
    fn linear_gatetx_and_holtek_roundtrip() {
        let linear = DecodedSubGhz::fixed(SubGhzProtocol::Linear, 0x02A5, 10, 500);
        assert_eq!(decode_ook(&encode_ook(&linear)), Some(linear));

        let gatetx = DecodedSubGhz::fixed(SubGhzProtocol::GateTx, 0x00A5_3C7E, 24, 350);
        assert_eq!(decode_ook(&encode_ook(&gatetx)), Some(gatetx));

        let holtek = DecodedSubGhz::fixed(
            SubGhzProtocol::Holtek,
            0x0000_00AB_CD12_3456 & ((1u64 << 40) - 1),
            40,
            430,
        );
        assert_eq!(decode_ook(&encode_ook(&holtek)), Some(holtek));
    }

    #[test]
    fn keeloq_66bit_roundtrip_and_flags() {
        let kl = DecodedSubGhz::keeloq(0xCAFE_BABE, 0x0123_4567, 0x09, true, false, 400);
        let enc = encode_ook(&kl);
        assert_eq!(enc.len(), 24 + 132);
        let dec = decode_ook(&enc).expect("KeeLoq should decode");
        assert_eq!(dec, kl);
        assert_eq!(dec.keeloq_hop(), 0xCAFE_BABE);
        assert_eq!(dec.serial, 0x0123_4567);
        assert_eq!(dec.btn, 0x09);
        assert!(dec.keeloq_vlow());
        assert!(!dec.keeloq_repeat());

        let kl_rpt = DecodedSubGhz::keeloq(0x1357_9BDF, 0x0ABC_DEF0, 0x04, false, true, 380);
        let mut enc_rpt = encode_ook(&kl_rpt);
        if let Some(last) = enc_rpt.last_mut() {
            *last -= 15_000;
        }
        let dec_rpt = decode_ook(&enc_rpt).expect("KeeLoq with guard gap should decode");
        assert_eq!(dec_rpt.serial, kl_rpt.serial);
        assert_eq!(dec_rpt.btn, kl_rpt.btn);
        assert_eq!(dec_rpt.keeloq_hop(), kl_rpt.keeloq_hop());
        assert!(!dec_rpt.keeloq_vlow());
        assert!(dec_rpt.keeloq_repeat());
    }

    #[test]
    fn somfy_telis_56bit_roundtrip_and_checksum_reject() {
        for (key_byte, btn, cnt, addr) in [
            (0xA7u8, 0x2u8, 0x0142u16, 0x123456u32),
            (0xA3u8, 0x4u8, 0xBEEFu16, 0xABCDEFu32),
            (0x27u8, 0x1u8, 0x0001u16, 0x000042u32),
            (0xA0u8, 0x8u8, 0xFFFFu16, 0xFFFFFFu32),
        ] {
            let somfy = DecodedSubGhz::somfy_telis(key_byte, btn, cnt, addr, 640);
            let enc = encode_ook(&somfy);
            let dec = decode_ook(&enc).expect("Somfy Telis should decode");
            assert_eq!(dec, somfy);
            assert_eq!(dec.serial, addr);
            assert_eq!(dec.btn, btn);
            assert_eq!(dec.cnt, cnt);
            assert_eq!(dec.extra, key_byte);
        }

        let somfy = DecodedSubGhz::somfy_telis(0xA7, 0x2, 0x0010, 0x112233, 640);
        let mut bad = encode_ook(&somfy);
        if let Some(slot) = bad.get_mut(10) {
            *slot = if *slot > 0 { 1280 } else { -1280 };
        }
        assert_eq!(decode_somfy_telis(&bad), None);
    }

    #[test]
    fn chamberlain_roundtrip() {
        assert_eq!(
            SubGhzProtocol::from_flipper_name("Chamberlain"),
            Some(SubGhzProtocol::Chamberlain)
        );
        assert_eq!(
            SubGhzProtocol::from_flipper_name("SecPlus_v1"),
            Some(SubGhzProtocol::Chamberlain)
        );

        let c9 = DecodedSubGhz::fixed(SubGhzProtocol::Chamberlain, 0x015A, 9, 1000);
        assert_eq!(decode_ook(&encode_ook(&c9)), Some(c9));

        let c10 = DecodedSubGhz::fixed(SubGhzProtocol::Chamberlain, 0x02B5, 10, 1000);
        assert_eq!(decode_ook(&encode_ook(&c10)), Some(c10));
    }

    #[test]
    fn nice_flor_s_roundtrip() {
        assert_eq!(
            SubGhzProtocol::from_flipper_name("Nice Flor S"),
            Some(SubGhzProtocol::NiceFlorS)
        );
        assert_eq!(
            SubGhzProtocol::from_flipper_name("NiceFlorS"),
            Some(SubGhzProtocol::NiceFlorS)
        );

        let key = 0x000A_BCDE_F123_4567 & ((1u64 << 52) - 1);
        let flor_s = DecodedSubGhz::fixed(SubGhzProtocol::NiceFlorS, key, 52, 500);
        assert_eq!(decode_ook(&encode_ook(&flor_s)), Some(flor_s));
    }

    #[test]
    fn faac_slh_roundtrip() {
        assert_eq!(
            SubGhzProtocol::from_flipper_name("FAAC SLH"),
            Some(SubGhzProtocol::FaacSlh)
        );
        assert_eq!(
            SubGhzProtocol::from_flipper_name("FaacSLH"),
            Some(SubGhzProtocol::FaacSlh)
        );

        let faac = DecodedSubGhz::fixed(SubGhzProtocol::FaacSlh, 0xCAFE_BABE_1234_5678, 64, 255);
        assert_eq!(decode_ook(&encode_ook(&faac)), Some(faac));
    }
}
