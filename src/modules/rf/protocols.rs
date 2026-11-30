use heapless::Vec;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubGhzProtocol {
    Princeton,
    Ev1527,
    Came,
    NiceFlo,
    Linear,
    GateTx,
    Holtek,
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
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodedSubGhz {
    pub protocol: SubGhzProtocol,
    pub key: u64,
    pub bits: u8,
    pub te_us: u16,
}

pub fn encode_ook(decoded: &DecodedSubGhz) -> Vec<i32, 128> {
    let mut out: Vec<i32, 128> = Vec::new();
    let te = decoded.te_us as i32;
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
    }
    out
}

pub fn decode_ook(timings: &[i32]) -> Option<DecodedSubGhz> {
    decode_linear(timings)
        .or_else(|| decode_princeton_or_ev1527(timings))
        .or_else(|| decode_gatetx(timings))
        .or_else(|| decode_holtek(timings))
        .or_else(|| decode_came_or_nice(timings))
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
        let (Some(&sync_h), Some(&sync_l_raw)) =
            (timings.get(start + 20), timings.get(start + 21))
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

        return Some(DecodedSubGhz {
            protocol: SubGhzProtocol::Linear,
            key,
            bits: 10,
            te_us: te,
        });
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
        return Some(DecodedSubGhz {
            protocol: SubGhzProtocol::GateTx,
            key,
            bits: 24,
            te_us: te,
        });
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
        return Some(DecodedSubGhz {
            protocol: SubGhzProtocol::Holtek,
            key,
            bits: 40,
            te_us: te,
        });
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
        return Some(DecodedSubGhz {
            protocol,
            key,
            bits: 24,
            te_us: te,
        });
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
        return Some(DecodedSubGhz {
            protocol,
            key,
            bits: bits as u8,
            te_us: te,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn princeton_and_ev1527_roundtrip() {
        let princeton = DecodedSubGhz {
            protocol: SubGhzProtocol::Princeton,
            key: 0x00A5_5A3C,
            bits: 24,
            te_us: 350,
        };
        let enc = encode_ook(&princeton);
        assert_eq!(decode_ook(&enc), Some(princeton));

        let ev = DecodedSubGhz {
            protocol: SubGhzProtocol::Ev1527,
            key: 0x00F1_2345,
            bits: 24,
            te_us: 250,
        };
        let enc_ev = encode_ook(&ev);
        assert_eq!(decode_ook(&enc_ev), Some(ev));
    }

    #[test]
    fn came_and_nice_flo_roundtrip() {
        let came12 = DecodedSubGhz {
            protocol: SubGhzProtocol::Came,
            key: 0x0ABC,
            bits: 12,
            te_us: 320,
        };
        let enc_came = encode_ook(&came12);
        assert_eq!(decode_ook(&enc_came), Some(came12));

        let nice24 = DecodedSubGhz {
            protocol: SubGhzProtocol::NiceFlo,
            key: 0x00D4_E5F6,
            bits: 24,
            te_us: 700,
        };
        let enc_nice = encode_ook(&nice24);
        assert_eq!(decode_ook(&enc_nice), Some(nice24));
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
        let linear = DecodedSubGhz {
            protocol: SubGhzProtocol::Linear,
            key: 0x02A5,
            bits: 10,
            te_us: 500,
        };
        assert_eq!(decode_ook(&encode_ook(&linear)), Some(linear));

        let gatetx = DecodedSubGhz {
            protocol: SubGhzProtocol::GateTx,
            key: 0x00A5_3C7E,
            bits: 24,
            te_us: 350,
        };
        assert_eq!(decode_ook(&encode_ook(&gatetx)), Some(gatetx));

        let holtek = DecodedSubGhz {
            protocol: SubGhzProtocol::Holtek,
            key: 0x0000_00AB_CD12_3456 & ((1u64 << 40) - 1),
            bits: 40,
            te_us: 430,
        };
        assert_eq!(decode_ook(&encode_ook(&holtek)), Some(holtek));
    }
}
