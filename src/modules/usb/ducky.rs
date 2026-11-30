use heapless::{String, Vec};

pub type HidKeyboardReport = [u8; 8];

pub const RELEASE_REPORT: HidKeyboardReport = [0; 8];

#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const BOOT_KEYBOARD_REPORT_DESCRIPTOR: &[u8] = &[
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x06, // Usage (Keyboard)
    0xA1, 0x01, // Collection (Application)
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
    0x25, 0x73, //   Logical Maximum (115, includes F13..F24)
    0x05, 0x07, //   Usage Page (Key Codes)
    0x19, 0x00, //   Usage Minimum (0)
    0x29, 0x73, //   Usage Maximum (115, includes F13..F24)
    0x81, 0x00, //   Input (Data, Array) - 6 keycodes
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
}

pub fn ascii_to_hid(byte: u8) -> Option<(u8, u8)> {
    match byte {
        b'a'..=b'z' => Some((0, 0x04 + (byte - b'a'))),
        b'A'..=b'Z' => Some((MOD_LSHIFT, 0x04 + (byte - b'A'))),
        b'1'..=b'9' => Some((0, 0x1E + (byte - b'1'))),
        b'0' => Some((0, 0x27)),
        b'\n' => Some((0, KEY_ENTER)),
        b'\t' => Some((0, KEY_TAB)),
        b' ' => Some((0, KEY_SPACE)),
        b'!' => Some((MOD_LSHIFT, 0x1E)),
        b'@' => Some((MOD_LSHIFT, 0x1F)),
        b'#' => Some((MOD_LSHIFT, 0x20)),
        b'$' => Some((MOD_LSHIFT, 0x21)),
        b'%' => Some((MOD_LSHIFT, 0x22)),
        b'^' => Some((MOD_LSHIFT, 0x23)),
        b'&' => Some((MOD_LSHIFT, 0x24)),
        b'*' => Some((MOD_LSHIFT, 0x25)),
        b'(' => Some((MOD_LSHIFT, 0x26)),
        b')' => Some((MOD_LSHIFT, 0x27)),
        b'-' => Some((0, 0x2D)),
        b'_' => Some((MOD_LSHIFT, 0x2D)),
        b'=' => Some((0, 0x2E)),
        b'+' => Some((MOD_LSHIFT, 0x2E)),
        b'[' => Some((0, 0x2F)),
        b'{' => Some((MOD_LSHIFT, 0x2F)),
        b']' => Some((0, 0x30)),
        b'}' => Some((MOD_LSHIFT, 0x30)),
        b'\\' => Some((0, 0x31)),
        b'|' => Some((MOD_LSHIFT, 0x31)),
        b';' => Some((0, 0x33)),
        b':' => Some((MOD_LSHIFT, 0x33)),
        b'\'' => Some((0, 0x34)),
        b'"' => Some((MOD_LSHIFT, 0x34)),
        b'`' => Some((0, 0x35)),
        b'~' => Some((MOD_LSHIFT, 0x35)),
        b',' => Some((0, 0x36)),
        b'<' => Some((MOD_LSHIFT, 0x36)),
        b'.' => Some((0, 0x37)),
        b'>' => Some((MOD_LSHIFT, 0x37)),
        b'/' => Some((0, 0x38)),
        b'?' => Some((MOD_LSHIFT, 0x38)),
        _ => None,
    }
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
        Self {
            default_delay_ms: 0,
            last_action: None,
            defines: Vec::new(),
        }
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
            Self::emit_action(&action, self.default_delay_ms, &mut emit);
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
            Self::emit_action(&action, self.default_delay_ms, &mut emit);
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
            Self::emit_action(&action, self.default_delay_ms, &mut emit);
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
            Self::emit_action(&action, self.default_delay_ms, &mut emit);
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
                Self::emit_action(action, self.default_delay_ms, &mut emit);
            }
            return Ok(());
        }

        let action = Self::parse_combo_line(expanded.as_str())?;
        Self::emit_action(&action, self.default_delay_ms, &mut emit);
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
                for &b in text.as_bytes() {
                    if let Some((mods, key)) = ascii_to_hid(b) {
                        emit(DuckyEvent::Report([mods, 0, key, 0, 0, 0, 0, 0]));
                        emit(DuckyEvent::Report(RELEASE_REPORT));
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
        }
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
}
