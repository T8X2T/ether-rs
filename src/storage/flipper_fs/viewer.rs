use core::fmt::Write;
use heapless::{String, Vec};

pub const VIEWER_WINDOW_BYTES: usize = 2048;

/// Bounded `.bss`-staged window of raw bytes for the scrollable Text & Hex File Viewer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileViewerWindow {
    pub path: String<128>,
    pub name: String<64>,
    pub window_offset: u32,
    pub total_size: u32,
    pub len: usize,
    pub buf: [u8; VIEWER_WINDOW_BYTES],
}

impl FileViewerWindow {
    pub fn empty() -> Self {
        Self {
            path: String::new(),
            name: String::new(),
            window_offset: 0,
            total_size: 0,
            len: 0,
            buf: [0u8; VIEWER_WINDOW_BYTES],
        }
    }

    pub fn slice(&self) -> &[u8] {
        &self.buf[..self.len.min(VIEWER_WINDOW_BYTES)]
    }
}

/// Formats a page of line-wrapped text rows (`cols` chars wide, up to `rows` visible lines)
/// from `data` starting at `line_offset`. Returns `(visible_lines, total_wrapped_lines)`.
pub fn format_viewer_text_page(
    data: &[u8],
    line_offset: usize,
    cols: usize,
    rows: usize,
) -> (Vec<String<52>, 8>, usize) {
    let width = cols.clamp(8, 52);
    let max_rows = rows.min(8);
    let mut visible: Vec<String<52>, 8> = Vec::new();
    let mut cur_line: String<52> = String::new();
    let mut cur_cols = 0usize;
    let mut line_idx = 0usize;

    let mut emit_line = |line: &mut String<52>, idx: &mut usize| {
        if *idx >= line_offset && visible.len() < max_rows {
            let _ = visible.push(line.clone());
        }
        line.clear();
        *idx += 1;
    };

    for &b in data {
        if b == b'\r' {
            continue;
        }
        if b == b'\n' {
            emit_line(&mut cur_line, &mut line_idx);
            cur_cols = 0;
            continue;
        }
        let ch = if (0x20..=0x7E).contains(&b) {
            b as char
        } else if b == b'\t' {
            ' '
        } else {
            '.'
        };
        if cur_cols >= width {
            emit_line(&mut cur_line, &mut line_idx);
            cur_cols = 0;
        }
        let _ = cur_line.push(ch);
        cur_cols += 1;
    }
    if !cur_line.is_empty() || line_idx == 0 {
        emit_line(&mut cur_line, &mut line_idx);
    }
    (visible, line_idx)
}

/// Formats a page of 8-byte Hex + ASCII inspector rows (`OOOO: XX .. |ASCII...`)
/// from `data` starting at `row_offset`. Returns `(visible_rows, total_hex_rows)`.
pub fn format_viewer_hex_page(
    data: &[u8],
    base_offset: u32,
    row_offset: usize,
    rows: usize,
) -> (Vec<String<52>, 8>, usize) {
    let max_rows = rows.min(8);
    let total_rows = data.len().div_ceil(8).max(1);
    let mut visible: Vec<String<52>, 8> = Vec::new();
    if data.is_empty() {
        if row_offset == 0 && max_rows > 0 {
            let mut s: String<52> = String::new();
            let _ = write!(s, "{:04X}: (empty)", base_offset & 0xFFFF);
            let _ = visible.push(s);
        }
        return (visible, 1);
    }

    for r in row_offset..total_rows.min(row_offset + max_rows) {
        let start = r * 8;
        let end = (start + 8).min(data.len());
        let chunk = &data[start..end];
        let addr = base_offset.saturating_add(start as u32) & 0xFFFF;
        let mut line: String<52> = String::new();
        let _ = write!(line, "{:04X}:", addr);
        for i in 0..8 {
            if let Some(&b) = chunk.get(i) {
                let _ = write!(line, " {:02X}", b);
            } else {
                let _ = line.push_str("   ");
            }
        }
        let _ = line.push_str(" |");
        for &b in chunk {
            let ch = if (0x20..=0x7E).contains(&b) {
                b as char
            } else {
                '.'
            };
            let _ = line.push(ch);
        }
        let _ = visible.push(line);
    }
    (visible, total_rows)
}

