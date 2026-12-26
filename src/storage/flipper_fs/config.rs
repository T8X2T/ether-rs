use crate::hal::{
    display::{DisplayBrightness, ScreenRotation},
    led::{LedBrightness, LedColor},
};
use crate::modules::ir::types::IrPinMode;
use core::fmt::Write;
use heapless::String;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeymapLayout {
    Us,
    Tr,
    De,
    Uk,
}

impl KeymapLayout {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Us => "US",
            Self::Tr => "TR",
            Self::De => "DE",
            Self::Uk => "UK",
        }
    }

    pub fn from_label(s: &str) -> Option<Self> {
        let t = s.trim();
        if t.eq_ignore_ascii_case("US") {
            Some(Self::Us)
        } else if t.eq_ignore_ascii_case("TR") {
            Some(Self::Tr)
        } else if t.eq_ignore_ascii_case("DE") {
            Some(Self::De)
        } else if t.eq_ignore_ascii_case("UK") {
            Some(Self::Uk)
        } else {
            None
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Us => Self::Tr,
            Self::Tr => Self::De,
            Self::De => Self::Uk,
            Self::Uk => Self::Us,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootApp {
    Menu,
    WifiScan,
    SubGhz,
    Nfc,
    Ble,
    Ir,
}

impl BootApp {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Menu => "Menu",
            Self::WifiScan => "WifiScan",
            Self::SubGhz => "SubGhz",
            Self::Nfc => "Nfc",
            Self::Ble => "Ble",
            Self::Ir => "Ir",
        }
    }

    pub fn from_label(s: &str) -> Option<Self> {
        let t = s.trim();
        if t.eq_ignore_ascii_case("Menu") {
            Some(Self::Menu)
        } else if t.eq_ignore_ascii_case("WifiScan") {
            Some(Self::WifiScan)
        } else if t.eq_ignore_ascii_case("SubGhz") {
            Some(Self::SubGhz)
        } else if t.eq_ignore_ascii_case("Nfc") {
            Some(Self::Nfc)
        } else if t.eq_ignore_ascii_case("Ble") {
            Some(Self::Ble)
        } else if t.eq_ignore_ascii_case("Ir") {
            Some(Self::Ir)
        } else {
            None
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Menu => Self::WifiScan,
            Self::WifiScan => Self::SubGhz,
            Self::SubGhz => Self::Nfc,
            Self::Nfc => Self::Ble,
            Self::Ble => Self::Ir,
            Self::Ir => Self::Menu,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiTheme {
    DarkAmber,
    MatrixGreen,
    CyberCyan,
    ClassicMono,
}

pub type Rgb565Triplet = (u8, u8, u8);
pub type ThemePaletteRgb565 = (Rgb565Triplet, Rgb565Triplet, Rgb565Triplet);

impl UiTheme {
    pub const fn label(self) -> &'static str {
        match self {
            Self::DarkAmber => "DarkAmber",
            Self::MatrixGreen => "MatrixGreen",
            Self::CyberCyan => "CyberCyan",
            Self::ClassicMono => "ClassicMono",
        }
    }

    pub fn from_label(s: &str) -> Option<Self> {
        let t = s.trim();
        if t.eq_ignore_ascii_case("DarkAmber") {
            Some(Self::DarkAmber)
        } else if t.eq_ignore_ascii_case("MatrixGreen") {
            Some(Self::MatrixGreen)
        } else if t.eq_ignore_ascii_case("CyberCyan") {
            Some(Self::CyberCyan)
        } else if t.eq_ignore_ascii_case("ClassicMono") {
            Some(Self::ClassicMono)
        } else {
            None
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::CyberCyan => Self::MatrixGreen,
            Self::MatrixGreen => Self::DarkAmber,
            Self::DarkAmber => Self::ClassicMono,
            Self::ClassicMono => Self::CyberCyan,
        }
    }

    /// Returns `(primary_rgb565, dim_rgb565, accent_rgb565)` as `(r5, g6, b5)` tuples.
    pub const fn palette_rgb565(self) -> ThemePaletteRgb565 {
        match self {
            Self::CyberCyan => ((0x0F, 0x3E, 0x1F), (0x04, 0x12, 0x0C), (0x1F, 0x3F, 0x00)),
            Self::MatrixGreen => ((0x04, 0x3F, 0x06), (0x02, 0x12, 0x02), (0x16, 0x3F, 0x16)),
            Self::DarkAmber => ((0x1F, 0x2B, 0x00), (0x0C, 0x0E, 0x00), (0x1F, 0x38, 0x10)),
            Self::ClassicMono => ((0x1F, 0x3F, 0x1F), (0x08, 0x10, 0x08), (0x14, 0x2C, 0x1F)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenTimeout {
    Sec15,
    Sec30,
    Sec60,
    Never,
}

impl ScreenTimeout {
    pub const fn secs(self) -> u16 {
        match self {
            Self::Sec15 => 15,
            Self::Sec30 => 30,
            Self::Sec60 => 60,
            Self::Never => 0,
        }
    }

    pub const fn from_secs(s: u16) -> Option<Self> {
        match s {
            15 => Some(Self::Sec15),
            30 => Some(Self::Sec30),
            60 => Some(Self::Sec60),
            0 => Some(Self::Never),
            _ => None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Sec15 => "15s",
            Self::Sec30 => "30s",
            Self::Sec60 => "60s",
            Self::Never => "Never",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Sec15 => Self::Sec30,
            Self::Sec30 => Self::Sec60,
            Self::Sec60 => Self::Never,
            Self::Never => Self::Sec15,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct WifiStaProfile {
    pub ssid: String<32>,
    pub pass: String<64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FavoriteTool {
    TvBGone,
    FreqAnalyzer,
    WifiScan,
    NfcRead,
    PowerDiag,
    BleRadar,
    PowerOff,
}

impl FavoriteTool {
    pub const fn label(self) -> &'static str {
        match self {
            Self::TvBGone => "TV-B-Gone",
            Self::FreqAnalyzer => "Freq Analyzer",
            Self::WifiScan => "Wi-Fi Scan",
            Self::NfcRead => "NFC Read",
            Self::PowerDiag => "Power Diagnostics",
            Self::BleRadar => "Tracker Radar",
            Self::PowerOff => "Power Off",
        }
    }

    pub const fn cfg_key(self) -> &'static str {
        match self {
            Self::TvBGone => "tvbgone",
            Self::FreqAnalyzer => "freq_analyzer",
            Self::WifiScan => "wifi_scan",
            Self::NfcRead => "nfc_read",
            Self::PowerDiag => "power_diag",
            Self::BleRadar => "ble_radar",
            Self::PowerOff => "power_off",
        }
    }

    pub fn from_cfg_key(s: &str) -> Option<Self> {
        if s.eq_ignore_ascii_case("tvbgone") {
            Some(Self::TvBGone)
        } else if s.eq_ignore_ascii_case("freq_analyzer") {
            Some(Self::FreqAnalyzer)
        } else if s.eq_ignore_ascii_case("wifi_scan") {
            Some(Self::WifiScan)
        } else if s.eq_ignore_ascii_case("nfc_read") {
            Some(Self::NfcRead)
        } else if s.eq_ignore_ascii_case("power_diag") {
            Some(Self::PowerDiag)
        } else if s.eq_ignore_ascii_case("ble_radar") {
            Some(Self::BleRadar)
        } else if s.eq_ignore_ascii_case("power_off") {
            Some(Self::PowerOff)
        } else {
            None
        }
    }
}

pub const DEFAULT_FAVORITES: [FavoriteTool; 5] = [
    FavoriteTool::TvBGone,
    FavoriteTool::FreqAnalyzer,
    FavoriteTool::WifiScan,
    FavoriteTool::NfcRead,
    FavoriteTool::PowerDiag,
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceConfig {
    pub display_brightness: DisplayBrightness,
    pub led_color: LedColor,
    pub led_brightness: LedBrightness,
    /// Default RF frequency in 10 kHz units (e.g., `43392` = `433.92 MHz`).
    pub rf_freq_mhz_x100: u32,
    pub wifi_hop_all: bool,
    pub wifi_sta_ssid: String<32>,
    pub wifi_sta_pass: String<64>,
    pub wifi_sta_profiles: [WifiStaProfile; 2],
    pub keymap: KeymapLayout,
    pub volume: u8,
    pub boot_app: BootApp,
    pub theme: UiTheme,
    pub rotation: ScreenRotation,
    pub screen_timeout_s: ScreenTimeout,
    pub ir_pin_mode: IrPinMode,
    pub favorites: [FavoriteTool; 5],
}

impl Default for DeviceConfig {
    fn default() -> Self {
        Self {
            display_brightness: DisplayBrightness::Pct80,
            led_color: LedColor::Teal,
            led_brightness: LedBrightness::Pct25,
            rf_freq_mhz_x100: 43392,
            wifi_hop_all: false,
            wifi_sta_ssid: String::new(),
            wifi_sta_pass: String::new(),
            wifi_sta_profiles: [WifiStaProfile::default(), WifiStaProfile::default()],
            keymap: KeymapLayout::Us,
            volume: 70,
            boot_app: BootApp::Menu,
            theme: UiTheme::CyberCyan,
            rotation: ScreenRotation::Deg0,
            screen_timeout_s: ScreenTimeout::Sec60,
            ir_pin_mode: IrPinMode::Onboard,
            favorites: DEFAULT_FAVORITES,
        }
    }
}

fn sanitize_cfg_str<const N: usize>(val: &str, out: &mut String<N>) {
    out.clear();
    for ch in val.chars() {
        if ch == '\r' || ch == '\n' || ch.is_control() {
            continue;
        }
        if out.len() + ch.len_utf8() > N {
            break;
        }
        let _ = out.push(ch);
    }
}

pub fn format_config_text(cfg: &DeviceConfig) -> String<768> {
    let mut out: String<768> = String::new();
    let _ = writeln!(out, "display_brightness={}", cfg.display_brightness.pct());
    let _ = writeln!(out, "led_color={}", cfg.led_color.label());
    let _ = writeln!(out, "led_brightness={}", cfg.led_brightness.pct());
    let _ = writeln!(out, "rf_freq_x100={}", cfg.rf_freq_mhz_x100);
    let _ = writeln!(out, "wifi_hop_all={}", if cfg.wifi_hop_all { 1 } else { 0 });
    let _ = writeln!(out, "wifi_sta_ssid={}", cfg.wifi_sta_ssid.as_str());
    let _ = writeln!(out, "wifi_sta_pass={}", cfg.wifi_sta_pass.as_str());
    let _ = writeln!(
        out,
        "wifi_sta1_ssid={}",
        cfg.wifi_sta_profiles[0].ssid.as_str()
    );
    let _ = writeln!(
        out,
        "wifi_sta1_pass={}",
        cfg.wifi_sta_profiles[0].pass.as_str()
    );
    let _ = writeln!(
        out,
        "wifi_sta2_ssid={}",
        cfg.wifi_sta_profiles[1].ssid.as_str()
    );
    let _ = writeln!(
        out,
        "wifi_sta2_pass={}",
        cfg.wifi_sta_profiles[1].pass.as_str()
    );
    let _ = writeln!(out, "keymap={}", cfg.keymap.label());
    let _ = writeln!(out, "volume={}", cfg.volume.min(100));
    let _ = writeln!(out, "boot_app={}", cfg.boot_app.label());
    let _ = writeln!(out, "theme={}", cfg.theme.label());
    let _ = writeln!(out, "rotation={}", cfg.rotation.degrees());
    let _ = writeln!(out, "screen_timeout_s={}", cfg.screen_timeout_s.secs());
    let _ = writeln!(out, "ir_pin_mode={}", cfg.ir_pin_mode.label());
    let _ = writeln!(
        out,
        "favorites={},{},{},{},{}",
        cfg.favorites[0].cfg_key(),
        cfg.favorites[1].cfg_key(),
        cfg.favorites[2].cfg_key(),
        cfg.favorites[3].cfg_key(),
        cfg.favorites[4].cfg_key()
    );
    out
}

pub fn parse_config_text(text: &str) -> DeviceConfig {
    let mut cfg = DeviceConfig::default();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        match key {
            "display_brightness" => {
                if let Some(pct) = val.parse::<u8>().ok().and_then(DisplayBrightness::from_pct) {
                    cfg.display_brightness = pct;
                }
            }
            "led_color" => {
                if let Some(c) = LedColor::from_label(val) {
                    cfg.led_color = c;
                }
            }
            "led_brightness" => {
                if let Some(b) = val.parse::<u8>().ok().and_then(LedBrightness::from_pct) {
                    cfg.led_brightness = b;
                }
            }
            "rf_freq_x100" => {
                if let Ok(f) = val.parse::<u32>()
                    && ((30000..=35000).contains(&f)
                        || (38700..=46800).contains(&f)
                        || (77900..=92800).contains(&f))
                {
                    cfg.rf_freq_mhz_x100 = f;
                }
            }
            "wifi_hop_all" => {
                if val == "1" || val.eq_ignore_ascii_case("true") {
                    cfg.wifi_hop_all = true;
                } else if val == "0" || val.eq_ignore_ascii_case("false") {
                    cfg.wifi_hop_all = false;
                }
            }
            "wifi_sta_ssid" => sanitize_cfg_str(val, &mut cfg.wifi_sta_ssid),
            "wifi_sta_pass" => sanitize_cfg_str(val, &mut cfg.wifi_sta_pass),
            "wifi_sta1_ssid" => sanitize_cfg_str(val, &mut cfg.wifi_sta_profiles[0].ssid),
            "wifi_sta1_pass" => sanitize_cfg_str(val, &mut cfg.wifi_sta_profiles[0].pass),
            "wifi_sta2_ssid" => sanitize_cfg_str(val, &mut cfg.wifi_sta_profiles[1].ssid),
            "wifi_sta2_pass" => sanitize_cfg_str(val, &mut cfg.wifi_sta_profiles[1].pass),
            "keymap" => {
                if let Some(km) = KeymapLayout::from_label(val) {
                    cfg.keymap = km;
                }
            }
            "volume" => {
                if let Ok(v) = val.parse::<u8>()
                    && v <= 100
                {
                    cfg.volume = v;
                }
            }
            "boot_app" => {
                if let Some(app) = BootApp::from_label(val) {
                    cfg.boot_app = app;
                }
            }
            "theme" => {
                if let Some(th) = UiTheme::from_label(val) {
                    cfg.theme = th;
                }
            }
            "rotation" => {
                if let Some(rot) = val
                    .parse::<u16>()
                    .ok()
                    .and_then(ScreenRotation::from_degrees)
                {
                    cfg.rotation = rot;
                }
            }
            "screen_timeout_s" => {
                if let Some(to) = val.parse::<u16>().ok().and_then(ScreenTimeout::from_secs) {
                    cfg.screen_timeout_s = to;
                }
            }
            "ir_pin_mode" => {
                if let Some(pm) = IrPinMode::from_label(val) {
                    cfg.ir_pin_mode = pm;
                }
            }
            "favorites" => {
                for (i, tok) in val.split(',').take(5).enumerate() {
                    if let Some(tool) = FavoriteTool::from_cfg_key(tok.trim()) {
                        cfg.favorites[i] = tool;
                    }
                }
            }
            _ => {}
        }
    }
    cfg
}


pub const DEFAULT_AP_SSID: &str = "ETHER-AP";
pub const AP_CFG_FILENAME: &str = "AP_CFG.TXT";

/// Persistent SoftAP credentials stored in `/ether/AP_CFG.TXT`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApConfig {
    pub ssid: String<32>,
    pub pass: String<64>,
}

pub fn is_valid_ap_ssid(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && b.iter()
            .all(|&c| (0x20..=0x7E).contains(&c) && c != b'"' && c != b'\\')
}

pub fn is_valid_ap_pass(s: &str) -> bool {
    let b = s.as_bytes();
    (8..=63).contains(&b.len())
        && b.iter()
            .all(|&c| (0x20..=0x7E).contains(&c) && c != b'"' && c != b'\\')
}

pub fn format_ap_config(cfg: &ApConfig, out: &mut String<128>) {
    out.clear();
    let _ = writeln!(out, "ssid={}", cfg.ssid.as_str());
    let _ = writeln!(out, "pass={}", cfg.pass.as_str());
}

pub fn parse_ap_config(text: &str, fallback: &ApConfig) -> ApConfig {
    let mut cfg = fallback.clone();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        if key.eq_ignore_ascii_case("ssid") && is_valid_ap_ssid(val) {
            cfg.ssid.clear();
            let _ = cfg.ssid.push_str(val);
        } else if key.eq_ignore_ascii_case("pass") && is_valid_ap_pass(val) {
            cfg.pass.clear();
            let _ = cfg.pass.push_str(val);
        }
    }
    cfg
}

