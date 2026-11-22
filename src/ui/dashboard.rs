#[cfg(target_arch = "xtensa")]
use core::fmt::Write;
#[cfg(target_arch = "xtensa")]
use embedded_graphics::{
    mono_font::{MonoTextStyle, ascii::FONT_6X10},
    pixelcolor::Rgb565,
    prelude::*,
    primitives::{Line, PrimitiveStyle, Rectangle},
    text::Text,
};
use heapless::Deque;
#[cfg(target_arch = "xtensa")]
use heapless::String;

#[cfg(target_arch = "xtensa")]
use super::st7789::{SCREEN_HEIGHT, SCREEN_WIDTH, STRIP_HEIGHT, St7789};

pub const MENU_ITEMS: [MenuItem; 5] = [
    MenuItem::SubGhzRx,
    MenuItem::SubGhzTx,
    MenuItem::Ir,
    MenuItem::Nfc,
    MenuItem::Settings,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuItem {
    SubGhzRx,
    SubGhzTx,
    Ir,
    Nfc,
    Settings,
}

impl MenuItem {
    pub const fn label(self) -> &'static str {
        match self {
            Self::SubGhzRx => "Sub-GHz RX",
            Self::SubGhzTx => "Sub-GHz TX",
            Self::Ir => "IR",
            Self::Nfc => "NFC",
            Self::Settings => "Settings",
        }
    }
}

pub struct DashboardState {
    pub freq_mhz: f64,
    pub rssi_history: Deque<i16, 64>,
    pub pulse_count: u32,
    pub selected: usize,
    pub active_mode: MenuItem,
    pub battery_soc: u8,
    pub battery_charging: bool,
}

impl DashboardState {
    pub fn new() -> Self {
        let mut rssi_history = Deque::new();
        let _ = rssi_history.push_back(-110);
        Self {
            freq_mhz: 433.92,
            rssi_history,
            pulse_count: 0,
            selected: 0,
            active_mode: MenuItem::SubGhzRx,
            battery_soc: 100,
            battery_charging: false,
        }
    }

    pub fn push_rssi(&mut self, rssi_dbm: i16) {
        if self.rssi_history.is_full() {
            let _ = self.rssi_history.pop_front();
        }
        let _ = self.rssi_history.push_back(rssi_dbm);
    }

    pub fn move_selection(&mut self, delta: i8) {
        let len = MENU_ITEMS.len() as isize;
        let next = (self.selected as isize + delta as isize).rem_euclid(len);
        self.selected = next as usize;
    }

    pub fn selected_item(&self) -> MenuItem {
        MENU_ITEMS[self.selected]
    }

    #[cfg(target_arch = "xtensa")]
    pub async fn render(&self, display: &mut St7789) {
        let bg = Rgb565::BLACK;
        let mut y = 0u16;
        while y < SCREEN_HEIGHT {
            display.begin_strip(y, bg);
            self.draw_frame(display);
            display.flush_strip().await;
            y += STRIP_HEIGHT;
        }
    }

    #[cfg(target_arch = "xtensa")]
    fn draw_frame(&self, display: &mut St7789) {
        let pri = Rgb565::new(0x1F, 0x30, 0x1F);
        let accent = Rgb565::CSS_CYAN;
        let dim = Rgb565::new(0x0C, 0x18, 0x0C);

        let text_pri = MonoTextStyle::new(&FONT_6X10, pri);
        let text_acc = MonoTextStyle::new(&FONT_6X10, accent);
        let text_sel = MonoTextStyle::new(&FONT_6X10, Rgb565::BLACK);

        let mut hdr: String<48> = String::new();
        let mhz_int = self.freq_mhz as u32;
        let mhz_frac = ((self.freq_mhz - mhz_int as f64) * 100.0 + 0.5) as u32;
        let chg_sym = if self.battery_charging { "+" } else { "" };
        let _ = write!(
            hdr,
            "{}.{:02}M {} P:{} {}%{}",
            mhz_int,
            mhz_frac,
            self.active_mode.label(),
            self.pulse_count,
            self.battery_soc,
            chg_sym
        );
        let _ = Text::new(&hdr, Point::new(6, 12), text_acc).draw(display);

        let _ = Line::new(Point::new(0, 18), Point::new(SCREEN_WIDTH as i32 - 1, 18))
            .into_styled(PrimitiveStyle::with_stroke(dim, 1))
            .draw(display);

        for (idx, item) in MENU_ITEMS.iter().enumerate() {
            let y = 26 + (idx as i32 * 22);
            let rect = Rectangle::new(Point::new(6, y), Size::new(112, 18));
            if idx == self.selected {
                let _ = rect
                    .into_styled(PrimitiveStyle::with_fill(accent))
                    .draw(display);
                let _ = Text::new(item.label(), Point::new(12, y + 12), text_sel).draw(display);
            } else {
                let _ = rect
                    .into_styled(PrimitiveStyle::with_stroke(dim, 1))
                    .draw(display);
                let _ = Text::new(item.label(), Point::new(12, y + 12), text_pri).draw(display);
            }
        }

        let graph_x = 128i32;
        let graph_y = 26i32;
        let graph_w = 186i32;
        let graph_h = 112i32;
        let _ = Rectangle::new(Point::new(graph_x, graph_y), Size::new(graph_w as u32, graph_h as u32))
            .into_styled(PrimitiveStyle::with_stroke(dim, 1))
            .draw(display);

        let latest_rssi = self.rssi_history.back().copied().unwrap_or(-120);
        let mut rssi_lbl: String<24> = String::new();
        let _ = write!(rssi_lbl, "RSSI: {} dBm", latest_rssi);
        let _ = Text::new(&rssi_lbl, Point::new(graph_x + 6, graph_y + 12), text_pri).draw(display);

        let bar_w = (((latest_rssi.clamp(-120, -20) + 120) as i32) * (graph_w - 12)) / 100;
        let _ = Rectangle::new(
            Point::new(graph_x + 6, graph_y + 18),
            Size::new(bar_w.max(1) as u32, 8),
        )
        .into_styled(PrimitiveStyle::with_fill(accent))
        .draw(display);

        let spark_top = graph_y + 34;
        let spark_h = graph_h - 40;
        let mut prev_pt: Option<Point> = None;
        for (i, &rssi) in self.rssi_history.iter().enumerate() {
            let x = graph_x + 6 + ((i as i32 * (graph_w - 12)) / 63);
            let norm = (rssi.clamp(-120, -20) + 120) as i32;
            let y = spark_top + spark_h - ((norm * spark_h) / 100);
            let pt = Point::new(x, y);
            if let Some(p0) = prev_pt {
                let _ = Line::new(p0, pt)
                    .into_styled(PrimitiveStyle::with_stroke(accent, 1))
                    .draw(display);
            }
            prev_pt = Some(pt);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoder_navigation_wraps() {
        let mut dash = DashboardState::new();
        assert_eq!(dash.selected_item(), MenuItem::SubGhzRx);
        dash.move_selection(-1);
        assert_eq!(dash.selected_item(), MenuItem::Settings);
        dash.move_selection(1);
        assert_eq!(dash.selected_item(), MenuItem::SubGhzRx);
        dash.move_selection(2);
        assert_eq!(dash.selected_item(), MenuItem::Ir);
    }

    #[test]
    fn rssi_ring_buffer_evicts_oldest() {
        let mut dash = DashboardState::new();
        for i in 0..70 {
            dash.push_rssi(-100 + i);
        }
        assert_eq!(dash.rssi_history.len(), 64);
        assert_eq!(dash.rssi_history.front().copied(), Some(-94));
        assert_eq!(dash.rssi_history.back().copied(), Some(-31));
    }
}
