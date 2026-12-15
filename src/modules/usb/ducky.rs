use super::keymap::{self, KeySequence};
use crate::storage::flipper_fs::KeymapLayout;
use heapless::{String, Vec};

pub type HidKeyboardReport = [u8; 8];

pub const RELEASE_REPORT: HidKeyboardReport = [0; 8];

pub const REPORT_ID_KEYBOARD: u8 = 1;
pub const REPORT_ID_MOUSE: u8 = 2;
pub const REPORT_ID_CONSUMER: u8 = 3;

pub const MOUSE_BTN_LEFT: u8 = 0x01;
pub const MOUSE_BTN_RIGHT: u8 = 0x02;
pub const MOUSE_BTN_MIDDLE: u8 = 0x04;

pub const CONSUMER_NEXT_TRACK: u16 = 0x00B5;
pub const CONSUMER_PREV_TRACK: u16 = 0x00B6;
pub const CONSUMER_PLAY_PAUSE: u16 = 0x00CD;
pub const CONSUMER_MUTE: u16 = 0x00E2;
pub const CONSUMER_VOL_UP: u16 = 0x00E9;
pub const CONSUMER_VOL_DOWN: u16 = 0x00EA;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct HidMouseReport {
    pub buttons: u8,
    pub x: i8,
    pub y: i8,
    pub wheel: i8,
}

impl HidMouseReport {
    pub const RELEASE: Self = Self {
        buttons: 0,
        x: 0,
        y: 0,
        wheel: 0,
    };

    pub const fn to_wire(self) -> [u8; 5] {
        [
            REPORT_ID_MOUSE,
            self.buttons,
            self.x as u8,
            self.y as u8,
            self.wheel as u8,
        ]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct HidConsumerReport {
    pub usage: u16,
}

impl HidConsumerReport {
    pub const RELEASE: Self = Self { usage: 0 };

    pub const fn to_wire(self) -> [u8; 3] {
        let [lo, hi] = self.usage.to_le_bytes();
        [REPORT_ID_CONSUMER, lo, hi]
    }
}

pub const fn keyboard_report_to_wire(rep: &HidKeyboardReport) -> [u8; 9] {
    [
        REPORT_ID_KEYBOARD,
        rep[0],
        rep[1],
        rep[2],
        rep[3],
        rep[4],
        rep[5],
        rep[6],
        rep[7],
    ]
}

/// Composite HID Report Descriptor combining Keyboard (ID 1), Mouse (ID 2), and Consumer Control (ID 3).
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const COMPOSITE_HID_REPORT_DESCRIPTOR: &[u8] = &[
    // --- Report ID 1: Keyboard (8-byte payload) ---
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x06, // Usage (Keyboard)
    0xA1, 0x01, // Collection (Application)
    0x85, REPORT_ID_KEYBOARD, // Report ID (1)
    0x05, 0x07, //   Usage Page (Key Codes)
    0x19, 0xE0, //   Usage Minimum (224)
    0x29, 0xE7, //   Usage Maximum (231)
    0x15, 0x00, //   Logical Minimum (0)
    0x25, 0x01, //   Logical Maximum (1)
    0x75, 0x01, //   Report Size (1)
    0x95, 0x08, //   Report Count (8)
    0x81, 0x02, //   Input (Data, Variable, Absolute) - Modifier byte
    0x95, 0x01, //   Report Count (1)
    0x75, 0x08, //   Report Size (8)
    0x81, 0x01, //   Input (Constant) - Reserved byte
    0x95, 0x06, //   Report Count (6)
    0x75, 0x08, //   Report Size (8)
    0x15, 0x00, //   Logical Minimum (0)
    0x25, 0x73, //   Logical Maximum (115, includes F13..F24 & ISO 0x64)
    0x05, 0x07, //   Usage Page (Key Codes)
    0x19, 0x00, //   Usage Minimum (0)
    0x29, 0x73, //   Usage Maximum (115)
    0x81, 0x00, //   Input (Data, Array) - 6 keycodes
    0xC0, // End Collection
    // --- Report ID 2: Mouse (4-byte payload: buttons, rel X, rel Y, wheel) ---
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x02, // Usage (Mouse)
    0xA1, 0x01, // Collection (Application)
    0x85, REPORT_ID_MOUSE, // Report ID (2)
    0x09, 0x01, //   Usage (Pointer)
    0xA1, 0x00, //   Collection (Physical)
    0x05, 0x09, //     Usage Page (Button)
    0x19, 0x01, //     Usage Minimum (Button 1)
    0x29, 0x03, //     Usage Maximum (Button 3)
    0x15, 0x00, //     Logical Minimum (0)
    0x25, 0x01, //     Logical Maximum (1)
    0x95, 0x03, //     Report Count (3)
    0x75, 0x01, //     Report Size (1)
    0x81, 0x02, //     Input (Data, Variable, Absolute)
    0x95, 0x01, //     Report Count (1)
    0x75, 0x05, //     Report Size (5)
    0x81, 0x01, //     Input (Constant) - 5-bit padding
    0x05, 0x01, //     Usage Page (Generic Desktop)
    0x09, 0x30, //     Usage (X)
    0x09, 0x31, //     Usage (Y)
    0x09, 0x38, //     Usage (Wheel)
    0x15, 0x81, //     Logical Minimum (-127)
    0x25, 0x7F, //     Logical Maximum (127)
    0x75, 0x08, //     Report Size (8)
    0x95, 0x03, //     Report Count (3)
    0x81, 0x06, //     Input (Data, Variable, Relative)
    0xC0, //   End Collection
    0xC0, // End Collection
    // --- Report ID 3: Consumer Control (2-byte 16-bit usage code) ---
    0x05, 0x0C, // Usage Page (Consumer)
    0x09, 0x01, // Usage (Consumer Control)
    0xA1, 0x01, // Collection (Application)
    0x85, REPORT_ID_CONSUMER, // Report ID (3)
    0x15, 0x00, //   Logical Minimum (0)
    0x26, 0xFF, 0x03, // Logical Maximum (0x03FF)
    0x19, 0x00, //   Usage Minimum (0x0000)
    0x2A, 0xFF, 0x03, // Usage Maximum (0x03FF)
    0x75, 0x10, //   Report Size (16)
    0x95, 0x01, //   Report Count (1)
    0x81, 0x00, //   Input (Data, Array)
    0xC0, // End Collection
];

pub const MOD_LCTRL: u8 = 0x01;
pub const MOD_LSHIFT: u8 = 0x02;
pub const MOD_LALT: u8 = 0x04;
pub const MOD_LGUI: u8 = 0x08;

pub const KEY_ENTER: u8 = 0x28;
pub const KEY_ESC: u8 = 0x29;
pub const KEY_BACKSPACE: u8 = 0x2A;
pub const KEY_TAB: u8 = 0x2B;
pub const KEY_SPACE: u8 = 0x2C;
pub const KEY_CAPSLOCK: u8 = 0x39;
pub const KEY_F1: u8 = 0x3A;
pub const KEY_PRINTSCREEN: u8 = 0x46;
pub const KEY_SCROLLLOCK: u8 = 0x47;
pub const KEY_PAUSE: u8 = 0x48;
pub const KEY_INSERT: u8 = 0x49;
pub const KEY_HOME: u8 = 0x4A;
pub const KEY_PAGEUP: u8 = 0x4B;
pub const KEY_DELETE: u8 = 0x4C;
pub const KEY_END: u8 = 0x4D;
pub const KEY_PAGEDOWN: u8 = 0x4E;
pub const KEY_RIGHT: u8 = 0x4F;
pub const KEY_LEFT: u8 = 0x50;
pub const KEY_DOWN: u8 = 0x51;
pub const KEY_UP: u8 = 0x52;
pub const KEY_KP_1: u8 = 0x59;
pub const KEY_KP_0: u8 = 0x62;
pub const KEY_MENU: u8 = 0x65;
pub const KEY_F13: u8 = 0x68;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DuckyEvent {
    Report(HidKeyboardReport),
    Mouse(HidMouseReport),
    Consumer(HidConsumerReport),
    DelayMs(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DuckyError {
    UnknownCommand,
    InvalidDelay,
    InvalidRepeatCount,
    RepeatWithoutAction,
    TextTooLong,
    BufferFull,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum LastAction {
    Delay(u32),
    String {
        text: String<128>,
        newline: bool,
        char_delay_ms: u32,
    },
    AltCode(String<8>),
    Combo {
        modifiers: u8,
        keys: [u8; 6],
    },
    MouseMove {
        x: i8,
        y: i8,
        wheel: i8,
    },
    MouseClick(u8),
    Consumer(u16),
}

#[allow(dead_code)]
pub fn ascii_to_hid(byte: u8) -> Option<(u8, u8)> {
    keymap::ascii_to_hid_us(byte)
}

pub fn named_key_to_hid(token: &str) -> Option<(u8, u8)> {
    if token.eq_ignore_ascii_case("GUI") || token.eq_ignore_ascii_case("WINDOWS") {
        Some((MOD_LGUI, 0))
    } else if token.eq_ignore_ascii_case("CTRL") || token.eq_ignore_ascii_case("CONTROL") {
        Some((MOD_LCTRL, 0))
    } else if token.eq_ignore_ascii_case("ALT") {
        Some((MOD_LALT, 0))
    } else if token.eq_ignore_ascii_case("SHIFT") {
        Some((MOD_LSHIFT, 0))
    } else if token.eq_ignore_ascii_case("ENTER") || token.eq_ignore_ascii_case("RETURN") {
        Some((0, KEY_ENTER))
    } else if token.eq_ignore_ascii_case("ESC") || token.eq_ignore_ascii_case("ESCAPE") {
        Some((0, KEY_ESC))
    } else if token.eq_ignore_ascii_case("BACKSPACE") {
        Some((0, KEY_BACKSPACE))
    } else if token.eq_ignore_ascii_case("TAB") {
        Some((0, KEY_TAB))
    } else if token.eq_ignore_ascii_case("SPACE") {
        Some((0, KEY_SPACE))
    } else if token.eq_ignore_ascii_case("CAPSLOCK") {
        Some((0, KEY_CAPSLOCK))
    } else if token.eq_ignore_ascii_case("PRINTSCREEN") {
        Some((0, KEY_PRINTSCREEN))
    } else if token.eq_ignore_ascii_case("SCROLLOCK") || token.eq_ignore_ascii_case("SCROLLLOCK") {
        Some((0, KEY_SCROLLLOCK))
    } else if token.eq_ignore_ascii_case("PAUSE") || token.eq_ignore_ascii_case("BREAK") {
        Some((0, KEY_PAUSE))
    } else if token.eq_ignore_ascii_case("INSERT") {
        Some((0, KEY_INSERT))
    } else if token.eq_ignore_ascii_case("HOME") {
        Some((0, KEY_HOME))
    } else if token.eq_ignore_ascii_case("PAGEUP") {
        Some((0, KEY_PAGEUP))
    } else if token.eq_ignore_ascii_case("DELETE") || token.eq_ignore_ascii_case("DEL") {
        Some((0, KEY_DELETE))
    } else if token.eq_ignore_ascii_case("END") {
        Some((0, KEY_END))
    } else if token.eq_ignore_ascii_case("PAGEDOWN") {
        Some((0, KEY_PAGEDOWN))
    } else if token.eq_ignore_ascii_case("RIGHT") || token.eq_ignore_ascii_case("RIGHTARROW") {
        Some((0, KEY_RIGHT))
    } else if token.eq_ignore_ascii_case("LEFT") || token.eq_ignore_ascii_case("LEFTARROW") {
        Some((0, KEY_LEFT))
    } else if token.eq_ignore_ascii_case("DOWN") || token.eq_ignore_ascii_case("DOWNARROW") {
        Some((0, KEY_DOWN))
    } else if token.eq_ignore_ascii_case("UP") || token.eq_ignore_ascii_case("UPARROW") {
        Some((0, KEY_UP))
    } else if token.eq_ignore_ascii_case("MENU") || token.eq_ignore_ascii_case("APP") {
        Some((0, KEY_MENU))
    } else if token.eq_ignore_ascii_case("SYSREQ") {
        Some((MOD_LALT, KEY_PRINTSCREEN))
    } else if let Some(fn_num) = parse_f_key(token) {
        if fn_num <= 12 {
            Some((0, KEY_F1 + (fn_num - 1)))
        } else {
            Some((0, KEY_F13 + (fn_num - 13)))
        }
    } else if token.len() == 1 {
        ascii_to_hid(token.as_bytes()[0])
    } else {
        None
    }
}

fn parse_f_key(token: &str) -> Option<u8> {
    let bytes = token.as_bytes();
    if (bytes.len() == 2 || bytes.len() == 3) && (bytes[0] == b'F' || bytes[0] == b'f') {
        let s = core::str::from_utf8(&bytes[1..]).ok()?;
        let n = s.parse::<u8>().ok()?;
        if (1..=24).contains(&n) {
            return Some(n);
        }
    }
    None
}

fn digit_to_keypad_hid(b: u8) -> Option<u8> {
    match b {
        b'1'..=b'9' => Some(KEY_KP_1 + (b - b'1')),
        b'0' => Some(KEY_KP_0),
        _ => None,
    }
}

const MAX_DEFINES: usize = 8;

pub struct DuckyParser {
    layout: KeymapLayout,
    default_delay_ms: u32,
    last_action: Option<LastAction>,
    defines: Vec<(String<16>, String<48>), MAX_DEFINES>,
}

impl Default for DuckyParser {
    fn default() -> Self {
        Self::new()
    }
}

impl DuckyParser {
    pub const fn new() -> Self {
        Self::with_layout(KeymapLayout::Us)
    }

    pub const fn with_layout(layout: KeymapLayout) -> Self {
        Self {
            layout,
            default_delay_ms: 0,
            last_action: None,
            defines: Vec::new(),
        }
    }

    #[allow(dead_code)]
    pub fn set_layout(&mut self, layout: KeymapLayout) {
        self.layout = layout;
    }

    fn expand_defines(&self, input: &str, out: &mut String<160>) {
        out.clear();
        if self.defines.is_empty() {
            let _ = out.push_str(input);
            return;
        }
        let mut cur: String<160> = String::new();
        let _ = cur.push_str(input);
        for (name, val) in &self.defines {
            let mut next: String<160> = String::new();
            let mut rest = cur.as_str();
            while let Some(pos) = rest.find(name.as_str()) {
                let _ = next.push_str(&rest[..pos]);
                let _ = next.push_str(val.as_str());
                rest = &rest[pos + name.len()..];
            }
            let _ = next.push_str(rest);
            cur = next;
        }
        *out = cur;
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub const fn default_delay_ms(&self) -> u32 {
        self.default_delay_ms
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn parse_line<const N: usize>(
        &mut self,
        line: &str,
        out: &mut Vec<DuckyEvent, N>,
    ) -> Result<(), DuckyError> {
        let mut overflow = false;
        self.parse_line_with(line, |ev| {
            if out.push(ev).is_err() {
                overflow = true;
            }
        })?;
        if overflow {
            Err(DuckyError::BufferFull)
        } else {
            Ok(())
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn parse_script<const N: usize>(
        &mut self,
        script: &str,
        out: &mut Vec<DuckyEvent, N>,
    ) -> Result<(), DuckyError> {
        for raw_line in script.lines() {
            self.parse_line(raw_line, out)?;
        }
        Ok(())
    }

    pub fn parse_line_with<F: FnMut(DuckyEvent)>(
        &mut self,
        line: &str,
        mut emit: F,
    ) -> Result<(), DuckyError> {
        let trimmed = line.trim_end_matches('\r').trim_start();
        if trimmed.is_empty() {
            return Ok(());
        }

        let (cmd, arg) = split_command_arg(trimmed);

        if cmd.eq_ignore_ascii_case("REM") || cmd.starts_with("//") {
            return Ok(());
        }

        if cmd.eq_ignore_ascii_case("DEFINE") {
            let (name, val) = split_command_arg(arg.trim());
            if name.is_empty() {
                return Err(DuckyError::UnknownCommand);
            }
            let mut k: String<16> = String::new();
            k.push_str(name).map_err(|_| DuckyError::TextTooLong)?;
            let mut v: String<48> = String::new();
            v.push_str(val.trim()).map_err(|_| DuckyError::TextTooLong)?;
            if let Some(existing) = self.defines.iter_mut().find(|(ek, _)| ek == &k) {
                existing.1 = v;
            } else {
                let _ = self.defines.push((k, v));
            }
            return Ok(());
        }

        let mut expanded: String<160> = String::new();
        self.expand_defines(trimmed, &mut expanded);
        let (cmd, arg) = split_command_arg(expanded.as_str());

        if cmd.eq_ignore_ascii_case("DEFAULT_DELAY") || cmd.eq_ignore_ascii_case("DEFAULTDELAY") {
            let ms = arg.trim().parse::<u32>().map_err(|_| DuckyError::InvalidDelay)?;
            self.default_delay_ms = ms;
            return Ok(());
        }

        if cmd.eq_ignore_ascii_case("DELAY") {
            let ms = arg.trim().parse::<u32>().map_err(|_| DuckyError::InvalidDelay)?;
            let action = LastAction::Delay(ms);
            Self::emit_action(&action, self.layout, self.default_delay_ms, &mut emit);
            self.last_action = Some(action);
            return Ok(());
        }

        if cmd.eq_ignore_ascii_case("STRING_DELAY") || cmd.eq_ignore_ascii_case("STRINGDELAY") {
            let (ms_str, text_arg) = split_command_arg(arg);
            let char_delay_ms = ms_str
                .trim()
                .parse::<u32>()
                .map_err(|_| DuckyError::InvalidDelay)?;
            let mut text = String::new();
            text.push_str(text_arg).map_err(|_| DuckyError::TextTooLong)?;
            let action = LastAction::String {
                text,
                newline: false,
                char_delay_ms,
            };
            Self::emit_action(&action, self.layout, self.default_delay_ms, &mut emit);
            self.last_action = Some(action);
            return Ok(());
        }

        if cmd.eq_ignore_ascii_case("STRING") || cmd.eq_ignore_ascii_case("STRINGLN") {
            let mut text = String::new();
            text.push_str(arg).map_err(|_| DuckyError::TextTooLong)?;
            let action = LastAction::String {
                text,
                newline: cmd.eq_ignore_ascii_case("STRINGLN"),
                char_delay_ms: 0,
            };
            Self::emit_action(&action, self.layout, self.default_delay_ms, &mut emit);
            self.last_action = Some(action);
            return Ok(());
        }

        if cmd.eq_ignore_ascii_case("ALTCODE") || cmd.eq_ignore_ascii_case("ALTCHAR") {
            let digits = arg.trim();
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return Err(DuckyError::UnknownCommand);
            }
            let mut code: String<8> = String::new();
            code.push_str(digits).map_err(|_| DuckyError::TextTooLong)?;
            let action = LastAction::AltCode(code);
            Self::emit_action(&action, self.layout, self.default_delay_ms, &mut emit);
            self.last_action = Some(action);
            return Ok(());
        }

        if cmd.eq_ignore_ascii_case("MOUSE_MOVE") {
            let mut it = arg.split_ascii_whitespace();
            let x = it
                .next()
                .and_then(|v| v.parse::<i16>().ok())
                .ok_or(DuckyError::UnknownCommand)?
                .clamp(-127, 127) as i8;
            let y = it
                .next()
                .and_then(|v| v.parse::<i16>().ok())
                .ok_or(DuckyError::UnknownCommand)?
                .clamp(-127, 127) as i8;
            let wheel = it
                .next()
                .and_then(|v| v.parse::<i16>().ok())
                .unwrap_or(0)
                .clamp(-127, 127) as i8;
            let action = LastAction::MouseMove { x, y, wheel };
            Self::emit_action(&action, self.layout, self.default_delay_ms, &mut emit);
            self.last_action = Some(action);
            return Ok(());
        }

        if cmd.eq_ignore_ascii_case("MOUSE_CLICK") {
            let tok = arg.trim();
            let btn = if tok.is_empty() || tok.eq_ignore_ascii_case("LEFT") {
                MOUSE_BTN_LEFT
            } else if tok.eq_ignore_ascii_case("RIGHT") {
                MOUSE_BTN_RIGHT
            } else if tok.eq_ignore_ascii_case("MIDDLE") || tok.eq_ignore_ascii_case("MID") {
                MOUSE_BTN_MIDDLE
            } else {
                return Err(DuckyError::UnknownCommand);
            };
            let action = LastAction::MouseClick(btn);
            Self::emit_action(&action, self.layout, self.default_delay_ms, &mut emit);
            self.last_action = Some(action);
            return Ok(());
        }

        if let Some(usage) = parse_media_command(cmd) {
            let action = LastAction::Consumer(usage);
            Self::emit_action(&action, self.layout, self.default_delay_ms, &mut emit);
            self.last_action = Some(action);
            return Ok(());
        }

        if cmd.eq_ignore_ascii_case("REPEAT") {
            const MAX_REPEAT_COUNT: usize = 64;
            let count = if arg.trim().is_empty() {
                1
            } else {
                arg.trim()
                    .parse::<usize>()
                    .ok()
                    .filter(|&c| c > 0)
                    .map(|c| c.min(MAX_REPEAT_COUNT))
                    .ok_or(DuckyError::InvalidRepeatCount)?
            };
            let action = self
                .last_action
                .as_ref()
                .ok_or(DuckyError::RepeatWithoutAction)?;
            for _ in 0..count {
                Self::emit_action(action, self.layout, self.default_delay_ms, &mut emit);
            }
            return Ok(());
        }

        let action = Self::parse_combo_line(expanded.as_str())?;
        Self::emit_action(&action, self.layout, self.default_delay_ms, &mut emit);
        self.last_action = Some(action);
        Ok(())
    }

    fn parse_combo_line(line: &str) -> Result<LastAction, DuckyError> {
        let mut modifiers: u8 = 0;
        let mut keys = [0u8; 6];
        let mut key_len = 0usize;

        for word in line.split_ascii_whitespace() {
            for part in word.split('-') {
                if part.is_empty() {
                    continue;
                }
                let (m, k) = named_key_to_hid(part).ok_or(DuckyError::UnknownCommand)?;
                modifiers |= m;
                if k != 0 && key_len < 6 {
                    keys[key_len] = k;
                    key_len += 1;
                }
            }
        }

        if modifiers == 0 && key_len == 0 {
            return Err(DuckyError::UnknownCommand);
        }

        Ok(LastAction::Combo { modifiers, keys })
    }

    fn emit_action<F: FnMut(DuckyEvent)>(
        action: &LastAction,
        layout: KeymapLayout,
        default_delay_ms: u32,
        emit: &mut F,
    ) {
        match action {
            LastAction::Delay(ms) => {
                emit(DuckyEvent::DelayMs(*ms));
                if default_delay_ms > 0 {
                    emit(DuckyEvent::DelayMs(default_delay_ms));
                }
            }
            LastAction::String {
                text,
                newline,
                char_delay_ms,
            } => {
                for ch in text.chars() {
                    if let Some(seq) = keymap::char_to_hid(layout, ch) {
                        match seq {
                            KeySequence::Single(ks) => {
                                emit(DuckyEvent::Report([ks.mods, 0, ks.key, 0, 0, 0, 0, 0]));
                                emit(DuckyEvent::Report(RELEASE_REPORT));
                            }
                            KeySequence::DeadKey(k1, k2) => {
                                emit(DuckyEvent::Report([k1.mods, 0, k1.key, 0, 0, 0, 0, 0]));
                                emit(DuckyEvent::Report(RELEASE_REPORT));
                                emit(DuckyEvent::Report([k2.mods, 0, k2.key, 0, 0, 0, 0, 0]));
                                emit(DuckyEvent::Report(RELEASE_REPORT));
                            }
                        }
                        if *char_delay_ms > 0 {
                            emit(DuckyEvent::DelayMs(*char_delay_ms));
                        }
                    }
                }
                if *newline {
                    emit(DuckyEvent::Report([0, 0, KEY_ENTER, 0, 0, 0, 0, 0]));
                    emit(DuckyEvent::Report(RELEASE_REPORT));
                }
                if default_delay_ms > 0 {
                    emit(DuckyEvent::DelayMs(default_delay_ms));
                }
            }
            LastAction::AltCode(digits) => {
                // Hold LALT, tap each numeric keypad digit, then release LALT.
                emit(DuckyEvent::Report([MOD_LALT, 0, 0, 0, 0, 0, 0, 0]));
                for &b in digits.as_bytes() {
                    if let Some(kp) = digit_to_keypad_hid(b) {
                        emit(DuckyEvent::Report([MOD_LALT, 0, kp, 0, 0, 0, 0, 0]));
                        emit(DuckyEvent::Report([MOD_LALT, 0, 0, 0, 0, 0, 0, 0]));
                    }
                }
                emit(DuckyEvent::Report(RELEASE_REPORT));
                if default_delay_ms > 0 {
                    emit(DuckyEvent::DelayMs(default_delay_ms));
                }
            }
            LastAction::Combo { modifiers, keys } => {
                let mut report = [0u8; 8];
                report[0] = *modifiers;
                report[2..8].copy_from_slice(keys);
                emit(DuckyEvent::Report(report));
                emit(DuckyEvent::Report(RELEASE_REPORT));
                if default_delay_ms > 0 {
                    emit(DuckyEvent::DelayMs(default_delay_ms));
                }
            }
            LastAction::MouseMove { x, y, wheel } => {
                emit(DuckyEvent::Mouse(HidMouseReport {
                    buttons: 0,
                    x: *x,
                    y: *y,
                    wheel: *wheel,
                }));
                if default_delay_ms > 0 {
                    emit(DuckyEvent::DelayMs(default_delay_ms));
                }
            }
            LastAction::MouseClick(btn) => {
                emit(DuckyEvent::Mouse(HidMouseReport {
                    buttons: *btn,
                    x: 0,
                    y: 0,
                    wheel: 0,
                }));
                emit(DuckyEvent::Mouse(HidMouseReport::RELEASE));
                if default_delay_ms > 0 {
                    emit(DuckyEvent::DelayMs(default_delay_ms));
                }
            }
            LastAction::Consumer(usage) => {
                emit(DuckyEvent::Consumer(HidConsumerReport { usage: *usage }));
                emit(DuckyEvent::Consumer(HidConsumerReport::RELEASE));
                if default_delay_ms > 0 {
                    emit(DuckyEvent::DelayMs(default_delay_ms));
                }
            }
        }
    }
}

fn parse_media_command(cmd: &str) -> Option<u16> {
    if cmd.eq_ignore_ascii_case("MEDIA_PLAY") || cmd.eq_ignore_ascii_case("MEDIA_PLAY_PAUSE") {
        Some(CONSUMER_PLAY_PAUSE)
    } else if cmd.eq_ignore_ascii_case("MEDIA_VOL_UP") {
        Some(CONSUMER_VOL_UP)
    } else if cmd.eq_ignore_ascii_case("MEDIA_VOL_DOWN") {
        Some(CONSUMER_VOL_DOWN)
    } else if cmd.eq_ignore_ascii_case("MEDIA_MUTE") {
        Some(CONSUMER_MUTE)
    } else if cmd.eq_ignore_ascii_case("MEDIA_NEXT") {
        Some(CONSUMER_NEXT_TRACK)
    } else if cmd.eq_ignore_ascii_case("MEDIA_PREV") {
        Some(CONSUMER_PREV_TRACK)
    } else {
        None
    }
}

fn split_command_arg(line: &str) -> (&str, &str) {
    match line.find(|c: char| c.is_ascii_whitespace()) {
        Some(idx) => {
            let cmd = &line[..idx];
            let rest = &line[idx + 1..];
            (cmd, rest)
        }
        None => (line, ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ducky_script_parses_string_gui_delay_and_repeat() {
        let script = "\
REM Open terminal and type command
DEFAULT_DELAY 10
GUI r
DELAY 250
STRING cmd
ENTER
REPEAT 2
";
        let mut parser = DuckyParser::new();
        assert_eq!(parser.default_delay_ms(), 0);
        let mut events: Vec<DuckyEvent, 64> = Vec::new();
        parser.parse_script(script, &mut events).unwrap();

        let expected = [
            // GUI r -> Left GUI (0x08) + 'r' (0x15), release, default delay 10
            DuckyEvent::Report([MOD_LGUI, 0, 0x15, 0, 0, 0, 0, 0]),
            DuckyEvent::Report(RELEASE_REPORT),
            DuckyEvent::DelayMs(10),
            // DELAY 250 + default delay 10
            DuckyEvent::DelayMs(250),
            DuckyEvent::DelayMs(10),
            // STRING cmd -> c (0x06), m (0x10), d (0x07)
            DuckyEvent::Report([0, 0, 0x06, 0, 0, 0, 0, 0]),
            DuckyEvent::Report(RELEASE_REPORT),
            DuckyEvent::Report([0, 0, 0x10, 0, 0, 0, 0, 0]),
            DuckyEvent::Report(RELEASE_REPORT),
            DuckyEvent::Report([0, 0, 0x07, 0, 0, 0, 0, 0]),
            DuckyEvent::Report(RELEASE_REPORT),
            DuckyEvent::DelayMs(10),
            // ENTER
            DuckyEvent::Report([0, 0, KEY_ENTER, 0, 0, 0, 0, 0]),
            DuckyEvent::Report(RELEASE_REPORT),
            DuckyEvent::DelayMs(10),
            // REPEAT 2 (replays ENTER twice)
            DuckyEvent::Report([0, 0, KEY_ENTER, 0, 0, 0, 0, 0]),
            DuckyEvent::Report(RELEASE_REPORT),
            DuckyEvent::DelayMs(10),
            DuckyEvent::Report([0, 0, KEY_ENTER, 0, 0, 0, 0, 0]),
            DuckyEvent::Report(RELEASE_REPORT),
            DuckyEvent::DelayMs(10),
        ];

        assert_eq!(events.as_slice(), &expected);
    }

    #[test]
    fn ducky_script_supports_combos_function_keys_and_stringln() {
        let script = "\
CTRL-ALT DELETE
F11
STRINGLN A1!
";
        let mut parser = DuckyParser::new();
        assert_eq!(parser.default_delay_ms(), 0);
        let mut events: Vec<DuckyEvent, 64> = Vec::new();
        parser.parse_script(script, &mut events).unwrap();

        let expected = [
            // CTRL-ALT DELETE
            DuckyEvent::Report([MOD_LCTRL | MOD_LALT, 0, KEY_DELETE, 0, 0, 0, 0, 0]),
            DuckyEvent::Report(RELEASE_REPORT),
            // F11 = 0x3A + 10 = 0x44
            DuckyEvent::Report([0, 0, 0x44, 0, 0, 0, 0, 0]),
            DuckyEvent::Report(RELEASE_REPORT),
            // STRINGLN A1!
            DuckyEvent::Report([MOD_LSHIFT, 0, 0x04, 0, 0, 0, 0, 0]),
            DuckyEvent::Report(RELEASE_REPORT),
            DuckyEvent::Report([0, 0, 0x1E, 0, 0, 0, 0, 0]),
            DuckyEvent::Report(RELEASE_REPORT),
            DuckyEvent::Report([MOD_LSHIFT, 0, 0x1E, 0, 0, 0, 0, 0]),
            DuckyEvent::Report(RELEASE_REPORT),
            DuckyEvent::Report([0, 0, KEY_ENTER, 0, 0, 0, 0, 0]),
            DuckyEvent::Report(RELEASE_REPORT),
        ];

        assert_eq!(events.as_slice(), &expected);
    }

    #[test]
    fn ducky_repeat_is_capped() {
        let mut parser = DuckyParser::new();
        let mut count = 0usize;
        parser.parse_line_with("ENTER", |_| {}).unwrap();
        parser
            .parse_line_with("REPEAT 10000", |_| {
                count += 1;
            })
            .unwrap();
        // Each ENTER emits press + release (2 events), capped at 64 repeats = 128 events.
        assert_eq!(count, 128);
    }

    #[test]
    fn ducky_supports_define_string_delay_altcode_and_f13_f24() {
        let script = "\
DEFINE #WAIT 25
DEFINE #MSG Hi
STRING_DELAY #WAIT #MSG
ALTCODE 65
F13
F24
";
        let mut parser = DuckyParser::new();
        let mut events: Vec<DuckyEvent, 64> = Vec::new();
        parser.parse_script(script, &mut events).unwrap();

        let expected = [
            // STRING_DELAY 25 Hi
            DuckyEvent::Report([MOD_LSHIFT, 0, 0x0B, 0, 0, 0, 0, 0]), // 'H'
            DuckyEvent::Report(RELEASE_REPORT),
            DuckyEvent::DelayMs(25),
            DuckyEvent::Report([0, 0, 0x0C, 0, 0, 0, 0, 0]), // 'i'
            DuckyEvent::Report(RELEASE_REPORT),
            DuckyEvent::DelayMs(25),
            // ALTCODE 65 -> LALT + KP6 + KP5 + release
            DuckyEvent::Report([MOD_LALT, 0, 0, 0, 0, 0, 0, 0]),
            DuckyEvent::Report([MOD_LALT, 0, KEY_KP_1 + 5, 0, 0, 0, 0, 0]),
            DuckyEvent::Report([MOD_LALT, 0, 0, 0, 0, 0, 0, 0]),
            DuckyEvent::Report([MOD_LALT, 0, KEY_KP_1 + 4, 0, 0, 0, 0, 0]),
            DuckyEvent::Report([MOD_LALT, 0, 0, 0, 0, 0, 0, 0]),
            DuckyEvent::Report(RELEASE_REPORT),
            // F13 (0x68), F24 (0x73)
            DuckyEvent::Report([0, 0, KEY_F13, 0, 0, 0, 0, 0]),
            DuckyEvent::Report(RELEASE_REPORT),
            DuckyEvent::Report([0, 0, KEY_F13 + 11, 0, 0, 0, 0, 0]),
            DuckyEvent::Report(RELEASE_REPORT),
        ];
        assert_eq!(events.as_slice(), &expected);
    }

    #[test]
    fn ducky_mouse_consumer_and_wire_serialization() {
        let script = "\
MOUSE_MOVE 20 -15 2
MOUSE_CLICK RIGHT
MEDIA_PLAY
MEDIA_VOL_UP
MEDIA_VOL_DOWN
";
        let mut parser = DuckyParser::new();
        let mut events: Vec<DuckyEvent, 32> = Vec::new();
        parser.parse_script(script, &mut events).unwrap();

        let expected = [
            DuckyEvent::Mouse(HidMouseReport {
                buttons: 0,
                x: 20,
                y: -15,
                wheel: 2,
            }),
            DuckyEvent::Mouse(HidMouseReport {
                buttons: MOUSE_BTN_RIGHT,
                x: 0,
                y: 0,
                wheel: 0,
            }),
            DuckyEvent::Mouse(HidMouseReport::RELEASE),
            DuckyEvent::Consumer(HidConsumerReport {
                usage: CONSUMER_PLAY_PAUSE,
            }),
            DuckyEvent::Consumer(HidConsumerReport::RELEASE),
            DuckyEvent::Consumer(HidConsumerReport {
                usage: CONSUMER_VOL_UP,
            }),
            DuckyEvent::Consumer(HidConsumerReport::RELEASE),
            DuckyEvent::Consumer(HidConsumerReport {
                usage: CONSUMER_VOL_DOWN,
            }),
            DuckyEvent::Consumer(HidConsumerReport::RELEASE),
        ];
        assert_eq!(events.as_slice(), &expected);

        assert_eq!(
            HidMouseReport {
                buttons: MOUSE_BTN_LEFT,
                x: -10,
                y: 12,
                wheel: -1,
            }
            .to_wire(),
            [REPORT_ID_MOUSE, 0x01, 0xF6, 0x0C, 0xFF]
        );
        assert_eq!(
            HidConsumerReport {
                usage: CONSUMER_VOL_UP
            }
            .to_wire(),
            [REPORT_ID_CONSUMER, 0xE9, 0x00]
        );
        assert_eq!(
            keyboard_report_to_wire(&[MOD_LSHIFT, 0, 0x04, 0, 0, 0, 0, 0]),
            [REPORT_ID_KEYBOARD, MOD_LSHIFT, 0, 0x04, 0, 0, 0, 0, 0]
        );
    }

    #[test]
    fn ducky_parser_uses_active_international_keymap() {
        let mut tr = DuckyParser::with_layout(KeymapLayout::Tr);
        let mut evs: Vec<DuckyEvent, 32> = Vec::new();
        tr.parse_line("STRING @ş^", &mut evs).unwrap();
        assert_eq!(
            evs.as_slice(),
            &[
                // '@' -> AltGr + Q (0x14)
                DuckyEvent::Report([keymap::MOD_RALT, 0, 0x14, 0, 0, 0, 0, 0]),
                DuckyEvent::Report(RELEASE_REPORT),
                // 'ş' -> 0x33
                DuckyEvent::Report([0, 0, 0x33, 0, 0, 0, 0, 0]),
                DuckyEvent::Report(RELEASE_REPORT),
                // '^' -> dead key Shift+3 (0x20) + Space (0x2C)
                DuckyEvent::Report([MOD_LSHIFT, 0, 0x20, 0, 0, 0, 0, 0]),
                DuckyEvent::Report(RELEASE_REPORT),
                DuckyEvent::Report([0, 0, KEY_SPACE, 0, 0, 0, 0, 0]),
                DuckyEvent::Report(RELEASE_REPORT),
            ]
        );
    }
}
