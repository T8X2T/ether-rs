use super::*;

impl DashboardState {
    pub fn enter_ducky_view(&mut self, script_name: &str) {
        self.active_view = ActiveView::UsbDucky;
        self.active_title = "USB Ducky";
        self.ducky_script_name.clear();
        let _ = self.ducky_script_name.push_str(script_name);
        self.ducky_reports_sent = 0;
        self.ducky_lines = 0;
        self.ducky_running = true;
        self.dirty_status = true;
        self.dirty_body = true;
    }


    pub fn enter_script_runner(&mut self) {
        self.active_view = ActiveView::ScriptRunner;
        self.active_title = "Script VM";
        self.dirty_status = true;
        self.dirty_body = true;
    }


    #[cfg(target_arch = "xtensa")]
    #[inline(never)]
    pub(super) fn draw_header(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        strip_y: u16,
        p: &DrawPalette,
    ) {
        use crate::ui::icons::{ICON_BOLT_10, draw_icon_10};
        use crate::ui::theme::{
            BORDER_SUBTLE, SIGNAL_GREEN, SURFACE_CARD, TEXT_HIGH, TEXT_MUTED, WARN_AMBER,
            fit_label_for_px, is_status_charging,
        };
        let (pri, warn, text_pri, text_sel, text_warn) =
            (p.pri, p.warn, p.text_pri, p.text_sel, p.text_warn);
        if strip_y < layout.header().bottom() {
            if let Some(sec_left) = self.sleep_countdown {
                let _ = Rectangle::new(layout.point(0, 0), layout.panel_size(0, 0, 24))
                    .into_styled(PrimitiveStyle::with_fill(warn))
                    .draw(display);
                let mut msg: String<32> = String::new();
                let _ = write!(msg, "DEEP SLEEP IN {}/3", sec_left);
                let _ = Text::new(&msg, layout.header_point(96), text_sel).draw(display);
            } else if let Some(toast) = self.toast_msg {
                let _ = Rectangle::new(layout.point(0, 0), layout.panel_size(0, 0, 24))
                    .into_styled(PrimitiveStyle::with_fill(pri))
                    .draw(display);
                let safe_toast = fit_label_for_px(toast, 304, 6);
                let _ = Text::new(safe_toast, layout.header_point(8), text_sel).draw(display);
            } else {
                let _ = Rectangle::new(layout.point(0, 0), layout.panel_size(0, 0, 24))
                    .into_styled(PrimitiveStyle::with_fill(SURFACE_CARD))
                    .draw(display);
                let safe_title = fit_label_for_px(self.active_title, 180, 6);
                let _ = Text::new(safe_title, layout.header_point(8), text_pri).draw(display);

                if BOARD_CAPABILITIES.sd {
                    let sd_style = if self.sd_mounted {
                        MonoTextStyle::new(&FONT_6X10, SIGNAL_GREEN)
                    } else {
                        text_warn
                    };
                    let _ = Text::new(
                        if self.sd_mounted { "SD[OK]" } else { "NO SD" },
                        layout.header_point(192),
                        sd_style,
                    )
                    .draw(display);
                }

                if BOARD_CAPABILITIES.battery_gauge {
                    let charging = is_status_charging(self.battery_charging, self.battery_ma);
                    if charging {
                        draw_icon_10(display, &ICON_BOLT_10, layout.point(236, 7), WARN_AMBER);
                    }
                    // Graphical battery icon + % (matches tools/ui-sim status bar)
                    let bat_x = 248;
                    let bat_y = 7;
                    let outline_col = if charging { SIGNAL_GREEN } else { TEXT_MUTED };
                    let _ = Rectangle::new(layout.point(bat_x, bat_y), layout.size(22, 10))
                        .into_styled(PrimitiveStyle::with_stroke(outline_col, 1))
                        .draw(display);
                    let _ = Rectangle::new(layout.point(bat_x + 22, bat_y + 3), layout.size(2, 4))
                        .into_styled(PrimitiveStyle::with_fill(outline_col))
                        .draw(display);
                    let fill_w = ((self.battery_soc.min(100) as u32) * 18) / 100;
                    let fill_col = if charging {
                        SIGNAL_GREEN
                    } else if self.battery_soc <= 20 {
                        WARN_AMBER
                    } else {
                        pri
                    };
                    if fill_w > 0 {
                        let _ = Rectangle::new(
                            layout.point(bat_x + 2, bat_y + 2),
                            layout.size(fill_w, 6),
                        )
                        .into_styled(PrimitiveStyle::with_fill(fill_col))
                        .draw(display);
                    }
                    let mut pct: String<8> = String::new();
                    if charging {
                        let _ = write!(pct, "+{}%", self.battery_soc.min(100));
                    } else {
                        let _ = write!(pct, "{}%", self.battery_soc.min(100));
                    }
                    let pct_col = if charging { SIGNAL_GREEN } else { TEXT_HIGH };
                    let _ = Text::new(
                        &pct,
                        layout.header_point(276),
                        MonoTextStyle::new(&FONT_6X10, pct_col),
                    )
                    .draw(display);
                }
            }

            let _ = Line::new(
                layout.point(0, 23),
                layout.point(DESIGN_WIDTH as i32 - 1, 23),
            )
            .into_styled(PrimitiveStyle::with_stroke(BORDER_SUBTLE, 1))
            .draw(display);
        }
    }

    #[cfg(target_arch = "xtensa")]
    #[inline(never)]
    pub(super) fn draw_footer(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        strip_y: u16,
        _p: &DrawPalette,
    ) {
        use crate::ui::theme::{BORDER_SUBTLE, SURFACE_CARD, TEXT_MUTED, grid_page_info};
        let footer_y = layout.footer().y;
        if strip_y.saturating_add(STRIP_HEIGHT) <= footer_y {
            return;
        }
        // Full-screen QWERTY keyboard uses Y: 24..170 for key rows
        if self.active_view == ActiveView::QwertyKeyboard {
            return;
        }
        let _ = Rectangle::new(layout.point(0, 146), layout.panel_size(0, 0, 24))
            .into_styled(PrimitiveStyle::with_fill(SURFACE_CARD))
            .draw(display);
        let _ = Line::new(
            layout.point(0, 146),
            layout.point(DESIGN_WIDTH as i32 - 1, 146),
        )
        .into_styled(PrimitiveStyle::with_stroke(BORDER_SUBTLE, 1))
        .draw(display);

        let muted = MonoTextStyle::new(&FONT_6X10, TEXT_MUTED);
        if self.active_view == ActiveView::Menu && self.nav.current == MenuId::Root {
            let (page, total_pages, _) =
                grid_page_info(self.nav.selected, self.nav.list.as_slice().len());
            let mut hint: String<52> = String::new();
            let _ = write!(
                hint,
                "[TURN] NAV  [PRESS] OPEN  P{}/{}",
                page + 1,
                total_pages
            );
            let _ = Text::new(&hint, layout.point(8, 161), muted).draw(display);
            return;
        }
        let hints = match self.active_view {
            ActiveView::Menu => "[TURN] NAV  [PRESS] SELECT  [BACK] UP",
            ActiveView::SubGhzAnalyzer => "[PRESS] RAW CAPTURE  *  [BACK] EXIT",
            ActiveView::SubGhzLive => "[PRESS] TX REPLAY  [HOLD] SAVE  [BACK] EXIT",
            ActiveView::SubGhzWaterfall => "[TURN] CUR  [PRESS] RX  [HOLD] BAND",
            ActiveView::SubGhzCustomTx => "[TURN] FIELD  [PRESS] EDIT  [HOLD] TX",
            ActiveView::IrLive => "[PRESS] TX REPLAY  [HOLD] SAVE  [BACK] EXIT",
            ActiveView::IrTvBGone => "TV-B-GONE SWEEP  *  [BACK] ABORT",
            ActiveView::IrUniversal => "[TURN] CAT  [PRESS] SWEEP  [BACK] STOP",
            ActiveView::NfcLive => "[PRESS] INSPECT/SCAN  [HOLD] SAVE  [BACK] EXIT",
            ActiveView::NfcInspector => "[TURN] SCROLL BLOCKS  *  [BACK] RETURN",
            ActiveView::WifiScan => "[TURN] AP  [PRESS] DETAIL  [BACK] STOP",
            ActiveView::WifiDetail => "[TURN] ACT  [PRESS] RUN  [BACK] SCAN",
            ActiveView::WifiAttack => "WIFI OP ACTIVE  *  [BACK] STOP",
            ActiveView::WifiWebUi => "[PRESS] EDIT AP  *  [BACK] STOP SOFTAP",
            ActiveView::WifiMonitor => "13-CH MONITOR  *  [BACK] STOP",
            ActiveView::WifiProbeSniffer => "[TURN] SCROLL PROBES  *  [BACK] STOP",
            ActiveView::Wardriving => "WIGLE CSV LOGGER  *  [BACK] STOP",
            ActiveView::BleLive { advert_mode: true } => "BLE ADVERT ACTIVE  *  [BACK] STOP",
            ActiveView::BleLive { advert_mode: false } => "[TURN] DEV  [PRESS] INFO  [BACK] STOP",
            ActiveView::BleDetail => "BLE DEVICE INFO  *  [BACK] RETURN",
            ActiveView::BleTrackerRadar => "AIRTAG/SMARTTAG/TILE  *  [BACK] EXIT",
            ActiveView::UsbDucky => "[PRESS] RE-RUN  *  [BACK] ABORT",
            ActiveView::UsbRemote => "[TURN] KEY  [PRESS] SEND  [BACK] EXIT",
            ActiveView::UsbMsc => "[BACK] EJECT & MAIN MENU",
            ActiveView::AudioPlayer => "[TURN] TRACK  [PRESS] PLAY  [BACK] STOP",
            ActiveView::AudioMic => "[PRESS] REC / STOP  *  [BACK] EXIT",
            ActiveView::AudioSpectrum => "PDM MIC FFT  *  [BACK] STOP",
            ActiveView::Nrf24Scanner => "2.4G 126-CH SCAN  *  [BACK] STOP",
            ActiveView::Nrf24Sniffer => "[TURN] CH  [PRESS] RATE  [BACK] STOP",
            ActiveView::ExtGps => "[PRESS] GPX LOG  [HOLD] BAUD  [BACK] EXIT",
            ActiveView::ExtSensors => "GROVE I2C SENSORS  *  [BACK] EXIT",
            ActiveView::ExtI2cScan => "[TURN] SCROLL  [PRESS] RESCAN  [BACK] EXIT",
            ActiveView::ExtCan => "[TURN] FRAME  [PRESS] MODE  [BACK] STOP",
            ActiveView::ScriptRunner => "SCRIPT VM ACTIVE  *  [BACK] STOP",
            ActiveView::FileBrowser(_) => "[PRESS] OPEN  [HOLD] ACTIONS  [BACK] UP",
            ActiveView::FilePreview => "[PRESS] RUN/VIEW  [HOLD] ACTIONS  [BACK] UP",
            ActiveView::FileViewer => "[TURN] SCROLL PAGE  *  [BACK] RETURN",
            ActiveView::FileActions => "[TURN] ACTION  [PRESS] OK  [BACK] CANCEL",
            ActiveView::ConfirmDelete => "[PRESS] CONFIRM DEL  *  [BACK] CANCEL",
            ActiveView::SdInfo => "[PRESS] REFRESH SD  *  [BACK] EXIT",
            ActiveView::BatteryPmic => "[PRESS] TOGGLE OTG 5V  *  [BACK] EXIT",
            ActiveView::DeviceInfo => "ETHER-RS SYSTEM INFO  *  [BACK] EXIT",
            ActiveView::QwertyKeyboard => "",
        };
        let _ = Text::new(hints, layout.point(8, 161), muted).draw(display);
    }

    #[cfg(target_arch = "xtensa")]
    #[inline(never)]
    pub(super) fn draw_menu(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        use crate::ui::icons::{
            ICON_24_BYTES, ICON_AUDIO, ICON_BADUSB, ICON_BLE, ICON_CONFIG, ICON_EXTERNAL,
            ICON_INFRARED, ICON_NFC, ICON_POWER, ICON_QUICK, ICON_SCRIPTS, ICON_SD, ICON_SUBGHZ,
            ICON_USB_STORAGE, ICON_WIFI, draw_icon_24,
        };
        use crate::ui::theme::{
            ACCENT_CYAN_DIM, BORDER_SUBTLE, GRID_PAGE_SIZE, SURFACE_CARD, TEXT_HIGH, TEXT_MUTED,
            fit_label_for_px, grid_page_info, grid_slot_rect,
        };
        use embedded_graphics::primitives::RoundedRectangle;

        let (pri, text_pri) = (p.pri, p.text_pri);

        if self.nav.current == MenuId::Root {
            let items = self.nav.list.as_slice();
            let (_, _, page_start) = grid_page_info(self.nav.selected, items.len());
            for (slot, (idx, entry)) in items
                .iter()
                .enumerate()
                .skip(page_start)
                .take(GRID_PAGE_SIZE)
                .enumerate()
            {
                let (x, y, w, h) = grid_slot_rect(slot);
                let is_sel = idx == self.nav.selected;
                let rect = Rectangle::new(layout.point(x, y), layout.size(w, h));
                let bg = if is_sel { ACCENT_CYAN_DIM } else { SURFACE_CARD };
                let border = if is_sel { pri } else { BORDER_SUBTLE };
                let _ = RoundedRectangle::with_equal_corners(rect, Size::new(6, 6))
                    .into_styled(PrimitiveStyle::with_fill(bg))
                    .draw(display);
                let _ = RoundedRectangle::with_equal_corners(rect, Size::new(6, 6))
                    .into_styled(PrimitiveStyle::with_stroke(border, if is_sel { 2 } else { 1 }))
                    .draw(display);
                if is_sel {
                    let _ = Rectangle::new(
                        layout.point(x + 10, y + 2),
                        layout.size(w.saturating_sub(20), 2),
                    )
                    .into_styled(PrimitiveStyle::with_fill(pri))
                    .draw(display);
                }

                let icon: &[u8; ICON_24_BYTES] = match entry.action {
                    MenuAction::OpenSubmenu(MenuId::Wifi) => &ICON_WIFI,
                    MenuAction::OpenSubmenu(MenuId::Ble) => &ICON_BLE,
                    MenuAction::OpenSubmenu(MenuId::SubGhz) => &ICON_SUBGHZ,
                    MenuAction::OpenSubmenu(MenuId::UsbHid) => &ICON_BADUSB,
                    MenuAction::OpenSubmenu(MenuId::Infrared) => &ICON_INFRARED,
                    MenuAction::OpenSubmenu(MenuId::Nfc) => &ICON_NFC,
                    MenuAction::OpenSubmenu(MenuId::Scripts) => &ICON_SCRIPTS,
                    MenuAction::ConfigBatteryPmic => &ICON_POWER,
                    MenuAction::OpenSubmenu(MenuId::QuickLaunch) => &ICON_QUICK,
                    MenuAction::OpenSubmenu(MenuId::Files) => &ICON_SD,
                    MenuAction::UsbMsc => &ICON_USB_STORAGE,
                    MenuAction::OpenSubmenu(MenuId::Audio) => &ICON_AUDIO,
                    MenuAction::OpenSubmenu(MenuId::External) => &ICON_EXTERNAL,
                    _ => &ICON_CONFIG,
                };
                draw_icon_24(
                    display,
                    icon,
                    layout.point(x + (w as i32 - 24) / 2, y + 6),
                    if is_sel { pri } else { TEXT_MUTED },
                );

                let lbl = fit_label_for_px(entry.label, w.saturating_sub(8), 6);
                let text_w = (lbl.chars().count() as i32) * 6;
                let tx = x + ((w as i32 - text_w) / 2).max(4);
                let _ = Text::new(
                    lbl,
                    layout.point(tx, y + 44),
                    MonoTextStyle::new(&FONT_6X10, if is_sel { TEXT_HIGH } else { TEXT_MUTED }),
                )
                .draw(display);
            }
            return;
        }

        // Submenus: dark-card rows strictly inside Y: 24..146 (4 visible rows * 28 px = 112 px)
        let visible_rows = 4usize;
        let start = visible_window_start(self.nav.selected, visible_rows);
        for (row, entry) in self
            .nav
            .list
            .as_slice()
            .iter()
            .enumerate()
            .skip(start)
            .take(visible_rows)
        {
            let y = 30 + ((row - start) as i32 * 28);
            let is_sel = row == self.nav.selected;
            let rect = Rectangle::new(layout.point(8, y), layout.panel_size(8, 8, 24));
            let _ = RoundedRectangle::with_equal_corners(rect, Size::new(4, 4))
                .into_styled(PrimitiveStyle::with_fill(if is_sel {
                    ACCENT_CYAN_DIM
                } else {
                    SURFACE_CARD
                }))
                .draw(display);
            let _ = RoundedRectangle::with_equal_corners(rect, Size::new(4, 4))
                .into_styled(PrimitiveStyle::with_stroke(
                    if is_sel { pri } else { BORDER_SUBTLE },
                    if is_sel { 2 } else { 1 },
                ))
                .draw(display);
            let safe_row_lbl = fit_label_for_px(entry.label, 220, 6);
            let _ = Text::new(
                safe_row_lbl,
                layout.point(16, y + 15),
                MonoTextStyle::new(&FONT_6X10, if is_sel { TEXT_HIGH } else { TEXT_MUTED }),
            )
            .draw(display);
            if matches!(
                entry.action,
                MenuAction::ConfigDisplayBrightness
                    | MenuAction::ConfigOtgBoost
                    | MenuAction::ConfigUsbStorage
                    | MenuAction::ConfigSerialCli
                    | MenuAction::ConfigLedColor
                    | MenuAction::ConfigLedBrightness
                    | MenuAction::ConfigKeymap
                    | MenuAction::IrCyclePins
                    | MenuAction::SubGhzCycleFreq
                    | MenuAction::WifiToggleHopMode
            ) {
                let mut badge: String<12> = String::new();
                match entry.action {
                    MenuAction::ConfigDisplayBrightness => {
                        let _ = badge.push_str(self.display_brightness.label());
                    }
                    MenuAction::ConfigOtgBoost => {
                        let _ = badge.push_str(if self.otg_boost { "ON" } else { "OFF" });
                    }
                    MenuAction::ConfigUsbStorage => {
                        let _ = badge.push_str(if self.usb_msc_enabled {
                            "ON"
                        } else {
                            "OFF"
                        });
                    }
                    MenuAction::ConfigSerialCli => {
                        let _ = badge.push_str(if self.serial_cli_enabled {
                            "ON"
                        } else {
                            "OFF"
                        });
                    }
                    MenuAction::ConfigLedColor => {
                        let _ = badge.push_str(self.led_color.label());
                    }
                    MenuAction::ConfigLedBrightness => {
                        let _ = badge.push_str(self.led_brightness.label());
                    }
                    MenuAction::ConfigKeymap => {
                        let _ = badge.push_str(self.keymap.label());
                    }
                    MenuAction::IrCyclePins => {
                        let _ = badge.push_str(self.ir_pin_mode.short_pins());
                    }
                    MenuAction::SubGhzCycleFreq => {
                        let mhz_int = self.freq_mhz as u32;
                        let mhz_frac =
                            ((self.freq_mhz - mhz_int as f64) * 100.0 + 0.5) as u32;
                        let _ = write!(badge, "{}.{:02}M", mhz_int, mhz_frac);
                    }
                    MenuAction::WifiToggleHopMode => {
                        let _ = badge.push_str(if self.wifi_hop_all {
                            "ALL"
                        } else {
                            "1/6/11"
                        });
                    }
                    _ => {}
                }
                let _ = Text::new(&badge, layout.point(242, y + 15), text_pri).draw(display);
            }
        }
    }

    #[cfg(target_arch = "xtensa")]
    #[inline(never)]
    pub(super) fn draw_usb_ducky(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        use crate::ui::theme::{
            BG_DARK, BORDER_SUBTLE, SIGNAL_GREEN, SURFACE_CARD, TEXT_HIGH, TEXT_MUTED, WARN_AMBER,
        };
        use embedded_graphics::primitives::RoundedRectangle;

        let pri = p.pri;
        let mut hdr: String<40> = String::new();
        let _ = write!(hdr, "File: {} [{}]", self.ducky_script_name, self.keymap.label());
        let _ = Text::new(&hdr, layout.point(10, 39), MonoTextStyle::new(&FONT_6X10, TEXT_HIGH))
            .draw(display);

        let (pill_bg, pill_lbl) = if self.ducky_running {
            (SIGNAL_GREEN, "RUNNING")
        } else {
            (WARN_AMBER, "IDLE")
        };
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(layout.point(248, 28), layout.size(62, 16)),
            Size::new(4, 4),
        )
        .into_styled(PrimitiveStyle::with_fill(pill_bg))
        .draw(display);
        let _ = Text::new(pill_lbl, layout.point(258, 39), MonoTextStyle::new(&FONT_6X10, BG_DARK))
            .draw(display);

        // Progress bar (Y: 50..64)
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(layout.point(10, 50), layout.size(264, 14)),
            Size::new(3, 3),
        )
        .into_styled(PrimitiveStyle::with_fill(SURFACE_CARD))
        .draw(display);
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(layout.point(10, 50), layout.size(264, 14)),
            Size::new(3, 3),
        )
        .into_styled(PrimitiveStyle::with_stroke(BORDER_SUBTLE, 1))
        .draw(display);
        let pct = if self.ducky_running { 68u32 } else if self.ducky_reports_sent > 0 { 100 } else { 0 };
        let fill_w = (pct * 260) / 100;
        if fill_w > 0 {
            let _ = Rectangle::new(layout.point(12, 52), layout.size(fill_w, 10))
                .into_styled(PrimitiveStyle::with_fill(SIGNAL_GREEN))
                .draw(display);
        }
        let mut pbuf: String<8> = String::new();
        let _ = write!(pbuf, "{}%", pct);
        let _ = Text::new(&pbuf, layout.point(282, 60), MonoTextStyle::new(&FONT_6X10, pri))
            .draw(display);

        // Execution log card (Y: 72..138)
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(layout.point(10, 72), layout.size(300, 66)),
            Size::new(5, 5),
        )
        .into_styled(PrimitiveStyle::with_fill(SURFACE_CARD))
        .draw(display);
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(layout.point(10, 72), layout.size(300, 66)),
            Size::new(5, 5),
        )
        .into_styled(PrimitiveStyle::with_stroke(BORDER_SUBTLE, 1))
        .draw(display);
        let mut l1: String<44> = String::new();
        let mut l2: String<44> = String::new();
        let _ = write!(l1, "LINES PARSED : {}", self.ducky_lines);
        let _ = write!(l2, "HID REPORTS  : {}", self.ducky_reports_sent);
        let _ = Text::new(&l1, layout.point(16, 90), MonoTextStyle::new(&FONT_6X10, TEXT_MUTED))
            .draw(display);
        let _ = Text::new(&l2, layout.point(16, 108), MonoTextStyle::new(&FONT_6X10, SIGNAL_GREEN))
            .draw(display);
        let _ = Text::new(
            "[PRESS] Re-Run Script",
            layout.point(16, 126),
            MonoTextStyle::new(&FONT_6X10, TEXT_HIGH),
        )
        .draw(display);
    }

    #[cfg(target_arch = "xtensa")]
    pub(super) fn draw_usb_remote(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (pri, text_pri, text_sec, text_sel, text_chg) =
            (p.pri, p.text_pri, p.text_sec, p.text_sel, p.text_chg);
        const REMOTE_ITEMS: [&str; 9] = [
            "Mouse Jiggler",
            "Mouse Left Click",
            "Mouse Right Click",
            "Media: Volume +",
            "Media: Volume -",
            "Media: Mute",
            "Media: Play / Pause",
            "Media: Next Track",
            "Media: Prev Track",
        ];
        let mut hdr: String<48> = String::new();
        let _ = write!(
            hdr,
            "USB HID Remote  Jiggler: {}",
            if self.usb_jiggler_on { "ON" } else { "OFF" }
        );
        let _ = Text::new(&hdr, layout.point(10, 35), text_pri).draw(display);

        let rows = layout.visible_rows(52, 19, 17, true);
        let start = if self.usb_remote_selected >= rows {
            self.usb_remote_selected + 1 - rows
        } else {
            0
        };
        for (offset, &item_label) in REMOTE_ITEMS
            .iter()
            .enumerate()
            .skip(start)
            .take(rows)
        {
            let idx = offset;
            let y = 52 + ((idx - start) as i32) * 19;
            let rect = Rectangle::new(layout.point(8, y - 12), layout.panel_size(8, 8, 17));
            let st = if idx == self.usb_remote_selected {
                let _ = rect
                    .into_styled(PrimitiveStyle::with_fill(pri))
                    .draw(display);
                text_sel
            } else {
                text_sec
            };
            let mut line: String<44> = String::new();
            if idx == 0 {
                let _ = write!(
                    line,
                    "Mouse Jiggler (+/-4px/4s): {}",
                    if self.usb_jiggler_on { "ON" } else { "OFF" }
                );
            } else {
                let _ = line.push_str(item_label);
            }
            let _ = Text::new(&line, layout.point(14, y), st).draw(display);
        }
        let _ = Text::new(
            "[ENC:Pick  SEL:Send/Toggle  BACK:Exit]",
            layout.footer_point(10, 6),
            text_chg,
        )
        .draw(display);
    }

    #[cfg(target_arch = "xtensa")]
    #[inline(never)]
    pub(super) fn draw_usb_msc(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        use crate::ui::icons::{ICON_USB_STORAGE, draw_icon_24};
        use crate::ui::theme::{
            BG_DARK, BORDER_SUBTLE, SIGNAL_GREEN, SURFACE_CARD, TEXT_HIGH, TEXT_MUTED, WARN_AMBER,
        };
        use embedded_graphics::primitives::{Circle, RoundedRectangle};

        let pri = p.pri;

        // Left status card (X: 10..118, Y: 32..138)
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(layout.point(10, 32), layout.size(108, 106)),
            Size::new(5, 5),
        )
        .into_styled(PrimitiveStyle::with_fill(SURFACE_CARD))
        .draw(display);
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(layout.point(10, 32), layout.size(108, 106)),
            Size::new(5, 5),
        )
        .into_styled(PrimitiveStyle::with_stroke(pri, 1))
        .draw(display);

        draw_icon_24(display, &ICON_USB_STORAGE, layout.point(52, 46), pri);

        let (pill_bg, pill_lbl) = if self.usb_msc_mounted {
            (SIGNAL_GREEN, "MOUNTED")
        } else {
            (WARN_AMBER, "WAITING")
        };
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(layout.point(22, 82), layout.size(84, 18)),
            Size::new(4, 4),
        )
        .into_styled(PrimitiveStyle::with_fill(pill_bg))
        .draw(display);
        let _ = Text::new(
            pill_lbl,
            layout.point(43, 94),
            MonoTextStyle::new(&FONT_6X10, BG_DARK),
        )
        .draw(display);

        let _ = Text::new(
            "NO-REBOOT MSC",
            layout.point(25, 124),
            MonoTextStyle::new(&FONT_6X10, TEXT_MUTED),
        )
        .draw(display);

        // Right telemetry card (X: 124..310, Y: 32..138)
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(layout.point(124, 32), layout.size(186, 106)),
            Size::new(5, 5),
        )
        .into_styled(PrimitiveStyle::with_fill(SURFACE_CARD))
        .draw(display);
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(layout.point(124, 32), layout.size(186, 106)),
            Size::new(5, 5),
        )
        .into_styled(PrimitiveStyle::with_stroke(BORDER_SUBTLE, 1))
        .draw(display);

        let _ = Text::new(
            "USB MASS STORAGE",
            layout.point(132, 48),
            MonoTextStyle::new(&FONT_6X10, pri),
        )
        .draw(display);

        // Active R/W indicator dot
        let active_io = self.usb_msc_reads > 0 || self.usb_msc_writes > 0;
        let _ = Circle::new(layout.point(296, 40), 7)
            .into_styled(PrimitiveStyle::with_fill(if active_io {
                SIGNAL_GREEN
            } else {
                BORDER_SUBTLE
            }))
            .draw(display);

        let mut sd_line: String<32> = String::new();
        let _ = write!(
            sd_line,
            "SD   : {} ({})",
            if self.sd_mounted { "OK" } else { "NO SD" },
            self.sd_cap_label.as_str()
        );
        let read_kb = self.usb_msc_reads / 2;
        let write_kb = self.usb_msc_writes / 2;
        let mut rd_line: String<32> = String::new();
        let mut wr_line: String<32> = String::new();
        let _ = write!(rd_line, "READ : {} KB ({})", read_kb, self.usb_msc_reads);
        let _ = write!(wr_line, "WRITE: {} KB ({})", write_kb, self.usb_msc_writes);

        let _ = Text::new(&sd_line, layout.point(132, 70), MonoTextStyle::new(&FONT_6X10, TEXT_HIGH))
            .draw(display);
        let _ = Text::new(
            &rd_line,
            layout.point(132, 90),
            MonoTextStyle::new(&FONT_6X10, SIGNAL_GREEN),
        )
        .draw(display);
        let _ = Text::new(&wr_line, layout.point(132, 110), MonoTextStyle::new(&FONT_6X10, pri))
            .draw(display);
        let diag = crate::modules::usb::msc::msc_diag_snapshot();
        let mut diag_line: String<32> = String::new();
        if diag.errs > 0 {
            let _ = write!(diag_line, "ERR:{} OP:0x{:02X}", diag.errs, diag.last_opcode);
        } else if self.usb_msc_mounted {
            let _ = write!(diag_line, "USB:ENUM OP:0x{:02X}", diag.last_opcode);
        } else {
            let _ = write!(diag_line, "USB:WAIT HOST RESET");
        }
        let _ = Text::new(
            &diag_line,
            layout.point(132, 128),
            MonoTextStyle::new(
                &FONT_6X10,
                if diag.errs > 0 { WARN_AMBER } else { TEXT_MUTED },
            ),
        )
        .draw(display);
    }

    #[cfg(target_arch = "xtensa")]
    pub(super) fn draw_audio_player(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (pri, text_pri, text_sec, text_sel, text_chg) =
            (p.pri, p.text_pri, p.text_sec, p.text_sel, p.text_chg);
        let wave_lbl = if self.audio_sine_wave {
            "Sine"
        } else {
            "Square"
        };
        let mut hdr: String<48> = String::new();
        let _ = write!(hdr, "I2S Speaker (Vol:{}%  Wave:{})", self.volume, wave_lbl);
        let _ = Text::new(&hdr, layout.point(10, 35), text_pri).draw(display);

        let total_items = BUILTIN_RTTTLS.len() + 2;
        let rows = layout.visible_rows(52, 19, 17, true);
        let start = if self.audio_selected >= rows {
            self.audio_selected + 1 - rows
        } else {
            0
        };
        for idx in start..(start + rows).min(total_items) {
            let y = 52 + ((idx - start) as i32) * 19;
            let rect = Rectangle::new(layout.point(8, y - 12), layout.panel_size(8, 8, 17));
            let st = if idx == self.audio_selected {
                let _ = rect
                    .into_styled(PrimitiveStyle::with_fill(pri))
                    .draw(display);
                text_sel
            } else {
                text_sec
            };
            let mut line: String<48> = String::new();
            if let Some(&(title, _)) = BUILTIN_RTTTLS.get(idx) {
                let _ = write!(line, "Play RTTTL: {}", title);
            } else if idx == BUILTIN_RTTTLS.len() {
                let _ = write!(line, "Waveform  : {} (SEL: Toggle)", wave_lbl);
            } else {
                let _ = write!(line, "Browse SD : /ether/audio (.WAV/.RTTTL)");
            }
            let _ = Text::new(&line, layout.point(14, y), st).draw(display);
        }
        let _ = Text::new(
            "[ENC:Select  SEL:Play/Open  BACK:Stop]",
            layout.point(10, 156),
            text_chg,
        )
        .draw(display);
    }

    #[cfg(target_arch = "xtensa")]
    pub(super) fn draw_audio_mic(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (pri, dim, warn, text_pri, text_sec, text_warn, text_chg) = (
            p.pri, p.dim, p.warn, p.text_pri, p.text_sec, p.text_warn, p.text_chg,
        );
        let st_lbl = if self.audio_busy {
            "RECORDING -> /ether/audio/REC_*.WAV"
        } else {
            "IDLE - Press SEL to Record .WAV"
        };
        let st_style = if self.audio_busy { text_warn } else { text_pri };
        let _ = Text::new(st_lbl, layout.point(12, 42), st_style).draw(display);

        let mut info: String<48> = String::new();
        let _ = write!(
            info,
            "16kHz 16-bit Mono   Time: {:02}s / 60s   VU: {:>3}%",
            self.audio_rec_secs, self.audio_vu_pct
        );
        let _ = Text::new(&info, layout.point(12, 66), text_sec).draw(display);

        // Live VU meter bar.
        let _ = Rectangle::new(layout.point(12, 86), layout.panel_size(12, 12, 18))
            .into_styled(PrimitiveStyle::with_stroke(dim, 1))
            .draw(display);
        let meter_width = layout.panel_width(14, 14);
        let warning_width = (meter_width * 220) / 292;
        let fill_w = ((self.audio_vu_pct.min(100) as u32) * meter_width) / 100;
        if fill_w > 0 {
            let normal_w = fill_w.min(warning_width);
            let _ = Rectangle::new(layout.point(14, 88), layout.size(normal_w, 14))
                .into_styled(PrimitiveStyle::with_fill(pri))
                .draw(display);
            if fill_w > warning_width {
                let _ = Rectangle::new(
                    layout.point(14 + warning_width as i32, 88),
                    layout.size(fill_w - warning_width, 14),
                )
                .into_styled(PrimitiveStyle::with_fill(warn))
                .draw(display);
            }
        }
        let _ =
            Text::new("PDM Mic: available", layout.point(12, 124), text_chg).draw(display);
        let _ = Text::new(
            "[SEL: Rec / Stop   BACK: Save & Exit]",
            layout.footer_point(12, 0),
            text_sec,
        )
        .draw(display);
    }

    #[cfg(all(target_arch = "xtensa", feature = "has-audio"))]
    pub(super) async fn draw_audio_spectrum(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (pri, dim, warn, chg, text_pri, text_sec, text_chg) = (
            p.pri, p.dim, p.warn, p.chg, p.text_pri, p.text_sec, p.text_chg,
        );
        let snap = *crate::sys::staging::AUDIO_SPECTRUM_STAGING.lock().await;

        let mut hdr: String<40> = String::new();
        if snap.peak_freq_hz > 0 {
            let _ = write!(hdr, "Peak:{:>4}Hz  VU:{:>3}%", snap.peak_freq_hz, snap.vu_pct);
        } else {
            let _ = write!(hdr, "Peak:----Hz  VU:{:>3}%", snap.vu_pct);
        }
        let _ = Text::new(&hdr, layout.point(8, 34), text_pri).draw(display);

        // Compact VU meter bar on the right side of the header row.
        let _ = Rectangle::new(layout.point(228, 25), layout.size(84, 10))
            .into_styled(PrimitiveStyle::with_stroke(dim, 1))
            .draw(display);
        let vu_w = ((snap.vu_pct.min(100) as u32) * 80) / 100;
        if vu_w > 0 {
            let vu_col = if snap.vu_pct >= 80 { warn } else { pri };
            let _ = Rectangle::new(layout.point(230, 27), layout.size(vu_w, 6))
                .into_styled(PrimitiveStyle::with_fill(vu_col))
                .draw(display);
        }

        // 16-band FFT spectrum bar chart with decaying peak-hold caps.
        let chart_top: i32 = 46;
        let chart_bottom: i32 = 132;
        let max_h = (chart_bottom - chart_top) as u16;
        let _ = Rectangle::new(
            layout.point(6, chart_top - 2),
            layout.panel_size(6, 6, (max_h + 4) as u32),
        )
        .into_styled(PrimitiveStyle::with_stroke(dim, 1))
        .draw(display);

        for i in 0..crate::modules::audio::fft::SPECTRUM_BARS {
            let x = 14 + (i as i32) * 18;
            let bar_h = snap.bar_height(i, max_h);
            let peak_h = snap.peak_height(i, max_h);
            if bar_h > 0 {
                let y_top = chart_bottom - bar_h as i32;
                let fill = if snap.bars[i] >= 85 { warn } else { pri };
                let _ = Rectangle::new(layout.point(x, y_top), layout.size(14, bar_h as u32))
                    .into_styled(PrimitiveStyle::with_fill(fill))
                    .draw(display);
            }
            if peak_h > 0 {
                let y_peak = (chart_bottom - peak_h as i32).max(chart_top);
                let _ = Rectangle::new(layout.point(x, y_peak), layout.size(14, 2))
                    .into_styled(PrimitiveStyle::with_fill(chg))
                    .draw(display);
            }
        }

        let _ = Text::new("0.25k", layout.point(10, 144), text_sec).draw(display);
        let _ = Text::new("2k", layout.point(86, 144), text_sec).draw(display);
        let _ = Text::new("4k", layout.point(156, 144), text_sec).draw(display);
        let _ = Text::new("6k", layout.point(228, 144), text_sec).draw(display);
        let _ = Text::new("8kHz", layout.point(284, 144), text_sec).draw(display);

        let _ = Text::new(
            "[PDM 16kHz 64pt FFT   BACK: Stop]",
            layout.footer_point(6, 0),
            text_chg,
        )
        .draw(display);
    }

    #[cfg(target_arch = "xtensa")]
    pub(super) fn draw_sd_info(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (text_pri, text_sec, text_warn, text_chg) =
            (p.text_pri, p.text_sec, p.text_warn, p.text_chg);
        let mut status: String<48> = String::new();
        if !BOARD_CAPABILITIES.sd {
            let _ = status.push_str("SD storage not supported");
        } else if self.sd_mounted {
            let _ = write!(status, "SD Status : MOUNTED ({})", self.sd_cap_label);
        } else {
            let _ = status.push_str("SD Status : NO SD / MOUNT FAIL");
        }
        let st = if self.sd_mounted && BOARD_CAPABILITIES.sd {
            text_pri
        } else {
            text_warn
        };
        let _ = Text::new(&status, layout.point(12, 46), st).draw(display);
        let mut board_line: String<52> = String::new();
        let _ = write!(board_line, "Board : {}", BOARD_INFO.name);
        let _ = Text::new(&board_line, layout.point(12, 68), text_sec).draw(display);
        let _ = Text::new(
            "Root Dirs : /ether/{subghz,ir,nfc,scripts}",
            layout.point(12, 90),
            text_sec,
        )
        .draw(display);
        let _ = Text::new(
            "[SEL: Remount  BACK: Menu]",
            layout.point(12, 146),
            text_chg,
        )
        .draw(display);
    }

    #[cfg(target_arch = "xtensa")]
    #[inline(never)]
    pub(super) fn draw_battery_pmic(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        use crate::ui::theme::{
            BG_DARK, BORDER_SUBTLE, SIGNAL_GREEN, SURFACE_CARD, TEXT_HIGH, TEXT_MUTED, WARN_AMBER,
        };
        use embedded_graphics::{
            geometry::Angle,
            mono_font::ascii::FONT_9X18_BOLD,
            primitives::{Arc, RoundedRectangle},
        };

        let (pri, text_warn, text_sec) = (p.pri, p.text_warn, p.text_sec);
        let soc_t = crate::sys::bus_logic::format_soc_temp_c(self.soc_temp_c_x10, "--.-C");
        if !BOARD_CAPABILITIES.battery_gauge {
            let mut temp_line: String<32> = String::new();
            let _ = write!(temp_line, "SoC Temp : {}", soc_t);
            let _ = Text::new("Battery gauge unavailable", layout.point(14, 48), text_warn)
                .draw(display);
            let _ = Text::new(&temp_line, layout.point(14, 70), text_sec).draw(display);
            return;
        }

        // Left circular SoC progress arc (centered around x=50, y=78, diameter=68)
        let _ = Arc::new(
            layout.point(16, 40),
            68,
            Angle::from_degrees(0.0),
            Angle::from_degrees(360.0),
        )
        .into_styled(PrimitiveStyle::with_stroke(BORDER_SUBTLE, 5))
        .draw(display);
        let sweep = (self.battery_soc.min(100) as f32) * 3.6;
        let _ = Arc::new(
            layout.point(16, 40),
            68,
            Angle::from_degrees(-90.0),
            Angle::from_degrees(sweep),
        )
        .into_styled(PrimitiveStyle::with_stroke(SIGNAL_GREEN, 5))
        .draw(display);
        let mut soc_buf: String<8> = String::new();
        let _ = write!(soc_buf, "{}%", self.battery_soc.min(100));
        let _ = Text::new(
            &soc_buf,
            layout.point(34, 80),
            MonoTextStyle::new(&FONT_9X18_BOLD, TEXT_HIGH),
        )
        .draw(display);
        let _ = Text::new(
            self.battery_charge_label,
            layout.point(30, 126),
            MonoTextStyle::new(&FONT_6X10, SIGNAL_GREEN),
        )
        .draw(display);

        // Middle BQ27220/BQ25896 telemetry card (X: 96..226, Y: 32..138)
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(layout.point(96, 32), layout.size(130, 106)),
            Size::new(5, 5),
        )
        .into_styled(PrimitiveStyle::with_fill(SURFACE_CARD))
        .draw(display);
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(layout.point(96, 32), layout.size(130, 106)),
            Size::new(5, 5),
        )
        .into_styled(PrimitiveStyle::with_stroke(BORDER_SUBTLE, 1))
        .draw(display);

        let pwr = crate::sys::bus_logic::format_power_mw(self.battery_power_mw);
        let bat_t = crate::sys::bus_logic::format_soc_temp_c(self.battery_temp_c_x10, "--.-C");
        let tte = crate::sys::bus_logic::format_duration_min(self.battery_tte_min);

        let mut l1: String<24> = String::new();
        let mut l2: String<24> = String::new();
        let mut l3: String<24> = String::new();
        let mut l4: String<24> = String::new();
        let mut l5: String<24> = String::new();
        let _ = write!(l1, "VOLT : {} mV", self.battery_mv);
        let _ = write!(l2, "CURR : {} mA", self.battery_ma);
        let _ = write!(l3, "PWR  : {}", pwr);
        let _ = write!(l4, "TEMP : {}", bat_t);
        let _ = write!(l5, "TTE  : {}", tte);
        let _ = Text::new(&l1, layout.point(104, 48), MonoTextStyle::new(&FONT_6X10, TEXT_HIGH))
            .draw(display);
        let _ = Text::new(
            &l2,
            layout.point(104, 66),
            MonoTextStyle::new(&FONT_6X10, SIGNAL_GREEN),
        )
        .draw(display);
        let _ = Text::new(&l3, layout.point(104, 84), MonoTextStyle::new(&FONT_6X10, pri))
            .draw(display);
        let _ = Text::new(&l4, layout.point(104, 102), MonoTextStyle::new(&FONT_6X10, TEXT_MUTED))
            .draw(display);
        let _ = Text::new(&l5, layout.point(104, 120), MonoTextStyle::new(&FONT_6X10, TEXT_MUTED))
            .draw(display);

        // Right OTG 5V Boost card (X: 232..312, Y: 32..138)
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(layout.point(232, 32), layout.size(80, 106)),
            Size::new(5, 5),
        )
        .into_styled(PrimitiveStyle::with_fill(SURFACE_CARD))
        .draw(display);
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(layout.point(232, 32), layout.size(80, 106)),
            Size::new(5, 5),
        )
        .into_styled(PrimitiveStyle::with_stroke(
            if self.otg_boost { WARN_AMBER } else { BORDER_SUBTLE },
            1,
        ))
        .draw(display);
        let _ = Text::new("OTG 5V", layout.point(254, 52), MonoTextStyle::new(&FONT_6X10, TEXT_HIGH))
            .draw(display);
        let _ = Text::new("BOOST", layout.point(257, 66), MonoTextStyle::new(&FONT_6X10, TEXT_MUTED))
            .draw(display);

        let (obg, ofg, olbl) = if self.otg_boost {
            (WARN_AMBER, BG_DARK, "ENABLED")
        } else {
            (BORDER_SUBTLE, TEXT_MUTED, "OFF")
        };
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(layout.point(240, 80), layout.size(64, 20)),
            Size::new(4, 4),
        )
        .into_styled(PrimitiveStyle::with_fill(obg))
        .draw(display);
        let _ = Text::new(
            olbl,
            layout.point(if self.otg_boost { 251 } else { 263 }, 93),
            MonoTextStyle::new(&FONT_6X10, ofg),
        )
        .draw(display);

        let mut vb: String<16> = String::new();
        if self.pmic_vbus_attached {
            let _ = write!(vb, "VB:{}mV", self.pmic_vbus_mv);
        } else {
            let _ = write!(vb, "VBUS:OFF");
        }
        let _ = Text::new(&vb, layout.point(244, 122), MonoTextStyle::new(&FONT_6X10, TEXT_MUTED))
            .draw(display);
    }

    #[cfg(target_arch = "xtensa")]
    pub(super) fn draw_device_info(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (text_pri, text_sec, text_chg) = (p.text_pri, p.text_sec, p.text_chg);
        let mut board_line: String<52> = String::new();
        let _ = write!(board_line, "Board : {}", BOARD_INFO.name);
        let _ = Text::new(&board_line, layout.point(14, 38), text_pri).draw(display);
        let temp_str = crate::sys::bus_logic::format_soc_temp_c(self.soc_temp_c_x10, "--.-C");
        let mut soc_line: String<44> = String::new();
        let _ = write!(soc_line, "SoC   : {}  ({})", BOARD_INFO.soc, temp_str);
        let _ = Text::new(&soc_line, layout.point(14, 53), text_sec).draw(display);
        let mut ui_line: String<48> = String::new();
        let _ = write!(
            ui_line,
            "UI    : {} {} TO:{}",
            self.theme.label(),
            self.rotation.label(),
            self.screen_timeout_s.label()
        );
        let _ = Text::new(&ui_line, layout.point(14, 68), text_sec).draw(display);
        let mut cfg_line: String<48> = String::new();
        let _ = write!(
            cfg_line,
            "Cfg   : Boot:{} KB:{} Vol:{}%",
            self.boot_app.label(),
            self.keymap.label(),
            self.volume
        );
        let _ = Text::new(&cfg_line, layout.point(14, 83), text_sec).draw(display);
        let mut io_line: String<44> = String::new();
        let _ = write!(
            io_line,
            "Input : {} (ticks: {})",
            self.last_input_label, self.encoder_ticks
        );
        let _ = Text::new(&io_line, layout.point(14, 98), text_chg).draw(display);
        let mut hardware: String<42> = String::new();
        let mut radios: String<42> = String::new();
        let _ = hardware.push_str("HW:");
        let _ = radios.push_str("EXT:");
        if BOARD_CAPABILITIES.cc1101 {
            let _ = hardware.push_str(" CC");
        }
        if BOARD_CAPABILITIES.pn532 {
            let _ = hardware.push_str(" NFC");
        }
        if BOARD_CAPABILITIES.ir {
            let _ = hardware.push_str(" IR");
        }
        if BOARD_CAPABILITIES.sd {
            let _ = hardware.push_str(" SD");
        }
        if BOARD_CAPABILITIES.audio {
            let _ = hardware.push_str(" AUD");
        }
        if BOARD_CAPABILITIES.led {
            let _ = hardware.push_str(" LED");
        }
        if BOARD_CAPABILITIES.battery_gauge {
            let _ = hardware.push_str(" BAT");
        }
        if BOARD_CAPABILITIES.nrf24 {
            let _ = radios.push_str(" N24");
        }
        if BOARD_CAPABILITIES.gps {
            let _ = radios.push_str(" GPS");
        }
        if BOARD_CAPABILITIES.usb {
            let _ = radios.push_str(" USB");
        }
        if BOARD_CAPABILITIES.wifi {
            let _ = radios.push_str(" WIFI");
        }
        if BOARD_CAPABILITIES.ble {
            let _ = radios.push_str(" BLE");
        }
        if BOARD_CAPABILITIES.power_hold {
            let _ = radios.push_str(" PWR");
        }
        if BOARD_CAPABILITIES.grove_sensors {
            let _ = radios.push_str(" GRV");
        }
        if hardware.len() == 3 {
            let _ = hardware.push_str(" none");
        }
        if radios.len() == 4 {
            let _ = radios.push_str(" none");
        }
        let _ = Text::new(&hardware, layout.point(14, 116), text_sec).draw(display);
        let _ = Text::new(&radios, layout.point(14, 134), text_sec).draw(display);
    }

    #[cfg(all(target_arch = "xtensa", feature = "has-gps"))]
    pub(super) async fn draw_ext_gps(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (text_pri, text_sec, text_warn, text_chg) =
            (p.text_pri, p.text_sec, p.text_warn, p.text_chg);
        let fix = *crate::sys::staging::GPS_FIX_STAGING.lock().await;
        let mut l1: String<52> = String::new();
        let mut l2: String<52> = String::new();
        let mut l3: String<52> = String::new();
        let mut l4: String<52> = String::new();
        let utc = core::str::from_utf8(&fix.utc_hhmmss)
            .ok()
            .filter(|s| s.is_ascii() && s.len() >= 6)
            .unwrap_or("000000");
        let _ = write!(
            l1,
            "Fix: {}  Sats:{}  UTC:{}:{}:{}",
            if fix.valid { "VALID" } else { "NO FIX" },
            fix.sats,
            &utc[0..2],
            &utc[2..4],
            &utc[4..6]
        );
        let _ = write!(l2, "Lat: {:.6}   Lon: {:.6}", fix.lat_deg, fix.lon_deg);
        let _ = write!(
            l3,
            "Alt: {:.1}m  Spd: {:.1}km/h  NMEA:{}",
            fix.alt_m, fix.speed_kmh, fix.sentences_rx
        );
        let _ = write!(
            l4,
            "GPS {}bps  GPX:{} ({})",
            self.gps_baud.label(),
            if self.gps_logging { "REC" } else { "OFF" },
            self.gps_points
        );
        let st1 = if fix.valid { text_pri } else { text_warn };
        let _ = Text::new(&l1, layout.point(8, 42), st1).draw(display);
        let _ = Text::new(&l2, layout.point(8, 66), text_sec).draw(display);
        let _ = Text::new(&l3, layout.point(8, 90), text_sec).draw(display);
        let _ = Text::new(&l4, layout.point(8, 116), text_chg).draw(display);
        let _ = Text::new(
            "[SEL: GPX Log  HOLD: Baud  BACK: Exit]",
            layout.footer_point(8, 0),
            text_sec,
        )
        .draw(display);
    }

    #[cfg(all(target_arch = "xtensa", feature = "has-gps"))]
    pub(super) async fn draw_wardriving(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (text_pri, text_sec, text_warn, text_chg) =
            (p.text_pri, p.text_sec, p.text_warn, p.text_chg);
        let fix = *crate::sys::staging::GPS_FIX_STAGING.lock().await;
        let mut l1: String<52> = String::new();
        let mut l2: String<52> = String::new();
        let mut l3: String<52> = String::new();
        let mut l4: String<52> = String::new();
        let _ = write!(
            l1,
            "GPS: {}   Sats: {}   Log: {}",
            if fix.valid { "FIX" } else { "NO FIX" },
            fix.sats,
            if self.wardrive_active { "REC" } else { "WAIT" }
        );
        let _ = write!(l2, "Lat: {:.5}   Lon: {:.5}", fix.lat_deg, fix.lon_deg);
        #[cfg(feature = "has-ble")]
        let _ = write!(
            l3,
            "Wi-Fi: {}  BLE: {}  Rows: {}",
            self.wardrive_wifi_logged, self.wardrive_ble_logged, self.wardrive_rows_written
        );
        #[cfg(not(feature = "has-ble"))]
        let _ = write!(
            l3,
            "Wi-Fi: {}  Rows: {}",
            self.wardrive_wifi_logged, self.wardrive_rows_written
        );
        if !self.wardrive_filename.is_empty() {
            let _ = write!(l4, "File: /ether/gps/{}", self.wardrive_filename.as_str());
        } else if self.sd_mounted {
            let _ = l4.push_str("File: opening WiGLE CSV...");
        } else {
            let _ = l4.push_str("File: NO SD CARD");
        }
        let st1 = if fix.valid { text_pri } else { text_warn };
        let _ = Text::new(&l1, layout.point(8, 42), st1).draw(display);
        let _ = Text::new(&l2, layout.point(8, 66), text_sec).draw(display);
        let _ = Text::new(&l3, layout.point(8, 90), text_chg).draw(display);
        let _ = Text::new(&l4, layout.point(8, 116), text_sec).draw(display);
        let _ = Text::new(
            "[BACK: Stop & Save]",
            layout.footer_point(8, 0),
            text_sec,
        )
        .draw(display);
    }

    #[cfg(all(target_arch = "xtensa", feature = "has-grove-sensors"))]
    pub(super) async fn draw_ext_sensors(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (text_pri, text_sec, text_chg) = (p.text_pri, p.text_sec, p.text_chg);
        let s = *crate::sys::staging::EXT_SENSORS_STAGING.lock().await;
        let mut l1: String<52> = String::new();
        let mut l2: String<52> = String::new();
        let mut l3: String<52> = String::new();
        let mut l4: String<52> = String::new();
        if s.has_bme280 || s.has_bmp280 {
            let name = if s.has_bme280 { "BME280" } else { "BMP280" };
            let t_i = s.temp_c_x100 / 100;
            let t_f = (s.temp_c_x100 % 100).abs();
            let p_i = s.press_hpa_x10 / 10;
            let p_f = s.press_hpa_x10 % 10;
            if s.has_bme280 {
                let _ = write!(
                    l1,
                    "{}(0x{:02X}): {}.{:02}C {}.{}hPa {}%",
                    name,
                    s.bme_addr,
                    t_i,
                    t_f,
                    p_i,
                    p_f,
                    s.hum_pct_x100 / 100
                );
            } else {
                let _ = write!(
                    l1,
                    "{}(0x{:02X}): {}.{:02}C {}.{}hPa",
                    name, s.bme_addr, t_i, t_f, p_i, p_f
                );
            }
        } else {
            let _ = l1.push_str("BMP/BME280 (0x76/77): Not found");
        }
        if s.has_bh1750 {
            let _ = write!(
                l2,
                "BH1750(0x{:02X}): {}.{} lux",
                s.bh1750_addr,
                s.lux_x10 / 10,
                s.lux_x10 % 10
            );
        } else {
            let _ = l2.push_str("BH1750 (0x23/5C)    : Not found");
        }
        if s.has_ina219 {
            let _ = write!(
                l3,
                "INA219(0x40) : {} mV  {} mA",
                s.ina_bus_mv, s.ina_shunt_ma
            );
        } else {
            let _ = l3.push_str("INA219 (0x40)       : Not found");
        }
        if s.grove_gpio_valid {
            let _ = write!(
                l4,
                "Grove GPIO: A={}  B={}",
                if s.grove_a_high { "HIGH" } else { "LOW" },
                if s.grove_b_high { "HIGH" } else { "LOW" }
            );
        } else {
            let _ = l4.push_str("Grove GPIO: Reserved (IR Grove active)");
        }
        let _ = Text::new(
            &l1,
            layout.point(8, 42),
            if s.has_bme280 || s.has_bmp280 {
                text_pri
            } else {
                text_sec
            },
        )
        .draw(display);
        let _ = Text::new(
            &l2,
            layout.point(8, 66),
            if s.has_bh1750 { text_pri } else { text_sec },
        )
        .draw(display);
        let _ = Text::new(
            &l3,
            layout.point(8, 90),
            if s.has_ina219 { text_pri } else { text_sec },
        )
        .draw(display);
        let _ = Text::new(&l4, layout.point(8, 116), text_chg).draw(display);
        let _ = Text::new(
            "[I2C0 Auto-Probe 1Hz   BACK: Menu]",
            layout.footer_point(8, 0),
            text_sec,
        )
        .draw(display);
    }

    #[cfg(all(target_arch = "xtensa", feature = "has-grove-sensors"))]
    pub(super) async fn draw_ext_can(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (pri, text_pri, text_sec, text_sel, text_warn, text_chg) = (
            p.pri,
            p.text_pri,
            p.text_sec,
            p.text_sel,
            p.text_warn,
            p.text_chg,
        );
        let tbl = crate::sys::staging::CAN_TABLE_STAGING.lock().await;
        let mut hdr: String<56> = String::new();
        let _ = write!(
            hdr,
            "CAN {} [{}] RX:{} E:{}/{}{}",
            self.can_bitrate.label(),
            self.can_mode.label(),
            tbl.total_rx,
            tbl.rx_errors,
            tbl.tx_errors,
            if tbl.bus_off { " BUSOFF" } else { "" }
        );
        let hdr_style = if tbl.bus_off {
            text_warn
        } else if self.can_mode == crate::modules::ext::can::CanBusMode::Normal {
            text_chg
        } else {
            text_pri
        };
        let _ = Text::new(&hdr, layout.point(6, 35), hdr_style).draw(display);

        let frames = tbl.as_slice();
        if frames.is_empty() {
            let _ = Text::new(
                "Listening on Grove TX=43 RX=44...",
                layout.point(8, 66),
                text_sec,
            )
            .draw(display);
        } else {
            let rows = layout.visible_rows(52, 18, 16, true);
            let sel = self.can_selected.min(frames.len().saturating_sub(1));
            let start = if sel >= rows { sel + 1 - rows } else { 0 };
            for (idx, rec) in frames.iter().enumerate().skip(start).take(rows) {
                let y = 52 + ((idx - start) as i32) * 18;
                let st = if idx == sel {
                    let rect = Rectangle::new(layout.point(6, y - 12), layout.panel_size(6, 6, 16));
                    let _ = rect.into_styled(PrimitiveStyle::with_fill(pri)).draw(display);
                    text_sel
                } else {
                    text_sec
                };
                let mut line: String<64> = String::new();
                crate::modules::ext::can::format_can_frame_line(rec, &mut line);
                let mut trunc: String<50> = String::new();
                for ch in line.as_str().chars().take(50) {
                    let _ = trunc.push(ch);
                }
                let _ = Text::new(&trunc, layout.point(10, y), st).draw(display);
            }
        }
        let _ = Text::new(
            "[SEL:TX/Rate  HOLD:Mode  BACK:Exit]",
            layout.footer_point(6, 0),
            text_sec,
        )
        .draw(display);
    }

    #[cfg(all(target_arch = "xtensa", feature = "has-grove-sensors"))]
    pub(super) async fn draw_ext_i2c_scan(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (pri, text_pri, text_sec, text_sel, text_chg) =
            (p.pri, p.text_pri, p.text_sec, p.text_sel, p.text_chg);
        let res = *crate::sys::staging::I2C_SCAN_STAGING.lock().await;
        let addrs = res.as_slice();

        let mut hdr: String<48> = String::new();
        if res.scanning {
            let _ = write!(hdr, "I2C0 0x08..0x77  SCANNING... ({})", addrs.len());
        } else {
            let _ = write!(
                hdr,
                "I2C0 0x08..0x77  FOUND {}  (#{})",
                addrs.len(),
                res.scan_runs
            );
        }
        let _ = Text::new(
            &hdr,
            layout.point(8, 36),
            if res.scanning { text_chg } else { text_pri },
        )
        .draw(display);

        if addrs.is_empty() {
            let msg = if res.scanning {
                "Probing 7-bit I2C0 addresses..."
            } else {
                "No I2C devices responded (ACK)"
            };
            let _ = Text::new(msg, layout.point(12, 74), text_sec).draw(display);
        } else {
            let rows = layout.visible_rows(54, 18, 0, true).min(5);
            let sel = self.i2c_scan_selected.min(addrs.len() - 1);
            let start = visible_window_start(sel, rows);
            for (idx, &addr) in addrs.iter().enumerate().skip(start).take(rows) {
                let y = 54 + ((idx - start) as i32 * 18);
                let rect =
                    Rectangle::new(layout.point(6, y - 11), layout.panel_size(6, 6, 15));
                let st = if idx == sel {
                    let _ = rect
                        .into_styled(PrimitiveStyle::with_fill(pri))
                        .draw(display);
                    text_sel
                } else {
                    text_sec
                };
                let mut line: String<32> = String::new();
                crate::modules::ext::i2c_scan::format_entry(addr, &mut line);
                let _ = Text::new(&line, layout.point(12, y), st).draw(display);
            }
        }

        let _ = Text::new(
            "[ENC:Scroll  SEL:Rescan  BACK:Exit]",
            layout.footer_point(6, 0),
            text_chg,
        )
        .draw(display);
    }

    #[cfg(target_arch = "xtensa")]
    pub(super) async fn draw_script_runner(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (pri, text_pri, text_sec, text_chg) = (p.pri, p.text_pri, p.text_sec, p.text_chg);
        let slot = crate::sys::staging::SCRIPT_CANVAS_STAGING.lock().await;
        if let Some(canvas) = slot.as_ref() {
            let mut hdr: String<52> = String::new();
            let _ = write!(
                hdr,
                "{} [{}]",
                canvas.script_name.as_str(),
                canvas.status_msg.as_str()
            );
            let hdr_style = if canvas.running { text_pri } else { text_chg };
            let _ = Text::new(&hdr, layout.point(6, 33), hdr_style).draw(display);

            for op in &canvas.draw_ops {
                match op {
                    crate::modules::script::api::ScriptDrawOp::Rect { x, y, w, h } => {
                        let rx = (*x as i32).clamp(0, DESIGN_WIDTH as i32 - 1);
                        let ry = (*y as i32).clamp(24, DESIGN_HEIGHT as i32 - 18);
                        let rw = (*w as u32).min(DESIGN_WIDTH as u32);
                        let rh = (*h as u32).min(DESIGN_HEIGHT as u32);
                        let _ = layout
                            .clipped_rect(rx, ry, rw, rh)
                            .into_styled(PrimitiveStyle::with_stroke(pri, 1))
                            .draw(display);
                    }
                    crate::modules::script::api::ScriptDrawOp::Text { x, y, text } => {
                        let tx = (*x as i32).clamp(0, DESIGN_WIDTH as i32 - 6);
                        let ty = (*y as i32).clamp(32, DESIGN_HEIGHT as i32 - 16);
                        let _ = Text::new(text.as_str(), layout.point(tx, ty), text_pri)
                            .draw(display);
                    }
                }
            }

            if canvas.draw_ops.is_empty() {
                let rows = layout.visible_rows(48, 13, 10, true);
                for (i, line) in canvas.console.iter().take(rows).enumerate() {
                    let y = 48 + (i as i32) * 13;
                    let _ = Text::new(line.as_str(), layout.point(8, y), text_sec)
                        .draw(display);
                }
            }

            let footer = if canvas.running {
                "[ENC/SEL: Input   BACK: Abort]"
            } else {
                "[DONE   BACK: Exit]"
            };
            let _ = Text::new(footer, layout.footer_point(8, 10), text_chg).draw(display);
        } else {
            let _ = Text::new("Loading script...", layout.point(12, 64), text_sec)
                .draw(display);
        }
    }
}
