use core::cmp::Ordering;
use core::fmt::Write;
use heapless::{String, Vec};

pub const MAX_PAGE_ENTRIES: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EtherFolder {
    SubGhz,
    Infrared,
    Nfc,
    Scripts,
}

impl EtherFolder {
    #[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
    pub const fn dir_name(self) -> &'static str {
        match self {
            Self::SubGhz => "subghz",
            Self::Infrared => "infrared",
            Self::Nfc => "nfc",
            Self::Scripts => "scripts",
        }
    }

    pub const fn full_path(self) -> &'static str {
        match self {
            Self::SubGhz => "/ether/subghz",
            Self::Infrared => "/ether/infrared",
            Self::Nfc => "/ether/nfc",
            Self::Scripts => "/ether/scripts",
        }
    }

    pub const fn default_ext(self) -> &'static str {
        match self {
            Self::SubGhz => "SUB",
            Self::Infrared => "IR",
            Self::Nfc => "NFC",
            Self::Scripts => "TXT",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String<64>,
    pub is_dir: bool,
    pub size_bytes: u32,
}

impl DirEntry {
    pub fn new(name: &str, is_dir: bool, size_bytes: u32) -> Option<Self> {
        let mut s = String::new();
        s.push_str(name).ok()?;
        Some(Self {
            name: s,
            is_dir,
            size_bytes,
        })
    }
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
    let mut ai = a.name.as_bytes().iter().map(|c| c.to_ascii_uppercase());
    let mut bi = b.name.as_bytes().iter().map(|c| c.to_ascii_uppercase());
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
}

impl DirPage {
    pub fn total_pages(&self) -> usize {
        if self.page_size == 0 || self.total_entries == 0 {
            1
        } else {
            self.total_entries.div_ceil(self.page_size)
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
}

impl SdBrowser {
    pub const fn new(folder: EtherFolder) -> Self {
        Self {
            folder,
            entries: Vec::new(),
        }
    }

    #[allow(dead_code)]
    pub const fn folder(&self) -> EtherFolder {
        self.folder
    }

    #[allow(dead_code)]
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    #[allow(dead_code)]
    pub fn reset_folder(&mut self, folder: EtherFolder) {
        self.folder = folder;
        self.entries.clear();
    }

    pub fn push_filtered(&mut self, name: &str, is_dir: bool, size_bytes: u32, allowed_ext: &str) {
        if name == "." || (name == ".." && self.entries.iter().any(|e| e.name.as_str() == "..")) {
            return;
        }
        if !is_dir && !matches_ext(name, allowed_ext) {
            return;
        }
        if let Some(entry) = DirEntry::new(name, is_dir, size_bytes) {
            let _ = self.entries.push(entry);
        }
    }

    pub fn finalize_sorted(&mut self) {
        sort_entries(&mut self.entries);
    }

    pub fn page(&self, page: usize, page_size: usize) -> DirPage {
        let size = page_size.clamp(1, MAX_PAGE_ENTRIES);
        let total = self.entries.len();
        let total_pages = if total == 0 { 1 } else { total.div_ceil(size) };
        let clamped_page = page.min(total_pages - 1);
        let start = clamped_page * size;
        let end = (start + size).min(total);

        let mut out = Vec::new();
        for item in &self.entries[start..end] {
            let _ = out.push(item.clone());
        }

        DirPage {
            folder: self.folder,
            entries: out,
            page: clamped_page,
            page_size: size,
            total_entries: total,
        }
    }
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
}
