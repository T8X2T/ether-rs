use super::*;

impl DashboardState {
    pub fn open_wifi_detail(&mut self) -> bool {
        let Some(ap) = self.wifi_aps.as_slice().get(self.wifi_selected) else {
            return false;
        };
        self.wifi_detail_bssid = ap.bssid;
        self.active_view = ActiveView::WifiDetail;
        self.active_title = "Wi-Fi AP Detail";
        self.dirty_status = true;
        self.dirty_body = true;
        true
    }

    /// `(bssid, channel)` of the currently selected/detail AP, if any.
    pub fn selected_wifi_ap(&self) -> Option<([u8; 6], u8)> {
        let ap = if self.active_view == ActiveView::WifiDetail {
            self.wifi_aps
                .as_slice()
                .iter()
                .find(|a| a.bssid == self.wifi_detail_bssid)
                .or_else(|| self.wifi_aps.as_slice().get(self.wifi_selected))
        } else {
            self.wifi_aps.as_slice().get(self.wifi_selected)
        }?;
        Some((ap.bssid, ap.channel))
    }

    pub fn open_wifi_attack(&mut self, op: WifiOpMode, bssid: [u8; 6], channel: u8) {
        self.wifi_op = op;
        self.wifi_attack_bssid = bssid;
        self.wifi_attack_channel = channel;
        self.wifi_tx_count = 0;
        self.wifi_pcap_eapol = 0;
        self.wifi_pcap_beacons = 0;
        self.wifi_pcap_channel = 0;
        self.active_view = ActiveView::WifiAttack;
        self.active_title = match op {
            WifiOpMode::Deauth => "Wi-Fi Deauth",
            WifiOpMode::BeaconSpam => "Beacon Spam",
            WifiOpMode::PcapCapture => "PCAP Capture",
            WifiOpMode::None => "Wi-Fi",
        };
        self.dirty_status = true;
        self.dirty_body = true;
    }

    /// Clears the active-op mode and all live counters immediately (on Stop).
    pub fn clear_wifi_op(&mut self) {
        self.wifi_op = WifiOpMode::None;
        self.wifi_tx_count = 0;
        self.wifi_pcap_eapol = 0;
        self.wifi_pcap_beacons = 0;
        self.wifi_pcap_channel = 0;
        self.dirty_body = true;
    }

    pub fn open_ble_detail(&mut self) -> bool {
        let Some(dev) = self.ble_devices.as_slice().get(self.ble_selected) else {
            return false;
        };
        self.ble_detail_mac = dev.mac;
        self.active_view = ActiveView::BleDetail;
        self.active_title = "BLE Dev Detail";
        self.dirty_status = true;
        self.dirty_body = true;
        true
    }


    #[cfg(target_arch = "xtensa")]
    #[inline(never)]
    pub(super) fn draw_wifi_scan(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (pri, text_pri) = (p.pri, p.text_pri);
        use crate::ui::theme::{
            ACCENT_CYAN_DIM, BORDER_SUBTLE, SIGNAL_GREEN, SURFACE_CARD, TEXT_HIGH, TEXT_MUTED,
            WARN_AMBER,
        };
        use embedded_graphics::primitives::Circle;

        let aps = self.wifi_aps.as_slice();
        // Vertical split divider at X = 186
        let _ = Line::new(layout.point(186, 28), layout.point(186, 142))
            .into_styled(PrimitiveStyle::with_stroke(BORDER_SUBTLE, 1))
            .draw(display);

        let mut hdr: String<32> = String::new();
        let _ = write!(hdr, "ACCESS POINTS ({})", aps.len());
        let _ = Text::new(&hdr, layout.point(8, 36), text_pri).draw(display);

        if aps.is_empty() {
            let _ = Text::new(
                "Passive scan waiting...",
                layout.point(8, 66),
                MonoTextStyle::new(&FONT_6X10, TEXT_MUTED),
            )
            .draw(display);
        } else {
            let rows = 4usize;
            let start = visible_window_start(self.wifi_selected, rows);
            for (idx, ap) in aps.iter().enumerate().skip(start).take(rows) {
                let y = 44 + ((idx - start) as i32 * 24);
                let is_sel = idx == self.wifi_selected;
                if is_sel {
                    let _ = Rectangle::new(layout.point(6, y - 1), layout.size(176, 22))
                        .into_styled(PrimitiveStyle::with_fill(ACCENT_CYAN_DIM))
                        .draw(display);
                    let _ = Rectangle::new(layout.point(6, y - 1), layout.size(176, 22))
                        .into_styled(PrimitiveStyle::with_stroke(pri, 1))
                        .draw(display);
                }
                let dot_col = if ap.rssi >= -60 {
                    SIGNAL_GREEN
                } else if ap.rssi >= -74 {
                    WARN_AMBER
                } else {
                    TEXT_MUTED
                };
                let _ = Circle::new(layout.point(10, y + 6), 6)
                    .into_styled(PrimitiveStyle::with_fill(dot_col))
                    .draw(display);
                let name = if ap.hidden_ssid {
                    "<hidden>"
                } else {
                    ap.ssid.as_str()
                };
                let trunc_name = name
                    .char_indices()
                    .nth(14)
                    .map_or(name, |(i, _)| &name[..i]);
                let _ = Text::new(
                    trunc_name,
                    layout.point(20, y + 8),
                    MonoTextStyle::new(&FONT_6X10, if is_sel { TEXT_HIGH } else { TEXT_MUTED }),
                )
                .draw(display);
                let mut meta: String<28> = String::new();
                let _ = write!(meta, "{}dBm Ch{:>2} {}", ap.rssi, ap.channel, ap.auth.as_str());
                let _ = Text::new(
                    &meta,
                    layout.point(20, y + 18),
                    MonoTextStyle::new(&FONT_6X10, TEXT_MUTED),
                )
                .draw(display);
            }
        }

        // Right half: 13-channel AP distribution bar chart (X: 194..312)
        let _ = Text::new("2.4G CHANNELS 1..13", layout.point(194, 36), text_pri).draw(display);
        let _ = Rectangle::new(layout.point(194, 44), layout.size(118, 84))
            .into_styled(PrimitiveStyle::with_fill(SURFACE_CARD))
            .draw(display);
        let _ = Rectangle::new(layout.point(194, 44), layout.size(118, 84))
            .into_styled(PrimitiveStyle::with_stroke(BORDER_SUBTLE, 1))
            .draw(display);

        let mut ch_counts = [0u8; 13];
        for ap in aps {
            if (1..=13).contains(&ap.channel) {
                ch_counts[(ap.channel - 1) as usize] =
                    ch_counts[(ap.channel - 1) as usize].saturating_add(1);
            }
        }
        let max_c = ch_counts.iter().copied().max().unwrap_or(1).max(1) as i32;
        let sel_ch = aps.get(self.wifi_selected).map_or(0, |a| a.channel);
        for (i, &c) in ch_counts.iter().enumerate() {
            let bx = 198 + (i as i32) * 8 + (i as i32) / 2;
            let h = if c == 0 {
                2
            } else {
                ((c as i32 * 70) / max_c).max(6)
            };
            let col = if (i as u8 + 1) == sel_ch {
                pri
            } else {
                SIGNAL_GREEN
            };
            let _ = Rectangle::new(layout.point(bx, 124 - h), layout.size(6, h as u32))
                .into_styled(PrimitiveStyle::with_fill(col))
                .draw(display);
        }
        let _ = Text::new(
            "1     6     11 13",
            layout.point(196, 139),
            MonoTextStyle::new(&FONT_6X10, TEXT_MUTED),
        )
        .draw(display);
    }

    #[cfg(target_arch = "xtensa")]
    pub(super) fn draw_wifi_webui(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (text_pri, text_sec, text_chg) = (p.text_pri, p.text_sec, p.text_chg);
        let status_str = if self.webui_running {
            "RUNNING"
        } else {
            "STARTING..."
        };
        let status_style = if self.webui_running {
            text_pri
        } else {
            text_sec
        };
        let ap_cfg = crate::modules::wifi::webui::get_ap_config();
        let auth_tok = crate::modules::wifi::webui::format_auth_token();
        let mut l1: String<48> = String::new();
        let mut l2: String<48> = String::new();
        let mut l3: String<48> = String::new();
        let mut l4: String<48> = String::new();
        let _ = write!(l1, "Status : {}  (192.168.4.1)", status_str);
        let _ = write!(l2, "SSID   : {} (Ch 6)", ap_cfg.ssid.as_str());
        let _ = write!(l3, "Pass   : {}", ap_cfg.pass.as_str());
        let _ = write!(
            l4,
            "Tok: {}  Cli:{} Req:{}",
            auth_tok.as_str(),
            self.webui_clients,
            self.webui_requests
        );
        let _ = Text::new(&l1, layout.point(14, 46), status_style).draw(display);
        let _ = Text::new(&l2, layout.point(14, 70), text_sec).draw(display);
        let _ = Text::new(&l3, layout.point(14, 94), text_chg).draw(display);
        let _ = Text::new(&l4, layout.point(14, 118), text_sec).draw(display);
        let _ = Text::new(
            "[SEL: Edit AP  BACK: Stop SoftAP]",
            layout.footer_point(14, 0),
            text_sec,
        )
        .draw(display);
    }

    #[cfg(target_arch = "xtensa")]
    #[inline(never)]
    pub(super) fn draw_wifi_attack(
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
        // Prominent amber [ACTIVE] pill badge
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(layout.point(10, 30), layout.size(56, 16)),
            Size::new(4, 4),
        )
        .into_styled(PrimitiveStyle::with_fill(WARN_AMBER))
        .draw(display);
        let _ = Text::new(
            "ACTIVE",
            layout.point(20, 41),
            MonoTextStyle::new(&FONT_6X10, BG_DARK),
        )
        .draw(display);

        let mut hdr: String<44> = String::new();
        let mut metrics: String<52> = String::new();
        let mut l1: String<48> = String::new();
        let mut l2: String<48> = String::new();
        match self.wifi_op {
            WifiOpMode::Deauth => {
                let _ = write!(hdr, "DEAUTH FLOOD  Ch:{}", self.wifi_attack_channel);
                let _ = write!(metrics, "TX FRAMES: {}  |  TARGETED AP", self.wifi_tx_count);
                let _ = write!(
                    l1,
                    "BSSID: {:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
                    self.wifi_attack_bssid[0],
                    self.wifi_attack_bssid[1],
                    self.wifi_attack_bssid[2],
                    self.wifi_attack_bssid[3],
                    self.wifi_attack_bssid[4],
                    self.wifi_attack_bssid[5]
                );
                let _ = write!(l2, "Status: Injecting 802.11 Deauth");
            }
            WifiOpMode::BeaconSpam => {
                let _ = write!(hdr, "BEACON SPAM (Ch 1/6/11)");
                let _ = write!(metrics, "TX BEACONS: {}  |  ACTIVE", self.wifi_tx_count);
                let _ = write!(l1, "Mode: Broadcast SSID Flood");
                let _ = write!(l2, "Interval: 100ms rotational");
            }
            WifiOpMode::PcapCapture => {
                let _ = write!(hdr, "PCAP SNIFFER  Ch:{}", self.wifi_pcap_channel);
                let _ = write!(
                    metrics,
                    "EAPOL: {}  |  BEACONS: {}",
                    self.wifi_pcap_eapol, self.wifi_pcap_beacons
                );
                let _ = write!(l1, "Path: /ether/pcaps/CAP_*.PCA");
                let _ = write!(l2, "Promiscuous 802.11 capture active");
            }
            WifiOpMode::None => {
                let _ = write!(hdr, "EVIL PORTAL / IDLE");
                let _ = write!(metrics, "IP: 192.168.4.1  |  DNS REDIRECT");
                let _ = write!(l1, "Captive Portal ready");
                let _ = write!(l2, "Listening for HTTP clients...");
            }
        }

        let _ = Text::new(&hdr, layout.point(74, 41), MonoTextStyle::new(&FONT_6X10, TEXT_HIGH))
            .draw(display);

        // Metrics strip (Y: 52..70)
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(layout.point(10, 52), layout.size(300, 18)),
            Size::new(4, 4),
        )
        .into_styled(PrimitiveStyle::with_fill(SURFACE_CARD))
        .draw(display);
        let _ = Text::new(&metrics, layout.point(16, 64), MonoTextStyle::new(&FONT_6X10, pri))
            .draw(display);

        // Live log card (Y: 76..138)
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(layout.point(10, 76), layout.size(300, 62)),
            Size::new(5, 5),
        )
        .into_styled(PrimitiveStyle::with_fill(SURFACE_CARD))
        .draw(display);
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(layout.point(10, 76), layout.size(300, 62)),
            Size::new(5, 5),
        )
        .into_styled(PrimitiveStyle::with_stroke(BORDER_SUBTLE, 1))
        .draw(display);
        let _ = Text::new(&l1, layout.point(16, 96), MonoTextStyle::new(&FONT_6X10, SIGNAL_GREEN))
            .draw(display);
        let _ = Text::new(&l2, layout.point(16, 118), MonoTextStyle::new(&FONT_6X10, TEXT_MUTED))
            .draw(display);
    }

    #[cfg(target_arch = "xtensa")]
    pub(super) fn draw_wifi_detail(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (text_pri, text_sec, text_warn, text_chg) =
            (p.text_pri, p.text_sec, p.text_warn, p.text_chg);
        let ap_opt = self
            .wifi_aps
            .as_slice()
            .iter()
            .find(|a| a.bssid == self.wifi_detail_bssid)
            .or_else(|| self.wifi_aps.as_slice().get(self.wifi_selected));
        if let Some(ap) = ap_opt {
            let mut l1: String<44> = String::new();
            let mut l2: String<44> = String::new();
            let mut l3: String<44> = String::new();
            let mut l4: String<44> = String::new();
            let ssid = if ap.hidden_ssid {
                "<hidden>"
            } else {
                ap.ssid.as_str()
            };
            let _ = write!(l1, "SSID : {}", ssid);
            let _ = write!(
                l2,
                "BSSID: {:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
                ap.bssid[0],
                ap.bssid[1],
                ap.bssid[2],
                ap.bssid[3],
                ap.bssid[4],
                ap.bssid[5]
            );
            let _ = write!(l3, "Ch   : {}   RSSI: {} dBm", ap.channel, ap.rssi);
            let _ = write!(
                l4,
                "Auth : {}   Type: {}",
                ap.auth.as_str(),
                if ap.is_probe_resp {
                    "ProbeRsp"
                } else {
                    "Beacon"
                }
            );
            let _ = Text::new(&l1, layout.point(12, 44), text_pri).draw(display);
            let _ = Text::new(&l2, layout.point(12, 68), text_sec).draw(display);
            let _ = Text::new(&l3, layout.point(12, 92), text_sec).draw(display);
            let _ = Text::new(&l4, layout.point(12, 116), text_chg).draw(display);
        } else {
            let _ = Text::new("AP no longer in table", layout.point(12, 68), text_warn)
                .draw(display);
        }
        let _ = Text::new(
            "[SEL: Join STA  HOLD: Deauth  BACK: Scan]",
            layout.point(12, 150),
            text_sec,
        )
        .draw(display);
    }

    #[cfg(target_arch = "xtensa")]
    pub(super) fn draw_ble_live(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        advert_mode: bool,
        p: &DrawPalette,
    ) {
        let (pri, text_pri, text_sec, text_sel) = (p.pri, p.text_pri, p.text_sec, p.text_sel);
        if advert_mode {
            let _ = Text::new("BLE Advertising Active", layout.point(14, 48), text_pri)
                .draw(display);
            let _ = Text::new(self.ble_advert_label, layout.point(14, 72), text_sec)
                .draw(display);
            let mut cnt: String<32> = String::new();
            let _ = write!(cnt, "Adv PDUs: {}", self.ble_advert_count);
            let _ = Text::new(&cnt, layout.point(14, 96), text_sec).draw(display);
            let _ = Text::new("[BACK: Stop Advert]", layout.point(14, 134), text_sec)
                .draw(display);
        } else {
            let devs = self.ble_devices.as_slice();
            let mut hdr: String<32> = String::new();
            let _ = write!(hdr, "BLE Devices: {}", devs.len());
            let _ = Text::new(&hdr, layout.point(10, 36), text_pri).draw(display);
            if devs.is_empty() {
                let _ = Text::new("Listening ADV_IND...", layout.point(10, 66), text_sec)
                    .draw(display);
            } else {
                let rows = layout.visible_rows(54, 22, 18, true);
                let start = if self.ble_selected >= rows {
                    self.ble_selected + 1 - rows
                } else {
                    0
                };
                for (idx, dev) in devs.iter().enumerate().skip(start).take(rows) {
                    let y = 54 + ((idx - start) as i32 * 22);
                    let rect = Rectangle::new(
                        layout.point(8, y - 12),
                        layout.panel_size(8, 8, 18),
                    );
                    let st = if idx == self.ble_selected {
                        let _ = rect
                            .into_styled(PrimitiveStyle::with_fill(pri))
                            .draw(display);
                        text_sel
                    } else {
                        text_sec
                    };
                    let dev_name = if dev.name.is_empty() {
                        "<unnamed>"
                    } else {
                        dev.name.as_str()
                    };
                    let trunc = dev_name
                        .char_indices()
                        .nth(16)
                        .map_or(dev_name, |(idx, _)| &dev_name[..idx]);
                    let mut line: String<52> = String::new();
                    let _ = write!(
                        line,
                        "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X} {:>3} {}",
                        dev.mac[0],
                        dev.mac[1],
                        dev.mac[2],
                        dev.mac[3],
                        dev.mac[4],
                        dev.mac[5],
                        dev.rssi,
                        trunc
                    );
                    let _ = Text::new(&line, layout.point(12, y), st).draw(display);
                }
            }
            let _ = Text::new(
                "[ENC: Scroll  SEL: Detail  BACK: Stop]",
                layout.footer_point(10, 0),
                text_sec,
            )
            .draw(display);
        }
    }

    #[cfg(target_arch = "xtensa")]
    #[inline(never)]
    pub(super) fn draw_ble_tracker_radar(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        use crate::modules::ble::advert::{classify_ble_tracker, tracker_proximity_pct};
        use crate::ui::theme::{
            BORDER_SUBTLE, SIGNAL_GREEN, SURFACE_CARD, TEXT_HIGH, TEXT_MUTED, WARN_AMBER,
        };
        use embedded_graphics::primitives::Circle;

        let pri = p.pri;
        let devs = self.ble_devices.as_slice();

        // Left concentric circular radar centered at (62, 86), radii 16, 32, 46
        let cx = 62;
        let cy = 86;
        for r in [46i32, 30, 15] {
            let _ = Circle::new(layout.point(cx - r, cy - r), (r * 2) as u32)
                .into_styled(PrimitiveStyle::with_stroke(BORDER_SUBTLE, 1))
                .draw(display);
        }
        let _ = Line::new(layout.point(cx - 48, cy), layout.point(cx + 48, cy))
            .into_styled(PrimitiveStyle::with_stroke(BORDER_SUBTLE, 1))
            .draw(display);
        let _ = Line::new(layout.point(cx, cy - 48), layout.point(cx, cy + 48))
            .into_styled(PrimitiveStyle::with_stroke(BORDER_SUBTLE, 1))
            .draw(display);
        let _ = Line::new(layout.point(cx, cy), layout.point(cx + 32, cy - 32))
            .into_styled(PrimitiveStyle::with_stroke(pri, 1))
            .draw(display);

        let mut count = 0usize;
        for d in devs {
            if classify_ble_tracker(d).is_some() {
                count += 1;
            }
        }
        let mut hdr: String<32> = String::new();
        let _ = write!(hdr, "TRACKERS ({}) BLE:{}", count, devs.len());
        let _ = Text::new(&hdr, layout.point(126, 36), MonoTextStyle::new(&FONT_6X10, pri))
            .draw(display);

        if count == 0 {
            let _ = Text::new(
                "Scanning AirTag/SmartTag/Tile",
                layout.point(126, 68),
                MonoTextStyle::new(&FONT_6X10, TEXT_MUTED),
            )
            .draw(display);
            return;
        }

        const BLIP_OFFSETS: [(i32, i32); 3] = [(14, -12), (-22, 16), (26, 24)];
        let mut shown = 0usize;
        for dev in devs {
            let Some(kind) = classify_ble_tracker(dev) else {
                continue;
            };
            if shown >= 3 {
                break;
            }
            let pct = tracker_proximity_pct(dev.rssi);
            let col = if pct >= 65 {
                SIGNAL_GREEN
            } else if pct >= 35 {
                WARN_AMBER
            } else {
                TEXT_MUTED
            };

            // Radar blip scaled by inverse proximity
            let (dx, dy) = BLIP_OFFSETS[shown];
            let bx = cx + dx;
            let by = cy + dy;
            let _ = Circle::new(layout.point(bx - 3, by - 3), 6)
                .into_styled(PrimitiveStyle::with_fill(col))
                .draw(display);

            // Right tracker card (X: 124..312)
            let y = 46 + (shown as i32 * 30);
            let _ = Rectangle::new(layout.point(124, y), layout.size(188, 26))
                .into_styled(PrimitiveStyle::with_fill(SURFACE_CARD))
                .draw(display);
            let _ = Rectangle::new(layout.point(124, y), layout.size(188, 26))
                .into_styled(PrimitiveStyle::with_stroke(
                    if shown == 0 { pri } else { BORDER_SUBTLE },
                    1,
                ))
                .draw(display);

            let mut line1: String<28> = String::new();
            let _ = write!(
                line1,
                "{} {:02X}:{:02X}:{:02X}",
                kind.label(),
                dev.mac[3],
                dev.mac[4],
                dev.mac[5]
            );
            let _ = Text::new(&line1, layout.point(130, y + 10), MonoTextStyle::new(&FONT_6X10, TEXT_HIGH))
                .draw(display);

            let prox = if pct >= 65 {
                "NEAR"
            } else if pct >= 35 {
                "MID"
            } else {
                "FAR"
            };
            let mut line2: String<24> = String::new();
            let _ = write!(line2, "{} dBm [{}]", dev.rssi, prox);
            let _ = Text::new(&line2, layout.point(130, y + 21), MonoTextStyle::new(&FONT_6X10, col))
                .draw(display);

            let bars = ((pct as u16 * 4 + 50) / 100).clamp(1, 4) as u8;
            for b in 0..4u8 {
                let bh = 3 + (b as i32) * 3;
                let rx = 284 + (b as i32) * 6;
                let ry = y + 20 - bh;
                let _ = Rectangle::new(layout.point(rx, ry), layout.size(4, bh as u32))
                    .into_styled(PrimitiveStyle::with_fill(if b < bars { col } else { BORDER_SUBTLE }))
                    .draw(display);
            }
            shown += 1;
        }
    }

    #[cfg(target_arch = "xtensa")]
    pub(super) fn draw_ble_detail(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (text_pri, text_sec, text_warn, text_chg) =
            (p.text_pri, p.text_sec, p.text_warn, p.text_chg);
        let dev_opt = self
            .ble_devices
            .as_slice()
            .iter()
            .find(|d| d.mac == self.ble_detail_mac)
            .or_else(|| self.ble_devices.as_slice().get(self.ble_selected));
        if let Some(dev) = dev_opt {
            let mut l1: String<44> = String::new();
            let mut l2: String<44> = String::new();
            let mut l3: String<44> = String::new();
            let mut l4: String<48> = String::new();
            let name = if dev.name.is_empty() {
                "<unnamed>"
            } else {
                dev.name.as_str()
            };
            let _ = write!(l1, "Name: {}", name);
            let addr_lbl = match dev.addr_type {
                0 => "Public",
                1 => "Random",
                2 => "PubID",
                3 => "RndID",
                _ => "Other",
            };
            let _ = write!(
                l2,
                "MAC : {:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X} ({})",
                dev.mac[0],
                dev.mac[1],
                dev.mac[2],
                dev.mac[3],
                dev.mac[4],
                dev.mac[5],
                addr_lbl
            );
            let _ = write!(l3, "RSSI: {} dBm", dev.rssi);
            if let Some(tx) = dev.tx_power {
                let _ = write!(l3, "  TX: {}dBm", tx);
            }
            if let Some(fl) = dev.flags {
                let _ = write!(l3, "  Fl:0x{:02X}", fl);
            }
            if let Some(mid) = dev.manufacturer_id {
                let vendor = match mid {
                    0x004C => "Apple",
                    0x0006 => "MSFT",
                    0x0075 => "Samsung",
                    0x00E0 => "Google",
                    _ => "Mfr",
                };
                let _ = write!(l4, "{}(0x{:04X}):", vendor, mid);
                for &b in dev.manufacturer_data.iter().take(6) {
                    let _ = write!(l4, " {:02X}", b);
                }
            } else if let Some(uuid) = dev.service_uuid16 {
                let _ = write!(l4, "Service UUID16: 0x{:04X}", uuid);
            } else {
                let _ = l4.push_str("Adv: No MFR / UUID16 data");
            }
            let _ = Text::new(&l1, layout.point(10, 44), text_pri).draw(display);
            let _ = Text::new(&l2, layout.point(10, 68), text_sec).draw(display);
            let _ = Text::new(&l3, layout.point(10, 92), text_sec).draw(display);
            let _ = Text::new(&l4, layout.point(10, 116), text_chg).draw(display);
        } else {
            let _ = Text::new("Device no longer in table", layout.point(12, 68), text_warn)
                .draw(display);
        }
        let _ = Text::new("[BACK: Return to Scan]", layout.point(10, 150), text_sec)
            .draw(display);
    }

    #[cfg(all(target_arch = "xtensa", feature = "has-wifi"))]
    pub(super) async fn draw_wifi_monitor(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (pri, dim, warn, chg, text_pri, text_sec, text_warn, text_chg) = (
            p.pri,
            p.dim,
            p.warn,
            p.chg,
            p.text_pri,
            p.text_sec,
            p.text_warn,
            p.text_chg,
        );
        let mon = *crate::sys::staging::WIFI_MONITOR_STAGING.lock().await;
        let (busy_ch, busy_pkts) = mon.busiest_channel();
        let mut hdr: String<52> = String::new();
        let _ = write!(
            hdr,
            "Peak:Ch{}({})  Deauth:{}/s (Tot:{})",
            busy_ch, busy_pkts, mon.deauth_per_sec, mon.total_deauth
        );
        let _ = Text::new(
            &hdr,
            layout.point(6, 34),
            if mon.alert_active { text_warn } else { text_pri },
        )
        .draw(display);

        if mon.alert_active {
            let _ = Rectangle::new(layout.point(6, 38), layout.panel_size(6, 6, 15))
                .into_styled(PrimitiveStyle::with_fill(warn))
                .draw(display);
            let _ = Text::new("!! DEAUTH / JAM FLOOD ALERT !!", layout.point(28, 49), p.text_sel)
                .draw(display);
        }

        // 13-channel vertical bar chart within safe layout bounds.
        let chart_top: i32 = if mon.alert_active { 58 } else { 46 };
        let chart_bottom: i32 = 132;
        let max_h = (chart_bottom - chart_top).max(16) as u16;
        let _ = Rectangle::new(
            layout.point(6, chart_top - 2),
            layout.panel_size(6, 6, (max_h + 4) as u32),
        )
        .into_styled(PrimitiveStyle::with_stroke(dim, 1))
        .draw(display);

        for ch_idx in 0..crate::modules::wifi::monitor::WIFI_MONITOR_CHANNELS {
            let ch = (ch_idx + 1) as u8;
            let x = 12 + (ch_idx as i32) * 23;
            let bar_h = mon.bar_height(ch_idx, max_h);
            let fill = if ch == mon.active_channel {
                chg
            } else if ch == busy_ch && busy_pkts > 0 {
                warn
            } else {
                pri
            };
            if bar_h > 0 {
                let y_top = chart_bottom - bar_h as i32;
                let _ = Rectangle::new(layout.point(x, y_top), layout.size(16, bar_h as u32))
                    .into_styled(PrimitiveStyle::with_fill(fill))
                    .draw(display);
            }
            let mut lbl: String<4> = String::new();
            let _ = write!(lbl, "{}", ch);
            let _ = Text::new(
                &lbl,
                layout.point(x + if ch < 10 { 4 } else { 1 }, 144),
                if ch == mon.active_channel {
                    text_chg
                } else {
                    text_sec
                },
            )
            .draw(display);
        }

        let mut ftr: String<48> = String::new();
        let _ = write!(
            ftr,
            "Ch:{:02}  Pkts:{}  [BACK: Exit]",
            mon.active_channel, mon.total_packets
        );
        let _ = Text::new(&ftr, layout.footer_point(6, 0), text_sec).draw(display);
    }

    #[cfg(all(target_arch = "xtensa", feature = "has-wifi"))]
    pub(super) async fn draw_wifi_probe_sniffer(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (pri, text_pri, text_sec, text_sel, text_chg) =
            (p.pri, p.text_pri, p.text_sec, p.text_sel, p.text_chg);
        let tbl = crate::sys::staging::WIFI_PROBE_STAGING.lock().await;
        let recs = tbl.as_slice();

        let mut hdr: String<48> = String::new();
        let _ = write!(
            hdr,
            "Uniq:{}/{}  Tot:{}  Ch:{:02}",
            recs.len(),
            crate::modules::wifi::probe::PROBE_TABLE_CAPACITY,
            tbl.total_probes,
            tbl.active_channel
        );
        let _ = Text::new(&hdr, layout.point(6, 35), text_pri).draw(display);

        let mut sel_mac: Option<[u8; 6]> = None;
        if recs.is_empty() {
            let _ = Text::new(
                "Listening for non-wildcard Wi-Fi probes...",
                layout.point(10, 74),
                text_sec,
            )
            .draw(display);
        } else {
            let rows = layout.visible_rows(52, 17, 0, true).min(5);
            let sel = self.probe_selected.min(recs.len() - 1);
            sel_mac = Some(recs[sel].client_mac);
            let start = visible_window_start(sel, rows);
            for (idx, rec) in recs.iter().enumerate().skip(start).take(rows) {
                let y = 52 + ((idx - start) as i32 * 17);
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
                let mut line: String<64> = String::new();
                crate::modules::wifi::probe::format_probe_line(rec, &mut line);
                let mut trunc: String<50> = String::new();
                for ch in line.as_str().chars().take(50) {
                    let _ = trunc.push(ch);
                }
                let _ = Text::new(&trunc, layout.point(10, y), st).draw(display);
            }
        }

        let mut ftr: String<52> = String::new();
        if let Some(m) = sel_mac {
            let _ = write!(
                ftr,
                "STA:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X} [SEL:Clr BACK:Stop]",
                m[0], m[1], m[2], m[3], m[4], m[5]
            );
        } else {
            let _ = ftr.push_str("[ENC:Scroll  SEL:Clear  BACK:Stop]");
        }
        let _ = Text::new(&ftr, layout.footer_point(6, 0), text_chg).draw(display);
    }
}
