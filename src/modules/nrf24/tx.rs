//! Zero-heap Enhanced ShockBurst (ESB) TX & Logitech Unifying HID frame builders.

/// Maximum nRF24L01+ hardware ESB TX payload length in bytes.
#[allow(dead_code)]
pub const NRF24_MAX_PAYLOAD_LEN: usize = 32;
/// Logitech Unifying keepalive frame length (5 bytes).
#[allow(dead_code)]
pub const UNIFYING_KEEPALIVE_LEN: usize = 5;
/// Logitech Unifying unencrypted HID keystroke report length (10 bytes).
#[allow(dead_code)]
pub const UNIFYING_KEY_REPORT_LEN: usize = 10;

/// Returns `true` if `len` is a valid nRF24L01+ ESB payload length (`1..=32` bytes).
#[allow(dead_code)]
#[inline]
pub const fn is_valid_esb_payload_len(len: usize) -> bool {
    len >= 1 && len <= NRF24_MAX_PAYLOAD_LEN
}

/// Computes the Logitech Unifying trailing checksum byte (`(0x100 - sum(frame)) & 0xFF`)
/// such that the modular 8-bit sum of all frame bytes including the checksum is `0`.
#[allow(dead_code)]
#[inline]
pub fn unifying_checksum(frame: &[u8]) -> u8 {
    let mut sum = 0u8;
    for &b in frame {
        sum = sum.wrapping_add(b);
    }
    0u8.wrapping_sub(sum)
}

/// Builds a 5-byte Logitech Unifying keepalive frame (`0x40`) with big-endian `timeout_ms`
/// and trailing Unifying checksum byte.
#[allow(dead_code)]
pub fn build_unifying_keepalive(timeout_ms: u16) -> [u8; UNIFYING_KEEPALIVE_LEN] {
    let mut frame = [
        0x00,
        0x40,
        (timeout_ms >> 8) as u8,
        (timeout_ms & 0xFF) as u8,
        0x00,
    ];
    frame[4] = unifying_checksum(&frame[..4]);
    frame
}

/// Builds a 10-byte Logitech Unifying unencrypted HID keyboard report (`0xC1`)
/// for `(modifier, hid_key)` with trailing Unifying checksum byte.
#[allow(dead_code)]
pub fn build_unifying_key_report(modifier: u8, hid_key: u8) -> [u8; UNIFYING_KEY_REPORT_LEN] {
    let mut frame = [0x00, 0xC1, modifier, hid_key, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];
    frame[9] = unifying_checksum(&frame[..9]);
    frame
}

/// Builds a 10-byte Logitech Unifying HID key-release frame (`modifier = 0, hid_key = 0`).
#[allow(dead_code)]
pub fn build_unifying_key_release() -> [u8; UNIFYING_KEY_REPORT_LEN] {
    build_unifying_key_report(0x00, 0x00)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::nrf24::driver::{Nrf24Vendor, classify_esb_vendor};

    fn sum_mod_256(bytes: &[u8]) -> u8 {
        bytes.iter().fold(0u8, |acc, &b| acc.wrapping_add(b))
    }

    #[test]
    fn unifying_checksum_and_frame_builders_satisfy_zero_sum_invariant() {
        assert_eq!(unifying_checksum(&[]), 0x00);
        assert_eq!(unifying_checksum(&[0x01]), 0xFF);
        assert_eq!(unifying_checksum(&[0xC1]), 0x3F);

        // Keepalive frame (5 bytes)
        let ka = build_unifying_keepalive(0x04B0);
        assert_eq!(ka.len(), UNIFYING_KEEPALIVE_LEN);
        assert_eq!(ka[0], 0x00);
        assert_eq!(ka[1], 0x40);
        assert_eq!(ka[2], 0x04);
        assert_eq!(ka[3], 0xB0);
        assert_eq!(sum_mod_256(&ka), 0);

        // Keystroke report: Left Shift (0x02) + 'A' (0x04)
        let press = build_unifying_key_report(0x02, 0x04);
        assert_eq!(press.len(), UNIFYING_KEY_REPORT_LEN);
        assert_eq!(press[0], 0x00);
        assert_eq!(press[1], 0xC1);
        assert_eq!(press[2], 0x02);
        assert_eq!(press[3], 0x04);
        assert_eq!(&press[4..9], &[0; 5]);
        assert_eq!(sum_mod_256(&press), 0);
        assert_eq!(classify_esb_vendor(&press), Nrf24Vendor::Logitech);

        // Key release report
        let release = build_unifying_key_release();
        assert_eq!(release[1], 0xC1);
        assert_eq!(release[2], 0x00);
        assert_eq!(release[3], 0x00);
        assert_eq!(release[9], 0x3F);
        assert_eq!(sum_mod_256(&release), 0);
    }

    #[test]
    fn esb_payload_length_bounds() {
        assert!(!is_valid_esb_payload_len(0));
        assert!(is_valid_esb_payload_len(1));
        assert!(is_valid_esb_payload_len(UNIFYING_KEEPALIVE_LEN));
        assert!(is_valid_esb_payload_len(UNIFYING_KEY_REPORT_LEN));
        assert!(is_valid_esb_payload_len(32));
        assert!(!is_valid_esb_payload_len(33));
        assert!(!is_valid_esb_payload_len(64));
    }
}
