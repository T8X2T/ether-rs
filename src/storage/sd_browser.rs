use core::cmp::Ordering;
use core::fmt::Write;
use heapless::{String, Vec};

pub const MAX_PAGE_ENTRIES: usize = 32;
pub const MAX_LFN_LEN: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EtherFolder {
    SubGhz,
    Infrared,
    Nfc,
    Scripts,
    Audio,
}

impl EtherFolder {
    #[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
    pub const fn dir_name(self) -> &'static str {
        match self {
            Self::SubGhz => "subghz",
            Self::Infrared => "infrared",
            Self::Nfc => "nfc",
            Self::Scripts => "scripts",
            Self::Audio => "audio",
        }
    }

    pub const fn full_path(self) -> &'static str {
        match self {
            Self::SubGhz => "/ether/subghz",
            Self::Infrared => "/ether/infrared",
            Self::Nfc => "/ether/nfc",
            Self::Scripts => "/ether/scripts",
            Self::Audio => "/ether/audio",
        }
    }

    pub const fn default_ext(self) -> &'static str {
        match self {
            Self::SubGhz => "SUB",
            Self::Infrared => "IR",
            Self::Nfc => "NFC",
            Self::Scripts => "TXT",
            Self::Audio => "WAV|RTTTL|TXT",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntry {
    /// Canonical FAT 8.3 short name (or `".."`) used for low-level SD directory/file handles.
    pub name: String<16>,
    /// Optional VFAT Long File Name (up to 64 ASCII/UTF-8 bytes) for display & extension matching.
    pub lfn: String<MAX_LFN_LEN>,
    pub is_dir: bool,
    pub size_bytes: u32,
}

impl DirEntry {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn new(name: &str, is_dir: bool, size_bytes: u32) -> Option<Self> {
        Self::new_with_lfn(name, None, is_dir, size_bytes)
    }

    pub fn new_with_lfn(
        short_name: &str,
        lfn_opt: Option<&str>,
        is_dir: bool,
        size_bytes: u32,
    ) -> Option<Self> {
        let mut s: String<16> = String::new();
        if short_name.len() <= 16 {
            s.push_str(short_name).ok()?;
        } else {
            derive_short_83_name(short_name, is_dir, &mut s)?;
        }
        let mut lfn: String<MAX_LFN_LEN> = String::new();
        let candidate = lfn_opt.unwrap_or(if short_name.len() > 16 { short_name } else { "" });
        if !candidate.is_empty() && !candidate.eq_ignore_ascii_case(s.as_str()) {
            truncate_lfn_into(candidate, MAX_LFN_LEN, &mut lfn);
        }
        Some(Self {
            name: s,
            lfn,
            is_dir,
            size_bytes,
        })
    }

    /// Preferred display name (VFAT LFN if present, otherwise 8.3 short name).
    pub fn display_name(&self) -> &str {
        if self.lfn.is_empty() {
            self.name.as_str()
        } else {
            self.lfn.as_str()
        }
    }
}

/// Copies up to `max_bytes` UTF-8 character boundaries of `src` into `out`, replacing non-printable controls.
pub fn truncate_lfn_into<const N: usize>(src: &str, max_bytes: usize, out: &mut String<N>) {
    out.clear();
    let cap = max_bytes.min(N);
    for ch in src.chars() {
        let safe = if ch.is_control() { '?' } else { ch };
        if out.len() + safe.len_utf8() > cap {
            break;
        }
        let _ = out.push(safe);
    }
}

/// Formats a (potentially 64-char) filename for an LCD row of `max_chars` columns.
/// - When `selected == false` (or `marquee_step == 0` with `trunc`), truncates with `..` suffix (`My_Long_File..`).
/// - When `selected == true` and `name.chars().count() > max_chars`, applies horizontal marquee scrolling.
pub fn format_lfn_display<const N: usize>(
    name: &str,
    max_chars: usize,
    selected: bool,
    marquee_step: usize,
    out: &mut String<N>,
) {
    out.clear();
    let cap = max_chars.min(N);
    if cap == 0 {
        return;
    }
    let char_count = name.chars().count();
    if char_count <= cap {
        for ch in name.chars() {
            let _ = out.push(ch);
        }
        return;
    }
    if selected {
        let max_shift = char_count - cap;
        // Pause 1 beat at start, scroll to end, wrap cleanly
        let cycle = max_shift + 3;
        let pos = marquee_step % cycle;
        let skip = if pos == 0 {
            0
        } else {
            (pos - 1).min(max_shift)
        };
        for ch in name.chars().skip(skip).take(cap) {
            let _ = out.push(ch);
        }
    } else if cap <= 2 {
        for ch in name.chars().take(cap) {
            let _ = out.push(ch);
        }
    } else {
        for ch in name.chars().take(cap - 2) {
            let _ = out.push(ch);
        }
        let _ = out.push_str("..");
    }
}

/// Validates a VFAT Long File Name (`1..=64` printable chars, no FAT forbidden characters `\/:*?"<>|`).
pub fn is_valid_lfn_name(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_LFN_LEN
        || trimmed == "."
        || trimmed == ".."
    {
        return false;
    }
    trimmed.bytes().all(|b| {
        (0x20..=0x7E).contains(&b)
            && !matches!(b, b'\\' | b'/' | b':' | b'*' | b'?' | b'"' | b'<' | b'>' | b'|')
    })
}

/// Derives a deterministic, valid FAT 8.3 short name from an arbitrary VFAT LFN.
pub fn derive_short_83_name(name: &str, is_dir: bool, out: &mut String<16>) -> Option<()> {
    out.clear();
    let trimmed = name.trim().trim_matches('.');
    if trimmed.is_empty() {
        return None;
    }
    if (!is_dir && is_valid_fat_name(trimmed)) || (is_dir && is_valid_dir_name(trimmed)) {
        for b in trimmed.bytes() {
            let _ = out.push((b as char).to_ascii_uppercase());
        }
        return Some(());
    }
    let (base_raw, ext_raw) = if is_dir {
        (trimmed, "")
    } else {
        match trimmed.rsplit_once('.') {
            Some((b, e)) if !b.is_empty() => (b, e),
            _ => (trimmed, ""),
        }
    };
    let mut base_len = 0usize;
    let mut truncated = false;
    for b in base_raw.bytes() {
        if b == b' ' || b == b'.' {
            truncated = true;
            continue;
        }
        let ch = if is_valid_fat_char(b) {
            (b as char).to_ascii_uppercase()
        } else {
            truncated = true;
            '_'
        };
        if base_len < 8 {
            let _ = out.push(ch);
            base_len += 1;
        } else {
            truncated = true;
        }
    }
    if base_len == 0 {
        let _ = out.push_str("FILE");
        base_len = 4;
    }
    if truncated || base_raw.len() > 8 {
        while out.len() > 6 {
            let _ = out.pop();
        }
        let _ = out.push_str("~1");
    }
    let _ = base_len;
    if !is_dir && !ext_raw.is_empty() {
        let mut ext_buf: String<4> = String::new();
        for b in ext_raw.bytes() {
            if b == b' ' || b == b'.' {
                continue;
            }
            let ch = if is_valid_fat_char(b) {
                (b as char).to_ascii_uppercase()
            } else {
                '_'
            };
            if ext_buf.len() < 3 {
                let _ = ext_buf.push(ch);
            }
        }
        if !ext_buf.is_empty() {
            let _ = out.push('.');
            let _ = out.push_str(ext_buf.as_str());
        }
    }
    Some(())
}

pub fn is_valid_fat_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'$' | b'~')
}

/// Validates a FAT 8.3 directory name (1..=8 safe ASCII characters, no dots or slashes).
pub fn is_valid_dir_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > 8 {
        return false;
    }
    bytes.iter().all(|&b| is_valid_fat_char(b))
}

/// Validates a FAT 8.3 filename (`1..=8` base chars, optional `.` + `1..=3` ext chars).
pub fn is_valid_fat_name(name: &str) -> bool {
    if name.is_empty() || name == "." || name == ".." {
        return false;
    }
    if let Some((base, ext)) = name.split_once('.') {
        if ext.contains('.') {
            return false;
        }
        let b = base.as_bytes();
        let e = ext.as_bytes();
        !b.is_empty()
            && b.len() <= 8
            && !e.is_empty()
            && e.len() <= 3
            && b.iter().all(|&c| is_valid_fat_char(c))
            && e.iter().all(|&c| is_valid_fat_char(c))
    } else {
        is_valid_dir_name(name)
    }
}

pub fn matches_ext(filename: &str, allowed_ext: &str) -> bool {
    if allowed_ext == "*" || allowed_ext.is_empty() {
        return true;
    }
    let ext = match filename.rsplit_once('.') {
        Some((_, e)) => e,
        None => return false,
    };
    allowed_ext
        .split('|')
        .any(|pat| ext.eq_ignore_ascii_case(pat.trim()))
}

pub fn format_capacity_label(total_bytes: u64, out: &mut String<16>) {
    out.clear();
    const GIB: u64 = 1_073_741_824;
    const MIB: u64 = 1_048_576;
    if total_bytes >= GIB {
        let tenths = (total_bytes * 10) / GIB;
        let _ = write!(out, "{}.{} GB", tenths / 10, tenths % 10);
    } else if total_bytes >= MIB {
        let tenths = (total_bytes * 10) / MIB;
        let _ = write!(out, "{}.{} MB", tenths / 10, tenths % 10);
    } else if total_bytes > 0 {
        let kb = (total_bytes / 1024).max(1);
        let _ = write!(out, "{} KB", kb);
    } else {
        let _ = out.push_str("0 B");
    }
}

pub fn push_path_segment(path: &mut String<128>, segment: &str) {
    let seg = segment.trim();
    if seg.is_empty() || seg == "." {
        return;
    }
    if seg == ".." {
        pop_path_segment(path);
        return;
    }
    if path.is_empty() {
        let _ = path.push('/');
    }
    if path.as_str() != "/" && !path.ends_with('/') {
        let _ = path.push('/');
    }
    let _ = path.push_str(seg);
}

pub fn pop_path_segment(path: &mut String<128>) -> bool {
    let trimmed = path.as_str().trim_end_matches('/');
    if trimmed.is_empty() {
        path.clear();
        let _ = path.push('/');
        return false;
    }
    let parent_len = trimmed.rsplit_once('/').map(|(p, _)| p.len());
    match parent_len {
        Some(len) if len > 0 => path.truncate(len),
        _ => {
            path.clear();
            let _ = path.push('/');
        }
    }
    true
}

pub fn compare_entries(a: &DirEntry, b: &DirEntry) -> Ordering {
    if a.name.as_str() == ".." && b.name.as_str() != ".." {
        return Ordering::Less;
    }
    if b.name.as_str() == ".." && a.name.as_str() != ".." {
        return Ordering::Greater;
    }
    if a.is_dir != b.is_dir {
        return b.is_dir.cmp(&a.is_dir);
    }
    let mut ai = a.display_name().as_bytes().iter().map(|c| c.to_ascii_uppercase());
    let mut bi = b.display_name().as_bytes().iter().map(|c| c.to_ascii_uppercase());
    loop {
        match (ai.next(), bi.next()) {
            (Some(ca), Some(cb)) => match ca.cmp(&cb) {
                Ordering::Equal => continue,
                ord => return ord,
            },
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (None, None) => return Ordering::Equal,
        }
    }
}

pub fn sort_entries(entries: &mut [DirEntry]) {
    for i in 1..entries.len() {
        let mut j = i;
        while j > 0 && compare_entries(&entries[j], &entries[j - 1]) == Ordering::Less {
            entries.swap(j, j - 1);
            j -= 1;
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirPage {
    pub folder: EtherFolder,
    pub entries: Vec<DirEntry, MAX_PAGE_ENTRIES>,
    pub page: usize,
    pub page_size: usize,
    pub total_entries: usize,
    pub available_entries: usize,
    pub overflow: bool,
}

impl DirPage {
    pub fn total_pages(&self) -> usize {
        if self.page_size == 0 || self.available_entries == 0 {
            1
        } else {
            self.available_entries.div_ceil(self.page_size)
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn has_next(&self) -> bool {
        self.page + 1 < self.total_pages()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn has_prev(&self) -> bool {
        self.page > 0
    }
}

pub struct SdBrowser {
    folder: EtherFolder,
    entries: Vec<DirEntry, MAX_PAGE_ENTRIES>,
    total_entries: usize,
    overflow: bool,
}

impl SdBrowser {
    pub const fn new(folder: EtherFolder) -> Self {
        Self {
            folder,
            entries: Vec::new(),
            total_entries: 0,
            overflow: false,
        }
    }

    #[allow(dead_code)]
    pub const fn folder(&self) -> EtherFolder {
        self.folder
    }

    #[allow(dead_code)]
    pub fn clear(&mut self) {
        self.entries.clear();
        self.total_entries = 0;
        self.overflow = false;
    }

    #[allow(dead_code)]
    pub fn reset_folder(&mut self, folder: EtherFolder) {
        self.folder = folder;
        self.entries.clear();
        self.total_entries = 0;
        self.overflow = false;
    }

    pub fn push_filtered(&mut self, name: &str, is_dir: bool, size_bytes: u32, allowed_ext: &str) {
        self.push_filtered_lfn(name, None, is_dir, size_bytes, allowed_ext);
    }

    pub fn push_filtered_lfn(
        &mut self,
        short_name: &str,
        lfn_opt: Option<&str>,
        is_dir: bool,
        size_bytes: u32,
        allowed_ext: &str,
    ) {
        if short_name == "."
            || (short_name == ".." && self.entries.iter().any(|e| e.name.as_str() == ".."))
        {
            return;
        }
        let check_name = lfn_opt.filter(|s| !s.is_empty()).unwrap_or(short_name);
        if !is_dir && !matches_ext(check_name, allowed_ext) {
            return;
        }
        if let Some(entry) = DirEntry::new_with_lfn(short_name, lfn_opt, is_dir, size_bytes) {
            self.total_entries = self.total_entries.saturating_add(1);
            if self.entries.push(entry).is_err() {
                self.overflow = true;
            }
        }
    }

    #[cfg(target_arch = "xtensa")]
    pub fn alloc_boxed(folder: EtherFolder) -> Option<alloc::boxed::Box<Self>> {
        let layout = core::alloc::Layout::new::<Self>();
        // SAFETY: `SdBrowser` has non-zero size. We check for null before initializing every
        // field in-place via `addr_of_mut!` + `write` and handing ownership to `Box::from_raw`.
        unsafe {
            let raw = alloc::alloc::alloc(layout) as *mut Self;
            if raw.is_null() {
                return None;
            }
            core::ptr::addr_of_mut!((*raw).folder).write(folder);
            core::ptr::addr_of_mut!((*raw).entries).write(Vec::new());
            core::ptr::addr_of_mut!((*raw).total_entries).write(0);
            core::ptr::addr_of_mut!((*raw).overflow).write(false);
            Some(alloc::boxed::Box::from_raw(raw))
        }
    }

    pub fn finalize_sorted(&mut self) {
        sort_entries(&mut self.entries);
    }

    pub fn page_into(&self, page: usize, page_size: usize, out: &mut DirPage) {
        let size = page_size.clamp(1, MAX_PAGE_ENTRIES);
        let available_entries = self.entries.len();
        let total_pages = if available_entries == 0 {
            1
        } else {
            available_entries.div_ceil(size)
        };
        let clamped_page = page.min(total_pages - 1);
        let start = clamped_page * size;
        let end = (start + size).min(available_entries);

        out.folder = self.folder;
        out.entries.clear();
        for item in &self.entries[start..end] {
            let _ = out.entries.push(item.clone());
        }
        out.page = clamped_page;
        out.page_size = size;
        out.total_entries = self.total_entries;
        out.available_entries = available_entries;
        out.overflow = self.overflow;
    }

    #[cfg_attr(target_arch = "xtensa", allow(dead_code))]
    pub fn page(&self, page: usize, page_size: usize) -> DirPage {
        let mut out = DirPage {
            folder: self.folder,
            entries: Vec::new(),
            page: 0,
            page_size: 16,
            total_entries: 0,
            available_entries: 0,
            overflow: false,
        };
        self.page_into(page, page_size, &mut out);
        out
    }
}

/// Auto-suffixes `_C` when copying a file into the same folder under the same 8.3 name.
pub fn resolve_copy_dst_name(
    src_path: &str,
    src_name: &str,
    dst_path: &str,
    dst_short: &str,
    is_move: bool,
) -> String<16> {
    if !is_move
        && src_path
            .trim_end_matches('/')
            .eq_ignore_ascii_case(dst_path.trim_end_matches('/'))
        && src_name.eq_ignore_ascii_case(dst_short)
    {
        let (base, ext) = dst_short.split_once('.').unwrap_or((dst_short, ""));
        let mut alt: String<16> = String::new();
        for ch in base.chars().take(6) {
            let _ = alt.push(ch);
        }
        let _ = alt.push_str("_C");
        if !ext.is_empty() {
            let _ = alt.push('.');
            let _ = alt.push_str(ext);
        }
        return alt;
    }
    let mut out: String<16> = String::new();
    let _ = out.push_str(dst_short);
    out
}

/// Returns `true` if `dst_root_dir` is the same directory as `src_root_dir` or a descendant
/// (case-insensitive), preventing recursive directory copy/move loops.
pub fn is_same_or_descendant_dir(src_root_dir: &str, dst_root_dir: &str) -> bool {
    let src = src_root_dir.trim_end_matches('/');
    let dst = dst_root_dir.trim_end_matches('/');
    if src.is_empty() {
        return dst.is_empty() || dst.starts_with('/');
    }
    dst.eq_ignore_ascii_case(src)
        || (dst.len() > src.len()
            && dst.as_bytes()[..src.len()].eq_ignore_ascii_case(src.as_bytes())
            && dst.as_bytes()[src.len()] == b'/')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sd_browser_filters_sorts_and_paginates() {
        assert_eq!(EtherFolder::SubGhz.full_path(), "/ether/subghz");
        assert_eq!(EtherFolder::Infrared.full_path(), "/ether/infrared");
        assert_eq!(EtherFolder::Nfc.full_path(), "/ether/nfc");
        assert_eq!(EtherFolder::Scripts.full_path(), "/ether/scripts");

        let mut browser = SdBrowser::new(EtherFolder::Scripts);
        let ext = EtherFolder::Scripts.default_ext();
        browser.push_filtered("notes.bak", false, 12, ext);
        browser.push_filtered("zeta.txt", false, 100, ext);
        browser.push_filtered("alpha.txt", false, 50, ext);
        browser.push_filtered("linux", true, 0, ext);
        browser.push_filtered("beta.TXT", false, 75, ext);
        browser.push_filtered("windows", true, 0, ext);
        browser.finalize_sorted();

        let p0 = browser.page(0, 3);
        assert_eq!(p0.total_entries, 5);
        assert_eq!(p0.total_pages(), 2);
        assert!(!p0.has_prev());
        assert!(p0.has_next());
        assert_eq!(p0.entries.len(), 3);
        assert_eq!(p0.entries[0].name.as_str(), "linux");
        assert!(p0.entries[0].is_dir);
        assert_eq!(p0.entries[1].name.as_str(), "windows");
        assert!(p0.entries[1].is_dir);
        assert_eq!(p0.entries[2].name.as_str(), "alpha.txt");

        let p1 = browser.page(1, 3);
        assert_eq!(p1.entries.len(), 2);
        assert!(p1.has_prev());
        assert!(!p1.has_next());
        assert_eq!(p1.entries[0].name.as_str(), "beta.TXT");
        assert_eq!(p1.entries[1].name.as_str(), "zeta.txt");
    }

    #[test]
    fn sd_browser_reports_entries_beyond_bounded_listing() {
        let mut browser = SdBrowser::new(EtherFolder::SubGhz);
        for idx in 0..40 {
            let mut name: String<16> = String::new();
            let _ = write!(name, "CAP{:03}.SUB", idx);
            browser.push_filtered(name.as_str(), false, 1, "*");
        }
        browser.finalize_sorted();

        let page = browser.page(1, 16);
        assert_eq!(page.total_entries, 40);
        assert_eq!(page.available_entries, MAX_PAGE_ENTRIES);
        assert!(page.overflow);
        assert_eq!(page.total_pages(), 2);
        assert_eq!(page.entries.len(), 16);
        assert_eq!(page.page, 1);
    }

    #[test]
    fn sd_path_traversal_and_capacity_formatting() {
        let mut path: String<128> = String::new();
        let _ = path.push('/');
        assert!(!pop_path_segment(&mut path));
        assert_eq!(path.as_str(), "/");

        push_path_segment(&mut path, "ether");
        assert_eq!(path.as_str(), "/ether");
        push_path_segment(&mut path, "subghz");
        assert_eq!(path.as_str(), "/ether/subghz");
        push_path_segment(&mut path, "..");
        assert_eq!(path.as_str(), "/ether");
        assert!(pop_path_segment(&mut path));
        assert_eq!(path.as_str(), "/");
        assert!(!pop_path_segment(&mut path));

        let mut browser = SdBrowser::new(EtherFolder::SubGhz);
        browser.push_filtered("Z.TXT", false, 5, "*");
        browser.push_filtered("SUB", true, 0, "*");
        browser.push_filtered("..", true, 0, "*");
        browser.finalize_sorted();
        let p = browser.page(0, 10);
        assert_eq!(p.entries[0].name.as_str(), "..");
        assert_eq!(p.entries[1].name.as_str(), "SUB");
        assert_eq!(p.entries[2].name.as_str(), "Z.TXT");

        let mut cap: String<16> = String::new();
        format_capacity_label(32 * 1_073_741_824, &mut cap);
        assert_eq!(cap.as_str(), "32.0 GB");
        format_capacity_label(15_931_539_456, &mut cap);
        assert_eq!(cap.as_str(), "14.8 GB");
        format_capacity_label(512 * 1_048_576, &mut cap);
        assert_eq!(cap.as_str(), "512.0 MB");
    }

    #[test]
    fn fat_filename_and_dirname_validation() {
        assert!(is_valid_dir_name("SUBGHZ"));
        assert!(is_valid_dir_name("DIR_01"));
        assert!(!is_valid_dir_name(""));
        assert!(!is_valid_dir_name("TOO_LONG_DIR"));
        assert!(!is_valid_dir_name("A.B"));
        assert!(!is_valid_dir_name("BAD/DIR"));

        assert!(is_valid_fat_name("CAP001.SUB"));
        assert!(is_valid_fat_name("NOTES.TXT"));
        assert!(is_valid_fat_name("README"));
        assert!(is_valid_fat_name("A_B-1.IR"));
        assert!(!is_valid_fat_name(""));
        assert!(!is_valid_fat_name("."));
        assert!(!is_valid_fat_name(".."));
        assert!(!is_valid_fat_name(".HIDDEN"));
        assert!(!is_valid_fat_name("TRAILING."));
        assert!(!is_valid_fat_name("TWO.DOTS.TXT"));
        assert!(!is_valid_fat_name("LONGFILENAME.TXT"));
        assert!(!is_valid_fat_name("FILE.LONG"));
        assert!(!is_valid_fat_name("BAD NAME.TXT"));
        assert!(!is_valid_fat_name("BAD:NAME.TXT"));
    }

    #[test]
    fn lfn_display_marquee_truncation_and_83_derivation() {
        let entry = DirEntry::new_with_lfn(
            "GARAGE~1.SUB",
            Some("Garage_Door_Rolling_Capture_433MHz.sub"),
            false,
            1024,
        )
        .expect("LFN entry");
        assert_eq!(entry.name.as_str(), "GARAGE~1.SUB");
        assert_eq!(entry.display_name(), "Garage_Door_Rolling_Capture_433MHz.sub");

        // Unselected row truncates cleanly with ".."
        let mut disp: String<32> = String::new();
        format_lfn_display(entry.display_name(), 18, false, 0, &mut disp);
        assert_eq!(disp.as_str(), "Garage_Door_Roll..");

        // Selected row scrolls horizontally via marquee_step
        format_lfn_display(entry.display_name(), 18, true, 0, &mut disp);
        assert_eq!(disp.as_str(), "Garage_Door_Rollin");
        format_lfn_display(entry.display_name(), 18, true, 4, &mut disp);
        assert_eq!(disp.as_str(), "age_Door_Rolling_C");

        // Short name derivation for LFN copy/create targets
        let mut short: String<16> = String::new();
        assert!(derive_short_83_name("My Long Wi-Fi Log 2026.log", false, &mut short).is_some());
        assert!(is_valid_fat_name(short.as_str()));
        assert_eq!(short.as_str(), "MYLONG~1.LOG");

        assert!(is_valid_lfn_name("My Long Wi-Fi Log 2026.log"));
        assert!(!is_valid_lfn_name("bad/slash.txt"));
        assert!(!is_valid_lfn_name("bad:colon.txt"));
    }

    #[test]
    fn copy_dst_collision_suffix_and_descendant_dir_guard() {
        // Same-folder copy gets `_C` suffix (case-insensitive path & name, preserving extension, <= 8.3)
        assert_eq!(
            resolve_copy_dst_name("/ether/subghz", "CAP0001.SUB", "/ETHER/SUBGHZ/", "CAP0001.SUB", false)
                .as_str(),
            "CAP000_C.SUB"
        );
        // Move or cross-folder copy preserves name
        assert_eq!(
            resolve_copy_dst_name("/ether/subghz", "CAP0001.SUB", "/ether/subghz", "CAP0001.SUB", true)
                .as_str(),
            "CAP0001.SUB"
        );
        assert_eq!(
            resolve_copy_dst_name("/ether/subghz", "CAP0001.SUB", "/ether/backup", "CAP0001.SUB", false)
                .as_str(),
            "CAP0001.SUB"
        );

        // Directory self/descendant guard (including trailing slashes and root `/`)
        assert!(is_same_or_descendant_dir("/ether/subghz", "/ETHER/SUBGHZ"));
        assert!(is_same_or_descendant_dir("/ether/subghz/", "/ether/subghz/nested"));
        assert!(is_same_or_descendant_dir("/", "/ether/subghz"));
        assert!(!is_same_or_descendant_dir("/ether/subghz", "/ether/subghz2"));
        assert!(!is_same_or_descendant_dir("/ether/subghz", "/ether/ir"));
    }
}
