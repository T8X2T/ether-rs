//! Pixel-perfect `24×24` 1-bit monochrome `const` bitmap icons (`72 B` each in Flash, `0 B` `.bss`)
//! plus a compact `10×10` lightning bolt icon for the `24 px` Status Bar.

#[cfg(target_arch = "xtensa")]
use embedded_graphics::{Drawable, draw_target::DrawTarget, geometry::Point, pixelcolor::Rgb565};

pub const ICON_24_W: usize = 24;
pub const ICON_24_H: usize = 24;
pub const ICON_24_BYTES: usize = (ICON_24_W * ICON_24_H) / 8; // 72 bytes

/// Draws a `24×24` 1-bit monochrome icon (`72 B`) at `pos` with foreground color `fg`.
#[cfg(target_arch = "xtensa")]
#[inline(never)]
pub fn draw_icon_24<D: DrawTarget<Color = Rgb565>>(
    display: &mut D,
    bitmap: &[u8; ICON_24_BYTES],
    pos: Point,
    fg: Rgb565,
) {
    for y in 0..ICON_24_H as i32 {
        for x in 0..ICON_24_W as i32 {
            let byte_idx = (y as usize) * 3 + (x as usize) / 8;
            let bit = 7 - ((x as usize) % 8);
            if (bitmap[byte_idx] >> bit) & 1 != 0 {
                let _ = embedded_graphics::Pixel(pos + Point::new(x, y), fg).draw(display);
            }
        }
    }
}

/// Draws a compact `10×10` 1-bit status-bar icon (10 rows of MSB-aligned `u16` bits).
#[cfg(target_arch = "xtensa")]
#[inline(never)]
pub fn draw_icon_10<D: DrawTarget<Color = Rgb565>>(
    display: &mut D,
    rows: &[u16; 10],
    pos: Point,
    fg: Rgb565,
) {
    for (y, &bits) in rows.iter().enumerate() {
        for x in 0..10 {
            if (bits >> (9 - x)) & 1 != 0 {
                let _ = embedded_graphics::Pixel(pos + Point::new(x, y as i32), fg).draw(display);
            }
        }
    }
}

/// Compact `10×10` lightning bolt glyph for the `24 px` Status Bar charging indicator.
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const ICON_BOLT_10: [u16; 10] = [
    0b0000110000,
    0b0001100000,
    0b0011000000,
    0b0111111100,
    0b0011111100,
    0b0000111000,
    0b0001110000,
    0b0011000000,
    0b0110000000,
    0b0100000000,
];

/// Packs 24 rows of 24-bit pixel masks (bit 23 = leftmost pixel) into a 72-byte 1-bit bitmap.
const fn icon24(rows: [u32; 24]) -> [u8; ICON_24_BYTES] {
    let mut out = [0u8; ICON_24_BYTES];
    let mut i = 0;
    while i < 24 {
        let r = rows[i];
        out[i * 3] = ((r >> 16) & 0xFF) as u8;
        out[i * 3 + 1] = ((r >> 8) & 0xFF) as u8;
        out[i * 3 + 2] = (r & 0xFF) as u8;
        i += 1;
    }
    out
}

/// Mirrors a 12-bit left-half row (`bit 11` = col 0 .. `bit 0` = col 11) into a
/// mathematically exact horizontally symmetric 24-bit row (cols `0..23`).
const fn sym_row(left12: u16) -> u32 {
    let mut right12 = 0u32;
    let mut b = 0u32;
    while b < 12 {
        if ((left12 as u32) >> b) & 1 != 0 {
            right12 |= 1u32 << (11 - b);
        }
        b += 1;
    }
    (((left12 as u32) & 0x0FFF) << 12) | right12
}

/// Builds a strictly horizontally symmetric `24×24` icon from 24 12-bit left-half rows.
const fn sym_icon24(left_rows: [u16; 24]) -> [u8; ICON_24_BYTES] {
    let mut full = [0u32; 24];
    let mut i = 0;
    while i < 24 {
        full[i] = sym_row(left_rows[i]);
        i += 1;
    }
    icon24(full)
}

/// Perfectly symmetric concentric Wi-Fi arcs + centered 4×3 bottom dot.
#[allow(dead_code)]
pub const ICON_WIFI: [u8; ICON_24_BYTES] = sym_icon24([
    0b0000_0000_0000,
    0b0000_0000_0000,
    0b0000_0011_1111,
    0b0000_1111_1111,
    0b0011_1100_0000,
    0b0111_0000_0000,
    0b1110_0000_0000,
    0b1100_0001_1111,
    0b0000_0111_1111,
    0b0001_1110_0000,
    0b0011_1000_0000,
    0b0011_0000_0000,
    0b0000_0000_1111,
    0b0000_0011_1111,
    0b0000_0111_0000,
    0b0000_0110_0000,
    0b0000_0000_0000,
    0b0000_0000_0011,
    0b0000_0000_0011,
    0b0000_0000_0011,
    0b0000_0000_0001,
    0b0000_0000_0000,
    0b0000_0000_0000,
    0b0000_0000_0000,
]);

/// Crisp Bluetooth rune centered around columns 11..12.
#[allow(dead_code)]
pub const ICON_BLE: [u8; ICON_24_BYTES] = icon24([
    0x000000, 0x001800, 0x001C00, 0x001E00, 0x001F00, 0x061B80, 0x0F19C0, 0x0798E0,
    0x03D9C0, 0x01FB80, 0x00FF00, 0x007E00, 0x007E00, 0x00FF00, 0x01FB80, 0x03D9C0,
    0x0798E0, 0x0F19C0, 0x061B80, 0x001F00, 0x001E00, 0x001C00, 0x001800, 0x000000,
]);

/// Symmetric Sub-GHz antenna mast + concentric RF emission waves.
#[allow(dead_code)]
pub const ICON_SUBGHZ: [u8; ICON_24_BYTES] = sym_icon24([
    0b0000_0000_0000,
    0b0000_0000_0000,
    0b0011_0000_0000,
    0b0110_0000_0000,
    0b1100_0110_0000,
    0b1100_1100_0000,
    0b1101_1000_0011,
    0b1101_1000_0011,
    0b1101_1000_0011,
    0b1101_1000_0011,
    0b1100_1100_0001,
    0b1100_0110_0001,
    0b0110_0000_0001,
    0b0011_0000_0001,
    0b0000_0000_0001,
    0b0000_0000_0001,
    0b0000_0000_0011,
    0b0000_0000_0011,
    0b0000_0000_0111,
    0b0000_0000_1111,
    0b0000_0011_1111,
    0b0000_0011_1111,
    0b0000_0000_0000,
    0b0000_0000_0000,
]);

/// Symmetric USB plug / BadUSB stick icon.
#[allow(dead_code)]
pub const ICON_BADUSB: [u8; ICON_24_BYTES] = sym_icon24([
    0b0000_0000_0000,
    0b0000_0011_1111,
    0b0000_0011_1111,
    0b0000_0011_0000,
    0b0000_0011_0110,
    0b0000_0011_0110,
    0b0000_0011_0000,
    0b0000_1111_1111,
    0b0001_1111_1111,
    0b0001_1000_0000,
    0b0001_1011_1111,
    0b0001_1011_1111,
    0b0001_1000_0000,
    0b0001_1001_1111,
    0b0001_1001_1111,
    0b0001_1000_0000,
    0b0001_1111_1111,
    0b0000_1111_1111,
    0b0000_0000_1111,
    0b0000_0000_0011,
    0b0000_0000_0011,
    0b0000_0000_0011,
    0b0000_0000_0000,
    0b0000_0000_0000,
]);

/// Symmetric Infrared LED emitter + top wave arcs.
#[allow(dead_code)]
pub const ICON_INFRARED: [u8; ICON_24_BYTES] = sym_icon24([
    0b0000_0000_0000,
    0b0000_0011_1111,
    0b0000_1111_1111,
    0b0001_1100_0000,
    0b0011_0000_0000,
    0b0000_0001_1111,
    0b0000_0111_1111,
    0b0000_1100_0000,
    0b0000_0000_0000,
    0b0000_0000_1111,
    0b0000_0011_1111,
    0b0000_0111_1111,
    0b0000_1111_1111,
    0b0000_1111_1111,
    0b0000_1111_1111,
    0b0000_0111_1111,
    0b0000_0011_1111,
    0b0000_0000_1111,
    0b0000_0000_0011,
    0b0000_0000_0011,
    0b0000_0000_0011,
    0b0000_0000_0011,
    0b0000_0000_0000,
    0b0000_0000_0000,
]);

/// Symmetric NFC/RFID contactless coil tag.
#[allow(dead_code)]
pub const ICON_NFC: [u8; ICON_24_BYTES] = sym_icon24([
    0b0000_0000_0000,
    0b0000_0000_0000,
    0b0011_1111_1111,
    0b0111_1111_1111,
    0b0110_0000_0000,
    0b0110_1111_1111,
    0b0110_1111_1111,
    0b0110_1100_0000,
    0b0110_1101_1111,
    0b0110_1101_1111,
    0b0110_1101_1000,
    0b0110_1101_1011,
    0b0110_1101_1011,
    0b0110_1101_1000,
    0b0110_1101_1111,
    0b0110_1101_1111,
    0b0110_1100_0000,
    0b0110_1111_1111,
    0b0110_1111_1111,
    0b0110_0000_0000,
    0b0111_1111_1111,
    0b0011_1111_1111,
    0b0000_0000_0000,
    0b0000_0000_0000,
]);

/// Crisp `</>` code glyph for Scripts.
#[allow(dead_code)]
pub const ICON_SCRIPTS: [u8; ICON_24_BYTES] = icon24([
    0x000000, 0x000000, 0x000000, 0x000380, 0x000380, 0x000700, 0x030700, 0x070E00,
    0x0E0E18, 0x1C1C38, 0x381C70, 0x7038E0, 0x383870, 0x1C7038, 0x0E701C, 0x07E00E,
    0x03E006, 0x01C000, 0x01C000, 0x018000, 0x000000, 0x000000, 0x000000, 0x000000,
]);

/// Symmetric Power button symbol (ring + top vertical bar).
#[allow(dead_code)]
pub const ICON_POWER: [u8; ICON_24_BYTES] = sym_icon24([
    0b0000_0000_0000,
    0b0000_0000_0001,
    0b0000_0000_0001,
    0b0000_0000_0001,
    0b0000_0110_0001,
    0b0000_1110_0001,
    0b0001_1100_0001,
    0b0011_1000_0001,
    0b0011_0000_0001,
    0b0111_0000_0001,
    0b0110_0000_0001,
    0b0110_0000_0001,
    0b0110_0000_0000,
    0b0110_0000_0000,
    0b0110_0000_0000,
    0b0111_0000_0000,
    0b0011_0000_0000,
    0b0011_1000_0000,
    0b0001_1100_0000,
    0b0000_1111_1111,
    0b0000_0111_1111,
    0b0000_0001_1111,
    0b0000_0000_0000,
    0b0000_0000_0000,
]);

/// Crisp lightning bolt for Quick Launch.
#[allow(dead_code)]
pub const ICON_QUICK: [u8; ICON_24_BYTES] = icon24([
    0x000000, 0x0003C0, 0x000780, 0x000F00, 0x001E00, 0x003C00, 0x007800, 0x00F000,
    0x01FFE0, 0x03FFE0, 0x07FFC0, 0x001F80, 0x003F00, 0x007E00, 0x00FC00, 0x01F800,
    0x03F000, 0x07E000, 0x07C000, 0x078000, 0x070000, 0x060000, 0x000000, 0x000000,
]);

/// Crisp SD card / folder icon for Files.
#[allow(dead_code)]
pub const ICON_SD: [u8; ICON_24_BYTES] = icon24([
    0x000000, 0x000000, 0x00FFF8, 0x01FFFC, 0x03FFFC, 0x07FFFC, 0x0F555C, 0x1F555C,
    0x1F555C, 0x1FFFFC, 0x1FFFFC, 0x1C001C, 0x1C001C, 0x1C001C, 0x1C001C, 0x1C001C,
    0x1C001C, 0x1C001C, 0x1C001C, 0x1FFFFC, 0x1FFFFC, 0x0FFFF8, 0x000000, 0x000000,
]);

/// Crisp speaker + sound waves for Audio.
#[allow(dead_code)]
pub const ICON_AUDIO: [u8; ICON_24_BYTES] = icon24([
    0x000000, 0x000000, 0x000300, 0x000700, 0x000F00, 0x001F08, 0x03FF1C, 0x07FF0E,
    0x0FFF26, 0x0FFF36, 0x0FFF36, 0x0FFF36, 0x0FFF36, 0x0FFF26, 0x07FF0E, 0x03FF1C,
    0x001F08, 0x000F00, 0x000700, 0x000300, 0x000000, 0x000000, 0x000000, 0x000000,
]);

/// Symmetric 2.4G / External transceiver chip + antenna.
#[allow(dead_code)]
pub const ICON_EXTERNAL: [u8; ICON_24_BYTES] = sym_icon24([
    0b0000_0000_0000,
    0b0000_0000_0000,
    0b0000_0111_1111,
    0b0001_1111_1111,
    0b0011_1000_0000,
    0b0110_0001_1111,
    0b1100_0111_1111,
    0b1100_1110_0000,
    0b1101_1000_1111,
    0b1101_1001_1111,
    0b1101_1001_1000,
    0b1101_1001_1111,
    0b1101_1000_1111,
    0b1100_1110_0000,
    0b1100_0111_1111,
    0b0110_0001_1111,
    0b0011_1000_0001,
    0b0001_1100_0001,
    0b0000_0110_0001,
    0b0000_0000_0001,
    0b0000_0000_0011,
    0b0000_0000_0111,
    0b0000_0000_0000,
    0b0000_0000_0000,
]);

/// Symmetric 8-tooth Config gear icon.
#[allow(dead_code)]
pub const ICON_CONFIG: [u8; ICON_24_BYTES] = sym_icon24([
    0b0000_0000_0000,
    0b0000_0000_0000,
    0b0000_0000_0011,
    0b0000_0000_0011,
    0b0000_1100_0011,
    0b0001_1111_1111,
    0b0001_1111_1111,
    0b0000_1111_0000,
    0b0001_1100_0000,
    0b0011_1000_0000,
    0b1111_1000_0000,
    0b1111_0000_0000,
    0b1111_0000_0000,
    0b1111_1000_0000,
    0b0011_1000_0000,
    0b0001_1100_0000,
    0b0000_1111_0000,
    0b0001_1111_1111,
    0b0001_1111_1111,
    0b0000_1100_0011,
    0b0000_0000_0011,
    0b0000_0000_0011,
    0b0000_0000_0000,
    0b0000_0000_0000,
]);

/// Symmetric USB Mass Storage / SD-to-USB drive icon.
#[allow(dead_code)]
pub const ICON_USB_STORAGE: [u8; ICON_24_BYTES] = sym_icon24([
    0b0000_0000_0000,
    0b0000_0011_1111,
    0b0000_0011_1111,
    0b0000_0011_0000,
    0b0000_0011_0110,
    0b0000_0011_0110,
    0b0000_0011_0000,
    0b0001_1111_1111,
    0b0011_1111_1111,
    0b0011_0000_0000,
    0b0011_0000_0011,
    0b0011_0000_0111,
    0b0011_0000_1111,
    0b0011_0000_0011,
    0b0011_0000_0011,
    0b0011_0000_0011,
    0b0011_0011_1111,
    0b0011_0011_1111,
    0b0011_0000_0000,
    0b0011_1111_1111,
    0b0001_1111_1111,
    0b0000_0000_0000,
    0b0000_0000_0000,
    0b0000_0000_0000,
]);

#[cfg(test)]
mod tests {
    use super::*;

    fn row_u24(icon: &[u8; ICON_24_BYTES], y: usize) -> u32 {
        ((icon[y * 3] as u32) << 16) | ((icon[y * 3 + 1] as u32) << 8) | (icon[y * 3 + 2] as u32)
    }

    fn is_horizontally_symmetric(icon: &[u8; ICON_24_BYTES]) -> bool {
        for y in 0..24 {
            let r = row_u24(icon, y);
            for x in 0..12 {
                let left = (r >> (23 - x)) & 1;
                let right = (r >> x) & 1;
                if left != right {
                    return false;
                }
            }
        }
        true
    }

    #[test]
    fn icons_24x24_have_exact_72_byte_footprint_and_strict_symmetry() {
        assert_eq!(ICON_24_BYTES, 72);
        for icon in [
            &ICON_WIFI,
            &ICON_BLE,
            &ICON_SUBGHZ,
            &ICON_BADUSB,
            &ICON_INFRARED,
            &ICON_NFC,
            &ICON_SCRIPTS,
            &ICON_POWER,
            &ICON_QUICK,
            &ICON_SD,
            &ICON_AUDIO,
            &ICON_EXTERNAL,
            &ICON_CONFIG,
            &ICON_USB_STORAGE,
        ] {
            assert_eq!(icon.len(), 72);
            assert!(icon.iter().any(|&b| b != 0));
        }

        for sym in [
            &ICON_WIFI,
            &ICON_SUBGHZ,
            &ICON_BADUSB,
            &ICON_INFRARED,
            &ICON_NFC,
            &ICON_POWER,
            &ICON_EXTERNAL,
            &ICON_CONFIG,
            &ICON_USB_STORAGE,
        ] {
            assert!(is_horizontally_symmetric(sym));
        }
        assert_eq!(ICON_BOLT_10.len(), 10);
    }
}
