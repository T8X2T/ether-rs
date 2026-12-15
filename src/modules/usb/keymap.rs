//! Zero-heap international USB HID keyboard layouts (US, Turkish Q, German, UK).
//!
//! Maps ASCII and common UTF-8 characters (`ı/İ/ş/ğ/ü/ö/ç`, `ä/ß`, `£`) to USB HID
//! Keyboard/Keypad Usage IDs + modifier bitmasks (`MOD_LSHIFT`, `MOD_RALT`/AltGr),
//! including dead-key + space sequences where required by the target OS layout.

use crate::storage::flipper_fs::KeymapLayout;

pub const MOD_LSHIFT: u8 = 0x02;
pub const MOD_RALT: u8 = 0x40; // AltGr

pub const KEY_ENTER: u8 = 0x28;
pub const KEY_TAB: u8 = 0x2B;
pub const KEY_SPACE: u8 = 0x2C;
/// ISO key located between Left Shift and Z (USB HID Keyboard Non-US `\` and `|`).
pub const KEY_ISO_NONUS_BSLASH: u8 = 0x64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyStroke {
    pub mods: u8,
    pub key: u8,
}

impl KeyStroke {
    pub const fn new(mods: u8, key: u8) -> Self {
        Self { mods, key }
    }
}

/// Either a single HID keystroke or a dead-key followed by a second stroke (typically Space).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeySequence {
    Single(KeyStroke),
    DeadKey(KeyStroke, KeyStroke),
}

const fn s(mods: u8, key: u8) -> Option<KeySequence> {
    Some(KeySequence::Single(KeyStroke::new(mods, key)))
}

const fn dead(mods: u8, key: u8) -> Option<KeySequence> {
    Some(KeySequence::DeadKey(
        KeyStroke::new(mods, key),
        KeyStroke::new(0, KEY_SPACE),
    ))
}

/// Translates a Unicode `char` into one or two USB HID keystrokes for `layout`.
pub fn char_to_hid(layout: KeymapLayout, ch: char) -> Option<KeySequence> {
    match layout {
        KeymapLayout::Us => map_us(ch),
        KeymapLayout::Tr => map_tr(ch),
        KeymapLayout::De => map_de(ch),
        KeymapLayout::Uk => map_uk(ch),
    }
}

/// Convenience helper for US-QWERTY ASCII-only translation (returns `(mods, key)`).
pub fn ascii_to_hid_us(byte: u8) -> Option<(u8, u8)> {
    match map_us(byte as char)? {
        KeySequence::Single(ks) => Some((ks.mods, ks.key)),
        KeySequence::DeadKey(ks, _) => Some((ks.mods, ks.key)),
    }
}

fn map_us(ch: char) -> Option<KeySequence> {
    match ch {
        'a'..='z' => s(0, 0x04 + (ch as u8 - b'a')),
        'A'..='Z' => s(MOD_LSHIFT, 0x04 + (ch as u8 - b'A')),
        '1'..='9' => s(0, 0x1E + (ch as u8 - b'1')),
        '0' => s(0, 0x27),
        '\n' => s(0, KEY_ENTER),
        '\t' => s(0, KEY_TAB),
        ' ' => s(0, KEY_SPACE),
        '!' => s(MOD_LSHIFT, 0x1E),
        '@' => s(MOD_LSHIFT, 0x1F),
        '#' => s(MOD_LSHIFT, 0x20),
        '$' => s(MOD_LSHIFT, 0x21),
        '%' => s(MOD_LSHIFT, 0x22),
        '^' => s(MOD_LSHIFT, 0x23),
        '&' => s(MOD_LSHIFT, 0x24),
        '*' => s(MOD_LSHIFT, 0x25),
        '(' => s(MOD_LSHIFT, 0x26),
        ')' => s(MOD_LSHIFT, 0x27),
        '-' => s(0, 0x2D),
        '_' => s(MOD_LSHIFT, 0x2D),
        '=' => s(0, 0x2E),
        '+' => s(MOD_LSHIFT, 0x2E),
        '[' => s(0, 0x2F),
        '{' => s(MOD_LSHIFT, 0x2F),
        ']' => s(0, 0x30),
        '}' => s(MOD_LSHIFT, 0x30),
        '\\' => s(0, 0x31),
        '|' => s(MOD_LSHIFT, 0x31),
        ';' => s(0, 0x33),
        ':' => s(MOD_LSHIFT, 0x33),
        '\'' => s(0, 0x34),
        '"' => s(MOD_LSHIFT, 0x34),
        '`' => s(0, 0x35),
        '~' => s(MOD_LSHIFT, 0x35),
        ',' => s(0, 0x36),
        '<' => s(MOD_LSHIFT, 0x36),
        '.' => s(0, 0x37),
        '>' => s(MOD_LSHIFT, 0x37),
        '/' => s(0, 0x38),
        '?' => s(MOD_LSHIFT, 0x38),
        // Graceful ASCII fallback for common Turkish/German UTF-8 characters on US hosts
        'ı' => s(0, 0x0C),
        'İ' => s(MOD_LSHIFT, 0x0C),
        'ş' => s(0, 0x16),
        'Ş' => s(MOD_LSHIFT, 0x16),
        'ğ' => s(0, 0x0A),
        'Ğ' => s(MOD_LSHIFT, 0x0A),
        'ü' => s(0, 0x18),
        'Ü' => s(MOD_LSHIFT, 0x18),
        'ö' => s(0, 0x12),
        'Ö' => s(MOD_LSHIFT, 0x12),
        'ç' => s(0, 0x06),
        'Ç' => s(MOD_LSHIFT, 0x06),
        'ä' => s(0, 0x04),
        'Ä' => s(MOD_LSHIFT, 0x04),
        'ß' => s(0, 0x16),
        _ => None,
    }
}

/// Turkish Q (`tr-TR`, ISO 105-key / Windows `KBDTUQ` / X11 `tr`).
fn map_tr(ch: char) -> Option<KeySequence> {
    match ch {
        // Dotted lowercase 'i' lives on key 0x34 (US apostrophe); dotless 'ı' lives on 0x0C (US 'i')
        'i' => s(0, 0x34),
        'İ' => s(MOD_LSHIFT, 0x34),
        'ı' => s(0, 0x0C),
        'I' => s(MOD_LSHIFT, 0x0C),
        // Native Turkish Q letters
        'ğ' => s(0, 0x2F),
        'Ğ' => s(MOD_LSHIFT, 0x2F),
        'ü' => s(0, 0x30),
        'Ü' => s(MOD_LSHIFT, 0x30),
        'ş' => s(0, 0x33),
        'Ş' => s(MOD_LSHIFT, 0x33),
        'ö' => s(0, 0x36),
        'Ö' => s(MOD_LSHIFT, 0x36),
        'ç' => s(0, 0x37),
        'Ç' => s(MOD_LSHIFT, 0x37),
        // Standard ASCII letters (excluding 'i'/'I' handled above)
        'a'..='z' => s(0, 0x04 + (ch as u8 - b'a')),
        'A'..='Z' => s(MOD_LSHIFT, 0x04 + (ch as u8 - b'A')),
        '1'..='9' => s(0, 0x1E + (ch as u8 - b'1')),
        '0' => s(0, 0x27),
        '\n' => s(0, KEY_ENTER),
        '\t' => s(0, KEY_TAB),
        ' ' => s(0, KEY_SPACE),
        // Number-row shifted & AltGr symbols
        '"' => s(0, 0x35),
        '!' => s(MOD_LSHIFT, 0x1E),
        '\'' => s(MOD_LSHIFT, 0x1F),
        '^' => dead(MOD_LSHIFT, 0x20),
        '#' => s(MOD_RALT, 0x20),
        '+' => s(MOD_LSHIFT, 0x21),
        '$' => s(MOD_RALT, 0x21),
        '%' => s(MOD_LSHIFT, 0x22),
        '&' => s(MOD_LSHIFT, 0x23),
        '/' => s(MOD_LSHIFT, 0x24),
        '{' => s(MOD_RALT, 0x24),
        '(' => s(MOD_LSHIFT, 0x25),
        '[' => s(MOD_RALT, 0x25),
        ')' => s(MOD_LSHIFT, 0x26),
        ']' => s(MOD_RALT, 0x26),
        '=' => s(MOD_LSHIFT, 0x27),
        '}' => s(MOD_RALT, 0x27),
        '*' => s(0, 0x2D),
        '?' => s(MOD_LSHIFT, 0x2D),
        '\\' => s(MOD_RALT, 0x2D),
        '-' => s(0, 0x2E),
        '_' => s(MOD_LSHIFT, 0x2E),
        '|' => s(MOD_RALT, 0x2E),
        // Letter & punctuation symbols
        '@' => s(MOD_RALT, 0x14), // AltGr + Q
        '~' => dead(MOD_RALT, 0x30),
        ',' => s(0, 0x31),
        ';' => s(MOD_LSHIFT, 0x31),
        '`' => dead(MOD_RALT, 0x31),
        '.' => s(0, 0x38),
        ':' => s(MOD_LSHIFT, 0x38),
        '<' => s(0, KEY_ISO_NONUS_BSLASH),
        '>' => s(MOD_LSHIFT, KEY_ISO_NONUS_BSLASH),
        // Fallback for non-TR German chars
        'ä' => s(0, 0x04),
        'Ä' => s(MOD_LSHIFT, 0x04),
        'ß' => s(0, 0x16),
        _ => None,
    }
}

/// German QWERTZ (`de-DE`, ISO 105-key).
fn map_de(ch: char) -> Option<KeySequence> {
    match ch {
        // Y and Z are swapped on QWERTZ
        'y' => s(0, 0x1D),
        'Y' => s(MOD_LSHIFT, 0x1D),
        'z' => s(0, 0x1C),
        'Z' => s(MOD_LSHIFT, 0x1C),
        // Native German umlauts & Eszett
        'ß' => s(0, 0x2D),
        'ü' => s(0, 0x2F),
        'Ü' => s(MOD_LSHIFT, 0x2F),
        'ö' => s(0, 0x33),
        'Ö' => s(MOD_LSHIFT, 0x33),
        'ä' => s(0, 0x34),
        'Ä' => s(MOD_LSHIFT, 0x34),
        // Standard letters (excluding y/z handled above)
        'a'..='z' => s(0, 0x04 + (ch as u8 - b'a')),
        'A'..='Z' => s(MOD_LSHIFT, 0x04 + (ch as u8 - b'A')),
        '1'..='9' => s(0, 0x1E + (ch as u8 - b'1')),
        '0' => s(0, 0x27),
        '\n' => s(0, KEY_ENTER),
        '\t' => s(0, KEY_TAB),
        ' ' => s(0, KEY_SPACE),
        // German symbols
        '^' => dead(0, 0x35),
        '!' => s(MOD_LSHIFT, 0x1E),
        '"' => s(MOD_LSHIFT, 0x1F),
        '$' => s(MOD_LSHIFT, 0x21),
        '%' => s(MOD_LSHIFT, 0x22),
        '&' => s(MOD_LSHIFT, 0x23),
        '/' => s(MOD_LSHIFT, 0x24),
        '{' => s(MOD_RALT, 0x24),
        '(' => s(MOD_LSHIFT, 0x25),
        '[' => s(MOD_RALT, 0x25),
        ')' => s(MOD_LSHIFT, 0x26),
        ']' => s(MOD_RALT, 0x26),
        '=' => s(MOD_LSHIFT, 0x27),
        '}' => s(MOD_RALT, 0x27),
        '?' => s(MOD_LSHIFT, 0x2D),
        '\\' => s(MOD_RALT, 0x2D),
        '`' => dead(MOD_LSHIFT, 0x2E),
        '@' => s(MOD_RALT, 0x14), // AltGr + Q
        '+' => s(0, 0x30),
        '*' => s(MOD_LSHIFT, 0x30),
        '~' => s(MOD_RALT, 0x30),
        '#' => s(0, 0x31),
        '\'' => s(MOD_LSHIFT, 0x31),
        '<' => s(0, KEY_ISO_NONUS_BSLASH),
        '>' => s(MOD_LSHIFT, KEY_ISO_NONUS_BSLASH),
        '|' => s(MOD_RALT, KEY_ISO_NONUS_BSLASH),
        ',' => s(0, 0x36),
        ';' => s(MOD_LSHIFT, 0x36),
        '.' => s(0, 0x37),
        ':' => s(MOD_LSHIFT, 0x37),
        '-' => s(0, 0x38),
        '_' => s(MOD_LSHIFT, 0x38),
        // Fallback for non-DE Turkish chars
        'ı' => s(0, 0x0C),
        'İ' => s(MOD_LSHIFT, 0x0C),
        'ş' => s(0, 0x16),
        'Ş' => s(MOD_LSHIFT, 0x16),
        'ğ' => s(0, 0x0A),
        'Ğ' => s(MOD_LSHIFT, 0x0A),
        'ç' => s(0, 0x06),
        'Ç' => s(MOD_LSHIFT, 0x06),
        _ => None,
    }
}

/// UK QWERTY (`en-GB`, ISO 105-key).
fn map_uk(ch: char) -> Option<KeySequence> {
    match ch {
        '"' => s(MOD_LSHIFT, 0x1F), // Shift + 2
        '£' => s(MOD_LSHIFT, 0x20), // Shift + 3
        '@' => s(MOD_LSHIFT, 0x34), // Shift + '
        '#' => s(0, 0x31),          // Non-US # / ~ key (0x31/0x32)
        '~' => s(MOD_LSHIFT, 0x31),
        '\\' => s(0, KEY_ISO_NONUS_BSLASH),
        '|' => s(MOD_LSHIFT, KEY_ISO_NONUS_BSLASH),
        '¬' => s(MOD_LSHIFT, 0x35),
        _ => map_us(ch),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keymap_us_tr_de_uk_symbols_and_utf8() {
        // '@' differs across all 4 layouts
        assert_eq!(
            char_to_hid(KeymapLayout::Us, '@'),
            s(MOD_LSHIFT, 0x1F)
        );
        assert_eq!(
            char_to_hid(KeymapLayout::Tr, '@'),
            s(MOD_RALT, 0x14)
        );
        assert_eq!(
            char_to_hid(KeymapLayout::De, '@'),
            s(MOD_RALT, 0x14)
        );
        assert_eq!(
            char_to_hid(KeymapLayout::Uk, '@'),
            s(MOD_LSHIFT, 0x34)
        );

        // '"' differs on US vs TR vs DE/UK
        assert_eq!(char_to_hid(KeymapLayout::Us, '"'), s(MOD_LSHIFT, 0x34));
        assert_eq!(char_to_hid(KeymapLayout::Tr, '"'), s(0, 0x35));
        assert_eq!(char_to_hid(KeymapLayout::De, '"'), s(MOD_LSHIFT, 0x1F));
        assert_eq!(char_to_hid(KeymapLayout::Uk, '"'), s(MOD_LSHIFT, 0x1F));

        // '-', '/', ':', ';' on TR & DE
        assert_eq!(char_to_hid(KeymapLayout::Tr, '-'), s(0, 0x2E));
        assert_eq!(char_to_hid(KeymapLayout::Tr, '/'), s(MOD_LSHIFT, 0x24));
        assert_eq!(char_to_hid(KeymapLayout::Tr, ':'), s(MOD_LSHIFT, 0x38));
        assert_eq!(char_to_hid(KeymapLayout::Tr, ';'), s(MOD_LSHIFT, 0x31));

        assert_eq!(char_to_hid(KeymapLayout::De, '-'), s(0, 0x38));
        assert_eq!(char_to_hid(KeymapLayout::De, '/'), s(MOD_LSHIFT, 0x24));
        assert_eq!(char_to_hid(KeymapLayout::De, ':'), s(MOD_LSHIFT, 0x37));
        assert_eq!(char_to_hid(KeymapLayout::De, ';'), s(MOD_LSHIFT, 0x36));
        assert_eq!(char_to_hid(KeymapLayout::De, 'y'), s(0, 0x1D));
        assert_eq!(char_to_hid(KeymapLayout::De, 'z'), s(0, 0x1C));

        // Native Turkish UTF-8 & dotted/dotless i
        assert_eq!(char_to_hid(KeymapLayout::Tr, 'i'), s(0, 0x34));
        assert_eq!(char_to_hid(KeymapLayout::Tr, 'İ'), s(MOD_LSHIFT, 0x34));
        assert_eq!(char_to_hid(KeymapLayout::Tr, 'ı'), s(0, 0x0C));
        assert_eq!(char_to_hid(KeymapLayout::Tr, 'ş'), s(0, 0x33));
        assert_eq!(char_to_hid(KeymapLayout::Tr, 'ğ'), s(0, 0x2F));
        assert_eq!(char_to_hid(KeymapLayout::Tr, 'ü'), s(0, 0x30));
        assert_eq!(char_to_hid(KeymapLayout::Tr, 'ö'), s(0, 0x36));
        assert_eq!(char_to_hid(KeymapLayout::Tr, 'ç'), s(0, 0x37));

        // Dead key + space on TR & DE
        assert_eq!(
            char_to_hid(KeymapLayout::Tr, '^'),
            dead(MOD_LSHIFT, 0x20)
        );
        assert_eq!(
            char_to_hid(KeymapLayout::De, '^'),
            dead(0, 0x35)
        );

        // UK pound & backslash
        assert_eq!(char_to_hid(KeymapLayout::Uk, '£'), s(MOD_LSHIFT, 0x20));
        assert_eq!(
            char_to_hid(KeymapLayout::Uk, '\\'),
            s(0, KEY_ISO_NONUS_BSLASH)
        );

        // US fallback for Turkish characters never drops characters
        assert_eq!(char_to_hid(KeymapLayout::Us, 'ş'), s(0, 0x16));
        assert_eq!(char_to_hid(KeymapLayout::Us, 'ğ'), s(0, 0x0A));
        assert_eq!(char_to_hid(KeymapLayout::Us, 'ı'), s(0, 0x0C));
        assert_eq!(char_to_hid(KeymapLayout::Us, 'İ'), s(MOD_LSHIFT, 0x0C));
    }
}
