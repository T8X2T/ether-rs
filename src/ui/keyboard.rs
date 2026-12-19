//! Reusable zero-heap Full On-Screen QWERTY Keyboard state machine for rotary-encoder navigation.
//!
//! Layout (5 rows, 42 selectable keys):
//! - Row 0 (10): `1 2 3 4 5 6 7 8 9 0` (SYM: `! @ # $ % ^ & * ( )`)
//! - Row 1 (10): `Q W E R T Y U I O P` (unshifted: lowercase; SYM: `[ ] { } < > / \ | ~`)
//! - Row 2 ( 9): `A S D F G H J K L`   (unshifted: lowercase; SYM: `; : ' " , . _ - =`)
//! - Row 3 ( 9): `SHIFT` | `Z X C V B N M` (SYM: `+ ? $ % & * #`) | `BKSP`
//! - Row 4 ( 4): `SYM` | `SPACE` | `OK` | `CANCEL`

use crate::storage::{
    flipper_fs::{is_valid_ap_pass, is_valid_ap_ssid},
    sd_browser::{is_valid_dir_name, is_valid_fat_name},
};
use heapless::String;

pub const QWERTY_KEY_COUNT: usize = 42;
pub const QWERTY_MAX_LEN: usize = 64;

pub const KEY_SHIFT: usize = 29;
pub const KEY_BKSP: usize = 37;
pub const KEY_SYM: usize = 38;
pub const KEY_SPACE: usize = 39;
pub const KEY_OK: usize = 40;
pub const KEY_CANCEL: usize = 41;

const ROW0_NORMAL: [u8; 10] = *b"1234567890";
const ROW0_SYM: [u8; 10] = *b"!@#$%^&*()";

const ROW1_UPPER: [u8; 10] = *b"QWERTYUIOP";
const ROW1_LOWER: [u8; 10] = *b"qwertyuiop";
const ROW1_SYM: [u8; 10] = *b"[]{}<>/\\|~";

const ROW2_UPPER: [u8; 9] = *b"ASDFGHJKL";
const ROW2_LOWER: [u8; 9] = *b"asdfghjkl";
const ROW2_SYM: [u8; 9] = *b";:'\",._-=";

const ROW3_UPPER: [u8; 7] = *b"ZXCVBNM";
const ROW3_LOWER: [u8; 7] = *b"zxcvbnm";
const ROW3_SYM: [u8; 7] = *b"+?$%&*#";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyboardPurpose {
    /// New directory name (`1..=8` FAT chars, no dots).
    Mkdir,
    /// Rename file/entry (`1..=12` FAT 8.3 name).
    RenameFile,
    /// SoftAP SSID (`1..=32` printable ASCII), chains to `SoftApPass`.
    SoftApSsid,
    /// SoftAP WPA2 passphrase (`8..=63` printable ASCII).
    SoftApPass,
    /// Wi-Fi STA SSID (`1..=32` printable ASCII), chains to `WifiStaPass`.
    WifiStaSsid,
    /// Wi-Fi STA WPA2 passphrase (empty for open AP or `8..=63` printable ASCII).
    WifiStaPass,
    /// Sub-GHz Custom TX 24-bit hex payload (`1..=6` hex digits `0-9A-F`).
    SubGhzHex,
    /// Sub-GHz Custom TX user preset/burst label (`1..=12` printable ASCII).
    SubGhzLabel,
    /// NFC NDEF URI payload (`1..=63` printable ASCII).
    NfcNdefUrl,
    /// NFC NDEF Text payload (`1..=63` printable ASCII).
    NfcNdefText,
}

impl KeyboardPurpose {
    pub const fn title(self) -> &'static str {
        match self {
            Self::Mkdir => "New Folder",
            Self::RenameFile => "Rename File",
            Self::SoftApSsid => "SoftAP SSID",
            Self::SoftApPass => "SoftAP WPA2 Pass",
            Self::WifiStaSsid => "Wi-Fi STA SSID",
            Self::WifiStaPass => "Wi-Fi STA Pass",
            Self::SubGhzHex => "Sub-GHz Hex Data",
            Self::SubGhzLabel => "Sub-GHz TX Label",
            Self::NfcNdefUrl => "NDEF URL",
            Self::NfcNdefText => "NDEF Text",
        }
    }

    pub const fn max_len(self) -> usize {
        match self {
            Self::Mkdir => 8,
            Self::RenameFile => 12,
            Self::SoftApSsid => 32,
            Self::SoftApPass => 63,
            Self::WifiStaSsid => 32,
            Self::WifiStaPass => 63,
            Self::SubGhzHex => 6,
            Self::SubGhzLabel => 12,
            Self::NfcNdefUrl => 63,
            Self::NfcNdefText => 63,
        }
    }

    pub const fn default_shifted(self) -> bool {
        matches!(
            self,
            Self::Mkdir | Self::RenameFile | Self::SubGhzHex | Self::SubGhzLabel
        )
    }

    pub const fn force_uppercase(self) -> bool {
        matches!(self, Self::Mkdir | Self::RenameFile | Self::SubGhzHex)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QwertyKey {
    Char(char),
    Shift,
    Bksp,
    Sym,
    Space,
    Ok,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QwertyOutcome {
    Editing,
    Submitted(KeyboardPurpose),
    Cancelled(KeyboardPurpose),
}

#[derive(Clone, Debug)]
pub struct QwertyState {
    pub purpose: KeyboardPurpose,
    pub buf: String<QWERTY_MAX_LEN>,
    pub cursor: usize,
    pub shifted: bool,
    pub sym_mode: bool,
    pub error_msg: &'static str,
}

impl QwertyState {
    pub const fn new() -> Self {
        Self {
            purpose: KeyboardPurpose::Mkdir,
            buf: String::new(),
            cursor: 10, // 'Q'
            shifted: true,
            sym_mode: false,
            error_msg: "",
        }
    }

    pub fn open(&mut self, purpose: KeyboardPurpose, initial: &str) {
        self.purpose = purpose;
        self.buf.clear();
        self.shifted = purpose.default_shifted();
        self.sym_mode = false;
        self.error_msg = "";
        let max_len = purpose.max_len().min(QWERTY_MAX_LEN);
        for ch in initial.chars().take(max_len) {
            let c = if purpose.force_uppercase() {
                ch.to_ascii_uppercase()
            } else {
                ch
            };
            let _ = self.buf.push(c);
        }
        // Start cursor on '1' for hex input, 'Q' for empty text, or 'OK' when pre-filled.
        self.cursor = if purpose == KeyboardPurpose::SubGhzHex {
            0
        } else if self.buf.is_empty() {
            10
        } else {
            KEY_OK
        };
    }

    pub fn rotate(&mut self, steps: i16) {
        if steps == 0 {
            return;
        }
        let n = QWERTY_KEY_COUNT as i32;
        let next = (self.cursor as i32 + steps as i32).rem_euclid(n);
        self.cursor = next as usize;
    }

    pub fn key_at(&self, idx: usize) -> QwertyKey {
        match idx {
            0..=9 => {
                let b = if self.sym_mode {
                    ROW0_SYM[idx]
                } else {
                    ROW0_NORMAL[idx]
                };
                QwertyKey::Char(b as char)
            }
            10..=19 => {
                let k = idx - 10;
                let b = if self.sym_mode {
                    ROW1_SYM[k]
                } else if self.shifted {
                    ROW1_UPPER[k]
                } else {
                    ROW1_LOWER[k]
                };
                QwertyKey::Char(b as char)
            }
            20..=28 => {
                let k = idx - 20;
                let b = if self.sym_mode {
                    ROW2_SYM[k]
                } else if self.shifted {
                    ROW2_UPPER[k]
                } else {
                    ROW2_LOWER[k]
                };
                QwertyKey::Char(b as char)
            }
            KEY_SHIFT => QwertyKey::Shift,
            30..=36 => {
                let k = idx - 30;
                let b = if self.sym_mode {
                    ROW3_SYM[k]
                } else if self.shifted {
                    ROW3_UPPER[k]
                } else {
                    ROW3_LOWER[k]
                };
                QwertyKey::Char(b as char)
            }
            KEY_BKSP => QwertyKey::Bksp,
            KEY_SYM => QwertyKey::Sym,
            KEY_SPACE => QwertyKey::Space,
            KEY_OK => QwertyKey::Ok,
            _ => QwertyKey::Cancel,
        }
    }

    pub fn press_select(&mut self) -> QwertyOutcome {
        self.error_msg = "";
        match self.key_at(self.cursor) {
            QwertyKey::Shift => {
                self.shifted = !self.shifted;
                self.sym_mode = false;
                QwertyOutcome::Editing
            }
            QwertyKey::Sym => {
                self.sym_mode = !self.sym_mode;
                QwertyOutcome::Editing
            }
            QwertyKey::Bksp => {
                let _ = self.buf.pop();
                QwertyOutcome::Editing
            }
            QwertyKey::Space => {
                self.push_char(' ');
                QwertyOutcome::Editing
            }
            QwertyKey::Char(ch) => {
                self.push_char(ch);
                QwertyOutcome::Editing
            }
            QwertyKey::Ok => self.try_submit(),
            QwertyKey::Cancel => QwertyOutcome::Cancelled(self.purpose),
        }
    }

    /// Physical `BACK` button: backspaces non-empty input, or cancels when empty or on `CANCEL`.
    pub fn press_back(&mut self) -> QwertyOutcome {
        self.error_msg = "";
        if self.cursor == KEY_CANCEL || self.buf.is_empty() {
            QwertyOutcome::Cancelled(self.purpose)
        } else {
            let _ = self.buf.pop();
            QwertyOutcome::Editing
        }
    }

    fn push_char(&mut self, raw_ch: char) {
        let max_len = self.purpose.max_len().min(QWERTY_MAX_LEN);
        if self.buf.len() >= max_len {
            self.error_msg = "Max length reached";
            return;
        }
        let ch = if self.purpose.force_uppercase() {
            raw_ch.to_ascii_uppercase()
        } else {
            raw_ch
        };

        match self.purpose {
            KeyboardPurpose::Mkdir => {
                if ch == '.' || ch == ' ' {
                    self.error_msg = "Use A-Z 0-9 _ -";
                    return;
                }
            }
            KeyboardPurpose::RenameFile => {
                if ch == ' ' {
                    self.error_msg = "No spaces in 8.3 name";
                    return;
                }
            }
            KeyboardPurpose::SubGhzHex if !ch.is_ascii_hexdigit() => {
                self.error_msg = "Hex digits 0-9 A-F only";
                return;
            }
            _ => {}
        }
        let _ = self.buf.push(ch);
    }

    pub fn try_submit(&mut self) -> QwertyOutcome {
        let s = self.buf.as_str();
        let valid = match self.purpose {
            KeyboardPurpose::Mkdir => is_valid_dir_name(s),
            KeyboardPurpose::RenameFile => is_valid_fat_name(s),
            KeyboardPurpose::SoftApSsid | KeyboardPurpose::WifiStaSsid => is_valid_ap_ssid(s),
            KeyboardPurpose::SoftApPass => is_valid_ap_pass(s),
            KeyboardPurpose::WifiStaPass => s.is_empty() || is_valid_ap_pass(s),
            KeyboardPurpose::SubGhzHex => {
                !s.is_empty() && s.len() <= 6 && s.bytes().all(|b| b.is_ascii_hexdigit())
            }
            KeyboardPurpose::SubGhzLabel => {
                let b = s.as_bytes();
                !b.is_empty() && b.len() <= 12 && b.iter().all(|&c| (0x20..=0x7E).contains(&c))
            }
            KeyboardPurpose::NfcNdefUrl | KeyboardPurpose::NfcNdefText => {
                let b = s.as_bytes();
                !b.is_empty() && b.len() <= 63 && b.iter().all(|&c| (0x20..=0x7E).contains(&c))
            }
        };

        if valid {
            QwertyOutcome::Submitted(self.purpose)
        } else {
            self.error_msg = match self.purpose {
                KeyboardPurpose::Mkdir => "Need 1-8 A-Z/0-9/_/-",
                KeyboardPurpose::RenameFile => "Need valid 8.3 name",
                KeyboardPurpose::SoftApSsid | KeyboardPurpose::WifiStaSsid => "Need 1-32 ASCII SSID",
                KeyboardPurpose::SoftApPass => "WPA2 needs 8-63 chars",
                KeyboardPurpose::WifiStaPass => "Empty (open) or 8-63",
                KeyboardPurpose::SubGhzHex => "Need 1-6 hex digits",
                KeyboardPurpose::SubGhzLabel => "Need 1-12 chars",
                KeyboardPurpose::NfcNdefUrl => "Need 1-63 char URL",
                KeyboardPurpose::NfcNdefText => "Need 1-63 char text",
            };
            QwertyOutcome::Editing
        }
    }

    pub fn parse_hex_u32(&self) -> Option<u32> {
        u32::from_str_radix(self.buf.as_str(), 16).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qwerty_navigation_wrap_shift_sym_and_typing() {
        let mut kb = QwertyState::new();
        kb.open(KeyboardPurpose::SoftApSsid, "");
        assert_eq!(kb.cursor, 10); // 'Q'
        assert!(!kb.shifted);

        // Wrap backwards from 0 -> 41 (CANCEL)
        kb.cursor = 0;
        kb.rotate(-1);
        assert_eq!(kb.cursor, KEY_CANCEL);
        kb.rotate(1);
        assert_eq!(kb.cursor, 0);

        // Type 'e', toggle SHIFT, type 'T', toggle SYM, type '-', SPACE
        kb.cursor = 12; // 'e'
        assert_eq!(kb.press_select(), QwertyOutcome::Editing);
        kb.cursor = KEY_SHIFT;
        let _ = kb.press_select();
        assert!(kb.shifted);
        kb.cursor = 14; // 'T'
        let _ = kb.press_select();
        kb.cursor = KEY_SYM;
        let _ = kb.press_select();
        assert!(kb.sym_mode);
        kb.cursor = 27; // '-' in ROW2_SYM
        let _ = kb.press_select();
        kb.cursor = KEY_SPACE;
        let _ = kb.press_select();
        kb.cursor = 0; // '!' in ROW0_SYM
        let _ = kb.press_select();
        assert_eq!(kb.buf.as_str(), "eT- !");

        // Physical BACK pops one char when non-empty, cancels when empty
        assert_eq!(kb.press_back(), QwertyOutcome::Editing);
        assert_eq!(kb.buf.as_str(), "eT- ");
        kb.cursor = KEY_OK;
        assert_eq!(
            kb.press_select(),
            QwertyOutcome::Submitted(KeyboardPurpose::SoftApSsid)
        );
    }

    #[test]
    fn qwerty_validates_wpa2_pass_mkdir_and_subghz_hex() {
        let mut kb = QwertyState::new();
        kb.open(KeyboardPurpose::SoftApPass, "short");
        kb.cursor = KEY_OK;
        assert_eq!(kb.press_select(), QwertyOutcome::Editing);
        assert!(!kb.error_msg.is_empty());

        kb.open(KeyboardPurpose::SoftApPass, "ether1234");
        assert_eq!(
            kb.press_select(),
            QwertyOutcome::Submitted(KeyboardPurpose::SoftApPass)
        );

        // Hex validator rejects non-hex 'G' and parses 24-bit payload
        kb.open(KeyboardPurpose::SubGhzHex, "A5B6");
        kb.cursor = 24; // 'G'
        let _ = kb.press_select();
        assert_eq!(kb.buf.as_str(), "A5B6");
        kb.cursor = 23; // 'F'
        let _ = kb.press_select();
        kb.cursor = 0; // '1'
        let _ = kb.press_select();
        assert_eq!(kb.buf.as_str(), "A5B6F1");
        assert_eq!(kb.parse_hex_u32(), Some(0xA5B6F1));
        kb.cursor = KEY_OK;
        assert_eq!(
            kb.press_select(),
            QwertyOutcome::Submitted(KeyboardPurpose::SubGhzHex)
        );

        // Empty BACK cancels
        kb.open(KeyboardPurpose::Mkdir, "");
        assert_eq!(
            kb.press_back(),
            QwertyOutcome::Cancelled(KeyboardPurpose::Mkdir)
        );
    }
}
