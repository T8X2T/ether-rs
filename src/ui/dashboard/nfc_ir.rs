use super::*;

impl DashboardState {
    pub fn open_nfc_inspector(&mut self, from_file: bool) {
        self.active_view = ActiveView::NfcInspector;
        self.active_title = "NFC Inspector";
        self.nfc_inspect_offset = 0;
        self.nfc_inspect_from_file = from_file;
        self.dirty_status = true;
        self.dirty_body = true;
    }


    #[cfg(target_arch = "xtensa")]
    pub(super) fn draw_ir_live(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (text_pri, text_sec, text_chg) = (p.text_pri, p.text_sec, p.text_chg);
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
            let _ = Text::new(&l1, layout.point(14, 52), text_pri).draw(display);
            let _ = Text::new(&l2, layout.point(14, 74), text_sec).draw(display);
            let _ = Text::new(
                "[SEL: Replay  HOLD: Save .ir]",
                layout.point(14, 118),
                text_sec,
            )
            .draw(display);
        } else if self.ir_raw_pulses > 0 {
            let mut l1: String<40> = String::new();
            let _ = write!(l1, "RAW IR: {} pulses captured", self.ir_raw_pulses);
            let _ = Text::new(&l1, layout.point(14, 54), text_chg).draw(display);
            let _ = Text::new(
                "[SEL: Replay  HOLD: Save .ir]",
                layout.point(14, 118),
                text_sec,
            )
            .draw(display);
        } else {
            let mut wait_lbl: String<40> = String::new();
            let _ = write!(
                wait_lbl,
                "Listening IR ({})...",
                self.ir_pin_mode.short_pins()
            );
            let _ = Text::new(&wait_lbl, layout.point(14, 60), text_pri).draw(display);
        }
    }

    #[cfg(target_arch = "xtensa")]
    pub(super) fn draw_ir_universal(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (pri, dim, text_pri, text_sec, text_sel, text_warn, text_chg) = (
            p.pri, p.dim, p.text_pri, p.text_sec, p.text_sel, p.text_warn, p.text_chg,
        );
        let codes = self.ir_univ_category.codes();
        let mut hdr: String<48> = String::new();
        let _ = write!(
            hdr,
            "Cat: {} ({} codes)  [{}]",
            self.ir_univ_category.label(),
            codes.len(),
            self.ir_pin_mode.short_pins()
        );
        let _ = Text::new(&hdr, layout.point(8, 35), text_pri).draw(display);

        if self.ir_univ_sweeping {
            let mut prog: String<48> = String::new();
            let _ = write!(
                prog,
                "Sweeping {}/{}: {} {}",
                self.ir_univ_sent,
                self.ir_univ_total,
                self.ir_univ_brand,
                self.ir_univ_action
            );
            let _ = Text::new(&prog, layout.point(10, 62), text_chg).draw(display);

            let _ = Rectangle::new(layout.point(10, 82), layout.panel_size(10, 10, 18))
                .into_styled(PrimitiveStyle::with_stroke(dim, 1))
                .draw(display);
            let total = self.ir_univ_total.max(1) as u32;
            let progress_width = layout.panel_width(12, 12);
            let fill_w = ((self.ir_univ_sent as u32) * progress_width) / total;
            if fill_w > 0 {
                let _ = Rectangle::new(
                    layout.point(12, 84),
                    layout.size(fill_w.min(progress_width), 14),
                )
                .into_styled(PrimitiveStyle::with_fill(pri))
                .draw(display);
            }
            let _ = Text::new("[BACK: Abort Sweep]", layout.point(10, 154), text_warn)
                .draw(display);
        } else {
            let rows = layout.visible_rows(52, 19, 17, true);
            let total_items = codes.len() + 2;
            let start = if self.ir_univ_selected >= rows {
                self.ir_univ_selected + 1 - rows
            } else {
                0
            };
            for idx in start..(start + rows).min(total_items) {
                let y = 52 + ((idx - start) as i32) * 19;
                let rect =
                    Rectangle::new(layout.point(8, y - 12), layout.panel_size(8, 8, 17));
                let st = if idx == self.ir_univ_selected {
                    let _ = rect
                        .into_styled(PrimitiveStyle::with_fill(pri))
                        .draw(display);
                    text_sel
                } else {
                    text_sec
                };
                let mut line: String<48> = String::new();
                if idx == 0 {
                    let _ = write!(
                        line,
                        "Category: {}  [SEL: Switch]",
                        self.ir_univ_category.label()
                    );
                } else if idx == 1 {
                    let _ = write!(
                        line,
                        ">> AUTO SWEEP ALL {} ({} codes)",
                        self.ir_univ_category.short_label(),
                        codes.len()
                    );
                } else {
                    let entry = &codes[idx - 2];
                    let _ = write!(
                        line,
                        "{:<10} {:<11} ({})",
                        entry.brand,
                        entry.action,
                        entry.frame.protocol.flipper_name()
                    );
                }
                let _ = Text::new(&line, layout.point(12, y), st).draw(display);
            }
            let _ = Text::new(
                "[ENC:Pick  SEL:TX/Cat  HOLD:Sweep]",
                layout.footer_point(8, 6),
                text_chg,
            )
            .draw(display);
        }
    }

    #[cfg(target_arch = "xtensa")]
    pub(super) fn draw_ir_tvbgone(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (pri, dim, text_pri, text_sec) = (p.pri, p.dim, p.text_pri, p.text_sec);
        let mut hdr: String<40> = String::new();
        let state_str = if self.tvbgone_running {
            "SWEEPING"
        } else {
            "DONE"
        };
        let _ = write!(hdr, "TV-B-Gone: {} ({})", self.tvbgone_proto, state_str);
        let _ = Text::new(&hdr, layout.point(14, 48), text_pri).draw(display);

        let total = self.tvbgone_total.max(1) as i32;
        let progress_width = layout.panel_width(15, 15) as i32;
        let fill_w = (((self.tvbgone_sent as i32) * progress_width) / total)
            .clamp(2, progress_width);
        let _ = Rectangle::new(layout.point(14, 66), layout.panel_size(14, 14, 12))
            .into_styled(PrimitiveStyle::with_stroke(dim, 1))
            .draw(display);
        let _ = Rectangle::new(layout.point(15, 67), layout.size(fill_w as u32, 10))
            .into_styled(PrimitiveStyle::with_fill(pri))
            .draw(display);

        let mut prog: String<32> = String::new();
        let _ = write!(prog, "Code: {} / {}", self.tvbgone_sent, self.tvbgone_total);
        let _ = Text::new(&prog, layout.point(14, 102), text_sec).draw(display);
        let _ = Text::new("[BACK: Abort]", layout.point(14, 134), text_sec).draw(display);
    }

    #[cfg(target_arch = "xtensa")]
    #[inline(never)]
    pub(super) fn draw_nfc_live(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        nfc_dump: Option<&crate::modules::nfc::protocols::NfcDump>,
        p: &DrawPalette,
    ) {
        let (text_pri, text_sec, text_warn, text_chg) =
            (p.text_pri, p.text_sec, p.text_warn, p.text_chg);
        let irq_ch = if self.nfc_irq_low { 'L' } else { 'H' };
        let mut hw_line: String<40> = String::new();
        let hw_style = match self.nfc_hw_ok {
            Some(true) => {
                let _ = write!(
                    hw_line,
                    "PN532 OK (v{}.{})  IRQ:{}",
                    self.nfc_fw_ver.0, self.nfc_fw_ver.1, irq_ch
                );
                text_pri
            }
            Some(false) => {
                let _ = write!(hw_line, "PN532 ERR (0x24)  IRQ:{}", irq_ch);
                text_warn
            }
            None => {
                let _ = write!(hw_line, "PN532 Probing...  IRQ:{}", irq_ch);
                text_chg
            }
        };
        let _ = Text::new(&hw_line, layout.point(14, 38), hw_style).draw(display);

        if let Some(dev_type) = self.last_nfc_type {
            let mut l1: String<48> = String::new();
            let mut l2: String<48> = String::new();
            let mut l3: String<48> = String::new();
            let mut l4: String<48> = String::new();
            if dev_type == NfcDeviceType::EmvIsoDep {
                if let Some(emv) = nfc_dump.and_then(|d| d.emv.as_ref()) {
                    let label = if !emv.app_label.is_empty() {
                        emv.app_label.as_str()
                    } else {
                        emv.brand_name()
                    };
                    let _ = write!(l1, "EMV: {} ({})", label, emv.brand_name());
                    let mut pan_str: String<24> = String::new();
                    emv.format_pan(self.nfc_emv_mask_pan, &mut pan_str);
                    let _ = write!(l2, "PAN: {}", pan_str.as_str());
                    let mut exp_str: String<8> = String::new();
                    emv.format_expiry(&mut exp_str);
                    if let Some(atc) = emv.atc {
                        let _ = write!(l3, "Exp: {}  ATC: {:04X}", exp_str.as_str(), atc);
                    } else {
                        let _ = write!(
                            l3,
                            "Exp: {}  SAK: {:02X}",
                            exp_str.as_str(),
                            self.last_nfc_sak
                        );
                    }
                    if !emv.cardholder.is_empty() {
                        let _ = write!(l4, "Name: {}", emv.cardholder.as_str());
                    } else {
                        let _ = write!(
                            l4,
                            "PAN Mode: {}  [ENC:Toggle]",
                            if self.nfc_emv_mask_pan {
                                "MASKED"
                            } else {
                                "FULL"
                            }
                        );
                    }
                } else {
                    let _ = write!(l1, "Type: EMV ISO-DEP");
                    let _ = write!(l2, "No EMV app responded");
                }
                let _ = Text::new(&l1, layout.point(10, 56), text_pri).draw(display);
                let _ = Text::new(&l2, layout.point(10, 74), text_chg).draw(display);
                let _ = Text::new(&l3, layout.point(10, 92), text_sec).draw(display);
                let _ = Text::new(&l4, layout.point(10, 110), text_sec).draw(display);
                let _ = Text::new(
                    "[ENC:Mask  SEL:Scan  HOLD:Save]",
                    layout.point(10, 144),
                    text_sec,
                )
                .draw(display);
            } else if let Some(amiibo) = nfc_dump.and_then(|d| d.amiibo_info()) {
                let _ = write!(
                    l1,
                    "NTAG215 (Amiibo) BCC:{}",
                    if amiibo.bcc_valid { "OK" } else { "ERR" }
                );
                let _ = l2.push_str("UID:");
                for &b in &amiibo.uid {
                    let _ = write!(l2, " {:02X}", b);
                }
                let _ = write!(
                    l3,
                    "CharID: {:02X}{:02X}{:02X}{:02X} {:02X}{:02X}{:02X}{:02X}",
                    amiibo.char_game_id[0],
                    amiibo.char_game_id[1],
                    amiibo.char_game_id[2],
                    amiibo.char_game_id[3],
                    amiibo.char_game_id[4],
                    amiibo.char_game_id[5],
                    amiibo.char_game_id[6],
                    amiibo.char_game_id[7],
                );
                let _ = write!(
                    l4,
                    "135 pgs  Lock: {}",
                    if amiibo.is_locked() { "LOCKED" } else { "OPEN" }
                );
                let _ = Text::new(&l1, layout.point(10, 56), text_pri).draw(display);
                let _ = Text::new(&l2, layout.point(10, 74), text_sec).draw(display);
                let _ = Text::new(&l3, layout.point(10, 92), text_chg).draw(display);
                let _ = Text::new(&l4, layout.point(10, 110), text_sec).draw(display);
                let _ = Text::new(
                    "[ENC:Inspect SEL:Scan H:Save]",
                    layout.point(10, 144),
                    text_sec,
                )
                .draw(display);
            } else {
                let _ = write!(l1, "Type: {}", dev_type.flipper_name());
                let _ = l2.push_str("UID :");
                for &b in &self.last_nfc_uid {
                    let _ = write!(l2, " {:02X}", b);
                }
                let ats_len = nfc_dump.map(|d| d.ats.len()).unwrap_or(0);
                if dev_type == NfcDeviceType::Srix4k {
                    let _ = write!(l3, "Proto: ISO14443-2B (ST25TB)");
                    let _ = write!(l4, "SRIX4K: {}x32b (OTP:0-6)", self.nfc_pages);
                    let _ = Text::new(&l1, layout.point(10, 56), text_pri).draw(display);
                    let _ = Text::new(&l2, layout.point(10, 74), text_sec).draw(display);
                    let _ = Text::new(&l3, layout.point(10, 92), text_sec).draw(display);
                    let _ = Text::new(&l4, layout.point(10, 110), text_chg).draw(display);
                } else {
                    use crate::ui::theme::{
                        BORDER_SUBTLE, SIGNAL_GREEN, SURFACE_CARD, TEXT_HIGH, TEXT_MUTED,
                    };
                    use embedded_graphics::primitives::{Circle, RoundedRectangle};

                    // Header: UID / ATQA / SAK
                    let _ = write!(
                        l3,
                        "{}  ATQA:{:02X}{:02X} SAK:{:02X}",
                        l2.as_str(),
                        self.last_nfc_atqa[0],
                        self.last_nfc_atqa[1],
                        self.last_nfc_sak
                    );
                    let _ = Text::new(&l3, layout.point(10, 52), text_pri).draw(display);

                    // 16-sector status dot matrix card (Y: 58..126)
                    let _ = RoundedRectangle::with_equal_corners(
                        Rectangle::new(layout.point(10, 58), layout.size(300, 68)),
                        Size::new(5, 5),
                    )
                    .into_styled(PrimitiveStyle::with_fill(SURFACE_CARD))
                    .draw(display);
                    let _ = RoundedRectangle::with_equal_corners(
                        Rectangle::new(layout.point(10, 58), layout.size(300, 68)),
                        Size::new(5, 5),
                    )
                    .into_styled(PrimitiveStyle::with_stroke(BORDER_SUBTLE, 1))
                    .draw(display);

                    let cracked_sectors = (self.nfc_blocks as usize / 4).min(16);
                    for sec in 0..16usize {
                        let col = (sec % 4) as i32;
                        let row = (sec / 4) as i32;
                        let x = 16 + col * 74;
                        let y = 63 + row * 16;
                        let ok = sec < cracked_sectors;
                        let _ = Circle::new(layout.point(x, y + 2), 6)
                            .into_styled(PrimitiveStyle::with_fill(if ok {
                                SIGNAL_GREEN
                            } else {
                                BORDER_SUBTLE
                            }))
                            .draw(display);
                        let mut sl: String<12> = String::new();
                        if ok {
                            let _ = write!(sl, "S{:02} A:OK", sec);
                        } else {
                            let _ = write!(sl, "S{:02} ----", sec);
                        }
                        let _ = Text::new(
                            &sl,
                            layout.point(x + 10, y + 8),
                            MonoTextStyle::new(&FONT_6X10, if ok { TEXT_HIGH } else { TEXT_MUTED }),
                        )
                        .draw(display);
                    }

                    let _ = write!(
                        l4,
                        "{}  DUMP: {}b/{}p  ATS:{}B",
                        dev_type.flipper_name(),
                        self.nfc_blocks,
                        self.nfc_pages,
                        ats_len
                    );
                    let _ = Text::new(
                        &l4,
                        layout.point(10, 140),
                        MonoTextStyle::new(&FONT_6X10, SIGNAL_GREEN),
                    )
                    .draw(display);
                }
            }
        } else {
            let scan_msg = match self.active_title {
                "EMV Reader" => "Scanning EMV ISO-DEP...",
                "SRIX4K / ST25TB" => "Scanning ST25TB (Type-B)...",
                _ => "Scanning ISO14443A...",
            };
            let _ = Text::new(scan_msg, layout.point(14, 70), text_sec).draw(display);
            let _ = Text::new("Present tag to antenna", layout.point(14, 92), text_sec)
                .draw(display);
            let _ = Text::new("[SEL: Rescan  BACK: Menu]", layout.point(14, 138), text_sec)
                .draw(display);
        }
    }

    #[cfg(target_arch = "xtensa")]
    pub(super) fn draw_nfc_inspector(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        nfc_dump: Option<&crate::modules::nfc::protocols::NfcDump>,
        p: &DrawPalette,
    ) {
        let (text_pri, text_sec, text_warn, text_chg) =
            (p.text_pri, p.text_sec, p.text_warn, p.text_chg);
        if let Some(dump) = nfc_dump {
            let mut hdr: String<52> = String::new();
            let tag_label = if dump.amiibo_info().is_some() {
                "NTAG215 Amiibo"
            } else {
                dump.device_type.flipper_name()
            };
            let _ = write!(
                hdr,
                "{} ({}b/{}p)",
                tag_label,
                dump.blocks.len(),
                dump.pages.len()
            );
            let _ = Text::new(&hdr, layout.point(6, 33), text_pri).draw(display);

            let mut meta: String<52> = String::new();
            let _ = meta.push_str("UID:");
            for &b in dump.uid.iter().take(7) {
                let _ = write!(meta, "{:02X}", b);
            }
            let _ = write!(meta, " SAK:{:02X} ATS:{}B", dump.sak, dump.ats.len());
            let _ = Text::new(&meta, layout.point(6, 45), text_sec).draw(display);

            let visible_rows = layout.visible_rows(60, 15, 10, true);
            if !dump.blocks.is_empty() {
                // 2 rows (8 bytes each) per 16-byte MIFARE block
                let total_rows = dump.blocks.len() * 2;
                let start = self
                    .nfc_inspect_offset
                    .min(total_rows.saturating_sub(visible_rows));
                for i in 0..visible_rows {
                    let row = start + i;
                    if row >= total_rows {
                        break;
                    }
                    let blk_i = row / 2;
                    let half = row % 2;
                    let slice = &dump.blocks[blk_i][half * 8..(half + 1) * 8];
                    let mut line: String<52> = String::new();
                    let _ =
                        write!(line, "{:03}{}:", blk_i, if half == 0 { 'a' } else { 'b' });
                    for &b in slice {
                        let _ = write!(line, " {:02X}", b);
                    }
                    let _ = line.push_str(" |");
                    for &b in slice {
                        let ch = if (0x20..=0x7E).contains(&b) {
                            b as char
                        } else {
                            '.'
                        };
                        let _ = line.push(ch);
                    }
                    let y = 60 + (i as i32) * 15;
                    let is_trailer =
                        !crate::modules::nfc::protocols::is_writable_mifare_block(
                            blk_i as u8,
                        );
                    let style = if is_trailer { text_chg } else { text_sec };
                    let _ = Text::new(&line, layout.point(6, y), style).draw(display);
                }
            } else if !dump.pages.is_empty() {
                let is_srix = dump.device_type == NfcDeviceType::Srix4k;
                let is_amiibo = dump.amiibo_info().is_some();
                let ndef_opt = if !is_srix {
                    crate::modules::nfc::ndef::parse_ndef_from_ntag_pages(dump.pages.as_slice())
                        .ok()
                } else {
                    None
                };
                let (y_base, page_rows) = if let Some(ref ndef) = ndef_opt {
                    let mut nline: String<52> = String::new();
                    let _ = write!(nline, "NDEF {}: ", ndef.kind.short_label());
                    for ch in ndef.payload.as_str().chars().take(40) {
                        let _ = nline.push(ch);
                    }
                    let _ = Text::new(&nline, layout.point(6, 58), text_chg).draw(display);
                    (73i32, visible_rows.saturating_sub(1).max(1))
                } else {
                    (60i32, visible_rows)
                };
                let total_rows = dump.pages.len();
                let start = self
                    .nfc_inspect_offset
                    .min(total_rows.saturating_sub(page_rows));
                for i in 0..page_rows {
                    let pg_i = start + i;
                    if pg_i >= total_rows {
                        break;
                    }
                    let pg = dump.pages[pg_i];
                    let mut line: String<52> = String::new();
                    let pfx = if is_srix { 'B' } else { 'P' };
                    let _ = write!(
                        line,
                        "{}{:03}: {:02X} {:02X} {:02X} {:02X} |",
                        pfx, pg_i, pg[0], pg[1], pg[2], pg[3]
                    );
                    for &b in &pg {
                        let ch = if (0x20..=0x7E).contains(&b) {
                            b as char
                        } else {
                            '.'
                        };
                        let _ = line.push(ch);
                    }
                    let note = if is_srix {
                        match pg_i {
                            0..=4 => " [OTP]",
                            5..=6 => " [CNT]",
                            _ => "",
                        }
                    } else {
                        match pg_i {
                            0..=1 => " [UID]",
                            2 => " [LOCK]",
                            3 => " [CC]",
                            21..=22 if is_amiibo => " [CHAR]",
                            130..=134 if is_amiibo => " [CFG]",
                            _ => "",
                        }
                    };
                    let _ = line.push_str(note);
                    let y = y_base + (i as i32) * 15;
                    let protected = !crate::modules::nfc::protocols::is_writable_ntag_page(
                        dump.device_type,
                        pg_i as u8,
                    );
                    let style = if protected { text_chg } else { text_sec };
                    let _ = Text::new(&line, layout.point(6, y), style).draw(display);
                }
            } else {
                let _ =
                    Text::new("No blocks/pages in dump", layout.point(14, 88), text_sec)
                        .draw(display);
            }
            let _ = Text::new(
                "[ENC:Scroll  SEL:Write  HOLD:Emu]",
                layout.point(6, 160),
                text_pri,
            )
            .draw(display);
        } else {
            let _ = Text::new("No NFC dump staged", layout.point(14, 88), text_warn)
                .draw(display);
        }
    }
}
