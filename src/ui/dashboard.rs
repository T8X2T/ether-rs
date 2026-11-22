#[cfg(target_arch = "xtensa")]
use core::fmt::Write;
use crate::modules::{
    ir::protocols::IrFrame,
    nfc::protocols::NfcDeviceType,
    rf::protocols::DecodedSubGhz,
};
#[cfg(target_arch = "xtensa")]
use crate::hal::display::{SCREEN_HEIGHT, SCREEN_WIDTH, STRIP_HEIGHT, St7789};
#[cfg(target_arch = "xtensa")]
use embedded_graphics::{
    mono_font::{MonoTextStyle, ascii::FONT_6X10},
    pixelcolor::Rgb565,
    prelude::*,
    primitives::{Line, PrimitiveStyle, Rectangle},
    text::Text,
};
use heapless::{Deque, Vec};
#[cfg(target_arch = "xtensa")]
use heapless::String;

use super::menu::{MenuAction, MenuId, MenuNavigator};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActiveView {
    Menu,
    SubGhzLive,
    SubGhzAnalyzer,
    IrLive,
    NfcLive,
    BatteryPmic,
    DeviceInfo,
}

pub struct DashboardState {
    pub nav: MenuNavigator,
    pub active_view: ActiveView,
    pub active_title: &'static str,
    pub freq_mhz: f64,
    pub rssi_history: Deque<i16, 64>,
    pub pulse_count: u32,
    pub last_decoded: Option<DecodedSubGhz>,
    pub last_ir: Option<IrFrame>,
    pub last_nfc_type: Option<NfcDeviceType>,
    pub last_nfc_uid: Vec<u8, 10>,
    pub analyzer_rssi: [i16; 7],
    pub analyzer_peak_idx: usize,
    pub analyzer_peak_dbm: i16,
    pub battery_soc: u8,
    pub battery_mv: u16,
    pub battery_ma: i16,
    pub battery_charging: bool,
    pub sd_mounted: bool,
    pub led_brightness_pct: u8,
    pub sleep_countdown: Option<u8>,
    pub dirty_status: bool,
    pub dirty_body: bool,
}

impl DashboardState {
    pub fn new() -> Self {
        let mut rssi_history = Deque::new();
        let _ = rssi_history.push_back(-110);
        Self {
            nav: MenuNavigator::new(),
            active_view: ActiveView::Menu,
            active_title: MenuId::Root.title(),
            freq_mhz: 433.92,
            rssi_history,
            pulse_count: 0,
            last_decoded: None,
            last_ir: None,
            last_nfc_type: None,
            last_nfc_uid: Vec::new(),
            analyzer_rssi: [-120; 7],
            analyzer_peak_idx: 4,
            analyzer_peak_dbm: -120,
            battery_soc: 100,
            battery_mv: 4200,
            battery_ma: 0,
            battery_charging: false,
            sd_mounted: false,
            led_brightness_pct: 25,
            sleep_countdown: None,
            dirty_status: true,
            dirty_body: true,
        }
    }

    pub fn push_rssi(&mut self, rssi_dbm: i16) {
        if self.rssi_history.is_full() {
            let _ = self.rssi_history.pop_front();
        }
        let _ = self.rssi_history.push_back(rssi_dbm);
        if self.active_view == ActiveView::SubGhzLive {
            self.dirty_body = true;
        }
    }

    pub fn move_selection(&mut self, delta: i8) {
        if self.active_view != ActiveView::Menu {
            return;
        }
        self.nav.move_by(delta);
        self.dirty_body = true;
    }

    pub fn select(&mut self) -> Option<MenuAction> {
        let entry = self.nav.selected_item();
        match entry.action {
            MenuAction::OpenSubmenu(sub) => {
                self.nav.enter_submenu(sub);
                self.active_view = ActiveView::Menu;
                self.active_title = self.nav.list.title;
                self.dirty_status = true;
                self.dirty_body = true;
                None
            }
            MenuAction::SubGhzRead => {
                self.active_view = ActiveView::SubGhzLive;
                self.active_title = "Sub-GHz RX";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::SubGhzFreqAnalyzer => {
                self.active_view = ActiveView::SubGhzAnalyzer;
                self.active_title = "Freq Analyzer";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::IrRead => {
                self.active_view = ActiveView::IrLive;
                self.active_title = "IR Receiver";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::NfcReadTag | MenuAction::NfcMifareDump | MenuAction::NfcSaved => {
                self.active_view = ActiveView::NfcLive;
                self.active_title = "NFC Reader";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigBatteryPmic => {
                self.active_view = ActiveView::BatteryPmic;
                self.active_title = "Battery & PMIC";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigDeviceInfo => {
                self.active_view = ActiveView::DeviceInfo;
                self.active_title = "Device Info";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigLedBrightness => {
                self.led_brightness_pct = match self.led_brightness_pct {
                    0 => 25,
                    25 => 50,
                    50 => 100,
                    _ => 0,
                };
                self.dirty_body = true;
                Some(entry.action)
            }
            other => Some(other),
        }
    }

    pub fn back(&mut self) -> bool {
        if self.active_view != ActiveView::Menu {
            self.active_view = ActiveView::Menu;
            self.active_title = self.nav.current.title();
            self.dirty_status = true;
            self.dirty_body = true;
            return true;
        }
        if self.nav.pop() {
            self.active_title = self.nav.current.title();
            self.dirty_status = true;
            self.dirty_body = true;
            return true;
        }
        false
    }

    #[cfg(target_arch = "xtensa")]
    pub async fn render_dirty(&mut self, display: &mut St7789) {
        let bg = Rgb565::BLACK;
        let y_start = if self.dirty_status { 0 } else { 20 };
        let y_end = if self.dirty_body {
            SCREEN_HEIGHT
        } else if self.dirty_status {
            30
        } else {
            return;
        };

        let mut y = y_start;
        while y < y_end {
            display.begin_strip(y, bg);
            self.draw_frame(display);
            display.flush_strip().await;
            y += STRIP_HEIGHT;
        }

        self.dirty_status = false;
        self.dirty_body = false;
    }

    #[cfg(target_arch = "xtensa")]
    fn draw_frame(&self, display: &mut St7789) {
        let pri = Rgb565::new(0x0F, 0x3E, 0x1F);
        let sec = Rgb565::WHITE;
        let dim = Rgb565::new(0x08, 0x10, 0x08);
        let warn = Rgb565::RED;
        let chg = Rgb565::YELLOW;

        let text_pri = MonoTextStyle::new(&FONT_6X10, pri);
        let text_sec = MonoTextStyle::new(&FONT_6X10, sec);
        let text_sel = MonoTextStyle::new(&FONT_6X10, Rgb565::BLACK);
        let text_warn = MonoTextStyle::new(&FONT_6X10, warn);
        let text_chg = MonoTextStyle::new(&FONT_6X10, chg);

        if let Some(sec_left) = self.sleep_countdown {
            let _ = Rectangle::new(Point::new(0, 0), Size::new(SCREEN_WIDTH as u32, 22))
                .into_styled(PrimitiveStyle::with_fill(warn))
                .draw(display);
            let mut msg: String<32> = String::new();
            let _ = write!(msg, "DEEP SLEEP IN {}/3", sec_left);
            let _ = Text::new(&msg, Point::new(96, 14), text_sel).draw(display);
        } else {
            let _ = Text::new(self.active_title, Point::new(6, 14), text_pri).draw(display);

            let sd_style = if self.sd_mounted { text_pri } else { text_warn };
            let _ = Text::new(
                if self.sd_mounted { "SD" } else { "--" },
                Point::new(178, 14),
                sd_style,
            )
            .draw(display);

            let mut bat: String<24> = String::new();
            let v_whole = self.battery_mv / 1000;
            let v_frac = (self.battery_mv % 1000) / 10;
            let bolt = if self.battery_charging { "+" } else { "" };
            let _ = write!(bat, "{}{}% {}.{:02}V", bolt, self.battery_soc, v_whole, v_frac);
            let bat_style = if self.battery_charging {
                text_chg
            } else {
                text_sec
            };
            let _ = Text::new(&bat, Point::new(204, 14), bat_style).draw(display);
        }

        let _ = Line::new(Point::new(0, 21), Point::new(SCREEN_WIDTH as i32 - 1, 21))
            .into_styled(PrimitiveStyle::with_stroke(dim, 1))
            .draw(display);

        match self.active_view {
            ActiveView::Menu => {
                const VISIBLE_ROWS: usize = 5;
                let start = if self.nav.selected >= VISIBLE_ROWS {
                    self.nav.selected + 1 - VISIBLE_ROWS
                } else {
                    0
                };
                for (row, entry) in self
                    .nav
                    .list
                    .as_slice()
                    .iter()
                    .enumerate()
                    .skip(start)
                    .take(VISIBLE_ROWS)
                {
                    let y = 28 + ((row - start) as i32 * 26);
                    let rect = Rectangle::new(Point::new(8, y), Size::new(304, 22));
                    if row == self.nav.selected {
                        let _ = rect
                            .into_styled(PrimitiveStyle::with_fill(pri))
                            .draw(display);
                        let _ = Text::new(entry.label, Point::new(16, y + 14), text_sel)
                            .draw(display);
                    } else {
                        let _ = rect
                            .into_styled(PrimitiveStyle::with_stroke(dim, 1))
                            .draw(display);
                        let _ = Text::new(entry.label, Point::new(16, y + 14), text_sec)
                            .draw(display);
                    }
                    if matches!(entry.action, MenuAction::ConfigLedBrightness) {
                        let mut pct: String<8> = String::new();
                        let _ = write!(pct, "{}%", self.led_brightness_pct);
                        let st = if row == self.nav.selected {
                            text_sel
                        } else {
                            text_pri
                        };
                        let _ = Text::new(&pct, Point::new(274, y + 14), st).draw(display);
                    }
                }
            }
            ActiveView::SubGhzLive => {
                let mut hdr: String<40> = String::new();
                let mhz_int = self.freq_mhz as u32;
                let mhz_frac = ((self.freq_mhz - mhz_int as f64) * 100.0 + 0.5) as u32;
                let _ = write!(
                    hdr,
                    "Freq: {}.{:02} MHz   Pulses: {}",
                    mhz_int, mhz_frac, self.pulse_count
                );
                let _ = Text::new(&hdr, Point::new(10, 38), text_pri).draw(display);

                let latest_rssi = self.rssi_history.back().copied().unwrap_or(-120);
                let mut rssi_lbl: String<24> = String::new();
                let _ = write!(rssi_lbl, "RSSI: {} dBm", latest_rssi);
                let _ = Text::new(&rssi_lbl, Point::new(10, 54), text_sec).draw(display);

                let bar_w = (((latest_rssi.clamp(-120, -20) + 120) as i32) * 296) / 100;
                let _ = Rectangle::new(Point::new(10, 62), Size::new(bar_w.max(2) as u32, 8))
                    .into_styled(PrimitiveStyle::with_fill(pri))
                    .draw(display);

                let _ = Rectangle::new(Point::new(10, 74), Size::new(300, 48))
                    .into_styled(PrimitiveStyle::with_stroke(dim, 1))
                    .draw(display);

                let mut prev_pt: Option<Point> = None;
                for (i, &rssi) in self.rssi_history.iter().enumerate() {
                    let x = 14 + ((i as i32 * 292) / 63);
                    let norm = (rssi.clamp(-120, -20) + 120) as i32;
                    let y = 118 - ((norm * 40) / 100);
                    let pt = Point::new(x, y);
                    if let Some(p0) = prev_pt {
                        let _ = Line::new(p0, pt)
                            .into_styled(PrimitiveStyle::with_stroke(pri, 1))
                            .draw(display);
                    }
                    prev_pt = Some(pt);
                }

                if let Some(dec) = self.last_decoded {
                    let mut p_line: String<48> = String::new();
                    let _ = write!(
                        p_line,
                        "{} {}b TE:{}us",
                        dec.protocol.flipper_name(),
                        dec.bits,
                        dec.te_us
                    );
                    let _ = Text::new(&p_line, Point::new(10, 136), text_pri).draw(display);
                    let mut k_line: String<48> = String::new();
                    let _ = write!(k_line, "Key: 0x{:X}  [SEL:TX HOLD:Save]", dec.key);
                    let _ = Text::new(&k_line, Point::new(10, 152), text_sec).draw(display);
                } else {
                    let _ = Text::new("Waiting OOK frame...", Point::new(10, 144), text_sec)
                        .draw(display);
                }
            }
            ActiveView::SubGhzAnalyzer => {
                const LABELS: [&str; 7] = ["300", "304", "315", "390", "434", "868", "915"];
                let peak_mhz =
                    crate::modules::rf::cc1101::ISM_SCAN_FREQS_MHZ[self.analyzer_peak_idx];
                let mut hdr: String<40> = String::new();
                let mhz_int = peak_mhz as u32;
                let mhz_frac = ((peak_mhz - mhz_int as f64) * 100.0 + 0.5) as u32;
                let peak_style =
                    if self.analyzer_peak_dbm > crate::modules::rf::cc1101::PEAK_RSSI_THRESHOLD_DBM {
                        text_warn
                    } else {
                        text_pri
                    };
                let _ = write!(
                    hdr,
                    "Peak: {}.{:02} MHz ({} dBm)",
                    mhz_int, mhz_frac, self.analyzer_peak_dbm
                );
                let _ = Text::new(&hdr, Point::new(10, 36), peak_style).draw(display);

                for (i, &rssi) in self.analyzer_rssi.iter().enumerate() {
                    let x = 14 + (i as i32 * 42);
                    let norm = (rssi.clamp(-120, -20) + 120) as i32;
                    let h = ((norm * 92) / 100).max(2);
                    let color = if i == self.analyzer_peak_idx
                        && self.analyzer_peak_dbm
                            > crate::modules::rf::cc1101::PEAK_RSSI_THRESHOLD_DBM
                    {
                        warn
                    } else {
                        pri
                    };
                    let _ = Rectangle::new(Point::new(x, 142 - h), Size::new(26, h as u32))
                        .into_styled(PrimitiveStyle::with_fill(color))
                        .draw(display);
                    let _ = Text::new(LABELS[i], Point::new(x + 3, 156), text_sec).draw(display);
                }
            }
            ActiveView::IrLive => {
                if let Some(ir) = self.last_ir {
                    let mut l1: String<40> = String::new();
                    let mut l2: String<40> = String::new();
                    let _ = write!(
                        l1,
                        "Proto: {} ({} kHz)",
                        ir.protocol.flipper_name(),
                        ir.protocol.carrier_hz() / 1000
                    );
                    let _ = write!(l2, "Addr: 0x{:04X}  Cmd: 0x{:02X}", ir.address, ir.command);
                    let _ = Text::new(&l1, Point::new(14, 52), text_pri).draw(display);
                    let _ = Text::new(&l2, Point::new(14, 74), text_sec).draw(display);
                    let _ = Text::new("[SEL: Replay  HOLD: Save .ir]", Point::new(14, 108), text_sec)
                        .draw(display);
                } else {
                    let _ = Text::new("Listening IR (GPIO1)...", Point::new(14, 60), text_pri)
                        .draw(display);
                }
            }
            ActiveView::NfcLive => {
                if let Some(dev_type) = self.last_nfc_type {
                    let mut l1: String<40> = String::new();
                    let mut l2: String<40> = String::new();
                    let _ = write!(l1, "Type: {}", dev_type.flipper_name());
                    let _ = l2.push_str("UID :");
                    for &b in &self.last_nfc_uid {
                        let _ = write!(l2, " {:02X}", b);
                    }
                    let _ = Text::new(&l1, Point::new(14, 52), text_pri).draw(display);
                    let _ = Text::new(&l2, Point::new(14, 74), text_sec).draw(display);
                    let _ = Text::new("[HOLD: Save .nfc]", Point::new(14, 108), text_sec)
                        .draw(display);
                } else {
                    let _ = Text::new("Scanning ISO14443A...", Point::new(14, 60), text_pri)
                        .draw(display);
                }
            }
            ActiveView::BatteryPmic => {
                let mut line1: String<40> = String::new();
                let mut line2: String<40> = String::new();
                let mut line3: String<40> = String::new();
                let _ = write!(line1, "BQ27220 SoC : {}%", self.battery_soc);
                let _ = write!(line2, "Voltage     : {} mV", self.battery_mv);
                let _ = write!(line3, "Current     : {} mA", self.battery_ma);
                let _ = Text::new(&line1, Point::new(14, 48), text_pri).draw(display);
                let _ = Text::new(&line2, Point::new(14, 70), text_sec).draw(display);
                let _ = Text::new(&line3, Point::new(14, 92), text_sec).draw(display);
                let chg_str = if self.battery_charging {
                    "BQ25896     : CHARGING"
                } else {
                    "BQ25896     : DISCHARGING"
                };
                let _ = Text::new(chg_str, Point::new(14, 114), text_chg).draw(display);
            }
            ActiveView::DeviceInfo => {
                let _ = Text::new("Board : LilyGO T-Embed CC1101", Point::new(14, 48), text_pri)
                    .draw(display);
                let _ = Text::new("MCU   : ESP32-S3 (no_std Rust)", Point::new(14, 70), text_sec)
                    .draw(display);
                let _ = Text::new("RF    : CC1101 + RMT CH1/CH6", Point::new(14, 92), text_sec)
                    .draw(display);
                let _ = Text::new("NFC/IR: PN532 I2C + RMT CH0/CH4", Point::new(14, 114), text_sec)
                    .draw(display);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hierarchical_menu_enter_back_and_wrap() {
        let mut dash = DashboardState::new();
        assert_eq!(dash.nav.current, MenuId::Root);
        assert_eq!(dash.nav.selected, 0);

        dash.move_selection(-1);
        assert_eq!(dash.nav.selected, 7);
        assert_eq!(dash.nav.selected_item().label, "Config / Info");

        assert_eq!(dash.select(), None);
        assert_eq!(dash.nav.current, MenuId::Config);
        assert_eq!(dash.nav.selected, 0);

        assert_eq!(dash.select(), Some(MenuAction::ConfigBatteryPmic));
        assert_eq!(dash.active_view, ActiveView::BatteryPmic);

        assert!(dash.back());
        assert_eq!(dash.active_view, ActiveView::Menu);
        assert_eq!(dash.nav.current, MenuId::Config);

        assert!(dash.back());
        assert_eq!(dash.nav.current, MenuId::Root);
        assert_eq!(dash.nav.selected, 7);
        assert!(!dash.back());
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
