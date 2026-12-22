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
    pub(super) fn draw_wifi_scan(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (pri, text_pri, text_sec, text_sel) = (p.pri, p.text_pri, p.text_sec, p.text_sel);
        let aps = self.wifi_aps.as_slice();
        let mut hdr: String<40> = String::new();
        let hop_label = if self.wifi_hop_all {
            "ALL 1-13"
        } else {
            "ch 1/6/11"
        };
        let _ = write!(hdr, "Wi-Fi APs: {} ({})", aps.len(), hop_label);
        let _ = Text::new(&hdr, layout.point(10, 36), text_pri).draw(display);
        if aps.is_empty() {
            let _ = Text::new("Passive scan waiting...", layout.point(10, 66), text_sec)
                .draw(display);
        } else {
            let rows = layout.visible_rows(54, 22, 18, true);
            let start = if self.wifi_selected >= rows {
                self.wifi_selected + 1 - rows
            } else {
                0
            };
            for (idx, ap) in aps.iter().enumerate().skip(start).take(rows) {
                let y = 54 + ((idx - start) as i32 * 22);
                let rect =
                    Rectangle::new(layout.point(8, y - 12), layout.panel_size(8, 8, 18));
                let st = if idx == self.wifi_selected {
                    let _ = rect
                        .into_styled(PrimitiveStyle::with_fill(pri))
                        .draw(display);
                    text_sel
                } else {
                    text_sec
                };
                let name = if ap.hidden_ssid {
                    "<hidden>"
                } else {
                    ap.ssid.as_str()
                };
                let trunc_name = name
                    .char_indices()
                    .nth(16)
                    .map_or(name, |(idx, _)| &name[..idx]);
                let mut line: String<52> = String::new();
                let _ = write!(
                    line,
                    "{:<16} c{:02} {:>3} {}",
                    trunc_name,
                    ap.channel,
                    ap.rssi,
                    ap.auth.as_str()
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
    pub(super) fn draw_wifi_attack(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (text_pri, text_sec, text_chg) = (p.text_pri, p.text_sec, p.text_chg);
        let mut l1: String<48> = String::new();
        let mut l2: String<48> = String::new();
        let mut l3: String<48> = String::new();
        match self.wifi_op {
            WifiOpMode::Deauth => {
                let _ = write!(
                    l1,
                    "Tgt: {:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
                    self.wifi_attack_bssid[0],
                    self.wifi_attack_bssid[1],
                    self.wifi_attack_bssid[2],
                    self.wifi_attack_bssid[3],
                    self.wifi_attack_bssid[4],
                    self.wifi_attack_bssid[5]
                );
                let _ = write!(
                    l2,
                    "Ch: {}   TX Deauth: {}",
                    self.wifi_attack_channel, self.wifi_tx_count
                );
                let _ = write!(l3, "Mode: Targeted (broadcast AP)");
            }
            WifiOpMode::BeaconSpam => {
                let _ = write!(l1, "Mode: Funny Spam");
                let _ = write!(l2, "TX Beacons: {}", self.wifi_tx_count);
                let _ = write!(l3, "Channels: 1 / 6 / 11");
            }
            WifiOpMode::PcapCapture => {
                let _ = write!(
                    l1,
                    "EAPOL: {}   Beacon: {}",
                    self.wifi_pcap_eapol, self.wifi_pcap_beacons
                );
                let _ = write!(l2, "Ch: {}", self.wifi_pcap_channel);
                let _ = write!(l3, "Saving /ether/pcaps/CAP_*.PCA");
            }
            WifiOpMode::None => {
                let _ = write!(l1, "Idle");
            }
        }
        let _ = Text::new(&l1, layout.point(12, 44), text_pri).draw(display);
        let _ = Text::new(&l2, layout.point(12, 68), text_sec).draw(display);
        let _ = Text::new(&l3, layout.point(12, 92), text_chg).draw(display);
        let _ = Text::new("[SEL/BACK: Stop & Clear]", layout.point(12, 150), text_sec)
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
        let (pri, warn, dim, text_pri, text_sec, text_warn) =
            (p.pri, p.warn, p.dim, p.text_pri, p.text_sec, p.text_warn);
        let devs = self.ble_devices.as_slice();
        let mut count = 0usize;
        for d in devs {
            if classify_ble_tracker(d).is_some() {
                count += 1;
            }
        }
        let mut hdr: String<40> = String::new();
        let _ = write!(hdr, "Trackers: {} (BLE: {})", count, devs.len());
        let _ = Text::new(&hdr, layout.point(10, 36), text_pri).draw(display);

        if count == 0 {
            let _ = Text::new(
                "Scanning AirTag/SmartTag/Tile...",
                layout.point(10, 68),
                text_sec,
            )
            .draw(display);
            let _ = Text::new("[BACK: Stop Radar]", layout.point(10, 140), text_sec).draw(display);
            return;
        }

        let mut shown = 0usize;
        for dev in devs {
            let Some(kind) = classify_ble_tracker(dev) else {
                continue;
            };
            if shown >= 4 {
                break;
            }
            let y = 56 + (shown as i32 * 26);
            let pct = tracker_proximity_pct(dev.rssi);
            let mut line: String<40> = String::new();
            let _ = write!(
                line,
                "{:<8} {:02X}:{:02X}:{:02X} {:>4}dBm",
                kind.label(),
                dev.mac[3],
                dev.mac[4],
                dev.mac[5],
                dev.rssi
            );
            let st = if pct >= 70 { text_warn } else { text_sec };
            let _ = Text::new(&line, layout.point(10, y), st).draw(display);

            // Proximity radar bar
            let bar_w = layout.panel_width(10, 10);
            let fill_w = ((bar_w * pct as u32) / 100).max(2);
            let _ = Rectangle::new(layout.point(10, y + 5), layout.size(bar_w, 6))
                .into_styled(PrimitiveStyle::with_stroke(dim, 1))
                .draw(display);
            let _ = Rectangle::new(layout.point(10, y + 5), layout.size(fill_w, 6))
                .into_styled(PrimitiveStyle::with_fill(if pct >= 70 { warn } else { pri }))
                .draw(display);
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
