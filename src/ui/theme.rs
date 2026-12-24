//! Exact semantic `Rgb565` color palette and 4×2 grid helpers for the `ether-rs` 320×170 UI.
//! Strict `no_std`, zero heap, zero `.bss`.

use embedded_graphics_core::pixelcolor::Rgb565;

/// Convert 24-bit `#RRGGBB` to `Rgb565` at compile time.
pub const fn rgb565(r: u8, g: u8, b: u8) -> Rgb565 {
    Rgb565::new(r >> 3, g >> 2, b >> 3)
}

/// Primary canvas background (`#0A0E17`).
pub const BG_DARK: Rgb565 = rgb565(0x0A, 0x0E, 0x17);
/// Elevated card / status bar / footer surface (`#141C2B`).
pub const SURFACE_CARD: Rgb565 = rgb565(0x14, 0x1C, 0x2B);
/// Subtle card border & hairline divider (`#22304A`).
pub const BORDER_SUBTLE: Rgb565 = rgb565(0x22, 0x30, 0x4A);
/// Primary active / selected border & highlight (`#00F0FF`).
pub const ACCENT_CYAN: Rgb565 = rgb565(0x00, 0xF0, 0xFF);
/// Subtle selected card inner tint (`#0B2836`).
pub const ACCENT_CYAN_DIM: Rgb565 = rgb565(0x0B, 0x28, 0x36);
/// Success / signals / active bars / progress (`#00FF66`).
pub const SIGNAL_GREEN: Rgb565 = rgb565(0x00, 0xFF, 0x66);
/// Warning / peak / active portal badge (`#FF9D00`).
pub const WARN_AMBER: Rgb565 = rgb565(0xFF, 0x9D, 0x00);
/// High-emphasis primary text (`#FFFFFF`).
pub const TEXT_HIGH: Rgb565 = rgb565(0xFF, 0xFF, 0xFF);
/// Muted secondary text & inactive icons (`#7E8E9F`).
pub const TEXT_MUTED: Rgb565 = rgb565(0x7E, 0x8E, 0x9F);

pub const GRID_COLS: usize = 4;
pub const GRID_ROWS: usize = 2;
pub const GRID_PAGE_SIZE: usize = GRID_COLS * GRID_ROWS;

/// Returns `(page_idx, total_pages, page_start_idx)` for a 4×2 paginated grid.
pub const fn grid_page_info(selected: usize, total_items: usize) -> (usize, usize, usize) {
    let total_pages = if total_items == 0 {
        1
    } else {
        total_items.div_ceil(GRID_PAGE_SIZE)
    };
    let page = selected / GRID_PAGE_SIZE;
    let clamped_page = if page >= total_pages {
        total_pages - 1
    } else {
        page
    };
    (clamped_page, total_pages, clamped_page * GRID_PAGE_SIZE)
}

/// Returns `(x, y, width, height)` in 320×170 design space for a 4×2 tile slot (`0..8`)
/// strictly inside `Y: 24..146` (`ORIGIN_X = 7`, `ORIGIN_Y = 30`, `72×52` cards, `6 px` gutters).
pub const fn grid_slot_rect(slot: usize) -> (i32, i32, u32, u32) {
    let col = (slot % GRID_COLS) as i32;
    let row = ((slot / GRID_COLS) % GRID_ROWS) as i32;
    let x = 7 + col * (72 + 6);
    let y = 30 + row * (52 + 6);
    (x, y, 72, 52)
}

/// Safely truncates `label` on a UTF-8 char boundary so its rendered pixel width
/// (`chars * char_w`) never exceeds `max_px`. Zero heap allocation.
pub fn fit_label_for_px(label: &str, max_px: u32, char_w: u32) -> &str {
    let max_chars = (max_px / char_w.max(1)) as usize;
    match label.char_indices().nth(max_chars) {
        Some((byte_idx, _)) => &label[..byte_idx],
        None => label,
    }
}

/// Returns `true` when the top Status Bar should display the active charging indicator:
/// either BQ25896 reports `PreCharge`/`FastCharging`, or BQ27220 reports a positive charge
/// current `>= 25 mA` (25 mA deadband prevents flicker near 0 mA).
pub const fn is_status_charging(pmic_charging: bool, current_ma: i16) -> bool {
    pmic_charging || current_ma >= 25
}

#[cfg(test)]
mod tests {
    use super::*;
    use embedded_graphics_core::pixelcolor::RgbColor;

    #[test]
    fn semantic_palette_rgb565_values_match_design_spec() {
        assert_eq!(BG_DARK, Rgb565::new(0x0A >> 3, 0x0E >> 2, 0x17 >> 3));
        assert_eq!(SURFACE_CARD, Rgb565::new(0x14 >> 3, 0x1C >> 2, 0x2B >> 3));
        assert_eq!(ACCENT_CYAN, Rgb565::new(0, 0xF0 >> 2, 0xFF >> 3));
        assert_eq!(SIGNAL_GREEN, Rgb565::new(0, 0xFF >> 2, 0x66 >> 3));
        assert_eq!(WARN_AMBER, Rgb565::new(0xFF >> 3, 0x9D >> 2, 0));
        assert_eq!(TEXT_HIGH, Rgb565::WHITE);
    }

    #[test]
    fn paginated_4x2_grid_bounds_stay_inside_24_to_146() {
        assert_eq!(grid_page_info(0, 13), (0, 2, 0));
        assert_eq!(grid_page_info(7, 13), (0, 2, 0));
        assert_eq!(grid_page_info(8, 13), (1, 2, 8));
        assert_eq!(grid_page_info(12, 13), (1, 2, 8));

        for slot in 0..GRID_PAGE_SIZE {
            let (x, y, w, h) = grid_slot_rect(slot);
            assert!(x >= 0 && x + w as i32 <= 320);
            assert!(y >= 24 && y + h as i32 <= 146);
        }
    }

    #[test]
    fn fit_label_for_px_and_status_charging_detection() {
        // 64 px inner width at 6 px/char => max 10 chars
        assert_eq!(fit_label_for_px("Config", 64, 6), "Config");
        assert_eq!(fit_label_for_px("Config / Info", 64, 6), "Config / I");
        assert_eq!(fit_label_for_px("NFC/RFID", 64, 6), "NFC/RFID");

        assert!(is_status_charging(true, 0));
        assert!(is_status_charging(true, 543));
        assert!(is_status_charging(false, 25));
        assert!(!is_status_charging(false, 24));
        assert!(!is_status_charging(false, 0));
        assert!(!is_status_charging(false, -180));
    }
}
