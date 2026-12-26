//! Zero-heap, host-testable Sub-GHz FSK/GFSK packet decoders for TPMS and Weather sensors.
//!
//! Designed to pair with CC1101 hardware packet-mode RX (`configure_fsk_packet_rx` + `GDO2` sync
//! interrupt + `read_rx_fifo`) without heap allocation.

use core::fmt::Write as _;
use heapless::String;

/// Decoded Schrader TPMS (433.92 MHz / 315 MHz) 10-byte telemetry frame.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SchraderTpms {
    pub flags: u8,
    pub sensor_id: u32,
    /// Tire gauge pressure in tenths of kPa (`2.5 kPa/LSB -> raw * 25`).
    pub pressure_kpa_x10: u16,
    /// Tire gauge pressure in tenths of PSI (`~0.3626 PSI/LSB`).
    pub pressure_psi_x10: u16,
    /// Tire air temperature in degrees Celsius (`raw - 50`).
    pub temp_c: i16,
    /// Raw 16-bit status/auxiliary field.
    pub status: u16,
}

/// Decoded Nexus-TH / Rubicson 36-bit weather sensor packet (433.92 MHz).
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NexusWeather {
    pub sensor_id: u8,
    pub battery_ok: bool,
    /// Sensor channel (`1..=3`).
    pub channel: u8,
    /// Signed temperature in tenths of °C (e.g. `-45` = `-4.5°C`).
    pub temp_c_x10: i16,
    /// Relative humidity percentage (`0..=100`).
    pub humidity_pct: u8,
}

/// Unified decoded Sub-GHz FSK/GFSK sensor packet for UI/CLI display.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodedFskPacket {
    SchraderTpms(SchraderTpms),
    NexusWeather(NexusWeather),
}

#[allow(dead_code)]
impl DecodedFskPacket {
    /// Formats a concise single-line summary into a bounded 64-byte string.
    pub fn format_summary(&self, out: &mut String<64>) {
        out.clear();
        match *self {
            Self::SchraderTpms(tpms) => {
                let _ = write!(
                    out,
                    "TPMS {:08X} {}.{}kPa ({}.{}PSI) {}C",
                    tpms.sensor_id,
                    tpms.pressure_kpa_x10 / 10,
                    tpms.pressure_kpa_x10 % 10,
                    tpms.pressure_psi_x10 / 10,
                    tpms.pressure_psi_x10 % 10,
                    tpms.temp_c,
                );
            }
            Self::NexusWeather(wx) => {
                let sign = if wx.temp_c_x10 < 0 { "-" } else { "" };
                let abs_t = wx.temp_c_x10.unsigned_abs();
                let bat = if wx.battery_ok { "OK" } else { "LOW" };
                let _ = write!(
                    out,
                    "WX CH{} ID:{:02X} {}{}.{}C {}% {}",
                    wx.channel,
                    wx.sensor_id,
                    sign,
                    abs_t / 10,
                    abs_t % 10,
                    wx.humidity_pct,
                    bat,
                );
            }
        }
    }
}

/// Decodes IEEE 802.3 Manchester-encoded bytes (`01 -> 0`, `10 -> 1`) into `out`.
///
/// Every 2 input bytes produce 1 output byte. Returns `None` if `encoded.len()` is odd,
/// `out` is too small, or any bit pair is an invalid Manchester symbol (`00` or `11`).
#[allow(dead_code)]
pub fn manchester_decode(encoded: &[u8], out: &mut [u8]) -> Option<usize> {
    if encoded.is_empty() || (encoded.len() & 1) != 0 {
        return None;
    }
    let out_len = encoded.len() / 2;
    if out.len() < out_len {
        return None;
    }
    for (idx, dst) in out[..out_len].iter_mut().enumerate() {
        let hi = encoded[idx * 2];
        let lo = encoded[idx * 2 + 1];
        let word = u16::from_be_bytes([hi, lo]);
        let mut byte = 0u8;
        for bit in 0..8 {
            let pair = (word >> (14 - bit * 2)) & 0x03;
            match pair {
                0b01 => {} // 0
                0b10 => byte |= 1 << (7 - bit),
                _ => return None, // Manchester violation (00 or 11)
            }
        }
        *dst = byte;
    }
    Some(out_len)
}

/// Computes the 8-bit additive checksum over `data` (`sum mod 256`).
#[allow(dead_code)]
#[inline]
pub fn schrader_checksum(data: &[u8]) -> u8 {
    let mut sum = 0u8;
    for &b in data {
        sum = sum.wrapping_add(b);
    }
    sum
}

/// Decodes a 10-byte (post-Manchester) Schrader TPMS payload:
/// `[flags, id3, id2, id1, id0, pressure_raw, temp_raw, status_hi, status_lo, checksum]`.
#[allow(dead_code)]
pub fn decode_schrader_tpms(bytes: &[u8]) -> Option<SchraderTpms> {
    if bytes.len() < 10 {
        return None;
    }
    if schrader_checksum(&bytes[..9]) != bytes[9] {
        return None;
    }
    let flags = bytes[0];
    let sensor_id = u32::from_be_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
    let pressure_raw = bytes[5] as u16;
    let pressure_kpa_x10 = pressure_raw * 25; // 2.5 kPa per LSB
    let pressure_psi_x10 = (((pressure_raw as u32) * 3626 + 500) / 1000) as u16;
    let temp_c = (bytes[6] as i16) - 50;
    let status = u16::from_be_bytes([bytes[7], bytes[8]]);
    Some(SchraderTpms {
        flags,
        sensor_id,
        pressure_kpa_x10,
        pressure_psi_x10,
        temp_c,
        status,
    })
}

/// Manchester-decodes a 20-byte raw CC1101 FIFO capture and parses it as a Schrader TPMS frame.
#[allow(dead_code)]
pub fn decode_schrader_tpms_manchester(raw_manchester: &[u8]) -> Option<SchraderTpms> {
    if raw_manchester.len() < 20 {
        return None;
    }
    let mut decoded = [0u8; 10];
    let n = manchester_decode(&raw_manchester[..20], &mut decoded)?;
    if n != 10 {
        return None;
    }
    decode_schrader_tpms(&decoded)
}

/// Decodes a 36-bit Nexus-TH / Rubicson weather sensor packet (right-aligned in `bits`).
///
/// Bit layout (MSB to LSB, 36 bits total):
/// - `35..=28` (8b): sensor ID
/// - `27` (1b): battery OK (`1` = OK, `0` = low)
/// - `26` (1b): reserved (`0`)
/// - `25..=24` (2b): channel (`0..=2` -> CH `1..=3`)
/// - `23..=12` (12b): signed two's-complement temperature (`°C * 10`)
/// - `11..=8` (4b): framing constant (`0xF`)
/// - `7..=0` (8b): humidity percentage (`0..=100`)
#[allow(dead_code)]
pub fn decode_nexus_th(bits: u64, bit_count: u8) -> Option<NexusWeather> {
    if bit_count != 36 {
        return None;
    }
    // Check reserved bit 26 == 0 and 4-bit framing marker 11..=8 == 0xF
    if ((bits >> 26) & 1) != 0 || ((bits >> 8) & 0x0F) != 0x0F {
        return None;
    }
    let ch_raw = ((bits >> 24) & 0x03) as u8;
    if ch_raw > 2 {
        return None;
    }
    let humidity_pct = (bits & 0xFF) as u8;
    if humidity_pct > 100 {
        return None;
    }
    let temp_raw_12 = ((bits >> 12) & 0x0FFF) as u16;
    // Sign-extend 12-bit two's complement into i16
    let temp_c_x10 = ((temp_raw_12 << 4) as i16) >> 4;
    if !(-400..=700).contains(&temp_c_x10) {
        return None;
    }
    let sensor_id = ((bits >> 28) & 0xFF) as u8;
    let battery_ok = ((bits >> 27) & 1) != 0;

    Some(NexusWeather {
        sensor_id,
        battery_ok,
        channel: ch_raw + 1,
        temp_c_x10,
        humidity_pct,
    })
}

/// Decodes a Nexus-TH 36-bit packet from 5 MSB-aligned bytes (`bytes[0..5]`, top 36 bits).
#[allow(dead_code)]
pub fn decode_nexus_th_bytes(bytes: &[u8]) -> Option<NexusWeather> {
    if bytes.len() < 5 {
        return None;
    }
    let raw40 = ((bytes[0] as u64) << 32)
        | ((bytes[1] as u64) << 24)
        | ((bytes[2] as u64) << 16)
        | ((bytes[3] as u64) << 8)
        | (bytes[4] as u64);
    decode_nexus_th(raw40 >> 4, 36)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manchester_encode(plain: &[u8], out: &mut [u8]) {
        for (idx, &b) in plain.iter().enumerate() {
            let mut w = 0u16;
            for bit in 0..8 {
                let sym = if ((b >> (7 - bit)) & 1) != 0 {
                    0b10u16
                } else {
                    0b01u16
                };
                w |= sym << (14 - bit * 2);
            }
            let enc = w.to_be_bytes();
            out[idx * 2] = enc[0];
            out[idx * 2 + 1] = enc[1];
        }
    }

    #[test]
    fn schrader_tpms_manchester_decode_and_checksum_validation() {
        let mut frame = [
            0x03, // flags
            0x1A, 0x2B, 0x3C, 0x4D, // sensor_id = 0x1A2B3C4D
            90,   // pressure = 90 * 2.5 = 225.0 kPa (~32.6 PSI)
            74,   // temp = 74 - 50 = +24 C
            0x00, 0x10, // status
            0x00, // checksum placeholder
        ];
        frame[9] = schrader_checksum(&frame[..9]);

        let mut raw = [0u8; 20];
        manchester_encode(&frame, &mut raw);

        let tpms = decode_schrader_tpms_manchester(&raw).expect("valid Schrader TPMS");
        assert_eq!(tpms.flags, 0x03);
        assert_eq!(tpms.sensor_id, 0x1A2B_3C4D);
        assert_eq!(tpms.pressure_kpa_x10, 2250);
        assert_eq!(tpms.pressure_psi_x10, 326);
        assert_eq!(tpms.temp_c, 24);
        assert_eq!(tpms.status, 0x0010);

        let mut summary: String<64> = String::new();
        DecodedFskPacket::SchraderTpms(tpms).format_summary(&mut summary);
        assert_eq!(summary.as_str(), "TPMS 1A2B3C4D 225.0kPa (32.6PSI) 24C");

        // Negative temperature (raw = 35 -> -15 C)
        frame[6] = 35;
        frame[9] = schrader_checksum(&frame[..9]);
        let cold = decode_schrader_tpms(&frame).expect("cold TPMS");
        assert_eq!(cold.temp_c, -15);

        // Corrupted checksum rejected
        frame[9] ^= 0x01;
        assert_eq!(decode_schrader_tpms(&frame), None);

        // Manchester violation (00 pair) rejected
        raw[0] = 0x00;
        assert_eq!(decode_schrader_tpms_manchester(&raw), None);

        // Truncated input rejected
        assert_eq!(decode_schrader_tpms(&frame[..9]), None);
        assert_eq!(decode_schrader_tpms_manchester(&raw[..18]), None);
    }

    #[test]
    fn nexus_th_weather_positive_negative_and_rejection() {
        // Positive temperature: ID=0x42, bat=1, ch=1 (raw 0), temp=+23.5 C (235 = 0x0EB), marker=0xF, hum=58%
        let pos_bits: u64 =
            (0x42u64 << 28) | (1u64 << 27) | (0u64 << 24) | (235u64 << 12) | (0xFu64 << 8) | 58u64;
        let wx = decode_nexus_th(pos_bits, 36).expect("valid Nexus-TH");
        assert_eq!(wx.sensor_id, 0x42);
        assert!(wx.battery_ok);
        assert_eq!(wx.channel, 1);
        assert_eq!(wx.temp_c_x10, 235);
        assert_eq!(wx.humidity_pct, 58);

        let mut summary: String<64> = String::new();
        DecodedFskPacket::NexusWeather(wx).format_summary(&mut summary);
        assert_eq!(summary.as_str(), "WX CH1 ID:42 23.5C 58% OK");

        // Also test 5-byte MSB-aligned wrapper
        let shifted = pos_bits << 4;
        let bytes = [
            ((shifted >> 32) & 0xFF) as u8,
            ((shifted >> 24) & 0xFF) as u8,
            ((shifted >> 16) & 0xFF) as u8,
            ((shifted >> 8) & 0xFF) as u8,
            (shifted & 0xFF) as u8,
        ];
        assert_eq!(decode_nexus_th_bytes(&bytes), Some(wx));

        // Negative temperature: -4.5 C (-45 in 12-bit two's complement = 0xFD3), bat=0 (LOW), ch=3 (raw 2)
        let neg_temp_12 = ((-45i16) as u16 & 0x0FFF) as u64;
        let neg_bits: u64 =
            (0xA5u64 << 28) | (2u64 << 24) | (neg_temp_12 << 12) | (0xFu64 << 8) | 82u64;
        let cold = decode_nexus_th(neg_bits, 36).expect("valid negative temp");
        assert!(!cold.battery_ok);
        assert_eq!(cold.channel, 3);
        assert_eq!(cold.temp_c_x10, -45);
        assert_eq!(cold.humidity_pct, 82);
        DecodedFskPacket::NexusWeather(cold).format_summary(&mut summary);
        assert_eq!(summary.as_str(), "WX CH3 ID:A5 -4.5C 82% LOW");

        // Invalid bit count, bad marker, invalid channel 3 (raw 3), humidity > 100 rejected
        assert_eq!(decode_nexus_th(pos_bits, 35), None);
        assert_eq!(decode_nexus_th(pos_bits ^ (1 << 8), 36), None); // marker != 0xF
        assert_eq!(decode_nexus_th(pos_bits | (1 << 26), 36), None); // reserved bit set
        assert_eq!(decode_nexus_th(pos_bits | (3 << 24), 36), None); // channel 4 invalid
        assert_eq!(decode_nexus_th((pos_bits & !0xFF) | 101, 36), None); // humidity > 100
        assert_eq!(decode_nexus_th_bytes(&bytes[..4]), None);
    }
}
