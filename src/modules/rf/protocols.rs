use heapless::Vec;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubGhzProtocol {
    Princeton,
    Ev1527,
    Came,
    NiceFlo,
}

impl SubGhzProtocol {
    pub const fn flipper_name(self) -> &'static str {
        match self {
            Self::Princeton => "Princeton",
            Self::Ev1527 => "EV1527",
            Self::Came => "CAME",
            Self::NiceFlo => "Nice FLO",
        }
    }

    pub fn from_flipper_name(s: &str) -> Option<Self> {
        match s.trim() {
            "Princeton" => Some(Self::Princeton),
            "EV1527" => Some(Self::Ev1527),
            "CAME" => Some(Self::Came),
            "Nice FLO" => Some(Self::NiceFlo),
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
    let bits = decoded.bits.min(32);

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
        SubGhzProtocol::Came | SubGhzProtocol::NiceFlo => {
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
    decode_princeton_or_ev1527(timings).or_else(|| decode_came_or_nice(timings))
}

fn decode_princeton_or_ev1527(timings: &[i32]) -> Option<DecodedSubGhz> {
    // Expect 24 bits (48 edges) + optional sync pulse (1Te H, ~31Te L)
    if timings.len() < 48 {
        return None;
    }

    for start in 0..=timings.len().saturating_sub(48) {
        if timings[start] <= 0 {
            continue;
        }
        let mut te_sum: i32 = 0;
        let mut key: u64 = 0;
        let mut valid = true;

        for bit in 0..24 {
            let hi = timings[start + bit * 2];
            let lo = timings[start + bit * 2 + 1];
            if hi <= 0 || lo >= 0 {
                valid = false;
                break;
            }
            let lo_abs = -lo;
            let unit = (hi + lo_abs) / 4;
            if !(150..=600).contains(&unit) {
                valid = false;
                break;
            }
            te_sum += unit;
            if hi > lo_abs * 2 {
                key = (key << 1) | 1;
            } else if lo_abs > hi * 2 {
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
        if start + 49 < timings.len() {
            let sync_h = timings[start + 48];
            let sync_l = -timings[start + 49];
            if sync_h <= 0 || sync_l < (te as i32 * 20) {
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
    // Header: ~36Te LOW, 1Te HIGH, followed by 12 or 24 bits (LOW, HIGH)
    for start in 0..=timings.len().saturating_sub(26) {
        if timings[start] >= 0 || timings[start + 1] <= 0 {
            continue;
        }
        let hdr_l = -timings[start];
        let hdr_h = timings[start + 1];
        if !(200..=1600).contains(&hdr_h) || hdr_l < hdr_h * 20 {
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
            let lo = timings[start + 2 + bit * 2];
            let hi = timings[start + 2 + bit * 2 + 1];
            if lo >= 0 || hi <= 0 {
                valid = false;
                break;
            }
            let lo_abs = -lo;
            let unit = (lo_abs + hi) / 3;
            if !(200..=1600).contains(&unit) {
                valid = false;
                break;
            }
            te_sum += unit;
            if lo_abs > (hi * 3) / 2 {
                key = (key << 1) | 1;
            } else if hi > (lo_abs * 3) / 2 {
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
}
