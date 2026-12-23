use super::*;

impl DashboardState {
    pub fn open_subghz_hex_qwerty(&mut self) {
        let mut hex: String<8> = String::new();
        let _ = write!(hex, "{:06X}", self.custom_tx_payload & 0x00FF_FFFF);
        self.custom_tx_editing = false;
        self.open_qwerty(
            KeyboardPurpose::SubGhzHex,
            hex.as_str(),
            ActiveView::SubGhzCustomTx,
            "Custom RF TX",
        );
    }

    pub fn open_subghz_label_qwerty(&mut self) {
        let init = self.custom_tx_label.clone();
        self.custom_tx_editing = false;
        self.open_qwerty(
            KeyboardPurpose::SubGhzLabel,
            init.as_str(),
            ActiveView::SubGhzCustomTx,
            "Custom RF TX",
        );
    }

    pub fn waterfall_cursor_freq_mhz(&self) -> f64 {
        let band = &WATERFALL_BANDS[(self.waterfall_band_idx as usize) % WATERFALL_BANDS.len()];
        band.freq_for_bin(self.waterfall_cursor_bin as usize)
    }

    pub fn waterfall_cycle_band(&mut self) -> u8 {
        self.waterfall_band_idx = (self.waterfall_band_idx + 1) % (WATERFALL_BANDS.len() as u8);
        self.waterfall_cursor_bin = (WATERFALL_BINS / 2) as u8;
        self.waterfall_peak_bin = (WATERFALL_BINS / 2) as u8;
        self.waterfall_peak_dbm = -120;
        self.dirty_body = true;
        self.waterfall_band_idx
    }

    pub fn waterfall_jump_to_rx(&mut self) -> f64 {
        let freq = self.waterfall_cursor_freq_mhz();
        self.freq_mhz = freq;
        self.active_view = ActiveView::SubGhzLive;
        self.active_title = "Sub-GHz RX";
        self.pulse_count = 0;
        self.last_decoded = None;
        self.dirty_status = true;
        self.dirty_body = true;
        freq
    }

    /// Handles `SEL` in `SubGhzCustomTx`. Returns `true` when `[TX NOW]` is triggered.
    pub fn custom_tx_press_select(&mut self) -> bool {
        match self.custom_tx_row {
            1 => {
                self.custom_tx_mod = self.custom_tx_mod.next();
                self.custom_tx_editing = false;
                self.dirty_body = true;
                false
            }
            2 => {
                self.custom_tx_proto = self.custom_tx_proto.next();
                self.custom_tx_editing = false;
                self.dirty_body = true;
                false
            }
            3 => {
                self.open_subghz_hex_qwerty();
                false
            }
            6 => {
                self.custom_tx_editing = false;
                self.dirty_body = true;
                true
            }
            _ => {
                self.custom_tx_editing = !self.custom_tx_editing;
                self.dirty_body = true;
                false
            }
        }
    }

    /// Handles `HOLD SEL` in `SubGhzCustomTx`: cycles ISM presets on Freq row or opens TX Label QWERTY on Data row.
    pub fn custom_tx_hold_select(&mut self) {
        match self.custom_tx_row {
            0 => {
                self.custom_tx_freq_mhz = if (self.custom_tx_freq_mhz - 315.0).abs() < 1.0 {
                    433.92
                } else if (self.custom_tx_freq_mhz - 433.92).abs() < 1.0 {
                    868.35
                } else if (self.custom_tx_freq_mhz - 868.35).abs() < 1.0 {
                    915.00
                } else {
                    315.00
                };
                self.dirty_body = true;
            }
            3 => {
                self.open_subghz_label_qwerty();
            }
            _ => {}
        }
    }

    /// Builds the `DecodedSubGhz` (or `None` for Raw OOK) for the current Custom TX configuration.
    pub fn build_custom_tx_frame(&mut self) -> (Option<DecodedSubGhz>, u16) {
        match self.custom_tx_proto {
            CustomTxProtocol::RawOok => (None, (self.custom_tx_payload & 0xFFFF) as u16),
            CustomTxProtocol::Princeton24 => {
                let key = ((self.custom_tx_payload & 0x00FF_FFF0)
                    | (self.custom_tx_btn as u32 & 0x0F)) as u64;
                (
                    Some(DecodedSubGhz::fixed(
                        SubGhzProtocol::Princeton,
                        key,
                        24,
                        350,
                    )),
                    0,
                )
            }
            CustomTxProtocol::NiceFlo12 => {
                let key =
                    ((self.custom_tx_payload & 0x0FF0) | (self.custom_tx_btn as u32 & 0x0F)) as u64;
                (
                    Some(DecodedSubGhz::fixed(SubGhzProtocol::NiceFlo, key, 12, 700)),
                    0,
                )
            }
            CustomTxProtocol::SomfyRts => {
                let cnt = self.custom_tx_cnt;
                self.custom_tx_cnt = self.custom_tx_cnt.wrapping_add(1);
                let dec = DecodedSubGhz::somfy_telis(
                    0xA7,
                    self.custom_tx_btn & 0x0F,
                    cnt,
                    self.custom_tx_payload & 0x00FF_FFFF,
                    640,
                );
                (Some(dec), 0)
            }
        }
    }


    #[cfg(target_arch = "xtensa")]
    pub(super) fn draw_subghz_live(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (pri, dim, text_pri, text_sec, text_chg) =
            (p.pri, p.dim, p.text_pri, p.text_sec, p.text_chg);
        let mut hdr: String<40> = String::new();
        let mhz_int = self.freq_mhz as u32;
        let mhz_frac = ((self.freq_mhz - mhz_int as f64) * 100.0 + 0.5) as u32;
        let _ = write!(
            hdr,
            "Freq: {}.{:02} MHz   Pulses: {}",
            mhz_int, mhz_frac, self.pulse_count
        );
        let _ = Text::new(&hdr, layout.point(10, 38), text_pri).draw(display);

        let latest_rssi = self.rssi_history.back().copied().unwrap_or(-120);
        let mut rssi_lbl: String<24> = String::new();
        let _ = write!(rssi_lbl, "RSSI: {} dBm", latest_rssi);
        let _ = Text::new(&rssi_lbl, layout.point(10, 54), text_sec).draw(display);

        let bar_w = (((latest_rssi.clamp(-120, -20) + 120) as i32)
            * layout.panel_width(10, 14) as i32)
            / 100;
        let _ = Rectangle::new(layout.point(10, 62), layout.size(bar_w.max(2) as u32, 8))
            .into_styled(PrimitiveStyle::with_fill(pri))
            .draw(display);

        let _ = Rectangle::new(layout.point(10, 74), layout.panel_size(10, 10, 48))
            .into_styled(PrimitiveStyle::with_stroke(dim, 1))
            .draw(display);

        let mut prev_pt: Option<Point> = None;
        for (i, &rssi) in self.rssi_history.iter().enumerate() {
            let x = 14 + ((i as i32 * layout.panel_width(14, 14) as i32) / 63);
            let norm = (rssi.clamp(-120, -20) + 120) as i32;
            let y = 118 - ((norm * 40) / 100);
            let pt = layout.point(x, y);
            if let Some(p0) = prev_pt {
                let _ = Line::new(p0, pt)
                    .into_styled(PrimitiveStyle::with_stroke(pri, 1))
                    .draw(display);
            }
            prev_pt = Some(pt);
        }

        if let Some(dec) = self.last_decoded {
            let mut p_line: String<48> = String::new();
            let mut k_line: String<48> = String::new();
            match dec.protocol {
                SubGhzProtocol::KeeLoq => {
                    let _ = write!(
                        p_line,
                        "KeeLoq 66b Ser:{:07X} Btn:{:X}",
                        dec.serial, dec.btn
                    );
                    let vl = if dec.keeloq_vlow() { "VL " } else { "" };
                    let rp = if dec.keeloq_repeat() { "RP " } else { "" };
                    let _ = write!(
                        k_line,
                        "Hop:{:08X} {}{}[SEL:TX H:Sv]",
                        dec.keeloq_hop(),
                        vl,
                        rp
                    );
                }
                SubGhzProtocol::SomfyTelis => {
                    let _ = write!(
                        p_line,
                        "Somfy {}b {}({:X}) Cnt:{:04X}",
                        dec.bits,
                        somfy_cmd_name(dec.btn),
                        dec.btn,
                        dec.cnt
                    );
                    let _ = write!(
                        k_line,
                        "Addr:{:06X} K:{:02X} [SEL:TX H:Sv]",
                        dec.serial, dec.extra
                    );
                }
                _ => {
                    let _ = write!(
                        p_line,
                        "{} {}b TE:{}us",
                        dec.protocol.flipper_name(),
                        dec.bits,
                        dec.te_us
                    );
                    let _ = write!(k_line, "Key: 0x{:X}  [SEL:TX HOLD:Save]", dec.key);
                }
            }
            let _ = Text::new(&p_line, layout.point(10, 136), text_pri).draw(display);
            let _ = Text::new(&k_line, layout.footer_point(10, 0), text_sec).draw(display);
        } else if self.pulse_count > 0 {
            let _ = Text::new(
                "RAW OOK Captured [SEL:TX HOLD:Save]",
                layout.point(10, 144),
                text_chg,
            )
            .draw(display);
        } else {
            let _ = Text::new("Waiting OOK frame...", layout.point(10, 144), text_sec)
                .draw(display);
        }
    }

    #[cfg(target_arch = "xtensa")]
    #[inline(never)]
    pub(super) fn draw_subghz_analyzer(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        use crate::ui::theme::{
            BG_DARK, BORDER_SUBTLE, SIGNAL_GREEN, SURFACE_CARD, TEXT_HIGH, TEXT_MUTED, WARN_AMBER,
        };
        use embedded_graphics::{mono_font::ascii::FONT_9X18_BOLD, primitives::RoundedRectangle};

        let pri = p.pri;
        const LABELS: [&str; 7] = ["300", "304", "315", "390", "434", "868", "915"];
        let peak_mhz = crate::modules::rf::cc1101::ISM_SCAN_FREQS_MHZ
            .get(self.analyzer_peak_idx)
            .copied()
            .unwrap_or(crate::modules::rf::cc1101::ISM_SCAN_FREQS_MHZ[0]);
        let disp_mhz = if self.analyzer_hold.locked {
            self.analyzer_hold.target_freq_mhz(self.analyzer_peak_idx)
        } else {
            peak_mhz
        };
        let disp_dbm = if self.analyzer_hold.locked {
            self.analyzer_hold.hold_dbm
        } else {
            self.analyzer_peak_dbm
        };

        let mhz_int = disp_mhz as u32;
        let mhz_frac = ((disp_mhz - mhz_int as f64) * 1000.0 + 0.5) as u32;
        let mut freq_hdr: String<24> = String::new();
        let _ = write!(freq_hdr, "{}.{:03} MHz", mhz_int, mhz_frac);
        let _ = Text::new(
            &freq_hdr,
            layout.point(10, 42),
            MonoTextStyle::new(&FONT_9X18_BOLD, TEXT_HIGH),
        )
        .draw(display);

        // OOK/ASK & Peak dBm pill badges
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(layout.point(164, 28), layout.size(64, 16)),
            Size::new(4, 4),
        )
        .into_styled(PrimitiveStyle::with_fill(SURFACE_CARD))
        .draw(display);
        let _ = Text::new("OOK/ASK", layout.point(175, 39), MonoTextStyle::new(&FONT_6X10, pri))
            .draw(display);

        let pk_bg = if disp_dbm > crate::modules::rf::cc1101::PEAK_RSSI_THRESHOLD_DBM {
            WARN_AMBER
        } else {
            SURFACE_CARD
        };
        let pk_fg = if disp_dbm > crate::modules::rf::cc1101::PEAK_RSSI_THRESHOLD_DBM {
            BG_DARK
        } else {
            TEXT_MUTED
        };
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(layout.point(234, 28), layout.size(76, 16)),
            Size::new(4, 4),
        )
        .into_styled(PrimitiveStyle::with_fill(pk_bg))
        .draw(display);
        let mut pk_buf: String<16> = String::new();
        let _ = write!(pk_buf, "{} dBm", disp_dbm);
        let _ = Text::new(&pk_buf, layout.point(244, 39), MonoTextStyle::new(&FONT_6X10, pk_fg))
            .draw(display);

        // Dark-card spectrum histogram box (Y: 48..126)
        let _ = Rectangle::new(layout.point(10, 48), layout.size(300, 78))
            .into_styled(PrimitiveStyle::with_fill(SURFACE_CARD))
            .draw(display);
        let _ = Rectangle::new(layout.point(10, 48), layout.size(300, 78))
            .into_styled(PrimitiveStyle::with_stroke(BORDER_SUBTLE, 1))
            .draw(display);

        // Threshold dashed line (-75 dBm)
        let thresh_y = 48 + 38;
        let mut dx = 14;
        while dx < 306 {
            let _ = Line::new(layout.point(dx, thresh_y), layout.point(dx + 4, thresh_y))
                .into_styled(PrimitiveStyle::with_stroke(WARN_AMBER, 1))
                .draw(display);
            dx += 8;
        }

        let peak_bar_idx = crate::modules::rf::cc1101::analyzer_bar_for_freq(peak_mhz);
        let hold_bar_idx = if self.analyzer_hold.locked {
            Some(crate::modules::rf::cc1101::analyzer_bar_for_freq(disp_mhz))
        } else {
            None
        };
        for (i, &rssi) in self.analyzer_rssi.iter().enumerate() {
            let x = 20 + (i as i32 * 41);
            let norm = (rssi.clamp(-120, -20) + 120) as i32;
            let h = ((norm * 60) / 100).max(2);
            let color = if i == peak_bar_idx
                && self.analyzer_peak_dbm > crate::modules::rf::cc1101::PEAK_RSSI_THRESHOLD_DBM
            {
                WARN_AMBER
            } else {
                SIGNAL_GREEN
            };
            let _ = Rectangle::new(layout.point(x, 114 - h), layout.size(26, h as u32))
                .into_styled(PrimitiveStyle::with_fill(color))
                .draw(display);
            if hold_bar_idx == Some(i) {
                let h_norm = (self.analyzer_hold.hold_dbm.clamp(-120, -20) + 120) as i32;
                let hh = ((h_norm * 60) / 100).max(2);
                let _ = Rectangle::new(layout.point(x - 1, 114 - hh), layout.size(28, 2))
                    .into_styled(PrimitiveStyle::with_fill(pri))
                    .draw(display);
            }
            let _ = Text::new(
                LABELS[i],
                layout.point(x + 4, 124),
                MonoTextStyle::new(&FONT_6X10, TEXT_MUTED),
            )
            .draw(display);
        }

        let mut strip: String<52> = String::new();
        let _ = write!(
            strip,
            "LIVE:{}dBm | HOLD:{} | MOD:AM650",
            self.analyzer_peak_dbm,
            if self.analyzer_hold.locked { "LOCK" } else { "SCAN" }
        );
        let _ = Text::new(
            &strip,
            layout.point(10, 140),
            MonoTextStyle::new(&FONT_6X10, TEXT_MUTED),
        )
        .draw(display);
    }

    #[cfg(target_arch = "xtensa")]
    pub(super) fn draw_subghz_waterfall(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        strip_y: u16,
        waterfall: Option<&crate::modules::rf::waterfall::PsramWaterfall>,
        p: &DrawPalette,
    ) {
        let (sec, warn, text_pri, text_sec, text_chg) =
            (p.sec, p.warn, p.text_pri, p.text_sec, p.text_chg);
        use crate::modules::rf::waterfall::{WATERFALL_ROWS, rssi_to_rgb565};
        let band =
            &WATERFALL_BANDS[(self.waterfall_band_idx as usize) % WATERFALL_BANDS.len()];
        let pk_mhz = band.freq_for_bin(self.waterfall_peak_bin as usize);
        let pk_i = pk_mhz as u32;
        let pk_f = ((pk_mhz - pk_i as f64) * 100.0 + 0.5) as u32;
        let cur_mhz = band.freq_for_bin(self.waterfall_cursor_bin as usize);
        let cur_i = cur_mhz as u32;
        let cur_f = ((cur_mhz - cur_i as f64) * 100.0 + 0.5) as u32;

        let mut l1: String<48> = String::new();
        let _ = write!(
            l1,
            "{}  Pk:{}.{:02} ({}dBm)",
            band.label, pk_i, pk_f, self.waterfall_peak_dbm
        );
        let _ = Text::new(&l1, layout.point(6, 33), text_pri).draw(display);

        let mut l2: String<48> = String::new();
        let _ = write!(
            l2,
            "Cur:{}.{:02} MHz  {}",
            cur_i,
            cur_f,
            if self.waterfall_psram_ok {
                "PSRAM 6K"
            } else {
                "NO PSRAM"
            }
        );
        let _ = Text::new(&l2, layout.point(6, 44), text_sec).draw(display);

        // Waterfall plot region: y = 48..144 (96 rows), x = 0..320 (64 bins * 5px)
        const WF_TOP: i32 = 48;
        const WF_BOT: i32 = WF_TOP + WATERFALL_ROWS as i32;
        let wf_top = layout.y(WF_TOP) as u16;
        let wf_bottom = layout.y(WF_BOT) as u16;
        let strip_end = strip_y.saturating_add(STRIP_HEIGHT);
        if let Some(wf) = waterfall {
            let y0 = wf_top.max(strip_y);
            let y1 = wf_bottom.min(strip_end);
            for py in y0..y1 {
                let age = if wf_bottom > wf_top {
                    ((py - wf_top) as usize * WATERFALL_ROWS)
                        / (wf_bottom - wf_top) as usize
                } else {
                    0
                };
                if let Some(row) = wf.row_at_age(age) {
                    for (bin, &dbm) in row.iter().enumerate() {
                        let col = rssi_to_rgb565(dbm);
                        let _ = waterfall_cell_rect(layout, bin, py)
                            .into_styled(PrimitiveStyle::with_fill(col))
                            .draw(display);
                    }
                }
            }
            // Cursor crosshair & peak marker
            let cur_x = (self.waterfall_cursor_bin as i32) * 5 + 2;
            let _ = Line::new(
                layout.point(cur_x, WF_TOP),
                layout.point(cur_x, WF_BOT - 1),
            )
            .into_styled(PrimitiveStyle::with_stroke(sec, 1))
            .draw(display);
            let pk_x = (self.waterfall_peak_bin as i32) * 5 + 2;
            let _ = Rectangle::new(layout.point(pk_x - 1, WF_TOP - 2), layout.size(3, 2))
                .into_styled(PrimitiveStyle::with_fill(warn))
                .draw(display);
        } else {
            let _ = Text::new(
                "PSRAM unavailable - Waterfall disabled",
                layout.point(36, 96),
                text_chg,
            )
            .draw(display);
        }

        let _ = Text::new(
            "[ENC:Cursor  SEL:RX  HOLD:Band]",
            layout.footer_point(6, 6),
            text_sec,
        )
        .draw(display);
    }

    #[cfg(target_arch = "xtensa")]
    pub(super) fn draw_subghz_custom_tx(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (pri, chg, text_pri, text_sec, text_sel) =
            (p.pri, p.chg, p.text_pri, p.text_sec, p.text_sel);
        let f_i = self.custom_tx_freq_mhz as u32;
        let f_f = ((self.custom_tx_freq_mhz - f_i as f64) * 100.0 + 0.5) as u32;
        let mut rows: [String<48>; 7] = [
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
        ];
        let _ = write!(rows[0], "Freq:   {}.{:02} MHz (HOLD:Band)", f_i, f_f);
        let _ = write!(rows[1], "Mod:    {}", self.custom_tx_mod.label());
        let _ = write!(rows[2], "Proto:  {}", self.custom_tx_proto.label());
        if self.custom_tx_label.is_empty() {
            let _ = write!(
                rows[3],
                "Data:   0x{:06X} (SEL:Hex HOLD:Lbl)",
                self.custom_tx_payload & 0x00FF_FFFF
            );
        } else {
            let _ = write!(
                rows[3],
                "Data:   0x{:06X} [{}]",
                self.custom_tx_payload & 0x00FF_FFFF,
                self.custom_tx_label.as_str()
            );
        }
        if self.custom_tx_proto == CustomTxProtocol::SomfyRts {
            let _ = write!(
                rows[4],
                "Btn:    0x{:X} ({}) Cnt:{:04X}",
                self.custom_tx_btn,
                somfy_cmd_name(self.custom_tx_btn),
                self.custom_tx_cnt
            );
        } else {
            let _ = write!(rows[4], "Btn:    0x{:X}", self.custom_tx_btn);
        }
        let _ = write!(rows[5], "Repeat: {}x burst", self.custom_tx_repeats);
        let _ = write!(rows[6], "[ TX NOW ]");

        for (idx, line) in rows.iter().enumerate() {
            let y = 26 + (idx as i32) * 18;
            let selected = idx == self.custom_tx_row;
            if selected {
                let fill = if self.custom_tx_editing { chg } else { pri };
                let _ = Rectangle::new(layout.point(6, y), layout.panel_size(6, 6, 16))
                    .into_styled(PrimitiveStyle::with_fill(fill))
                    .draw(display);
            }
            let style = if selected { text_sel } else { text_sec };
            let _ = Text::new(line.as_str(), layout.point(12, y + 11), style).draw(display);
        }
        let hint = if self.custom_tx_editing {
            "[ENC:Edit  SEL:Done  HOLD:Digit]"
        } else {
            "[ENC:Nav  SEL:Edit/TX  BACK:Exit]"
        };
        let _ = Text::new(hint, layout.footer_point(12, 10), text_pri).draw(display);
    }

    #[cfg(all(target_arch = "xtensa", feature = "has-nrf24"))]
    pub(super) async fn draw_nrf24_scanner(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (pri, dim, warn, text_pri, text_sec, text_warn, text_chg) = (
            p.pri, p.dim, p.warn, p.text_pri, p.text_sec, p.text_warn, p.text_chg,
        );
        if self.nrf24_detected == Some(false) {
            let _ = Text::new("nRF24 NOT DETECTED", layout.point(16, 56), text_warn)
                .draw(display);
            let _ = Text::new(
                "Check board nRF24 pins and SPI",
                layout.point(16, 80),
                text_sec,
            )
            .draw(display);
            let _ = Text::new("Ensure IR Pins = Onboard", layout.point(16, 102), text_chg)
                .draw(display);
            let _ =
                Text::new("[BACK: Menu]", layout.point(16, 148), text_sec).draw(display);
            return;
        }
        let spec = crate::sys::staging::NRF24_SPECTRUM_STAGING.lock().await;
        let (pk_ch, pk_lvl) = spec.peak_channel();
        let mut hdr: String<52> = String::new();
        let _ = write!(
            hdr,
            "Peak: Ch {} ({} MHz)  Lvl:{}  Sw:{}",
            pk_ch,
            2400u16 + pk_ch as u16,
            pk_lvl,
            spec.sweeps
        );
        let _ = Text::new(&hdr, layout.point(6, 35), text_pri).draw(display);

        let _ = Rectangle::new(layout.point(34, 44), layout.panel_size(34, 32, 92))
            .into_styled(PrimitiveStyle::with_stroke(dim, 1))
            .draw(display);
        for ch in 0..crate::modules::nrf24::driver::NRF24_CHANNELS {
            let lvl = spec.levels[ch] as i32;
            if lvl > 0 {
                let h = ((lvl * 86) / 255).max(2);
                let x = 35 + (ch as i32 * 2);
                let col = if ch as u8 == pk_ch && pk_lvl > 40 {
                    warn
                } else {
                    pri
                };
                let _ = Rectangle::new(layout.point(x, 134 - h), layout.size(2, h as u32))
                    .into_styled(PrimitiveStyle::with_fill(col))
                    .draw(display);
            }
        }
        let _ = Text::new(
            "2400      2440      2480     2525MHz",
            layout.point(34, 148),
            text_sec,
        )
        .draw(display);
        let _ = Text::new(
            "[BACK: Stop & Park CS44/CE43]",
            layout.footer_point(34, 10),
            text_chg,
        )
        .draw(display);
    }

    #[cfg(all(target_arch = "xtensa", feature = "has-nrf24"))]
    pub(super) async fn draw_nrf24_sniffer(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (text_pri, text_sec, text_warn, text_chg) =
            (p.text_pri, p.text_sec, p.text_warn, p.text_chg);
        if self.nrf24_detected == Some(false) {
            let _ = Text::new("nRF24 NOT DETECTED", layout.point(16, 56), text_warn)
                .draw(display);
            let _ = Text::new(
                "Check board nRF24 pins and SPI",
                layout.point(16, 80),
                text_sec,
            )
            .draw(display);
            let _ =
                Text::new("[BACK: Menu]", layout.point(16, 148), text_sec).draw(display);
            return;
        }
        let mut hdr: String<52> = String::new();
        let _ = write!(
            hdr,
            "ESB Monitor  Ch:{} ({}MHz)  Rate:{}",
            self.nrf24_channel,
            2400u16 + self.nrf24_channel as u16,
            self.nrf24_rate.label()
        );
        let _ = Text::new(&hdr, layout.point(6, 35), text_pri).draw(display);

        let tbl = crate::sys::staging::NRF24_SNIFF_STAGING.lock().await;
        if tbl.items.is_empty() {
            let _ = Text::new(
                "Listening passive 2.4G ESB...",
                layout.point(12, 74),
                text_sec,
            )
            .draw(display);
        } else {
            let rows = layout.visible_rows(54, 19, 10, true);
            for (i, dev) in tbl.items.iter().take(rows).enumerate() {
                let y = 54 + (i as i32) * 19;
                let mut line: String<52> = String::new();
                let _ = write!(
                    line,
                    "{:02X}{:02X}{:02X}{:02X}{:02X} {:<8} Ch{:>3} #{}",
                    dev.addr[0],
                    dev.addr[1],
                    dev.addr[2],
                    dev.addr[3],
                    dev.addr[4],
                    dev.vendor.label(),
                    dev.channel,
                    dev.packets
                );
                let _ = Text::new(&line, layout.point(8, y), text_sec).draw(display);
            }
        }
        let _ = Text::new(
            "[ENC:Ch  SEL:Rate  BACK:Stop]",
            layout.footer_point(8, 6),
            text_chg,
        )
        .draw(display);
    }
}
