use super::*;

impl DashboardState {
    #[cfg_attr(target_arch = "xtensa", allow(dead_code))]
    pub fn set_dir_page(&mut self, page: DirPage) {
        self.set_dir_page_ref(&page);
    }

    pub fn set_dir_page_ref(&mut self, page: &DirPage) {
        self.dir_page.folder = page.folder;
        self.dir_page.entries.clear();
        for e in &page.entries {
            let _ = self.dir_page.entries.push(e.clone());
        }
        self.dir_page.page = page.page;
        self.dir_page.page_size = page.page_size;
        self.dir_page.total_entries = page.total_entries;
        self.dir_page.available_entries = page.available_entries;
        self.dir_page.overflow = page.overflow;
        self.dir_loading = false;
        if self.dir_selected >= self.dir_page.entries.len() {
            self.dir_selected = 0;
        }
        if matches!(self.active_view, ActiveView::FileBrowser(_)) {
            self.dirty_body = true;
        }
    }

    #[cfg_attr(target_arch = "xtensa", allow(dead_code))]
    pub fn set_file_preview(&mut self, preview: FilePreview) {
        self.set_file_preview_ref(&preview);
    }

    pub fn set_file_preview_ref(&mut self, preview: &FilePreview) {
        self.file_preview.folder = preview.folder;
        self.file_preview.name.clear();
        let _ = self.file_preview.name.push_str(preview.name.as_str());
        self.file_preview.size_bytes = preview.size_bytes;
        self.file_preview.line_count = preview.line_count;
        self.file_preview.lines.clear();
        for l in &preview.lines {
            let _ = self.file_preview.lines.push(l.clone());
        }
        self.file_preview.ir_signals.clear();
        for s in &preview.ir_signals {
            let _ = self.file_preview.ir_signals.push(s.clone());
        }
        self.ir_signal_selected = 0;
        self.active_view = ActiveView::FilePreview;
        self.active_title = "File Inspector";
        self.dirty_status = true;
        self.dirty_body = true;
    }

    pub fn selected_dir_entry(&self) -> Option<&DirEntry> {
        self.dir_page.entries.get(self.dir_selected)
    }

    pub fn navigate_selected_dir(&mut self) -> bool {
        let Some(entry) = self.selected_dir_entry().cloned() else {
            return false;
        };
        if !entry.is_dir {
            return false;
        }
        if entry.name.as_str() == ".." {
            pop_path_segment(&mut self.dir_path);
        } else {
            push_path_segment(&mut self.dir_path, entry.name.as_str());
        }
        self.dir_selected = 0;
        self.dir_loading = true;
        self.dirty_body = true;
        true
    }


    pub fn enter_file_browser(&mut self, folder: EtherFolder, path: &str, title: &'static str) {
        self.active_view = ActiveView::FileBrowser(folder);
        self.active_title = title;
        self.dir_path.clear();
        let _ = self.dir_path.push_str(path);
        self.dir_page.folder = folder;
        self.dir_page.entries.clear();
        self.dir_page.page = 0;
        self.dir_page.total_entries = 0;
        self.dir_page.available_entries = 0;
        self.dir_page.overflow = false;
        self.dir_selected = 0;
        self.dir_loading = true;
        self.dirty_status = true;
        self.dirty_body = true;
    }


    pub fn available_file_actions(&self) -> Vec<FileActionItem, 9> {
        let mut items: Vec<FileActionItem, 9> = Vec::new();
        let has_target = !self.file_action_target.is_empty()
            && self.file_action_target.as_str() != "."
            && self.file_action_target.as_str() != "..";
        if has_target && !self.file_action_is_dir {
            if matches_ext(self.file_action_target.as_str(), "JS")
                || matches_ext(self.file_action_target.as_str(), "BJS")
                || matches_ext(self.file_action_display.as_str(), "JS")
                || matches_ext(self.file_action_display.as_str(), "BJS")
            {
                let _ = items.push(FileActionItem::RunScript);
            }
            let _ = items.push(FileActionItem::ViewTextHex);
        }
        if has_target {
            let _ = items.push(FileActionItem::Copy);
            let _ = items.push(FileActionItem::Move);
        }
        if self.clipboard.is_some() {
            let _ = items.push(FileActionItem::Paste);
        }
        let _ = items.push(FileActionItem::Mkdir);
        if has_target && !self.file_action_is_dir {
            let _ = items.push(FileActionItem::Rename);
            let _ = items.push(FileActionItem::Delete);
        }
        if self.dir_page.total_pages() > 1 {
            let _ = items.push(FileActionItem::NextPage);
        }
        items
    }


    pub fn open_file_actions(&mut self, target: &str, is_dir: bool) {
        self.open_file_actions_with_display(target, target, is_dir);
    }

    pub fn open_file_actions_with_display(
        &mut self,
        short_target: &str,
        display_name: &str,
        is_dir: bool,
    ) {
        self.file_action_target.clear();
        let _ = self.file_action_target.push_str(short_target);
        self.file_action_display.clear();
        let _ = self.file_action_display.push_str(display_name);
        self.file_action_is_dir = is_dir;
        self.file_action_selected = 0;
        self.active_view = ActiveView::FileActions;
        self.active_title = "File Actions";
        self.dirty_status = true;
        self.dirty_body = true;
    }

    pub fn open_file_viewer(&mut self, total_size: u32) {
        self.viewer_hex_mode = false;
        self.viewer_scroll = 0;
        self.viewer_window_offset = 0;
        self.viewer_total_size = total_size;
        self.active_view = ActiveView::FileViewer;
        self.active_title = "Text / Hex View";
        self.dirty_status = true;
        self.dirty_body = true;
    }

    pub fn toggle_viewer_mode(&mut self) {
        self.viewer_hex_mode = !self.viewer_hex_mode;
        self.viewer_scroll = 0;
        self.dirty_body = true;
    }

    pub fn open_confirm_delete(&mut self) {
        self.confirm_delete_yes = false;
        self.active_view = ActiveView::ConfirmDelete;
        self.active_title = "Confirm Delete";
        self.dirty_status = true;
        self.dirty_body = true;
    }

    pub fn open_qwerty(
        &mut self,
        purpose: KeyboardPurpose,
        initial: &str,
        return_view: ActiveView,
        return_title: &'static str,
    ) {
        self.qwerty.open(purpose, initial);
        self.qwerty_return_view = return_view;
        self.qwerty_return_title = return_title;
        self.active_view = ActiveView::QwertyKeyboard;
        self.active_title = purpose.title();
        self.dirty_status = true;
        self.dirty_body = true;
    }

    pub fn close_qwerty(&mut self) {
        self.active_view = self.qwerty_return_view;
        self.active_title = self.qwerty_return_title;
        self.dirty_status = true;
        self.dirty_body = true;
    }


    #[cfg(target_arch = "xtensa")]
    pub(super) fn draw_file_browser(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (pri, text_pri, text_sec, text_sel, text_warn) =
            (p.pri, p.text_pri, p.text_sec, p.text_sel, p.text_warn);
        let mut hdr: String<52> = String::new();
        let _ = write!(
            hdr,
            "{} [{}] {}/{}",
            self.dir_path,
            if self.sd_mounted {
                self.sd_cap_label.as_str()
            } else {
                "NO SD"
            },
            self.dir_page.page + 1,
            self.dir_page.total_pages()
        );
        let _ = Text::new(&hdr, layout.point(10, 36), text_pri).draw(display);
        if self.dir_loading {
            let _ = Text::new("Reading FAT32 directory...", layout.point(10, 68), text_sec)
                .draw(display);
        } else if self.dir_page.entries.is_empty() {
            let msg = if self.sd_mounted {
                "Empty folder"
            } else {
                "NO SD card mounted"
            };
            let _ = Text::new(msg, layout.point(10, 68), text_warn).draw(display);
        } else {
            let rows = layout.visible_rows(54, 22, 18, true);
            let start = if self.dir_selected >= rows {
                self.dir_selected + 1 - rows
            } else {
                0
            };
            for (idx, item) in self
                .dir_page
                .entries
                .iter()
                .enumerate()
                .skip(start)
                .take(rows)
            {
                let y = 54 + ((idx - start) as i32 * 22);
                let rect =
                    Rectangle::new(layout.point(8, y - 12), layout.panel_size(8, 8, 18));
                let is_sel = idx == self.dir_selected;
                let st = if is_sel {
                    let _ = rect
                        .into_styled(PrimitiveStyle::with_fill(pri))
                        .draw(display);
                    text_sel
                } else {
                    text_sec
                };
                let mut disp_nm: String<40> = String::new();
                let max_cols = if item.is_dir { 38 } else { 32 };
                format_lfn_display(
                    item.display_name(),
                    max_cols,
                    is_sel,
                    self.lfn_marquee_tick,
                    &mut disp_nm,
                );
                let mut line: String<56> = String::new();
                if item.is_dir {
                    let _ = write!(line, "[DIR] {}", disp_nm);
                } else {
                    let _ = write!(line, "{} ({}B)", disp_nm, item.size_bytes);
                }
                let _ = Text::new(&line, layout.point(12, y), st).draw(display);
            }
            let hint = if self.dir_page.total_pages() > 1 {
                "[SEL: Open  HOLD: Actions/Pg  BACK: Up]"
            } else {
                "[SEL: Open  HOLD: Actions  BACK: Up]"
            };
            let _ = Text::new(hint, layout.footer_point(10, 0), text_sec).draw(display);
        }
    }

    #[cfg(target_arch = "xtensa")]
    pub(super) fn draw_file_actions(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (pri, text_pri, text_sec, text_sel, text_warn) =
            (p.pri, p.text_pri, p.text_sec, p.text_sel, p.text_warn);
        let mut hdr: String<52> = String::new();
        if self.file_action_target.is_empty() {
            let _ = write!(hdr, "Dir: {}", self.dir_path);
        } else {
            let mut disp_nm: String<36> = String::new();
            let label_src = if self.file_action_display.is_empty() {
                self.file_action_target.as_str()
            } else {
                self.file_action_display.as_str()
            };
            format_lfn_display(label_src, 34, false, 0, &mut disp_nm);
            let _ = write!(hdr, "Target: {}", disp_nm);
        }
        let _ = Text::new(&hdr, layout.point(10, 36), text_pri).draw(display);

        let actions = self.available_file_actions();
        let visible_actions = layout.visible_rows(56, 22, 18, true);
        let start = if self.file_action_selected >= visible_actions {
            self.file_action_selected + 1 - visible_actions
        } else {
            0
        };
        for (idx, act) in actions.iter().enumerate().skip(start).take(visible_actions) {
            let y = 56 + ((idx - start) as i32 * 22);
            let rect = Rectangle::new(layout.point(8, y - 12), layout.panel_size(8, 8, 18));
            let st = if idx == self.file_action_selected {
                let _ = rect
                    .into_styled(PrimitiveStyle::with_fill(pri))
                    .draw(display);
                text_sel
            } else if *act == FileActionItem::Delete {
                text_warn
            } else {
                text_sec
            };
            let _ = Text::new(act.label(), layout.point(16, y), st).draw(display);
        }
        let _ = Text::new(
            "[ENC: Pick  SEL: Run  BACK: Cancel]",
            layout.footer_point(10, 0),
            text_sec,
        )
        .draw(display);
    }

    #[cfg(target_arch = "xtensa")]
    pub(super) fn draw_file_viewer(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        viewer_win: Option<&crate::storage::flipper_fs::FileViewerWindow>,
        p: &DrawPalette,
    ) {
        let (text_pri, text_sec, text_chg) = (p.text_pri, p.text_sec, p.text_chg);
        if let Some(win) = viewer_win {
            let mut disp_nm: String<28> = String::new();
            format_lfn_display(win.name.as_str(), 24, false, 0, &mut disp_nm);
            let mode_lbl = if self.viewer_hex_mode { "HEX" } else { "TEXT" };
            let mut hdr: String<52> = String::new();
            let _ = write!(
                hdr,
                "[{}] {} (@{}/{}B)",
                mode_lbl, disp_nm, win.window_offset, win.total_size
            );
            let _ = Text::new(&hdr, layout.point(6, 35), text_pri).draw(display);

            let rows = layout.visible_rows(52, 16, 10, true);
            let (lines, total_rows) = if self.viewer_hex_mode {
                format_viewer_hex_page(
                    win.slice(),
                    win.window_offset,
                    self.viewer_scroll,
                    rows,
                )
            } else {
                format_viewer_text_page(
                    win.slice(),
                    self.viewer_scroll,
                    layout.text_columns(layout.body().inset(16)),
                    rows,
                )
            };
            for (i, line) in lines.iter().enumerate() {
                let y = 52 + (i as i32) * 16;
                let _ =
                    Text::new(line.as_str(), layout.point(6, y), text_sec).draw(display);
            }
            let mut foot: String<52> = String::new();
            let _ = write!(
                foot,
                "Row {}/{}  [ENC:Scroll SEL:Mode BACK:Exit]",
                (self.viewer_scroll + 1).min(total_rows.max(1)),
                total_rows.max(1)
            );
            let _ = Text::new(&foot, layout.footer_point(6, 6), text_chg).draw(display);
        } else {
            let _ = Text::new("Loading file window...", layout.point(12, 84), text_sec)
                .draw(display);
        }
    }

    #[cfg(target_arch = "xtensa")]
    pub(super) fn draw_confirm_delete(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (pri, dim, warn, text_sec, text_sel, text_warn) =
            (p.pri, p.dim, p.warn, p.text_sec, p.text_sel, p.text_warn);
        let mut msg: String<52> = String::new();
        let _ = write!(msg, "Delete {}?", self.file_action_target);
        let _ = Text::new(&msg, layout.point(14, 48), text_warn).draw(display);
        let _ = Text::new("This cannot be undone.", layout.point(14, 68), text_sec)
            .draw(display);

        let cancel_rect = Rectangle::new(layout.point(24, 92), layout.size(120, 24));
        let del_rect = Rectangle::new(layout.point(172, 92), layout.size(120, 24));
        if !self.confirm_delete_yes {
            let _ = cancel_rect
                .into_styled(PrimitiveStyle::with_fill(pri))
                .draw(display);
            let _ = Text::new("Cancel", layout.point(62, 108), text_sel).draw(display);
            let _ = del_rect
                .into_styled(PrimitiveStyle::with_stroke(warn, 1))
                .draw(display);
            let _ = Text::new("DELETE", layout.point(212, 108), text_warn).draw(display);
        } else {
            let _ = cancel_rect
                .into_styled(PrimitiveStyle::with_stroke(dim, 1))
                .draw(display);
            let _ = Text::new("Cancel", layout.point(62, 108), text_sec).draw(display);
            let _ = del_rect
                .into_styled(PrimitiveStyle::with_fill(warn))
                .draw(display);
            let _ = Text::new("DELETE", layout.point(212, 108), text_sel).draw(display);
        }
        let _ = Text::new(
            "[ENC: Toggle  SEL: Confirm  BACK: Cancel]",
            layout.point(10, 150),
            text_sec,
        )
        .draw(display);
    }

    #[cfg(target_arch = "xtensa")]
    pub(super) fn draw_qwerty_keyboard(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (pri, dim, chg, text_pri, text_sec, text_sel, text_warn) = (
            p.pri, p.dim, p.chg, p.text_pri, p.text_sec, p.text_sel, p.text_warn,
        );
        // Input field box (y = 22..40)
        let _ = Rectangle::new(layout.point(6, 22), layout.panel_size(6, 6, 18))
            .into_styled(PrimitiveStyle::with_stroke(pri, 1))
            .draw(display);
        if !self.qwerty.error_msg.is_empty() {
            let _ = Text::new(self.qwerty.error_msg, layout.point(10, 34), text_warn)
                .draw(display);
        } else {
            let mut line: String<52> = String::new();
            let s = self.qwerty.buf.as_str();
            let char_cnt = s.chars().count();
            let skip = char_cnt.saturating_sub(36);
            let _ = line.push_str("> ");
            for ch in s.chars().skip(skip) {
                let _ = line.push(ch);
            }
            let _ = line.push('_');
            let _ = Text::new(&line, layout.point(10, 34), text_pri).draw(display);
        }

        // 5-row Full On-Screen QWERTY Keyboard (y = 43..160)
        for idx in 0..crate::ui::keyboard::QWERTY_KEY_COUNT {
            let (kx, ky, kw): (i32, i32, u32) = match idx {
                0..=9 => (6 + (idx as i32) * 31, 43, 29),
                10..=19 => (6 + ((idx - 10) as i32) * 31, 67, 29),
                20..=28 => (21 + ((idx - 20) as i32) * 31, 91, 29),
                KEY_SHIFT => (6, 115, 40),
                30..=36 => (49 + ((idx - 30) as i32) * 31, 115, 29),
                KEY_BKSP => (268, 115, 46),
                KEY_SYM => (6, 139, 52),
                KEY_SPACE => (62, 139, 124),
                KEY_OK => (190, 139, 58),
                _ => (252, 139, 62), // KEY_CANCEL
            };
            let rect = Rectangle::new(layout.point(kx, ky), layout.size(kw, 21));
            let selected = idx == self.qwerty.cursor;
            let toggled = (idx == KEY_SHIFT && self.qwerty.shifted)
                || (idx == KEY_SYM && self.qwerty.sym_mode);
            let st = if selected {
                let _ = rect
                    .into_styled(PrimitiveStyle::with_fill(pri))
                    .draw(display);
                text_sel
            } else if toggled {
                let _ = rect
                    .into_styled(PrimitiveStyle::with_fill(chg))
                    .draw(display);
                text_sel
            } else {
                let _ = rect
                    .into_styled(PrimitiveStyle::with_stroke(dim, 1))
                    .draw(display);
                text_sec
            };

            let mut lbl: String<6> = String::new();
            match self.qwerty.key_at(idx) {
                QwertyKey::Char(c) => {
                    let _ = lbl.push(c);
                }
                QwertyKey::Shift => {
                    let _ = lbl.push_str("SHF");
                }
                QwertyKey::Bksp => {
                    let _ = lbl.push_str("DEL");
                }
                QwertyKey::Sym => {
                    let _ = lbl.push_str("SYM");
                }
                QwertyKey::Space => {
                    let _ = lbl.push_str("SPACE");
                }
                QwertyKey::Ok => {
                    let _ = lbl.push_str("OK");
                }
                QwertyKey::Cancel => {
                    let _ = lbl.push_str("ESC");
                }
            }
            let text_w = (lbl.len() as i32) * 6;
            let tx = kx + ((kw as i32 - text_w) / 2).max(2);
            let _ = Text::new(&lbl, layout.point(tx, ky + 14), st).draw(display);
        }
    }

    #[cfg(target_arch = "xtensa")]
    pub(super) fn draw_file_preview(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        p: &DrawPalette,
    ) {
        let (pri, text_pri, text_sec, text_sel, text_chg) =
            (p.pri, p.text_pri, p.text_sec, p.text_sel, p.text_chg);
        let mut hdr: String<52> = String::new();
        if self.file_preview.ir_signals.len() > 1 {
            let _ = write!(
                hdr,
                "{} ({} buttons)",
                self.file_preview.name,
                self.file_preview.ir_signals.len()
            );
        } else {
            let _ = write!(
                hdr,
                "{} ({}B, {} lines)",
                self.file_preview.name,
                self.file_preview.size_bytes,
                self.file_preview.line_count
            );
        }
        let _ = Text::new(&hdr, layout.point(10, 38), text_pri).draw(display);
        if self.file_preview.ir_signals.len() > 1 {
            let rows = layout.visible_rows(58, 21, 18, true);
            let start = if self.ir_signal_selected >= rows {
                self.ir_signal_selected + 1 - rows
            } else {
                0
            };
            for (idx, sig) in self
                .file_preview
                .ir_signals
                .iter()
                .enumerate()
                .skip(start)
                .take(rows)
            {
                let y = 58 + ((idx - start) as i32 * 21);
                let rect =
                    Rectangle::new(layout.point(8, y - 12), layout.panel_size(8, 8, 18));
                let st = if idx == self.ir_signal_selected {
                    let _ = rect
                        .into_styled(PrimitiveStyle::with_fill(pri))
                        .draw(display);
                    text_sel
                } else {
                    text_sec
                };
                let mut line: String<48> = String::new();
                let _ = write!(
                    line,
                    "{:<20} {} {}kHz",
                    sig.name.as_str(),
                    if sig.is_raw { "RAW" } else { "PAR" },
                    sig.frequency_hz / 1000
                );
                let _ = Text::new(&line, layout.point(12, y), st).draw(display);
            }
            let _ = Text::new(
                "[ENC: Button  SEL: TX IR  BACK: Dir]",
                layout.footer_point(10, 0),
                text_chg,
            )
            .draw(display);
        } else {
            if self.file_preview.lines.is_empty() {
                let _ =
                    Text::new("<Empty file>", layout.point(10, 64), text_sec).draw(display);
            } else {
                for (i, line) in self
                    .file_preview
                    .lines
                    .iter()
                    .take(layout.visible_rows(62, 20, 10, true).min(4))
                    .enumerate()
                {
                    let y = 62 + (i as i32 * 20);
                    let _ = Text::new(line.as_str(), layout.point(10, y), text_sec)
                        .draw(display);
                }
            }
            let footer = if matches_ext(self.file_preview.name.as_str(), "SUB") {
                "[SEL: TX RF  HOLD: Actions  BACK: Dir]"
            } else if matches_ext(self.file_preview.name.as_str(), "IR") {
                "[SEL: TX IR  HOLD: Actions  BACK: Dir]"
            } else if matches_ext(self.file_preview.name.as_str(), "NFC") {
                "[SEL: Write  HOLD: Emulate  BACK: Dir]"
            } else if matches_ext(self.file_preview.name.as_str(), "WAV") {
                "[SEL: Play WAV  HOLD: Actions  BACK: Stop]"
            } else if matches_ext(self.file_preview.name.as_str(), "RTTTL")
                || (matches_ext(self.file_preview.name.as_str(), "TXT")
                    && self.dir_path.as_str().contains("audio"))
            {
                "[SEL: Play RTTTL  HOLD: Actions  BACK: Stop]"
            } else if matches_ext(self.file_preview.name.as_str(), "TXT")
                && self.dir_path.as_str().contains("scripts")
            {
                "[SEL: Run HID  HOLD: Actions  BACK: Dir]"
            } else {
                "[SEL: Text/Hex  HOLD: Actions  BACK: Dir]"
            };
            let _ = Text::new(footer, layout.footer_point(10, 0), text_chg).draw(display);
        }
    }
}
