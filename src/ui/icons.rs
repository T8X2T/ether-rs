//! Hand-crafted `24×24` 1-bit monochrome `const` bitmap icons (`72 B` each in Flash, `0 B` `.bss`)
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
                let _ = embedded_graphics::Pixel(pos + Point::new(x, y as i32), fg)
                    .draw(display);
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

#[allow(dead_code)]
pub const ICON_WIFI: [u8; ICON_24_BYTES] = icon24([
    0x000000, 0x000000, 0x03FFC0, 0x0FFFF0, 0x3F00FC, 0x7C003E, 0xF0000F, 0xE07FE7,
    0x01FFF8, 0x07E07E, 0x0F000F, 0x0E0007, 0x003FC0, 0x00FFF0, 0x01F0F8, 0x01C038,
    0x000000, 0x001800, 0x003C00, 0x003C00, 0x001800, 0x000000, 0x000000, 0x000000,
]);

#[allow(dead_code)]
pub const ICON_BLE: [u8; ICON_24_BYTES] = icon24([
    0x000000, 0x001800, 0x001C00, 0x001E00, 0x001F00, 0x061B80, 0x0F19C0, 0x0798E0,
    0x03D9C0, 0x01FB80, 0x00FF00, 0x007E00, 0x007E00, 0x00FF00, 0x01FB80, 0x03D9C0,
    0x0798E0, 0x0F19C0, 0x061B80, 0x001F00, 0x001E00, 0x001C00, 0x001800, 0x000000,
]);

#[allow(dead_code)]
pub const ICON_SUBGHZ: [u8; ICON_24_BYTES] = icon24([
    0x000000, 0x000000, 0x100008, 0x30000C, 0x620046, 0x660066, 0xCC9933, 0xCD99B3,
    0xCD3CB3, 0xCD3CB3, 0xCC9933, 0x661866, 0x621846, 0x30180C, 0x101808, 0x001800,
    0x001800, 0x003C00, 0x003C00, 0x007E00, 0x01FF80, 0x03FFC0, 0x000000, 0x000000,
]);

#[allow(dead_code)]
pub const ICON_BADUSB: [u8; ICON_24_BYTES] = icon24([
    0x000000, 0x00FF00, 0x00FF00, 0x00C300, 0x00DB00, 0x00DB00, 0x00C300, 0x03FFC0,
    0x07FFE0, 0x060060, 0x067E60, 0x067E60, 0x060060, 0x063C60, 0x063C60, 0x060060,
    0x07FFE0, 0x03FFC0, 0x007E00, 0x003C00, 0x003C00, 0x001800, 0x000000, 0x000000,
]);

#[allow(dead_code)]
pub const ICON_INFRARED: [u8; ICON_24_BYTES] = icon24([
    0x000000, 0x007E00, 0x03FFC0, 0x0781E0, 0x0E0070, 0x003C00, 0x00FF00, 0x01C380,
    0x000000, 0x003C00, 0x00FF00, 0x01FF80, 0x03FFC0, 0x03FFC0, 0x03FFC0, 0x01FF80,
    0x00FF00, 0x003C00, 0x001800, 0x001800, 0x001800, 0x001800, 0x000000, 0x000000,
]);

#[allow(dead_code)]
pub const ICON_NFC: [u8; ICON_24_BYTES] = icon24([
    0x000000, 0x000000, 0x1FFFF8, 0x3FFFFC, 0x30000C, 0x33FFCC, 0x37FFEC, 0x36006C,
    0x367E6C, 0x36FF6C, 0x36C36C, 0x36DB6C, 0x36DB6C, 0x36C36C, 0x36FF6C, 0x367E6C,
    0x36006C, 0x37FFEC, 0x33FFCC, 0x30000C, 0x3FFFFC, 0x1FFFF8, 0x000000, 0x000000,
]);

#[allow(dead_code)]
pub const ICON_SCRIPTS: [u8; ICON_24_BYTES] = icon24([
    0x000000, 0x000000, 0x000000, 0x000300, 0x000380, 0x000700, 0x030600, 0x070E00,
    0x0E0C18, 0x1C1C38, 0x381870, 0x7038E0, 0x383070, 0x1C7038, 0x0E601C, 0x07E00E,
    0x03C006, 0x00C000, 0x01C000, 0x018000, 0x000000, 0x000000, 0x000000, 0x000000,
]);

#[allow(dead_code)]
pub const ICON_POWER: [u8; ICON_24_BYTES] = icon24([
    0x000000, 0x001800, 0x001800, 0x001800, 0x019980, 0x0799E0, 0x0F18F0, 0x1E1878,
    0x38181C, 0x38181C, 0x70180E, 0x70180E, 0x70000E, 0x70000E, 0x70000E, 0x38001C,
    0x38001C, 0x1E0078, 0x0F00F0, 0x07FFE0, 0x01FF80, 0x007E00, 0x000000, 0x000000,
]);

#[allow(dead_code)]
pub const ICON_QUICK: [u8; ICON_24_BYTES] = icon24([
    0x000000, 0x0003C0, 0x000780, 0x000F00, 0x001E00, 0x003C00, 0x007800, 0x00F000,
    0x01FFE0, 0x03FFE0, 0x07FFC0, 0x001F80, 0x003F00, 0x007E00, 0x00FC00, 0x01F800,
    0x03F000, 0x07E000, 0x07C000, 0x078000, 0x070000, 0x060000, 0x000000, 0x000000,
]);

#[allow(dead_code)]
pub const ICON_SD: [u8; ICON_24_BYTES] = icon24([
    0x000000, 0x000000, 0x00FFF8, 0x01FFFC, 0x03FFFC, 0x07FFFC, 0x0F555C, 0x1F555C,
    0x1F555C, 0x1FFFFC, 0x1FFFFC, 0x1C001C, 0x1C001C, 0x1C001C, 0x1C001C, 0x1C001C,
    0x1C001C, 0x1C001C, 0x1C001C, 0x1FFFFC, 0x1FFFFC, 0x0FFFF8, 0x000000, 0x000000,
]);

#[allow(dead_code)]
pub const ICON_AUDIO: [u8; ICON_24_BYTES] = icon24([
    0x000000, 0x000000, 0x000300, 0x000700, 0x000F00, 0x001F08, 0x03FF1C, 0x07FF0E,
    0x0FFF26, 0x0FFF36, 0x0FFF36, 0x0FFF36, 0x0FFF36, 0x0FFF26, 0x07FF0E, 0x03FF1C,
    0x001F08, 0x000F00, 0x000700, 0x000300, 0x000000, 0x000000, 0x000000, 0x000000,
]);

#[allow(dead_code)]
pub const ICON_EXTERNAL: [u8; ICON_24_BYTES] = icon24([
    0x000000, 0x000000, 0x01FF80, 0x07FFE0, 0x0E0070, 0x187E18, 0x31FF8C, 0x3381CC,
    0x663C66, 0x667E66, 0x666666, 0x667E66, 0x663C66, 0x3381CC, 0x31FF8C, 0x187E18,
    0x0E1870, 0x0718E0, 0x019980, 0x001800, 0x003C00, 0x007E00, 0x000000, 0x000000,
]);

#[allow(dead_code)]
pub const ICON_CONFIG: [u8; ICON_24_BYTES] = icon24([
    0x000000, 0x000000, 0x003C00, 0x003C00, 0x073CE0, 0x0FFFE0, 0x0FFFE0, 0x1FC3F8,
    0x3F00FC, 0x7E007E, 0x7E007E, 0x7C003E, 0x7C003E, 0x7E007E, 0x7E007E, 0x3F00FC,
    0x1FC3F8, 0x0FFFE0, 0x0FFFE0, 0x073CE0, 0x003C00, 0x003C00, 0x000000, 0x000000,
]);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_24x24_have_exact_72_byte_flash_footprint() {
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
        ] {
            assert_eq!(icon.len(), 72);
            assert!(icon.iter().any(|&b| b != 0));
        }
        assert_eq!(ICON_BOLT_10.len(), 10);
    }
}
