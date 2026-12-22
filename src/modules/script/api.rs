//! Bruce-compatible script runtime values, LCD canvas staging, safe path guards, and `ScriptHost` trait.

use crate::storage::{flipper_fs::is_safe_sd_path, sd_browser::is_valid_fat_name};
use core::fmt::Write;
use heapless::{Deque, String, Vec};

pub const MAX_SCRIPT_SOURCE_BYTES: usize = 4096;
pub const MAX_CONSOLE_LINES: usize = 8;
pub const MAX_DRAW_OPS: usize = 16;

/// `.bss`-staged script source buffer (`4 KiB`).
pub struct ScriptSourceBuf {
    pub name: String<32>,
    pub len: usize,
    pub data: [u8; MAX_SCRIPT_SOURCE_BYTES],
}

impl ScriptSourceBuf {
    pub fn empty() -> Self {
        Self {
            name: String::new(),
            len: 0,
            data: [0u8; MAX_SCRIPT_SOURCE_BYTES],
        }
    }

    /// Initializes a `ScriptSourceBuf` directly in `.bss` without constructing a 4.1 KiB
    /// temporary on Core 1's stack.
    #[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
    pub fn init_in_place(slot: &mut core::mem::MaybeUninit<Self>) -> &mut Self {
        let ptr = slot.as_mut_ptr();
        // SAFETY: Every field of `ScriptSourceBuf` is initialized before `assume_init_mut()`.
        unsafe {
            core::ptr::addr_of_mut!((*ptr).name).write(String::new());
            core::ptr::addr_of_mut!((*ptr).len).write(0);
            core::ptr::write_bytes(core::ptr::addr_of_mut!((*ptr).data), 0, 1);
            slot.assume_init_mut()
        }
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.data[..self.len.min(MAX_SCRIPT_SOURCE_BYTES)]).unwrap_or("")
    }

    pub fn set_from_str(&mut self, name: &str, src: &str) {
        self.name.clear();
        for ch in name.chars().take(32) {
            let _ = self.name.push(ch);
        }
        let bytes = src.as_bytes();
        let n = bytes.len().min(MAX_SCRIPT_SOURCE_BYTES);
        self.data[..n].copy_from_slice(&bytes[..n]);
        self.len = n;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScriptVal {
    Int(i32),
    Bool(bool),
    Str(String<64>),
    Null,
}

impl ScriptVal {
    pub fn as_bool(&self) -> bool {
        match self {
            Self::Bool(b) => *b,
            Self::Int(n) => *n != 0,
            Self::Str(s) => !s.is_empty(),
            Self::Null => false,
        }
    }

    pub fn as_i32(&self) -> i32 {
        match self {
            Self::Int(n) => *n,
            Self::Bool(b) => *b as i32,
            Self::Str(s) => s.trim().parse::<i32>().unwrap_or(0),
            Self::Null => 0,
        }
    }

    pub fn to_str64(&self) -> String<64> {
        let mut out: String<64> = String::new();
        match self {
            Self::Int(n) => {
                let _ = write!(out, "{}", n);
            }
            Self::Bool(b) => {
                let _ = out.push_str(if *b { "true" } else { "false" });
            }
            Self::Str(s) => {
                let _ = out.push_str(s.as_str());
            }
            Self::Null => {
                let _ = out.push_str("null");
            }
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptInput {
    None,
    Left,
    Right,
    Select,
    Back,
}

impl ScriptInput {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Left => "LEFT",
            Self::Right => "RIGHT",
            Self::Select => "SELECT",
            Self::Back => "BACK",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScriptDrawOp {
    Text { x: i16, y: i16, text: String<36> },
    Rect { x: i16, y: i16, w: u16, h: u16 },
}

#[derive(Clone, Debug)]
pub struct ScriptCanvas {
    pub script_name: String<32>,
    pub running: bool,
    pub status_msg: String<40>,
    pub console: Deque<String<44>, MAX_CONSOLE_LINES>,
    pub draw_ops: Vec<ScriptDrawOp, MAX_DRAW_OPS>,
}

impl ScriptCanvas {
    pub fn empty() -> Self {
        Self {
            script_name: String::new(),
            running: false,
            status_msg: String::new(),
            console: Deque::new(),
            draw_ops: Vec::new(),
        }
    }

    pub fn reset(&mut self, name: &str) {
        self.script_name.clear();
        for ch in name.chars().take(32) {
            let _ = self.script_name.push(ch);
        }
        self.running = true;
        self.status_msg.clear();
        let _ = self.status_msg.push_str("RUNNING");
        self.console.clear();
        self.draw_ops.clear();
    }

    pub fn push_console(&mut self, msg: &str) {
        if self.console.is_full() {
            let _ = self.console.pop_front();
        }
        let mut line: String<44> = String::new();
        for ch in msg.chars().take(44) {
            if ch != '\r' && ch != '\n' {
                let _ = line.push(ch);
            }
        }
        let _ = self.console.push_back(line);
    }
}

/// Strictly confines script storage paths to `/ether/...` with valid FAT 8.3 filenames.
/// Returns `(dir_path, filename)`.
pub fn split_ether_storage_path(path: &str) -> Option<(&str, &str)> {
    let trimmed = path.trim();
    if !trimmed.starts_with("/ether/") || !is_safe_sd_path(trimmed) {
        return None;
    }
    let slash = trimmed.rfind('/')?;
    let dir = &trimmed[..slash];
    let file = &trimmed[slash + 1..];
    if dir.is_empty() || !dir.starts_with("/ether") || !is_valid_fat_name(file) {
        return None;
    }
    Some((dir, file))
}

/// Parses `"AA:BB:CC:DD:EE:FF"` or `"AABBCCDDEEFF"` into a 6-byte BSSID.
pub fn parse_bssid_str(s: &str) -> Option<[u8; 6]> {
    let mut out = [0u8; 6];
    let mut nibbles = 0usize;
    let mut cur = 0u8;
    for ch in s.chars() {
        if ch == ':' || ch == '-' || ch == ' ' {
            continue;
        }
        let d = ch.to_digit(16)? as u8;
        if nibbles.is_multiple_of(2) {
            cur = d << 4;
        } else {
            let idx = nibbles / 2;
            if idx >= 6 {
                return None;
            }
            out[idx] = cur | d;
        }
        nibbles += 1;
    }
    if nibbles == 12 { Some(out) } else { None }
}

/// Parses hex UID string (`"04A1B2C3"` or `"04:A1:B2:C3"`) into up to 10 bytes.
pub fn parse_hex_uid(s: &str) -> Vec<u8, 10> {
    let mut out: Vec<u8, 10> = Vec::new();
    let mut hi: Option<u8> = None;
    for ch in s.chars() {
        if let Some(d) = ch.to_digit(16) {
            if let Some(h) = hi.take() {
                let _ = out.push((h << 4) | (d as u8));
            } else {
                hi = Some(d as u8);
            }
        }
    }
    out
}

/// Built-in demo `.bjs` scripts available directly from the Scripts menu.
pub const BUILTIN_SCRIPTS: &[(&str, &str)] = &[
    (
        "LED_RAINBOW.BJS",
        "// Built-in RGB Ring Demo\nprintln(\"RGB Ring Cycle\");\nfor (let i = 0; i < 3; i++) {\n  led.set(220, 30, 0);\n  delay(250);\n  led.set(0, 220, 60);\n  delay(250);\n  led.set(0, 120, 255);\n  delay(250);\n}\nled.off();\nprintln(\"Done!\");\n",
    ),
    (
        "IR_TV_POWER.BJS",
        "// Send Samsung + LG Power\nprintln(\"IR Power Burst\");\nir.tx(\"Samsung32\", 0x07, 0x02);\ndelay(150);\nir.tx(\"NEC\", 0x04, 0x08);\nprintln(\"Sent 2 IR frames\");\n",
    ),
    (
        "DISPLAY_DEMO.BJS",
        "// Canvas Draw + Input Demo\ndisplay.clear();\ndisplay.rect(10, 32, 300, 96);\ndisplay.text(24, 58, \"ETHER-RS SCRIPT VM\");\ndisplay.text(24, 82, \"Press SEL or BACK...\");\nlet k = input.wait();\ndisplay.text(24, 106, \"Key: \" + k);\ndelay(600);\n",
    ),
];

/// Host abstraction implemented by both the on-device Embassy bridge and host unit-test mocks.
#[allow(async_fn_in_trait)]
pub trait ScriptHost {
    async fn delay_ms(&mut self, ms: u32);
    async fn print(&mut self, msg: &str, newline: bool);
    async fn display_clear(&mut self);
    async fn display_text(&mut self, x: i16, y: i16, text: &str);
    async fn display_rect(&mut self, x: i16, y: i16, w: u16, h: u16);
    async fn input_read(&mut self) -> ScriptInput;
    async fn input_wait(&mut self) -> ScriptInput;
    async fn led_set(&mut self, r: u8, g: u8, b: u8);
    async fn led_off(&mut self);
    async fn wifi_deauth(&mut self, bssid: [u8; 6], ch: u8, ms: u32);
    async fn wifi_beacon_spam(&mut self, ms: u32);
    async fn wifi_scan(&mut self) -> i32;
    async fn subghz_tx(&mut self, freq_mhz: i32, proto: &str, code: u64, bits: u8);
    async fn ir_tx(&mut self, proto: &str, addr: u16, cmd: u8);
    async fn nfc_emulate(&mut self, uid: &[u8]);
    async fn badusb_string(&mut self, text: &str);
    async fn badusb_key(&mut self, key: &str);
    async fn storage_read(&mut self, path: &str) -> String<64>;
    async fn storage_write(&mut self, path: &str, data: &str) -> bool;
    async fn audio_tone(&mut self, freq_hz: u16, ms: u32);
    async fn audio_rtttl(&mut self, rtttl: &str);
    fn check_abort(&mut self) -> bool;
    async fn yield_step(&mut self);
}
