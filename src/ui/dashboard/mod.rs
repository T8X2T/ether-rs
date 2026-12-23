mod files;
mod navigation;
mod nfc_ir;
mod rf;
mod system;
mod wifi_ble;
#[cfg(test)]
mod tests;

use crate::boards::board::{BOARD_CAPABILITIES, BOARD_INFO};
#[cfg(target_arch = "xtensa")]
use crate::hal::display::{DisplayPort, STRIP_HEIGHT};
use crate::hal::{
    display::{DisplayBrightness, ScreenRotation},
    led::{LedBrightness, LedColor},
};
#[cfg(target_arch = "xtensa")]
use crate::modules::rf::protocols::somfy_cmd_name;
use crate::modules::{
    audio::rtttl::BUILTIN_RTTTLS,
    ble::advert::BleScanTable,
    ext::{
        can::{CanBitrate, CanBusMode},
        gps::GpsBaud,
    },
    ir::{protocols::IrFrame, types::IrPinMode, universal::IrUniversalCategory},
    nfc::protocols::NfcDeviceType,
    nrf24::driver::Nrf24DataRate,
    rf::{
        cc1101::{ModulationProfile, band_for_freq},
        protocols::{DecodedSubGhz, SubGhzProtocol},
        waterfall::{WATERFALL_BANDS, WATERFALL_BINS},
    },
    wifi::scan::WifiApTable,
};
use crate::storage::sd_browser::matches_ext;
use crate::storage::{
    flipper_fs::{BootApp, FilePreview, KeymapLayout, ScreenTimeout, UiTheme},
    sd_browser::{
        DirEntry, DirPage, EtherFolder, format_capacity_label, pop_path_segment, push_path_segment,
    },
};
#[cfg(target_arch = "xtensa")]
use crate::storage::{
    flipper_fs::{format_viewer_hex_page, format_viewer_text_page},
    sd_browser::format_lfn_display,
};
use core::fmt::Write;
#[cfg(target_arch = "xtensa")]
use embedded_graphics::{
    mono_font::{
        MonoTextStyle,
        ascii::{FONT_4X6, FONT_6X10, FONT_8X13},
    },
    pixelcolor::Rgb565,
    prelude::*,
    primitives::{Line, PrimitiveStyle, Rectangle},
    text::Text,
};
use heapless::{Deque, String, Vec};

#[cfg(target_arch = "xtensa")]
use super::keyboard::{KEY_BKSP, KEY_OK, KEY_SHIFT, KEY_SPACE, KEY_SYM, QwertyKey};
#[cfg(target_arch = "xtensa")]
use super::layout::{DESIGN_HEIGHT, DESIGN_WIDTH, Layout};
use super::{
    keyboard::{KeyboardPurpose, QwertyState},
    menu::{MenuAction, MenuId, MenuNavigator},
};

/// Computes the first visible list index for a scrollable viewport of `visible_rows`.
pub const fn visible_window_start(selected: usize, visible_rows: usize) -> usize {
    if visible_rows > 0 && selected >= visible_rows {
        selected + 1 - visible_rows
    } else {
        0
    }
}

/// Formats header battery telemetry (`+85% 4.12V` or `85% 4.12V`) into `out`.
#[cfg_attr(target_arch = "xtensa", allow(dead_code))]
pub fn format_battery_status(soc: u8, mv: u16, charging: bool, out: &mut String<24>) {
    out.clear();
    let v_whole = mv / 1000;
    let v_frac = (mv % 1000) / 10;
    let bolt = if charging { "+" } else { "" };
    let _ = write!(out, "{}{}% {}.{:02}V", bolt, soc, v_whole, v_frac);
}

/// Compute the screen-space rectangle for a single waterfall cell at physical
/// row `py` (already scaled into display coordinates via `layout.y(...)`).
///
/// Avoids double-scaling `py` through `layout.point(_, py)` and guarantees a
/// non-zero `(width >= 1, height == 1)` cell even on `< 170` px displays.
pub fn waterfall_cell_rect(
    layout: &super::layout::Layout,
    bin: usize,
    py: u16,
) -> embedded_graphics::primitives::Rectangle {
    let x0 = layout.x((bin * 5) as i32);
    let x1 = layout.x(((bin + 1) * 5) as i32);
    let width = (x1 - x0).max(1) as u32;
    embedded_graphics::primitives::Rectangle::new(
        embedded_graphics::prelude::Point::new(x0, py as i32),
        embedded_graphics::prelude::Size::new(width, 1),
    )
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActiveView {
    Menu,
    SubGhzLive,
    SubGhzAnalyzer,
    SubGhzWaterfall,
    SubGhzCustomTx,
    IrLive,
    IrTvBGone,
    IrUniversal,
    NfcLive,
    NfcInspector,
    WifiScan,
    WifiDetail,
    WifiAttack,
    WifiWebUi,
    WifiMonitor,
    WifiProbeSniffer,
    Wardriving,
    BleLive { advert_mode: bool },
    BleDetail,
    BleTrackerRadar,
    UsbDucky,
    UsbRemote,
    UsbMsc,
    AudioPlayer,
    AudioMic,
    AudioSpectrum,
    Nrf24Scanner,
    Nrf24Sniffer,
    ExtGps,
    ExtSensors,
    ExtI2cScan,
    ExtCan,
    ScriptRunner,
    FileBrowser(EtherFolder),
    FilePreview,
    FileViewer,
    FileActions,
    ConfirmDelete,
    QwertyKeyboard,
    SdInfo,
    BatteryPmic,
    DeviceInfo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CustomTxMod {
    AskOok,
    Fsk2,
}

impl CustomTxMod {
    pub const fn label(self) -> &'static str {
        match self {
            Self::AskOok => "ASK/OOK",
            Self::Fsk2 => "2-FSK",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::AskOok => Self::Fsk2,
            Self::Fsk2 => Self::AskOok,
        }
    }

    pub const fn profile(self) -> ModulationProfile {
        match self {
            Self::AskOok => ModulationProfile::Ook650Khz,
            Self::Fsk2 => ModulationProfile::Fsk2Dev2_38Khz,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CustomTxProtocol {
    RawOok,
    Princeton24,
    NiceFlo12,
    SomfyRts,
}

impl CustomTxProtocol {
    pub const fn label(self) -> &'static str {
        match self {
            Self::RawOok => "Raw Pulse/OOK",
            Self::Princeton24 => "Princeton 24b",
            Self::NiceFlo12 => "Nice FLO 12b",
            Self::SomfyRts => "Somfy RTS 56b",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::RawOok => Self::Princeton24,
            Self::Princeton24 => Self::NiceFlo12,
            Self::NiceFlo12 => Self::SomfyRts,
            Self::SomfyRts => Self::RawOok,
        }
    }
}

/// Steps a Sub-GHz frequency by `delta * 0.10 MHz` while staying strictly inside CC1101 PLL bands
/// (`300..=350`, `387..=468`, `779..=928 MHz`).
pub fn step_valid_cc1101_freq(freq_mhz: f64, delta: i8) -> f64 {
    if delta == 0 {
        return if band_for_freq(freq_mhz).is_some() {
            freq_mhz
        } else {
            433.92
        };
    }
    let step = (delta as f64) * 0.10;
    let raw = (freq_mhz + step).max(0.0);
    let mut next = ((raw * 100.0 + 0.5) as u32 as f64) / 100.0;
    if band_for_freq(next).is_some() {
        return next;
    }
    // Jump cleanly across CC1101 VCO band gaps
    if delta > 0 {
        if next < 300.0 {
            next = 300.0;
        } else if next > 350.0 && next < 387.0 {
            next = 387.0;
        } else if next > 468.0 && next < 779.0 {
            next = 779.0;
        } else if next > 928.0 {
            next = 300.0;
        }
    } else if next < 300.0 {
        next = 928.0;
    } else if next > 350.0 && next < 387.0 {
        next = 350.0;
    } else if next > 468.0 && next < 779.0 {
        next = 468.0;
    }
    next
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WifiOpMode {
    None,
    Deauth,
    BeaconSpam,
    PcapCapture,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardEntry {
    pub src_path: String<128>,
    pub src_name: String<64>,
    pub is_dir: bool,
    pub is_move: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileActionItem {
    RunScript,
    ViewTextHex,
    Copy,
    Move,
    Paste,
    Mkdir,
    Rename,
    Delete,
    NextPage,
}

impl FileActionItem {
    #[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
    pub const fn label(self) -> &'static str {
        match self {
            Self::RunScript => "Run Script (.js/.bjs)",
            Self::ViewTextHex => "View Text / Hex",
            Self::Copy => "Copy Entry",
            Self::Move => "Move (Cut) Entry",
            Self::Paste => "Paste Here",
            Self::Mkdir => "New Folder (Mkdir)",
            Self::Rename => "Rename File",
            Self::Delete => "Delete Entry",
            Self::NextPage => "Next Page",
        }
    }
}

fn wrap_index(idx: &mut usize, len: usize, delta: i8) {
    if len == 0 {
        *idx = 0;
        return;
    }
    *idx = (*idx as isize + delta as isize).rem_euclid(len as isize) as usize;
}

#[allow(dead_code)]
pub struct DashboardState {
    pub nav: MenuNavigator,
    pub active_view: ActiveView,
    pub active_title: &'static str,
    pub freq_mhz: f64,
    pub rssi_history: Deque<i16, 64>,
    pub pulse_count: u32,
    pub last_decoded: Option<DecodedSubGhz>,
    pub last_ir: Option<IrFrame>,
    pub ir_raw_pulses: u16,
    pub tvbgone_sent: u8,
    pub tvbgone_total: u8,
    pub tvbgone_proto: &'static str,
    pub tvbgone_running: bool,
    pub ir_pin_mode: IrPinMode,
    pub favorites: [crate::storage::flipper_fs::FavoriteTool; 5],
    pub ir_univ_category: IrUniversalCategory,
    pub ir_univ_selected: usize,
    pub ir_univ_sweeping: bool,
    pub ir_univ_sent: u8,
    pub ir_univ_total: u8,
    pub ir_univ_brand: &'static str,
    pub ir_univ_action: &'static str,
    pub last_nfc_type: Option<NfcDeviceType>,
    pub last_nfc_uid: Vec<u8, 10>,
    pub last_nfc_atqa: [u8; 2],
    pub last_nfc_sak: u8,
    pub nfc_blocks: u16,
    pub nfc_pages: u16,
    pub nfc_hw_ok: Option<bool>,
    pub nfc_fw_ver: (u8, u8),
    pub nfc_irq_low: bool,
    pub nfc_emv_mask_pan: bool,
    pub nfc_inspect_offset: usize,
    pub nfc_inspect_from_file: bool,
    pub wifi_aps: WifiApTable<16>,
    pub wifi_selected: usize,
    pub wifi_detail_bssid: [u8; 6],
    pub wifi_hop_all: bool,
    pub wifi_op: WifiOpMode,
    pub wifi_attack_bssid: [u8; 6],
    pub wifi_attack_channel: u8,
    pub wifi_tx_count: u32,
    pub wifi_pcap_eapol: u32,
    pub wifi_pcap_beacons: u32,
    pub wifi_pcap_channel: u8,
    pub webui_running: bool,
    pub webui_clients: u8,
    pub webui_requests: u32,
    pub ble_devices: BleScanTable<16>,
    pub ble_selected: usize,
    pub ble_detail_mac: [u8; 6],
    pub ble_advert_count: u32,
    pub ble_advert_label: &'static str,
    pub ducky_script_name: String<32>,
    pub ducky_reports_sent: u32,
    pub ducky_lines: u16,
    pub ducky_running: bool,
    pub usb_remote_selected: usize,
    pub usb_jiggler_on: bool,
    pub usb_msc_mounted: bool,
    pub usb_msc_reads: u32,
    pub usb_msc_writes: u32,
    pub dir_path: String<128>,
    pub dir_page: DirPage,
    pub dir_selected: usize,
    pub dir_loading: bool,
    pub sd_cap_bytes: u64,
    pub sd_cap_label: String<16>,
    pub file_preview: FilePreview,
    pub file_action_selected: usize,
    pub file_action_target: String<64>,
    pub file_action_display: String<64>,
    pub file_action_is_dir: bool,
    pub clipboard: Option<ClipboardEntry>,
    pub viewer_hex_mode: bool,
    pub viewer_scroll: usize,
    pub viewer_window_offset: u32,
    pub viewer_total_size: u32,
    pub lfn_marquee_tick: usize,
    pub confirm_delete_yes: bool,
    pub qwerty: QwertyState,
    pub qwerty_return_view: ActiveView,
    pub qwerty_return_title: &'static str,
    pub pending_ssid: String<32>,
    pub wifi_sta_ssid: String<32>,
    pub wifi_sta_pass: String<64>,
    pub custom_tx_label: String<12>,
    pub audio_selected: usize,
    pub audio_sine_wave: bool,
    pub audio_busy: bool,
    pub audio_vu_pct: u8,
    pub audio_rec_secs: u32,
    pub nrf24_detected: Option<bool>,
    pub nrf24_channel: u8,
    pub nrf24_rate: Nrf24DataRate,
    pub gps_baud: GpsBaud,
    pub gps_logging: bool,
    pub gps_points: u32,
    pub wardrive_active: bool,
    pub wardrive_wifi_logged: u32,
    pub wardrive_ble_logged: u32,
    pub wardrive_rows_written: u32,
    pub wardrive_filename: String<16>,
    pub can_bitrate: CanBitrate,
    pub can_mode: CanBusMode,
    pub can_selected: usize,
    pub i2c_scan_selected: usize,
    pub probe_selected: usize,
    pub ir_signal_selected: usize,
    pub analyzer_rssi: [i16; 7],
    pub analyzer_peak_idx: usize,
    pub analyzer_peak_dbm: i16,
    pub analyzer_hold: crate::modules::rf::cc1101::AnalyzerPeakHold,
    pub waterfall_band_idx: u8,
    pub waterfall_cursor_bin: u8,
    pub waterfall_peak_bin: u8,
    pub waterfall_peak_dbm: i16,
    pub waterfall_psram_ok: bool,
    pub custom_tx_row: usize,
    pub custom_tx_editing: bool,
    pub custom_tx_freq_mhz: f64,
    pub custom_tx_mod: CustomTxMod,
    pub custom_tx_proto: CustomTxProtocol,
    pub custom_tx_payload: u32,
    pub custom_tx_digit: u8,
    pub custom_tx_btn: u8,
    pub custom_tx_cnt: u16,
    pub custom_tx_repeats: u8,
    pub battery_soc: u8,
    pub battery_mv: u16,
    pub battery_ma: i16,
    pub battery_power_mw: i32,
    pub battery_charging: bool,
    pub battery_charge_label: &'static str,
    pub battery_temp_c_x10: Option<i16>,
    pub battery_tte_min: Option<u16>,
    pub battery_ttf_min: Option<u16>,
    pub pmic_vbus_mv: u16,
    pub pmic_vbus_attached: bool,
    pub pmic_ichg_ma: u16,
    pub soc_temp_c_x10: Option<i16>,
    pub sd_mounted: bool,
    pub display_brightness: DisplayBrightness,
    pub theme: UiTheme,
    pub rotation: ScreenRotation,
    pub screen_timeout_s: ScreenTimeout,
    pub boot_app: BootApp,
    pub keymap: KeymapLayout,
    pub volume: u8,
    pub otg_boost: bool,
    pub usb_msc_enabled: bool,
    pub serial_cli_enabled: bool,
    pub led_color: LedColor,
    pub led_brightness: LedBrightness,
    pub encoder_ticks: i32,
    pub last_input_label: &'static str,
    pub toast_msg: Option<&'static str>,
    pub sleep_countdown: Option<u8>,
    pub dirty_status: bool,
    pub dirty_body: bool,
}

#[cfg(target_arch = "xtensa")]
#[allow(dead_code)]
pub(super) struct DrawPalette {
    pub pri: Rgb565,
    pub sec: Rgb565,
    pub dim: Rgb565,
    pub warn: Rgb565,
    pub chg: Rgb565,
    pub text_pri: MonoTextStyle<'static, Rgb565>,
    pub text_sec: MonoTextStyle<'static, Rgb565>,
    pub text_sel: MonoTextStyle<'static, Rgb565>,
    pub text_warn: MonoTextStyle<'static, Rgb565>,
    pub text_chg: MonoTextStyle<'static, Rgb565>,
}

#[cfg(target_arch = "xtensa")]
impl DrawPalette {
    fn from_theme(theme: UiTheme, layout: &Layout, ext_chg_font: bool) -> Self {
        use crate::ui::theme::{
            ACCENT_CYAN, BORDER_SUBTLE, SIGNAL_GREEN, TEXT_HIGH, WARN_AMBER,
        };
        let (pri, dim, chg) = if theme == UiTheme::CyberCyan {
            (ACCENT_CYAN, BORDER_SUBTLE, SIGNAL_GREEN)
        } else {
            let ((pr, pg, pb), (dr, dg, db), (ar, ag, ab)) = theme.palette_rgb565();
            (
                Rgb565::new(pr, pg, pb),
                Rgb565::new(dr, dg, db),
                Rgb565::new(ar, ag, ab),
            )
        };
        let sec = TEXT_HIGH;
        let warn = WARN_AMBER;
        let font = match layout.font().char_width {
            4 => &FONT_4X6,
            8 => &FONT_8X13,
            _ => &FONT_6X10,
        };
        Self {
            pri,
            sec,
            dim,
            warn,
            chg,
            text_pri: MonoTextStyle::new(font, pri),
            text_sec: MonoTextStyle::new(font, sec),
            text_sel: MonoTextStyle::new(font, Rgb565::BLACK),
            text_warn: MonoTextStyle::new(font, warn),
            text_chg: MonoTextStyle::new(if ext_chg_font { &FONT_6X10 } else { font }, chg),
        }
    }
}

impl DashboardState {
    pub const fn new_const() -> Self {
        Self {
            nav: MenuNavigator::empty_const(),
            active_view: ActiveView::Menu,
            active_title: MenuId::Root.title(),
            freq_mhz: 433.92,
            rssi_history: Deque::new(),
            pulse_count: 0,
            last_decoded: None,
            last_ir: None,
            ir_raw_pulses: 0,
            tvbgone_sent: 0,
            tvbgone_total: 0,
            tvbgone_proto: "Ready",
            tvbgone_running: false,
            ir_pin_mode: IrPinMode::Onboard,
            favorites: crate::storage::flipper_fs::DEFAULT_FAVORITES,
            ir_univ_category: IrUniversalCategory::Tv,
            ir_univ_selected: 0,
            ir_univ_sweeping: false,
            ir_univ_sent: 0,
            ir_univ_total: 0,
            ir_univ_brand: "Ready",
            ir_univ_action: "",
            last_nfc_type: None,
            last_nfc_uid: Vec::new(),
            last_nfc_atqa: [0; 2],
            last_nfc_sak: 0,
            nfc_blocks: 0,
            nfc_pages: 0,
            nfc_hw_ok: None,
            nfc_fw_ver: (0, 0),
            nfc_irq_low: false,
            nfc_emv_mask_pan: true,
            nfc_inspect_offset: 0,
            nfc_inspect_from_file: false,
            wifi_aps: WifiApTable::new(),
            wifi_selected: 0,
            wifi_detail_bssid: [0; 6],
            wifi_hop_all: false,
            wifi_op: WifiOpMode::None,
            wifi_attack_bssid: [0; 6],
            wifi_attack_channel: 0,
            wifi_tx_count: 0,
            wifi_pcap_eapol: 0,
            wifi_pcap_beacons: 0,
            wifi_pcap_channel: 0,
            webui_running: false,
            webui_clients: 0,
            webui_requests: 0,
            ble_devices: BleScanTable::new(),
            ble_selected: 0,
            ble_detail_mac: [0; 6],
            ble_advert_count: 0,
            ble_advert_label: "iBeacon / SwiftPair",
            ducky_script_name: String::new(),
            ducky_reports_sent: 0,
            ducky_lines: 0,
            ducky_running: false,
            usb_remote_selected: 0,
            usb_jiggler_on: false,
            usb_msc_mounted: false,
            usb_msc_reads: 0,
            usb_msc_writes: 0,
            dir_path: String::new(),
            dir_page: DirPage {
                folder: EtherFolder::SubGhz,
                entries: Vec::new(),
                page: 0,
                page_size: 16,
                total_entries: 0,
                available_entries: 0,
                overflow: false,
            },
            dir_selected: 0,
            dir_loading: false,
            sd_cap_bytes: 0,
            sd_cap_label: String::new(),
            file_preview: FilePreview::empty_const(EtherFolder::SubGhz),
            file_action_selected: 0,
            file_action_target: String::new(),
            file_action_display: String::new(),
            file_action_is_dir: false,
            clipboard: None,
            viewer_hex_mode: false,
            viewer_scroll: 0,
            viewer_window_offset: 0,
            viewer_total_size: 0,
            lfn_marquee_tick: 0,
            confirm_delete_yes: false,
            qwerty: QwertyState::new(),
            qwerty_return_view: ActiveView::Menu,
            qwerty_return_title: MenuId::Root.title(),
            pending_ssid: String::new(),
            wifi_sta_ssid: String::new(),
            wifi_sta_pass: String::new(),
            custom_tx_label: String::new(),
            audio_selected: 0,
            audio_sine_wave: false,
            audio_busy: false,
            audio_vu_pct: 0,
            audio_rec_secs: 0,
            nrf24_detected: None,
            nrf24_channel: 38,
            nrf24_rate: Nrf24DataRate::Rate2Mbps,
            gps_baud: GpsBaud::B9600,
            gps_logging: false,
            gps_points: 0,
            wardrive_active: false,
            wardrive_wifi_logged: 0,
            wardrive_ble_logged: 0,
            wardrive_rows_written: 0,
            wardrive_filename: String::new(),
            can_bitrate: CanBitrate::Kbps500,
            can_mode: CanBusMode::ListenOnly,
            can_selected: 0,
            i2c_scan_selected: 0,
            probe_selected: 0,
            ir_signal_selected: 0,
            analyzer_rssi: [-120; 7],
            analyzer_peak_idx: 4,
            analyzer_peak_dbm: -120,
            analyzer_hold: crate::modules::rf::cc1101::AnalyzerPeakHold::new(),
            waterfall_band_idx: 1, // 433.92 MHz default
            waterfall_cursor_bin: (WATERFALL_BINS / 2) as u8,
            waterfall_peak_bin: (WATERFALL_BINS / 2) as u8,
            waterfall_peak_dbm: -120,
            waterfall_psram_ok: false,
            custom_tx_row: 0,
            custom_tx_editing: false,
            custom_tx_freq_mhz: 433.92,
            custom_tx_mod: CustomTxMod::AskOok,
            custom_tx_proto: CustomTxProtocol::Princeton24,
            custom_tx_payload: 0x00A5_5A3C,
            custom_tx_digit: 0,
            custom_tx_btn: 0x02, // Somfy Up
            custom_tx_cnt: 0x0001,
            custom_tx_repeats: 3,
            battery_soc: 100,
            battery_mv: 4200,
            battery_ma: 0,
            battery_power_mw: 0,
            battery_charging: false,
            battery_charge_label: "IDLE",
            battery_temp_c_x10: None,
            battery_tte_min: None,
            battery_ttf_min: None,
            pmic_vbus_mv: 0,
            pmic_vbus_attached: false,
            pmic_ichg_ma: 832,
            soc_temp_c_x10: None,
            sd_mounted: false,
            display_brightness: DisplayBrightness::Pct80,
            theme: UiTheme::CyberCyan,
            rotation: ScreenRotation::Deg0,
            screen_timeout_s: ScreenTimeout::Sec60,
            boot_app: BootApp::Menu,
            keymap: KeymapLayout::Us,
            volume: 70,
            otg_boost: false,
            usb_msc_enabled: false,
            serial_cli_enabled: true,
            led_color: LedColor::Teal,
            led_brightness: LedBrightness::Pct25,
            encoder_ticks: 0,
            last_input_label: "READY",
            toast_msg: None,
            sleep_countdown: None,
            dirty_status: true,
            dirty_body: true,
        }
    }

    pub fn init_defaults(&mut self) {
        self.nav.init_root();
        if self.rssi_history.is_empty() {
            let _ = self.rssi_history.push_back(-110);
        }
        if self.dir_path.is_empty() {
            let _ = self.dir_path.push('/');
        }
        if self.sd_cap_label.is_empty() {
            let _ = self.sd_cap_label.push_str("0 B");
        }
    }

    #[cfg_attr(target_arch = "xtensa", allow(dead_code))]
    pub fn new() -> Self {
        let mut s = Self::new_const();
        s.init_defaults();
        s
    }

    pub fn show_toast(&mut self, msg: &'static str) {
        self.toast_msg = Some(msg);
        self.dirty_status = true;
    }

    pub fn clear_toast(&mut self) {
        if self.toast_msg.take().is_some() {
            self.dirty_status = true;
        }
    }

    pub fn push_rssi(&mut self, rssi_dbm: i16) {
        if self.rssi_history.is_full() {
            let _ = self.rssi_history.pop_front();
        }
        let _ = self.rssi_history.push_back(rssi_dbm);
        if self.active_view == ActiveView::SubGhzLive {
            self.dirty_body = true;
        }
    }

    pub fn set_sd_capacity(&mut self, bytes: u64) {
        self.sd_cap_bytes = bytes;
        format_capacity_label(bytes, &mut self.sd_cap_label);
        if matches!(
            self.active_view,
            ActiveView::SdInfo | ActiveView::FileBrowser(_)
        ) {
            self.dirty_body = true;
        }
    }


    pub fn cycle_freq(&mut self) -> f64 {
        self.freq_mhz = if (self.freq_mhz - 433.92).abs() < 0.1 {
            868.35
        } else if (self.freq_mhz - 868.35).abs() < 0.1 {
            915.00
        } else if (self.freq_mhz - 915.00).abs() < 0.1 {
            315.00
        } else {
            433.92
        };
        self.dirty_body = true;
        self.freq_mhz
    }


    #[cfg(target_arch = "xtensa")]
    pub async fn render_dirty(&mut self, display: &mut impl DisplayPort) {
        let layout = Layout::active();
        let bg = crate::ui::theme::BG_DARK;
        let y_start = if self.dirty_status {
            0
        } else {
            layout.header().bottom()
        };
        let y_end = if self.dirty_body {
            layout.height()
        } else if self.dirty_status {
            layout.header().bottom().min(layout.height())
        } else {
            return;
        };

        let mut y = y_start;
        let mut flush_ok = true;
        while y < y_end {
            display.begin_strip(y, bg);
            if self.active_view == ActiveView::SubGhzWaterfall {
                let wf_guard = crate::modules::rf::waterfall::WATERFALL_STATE.lock().await;
                self.draw_frame(display, &layout, y, wf_guard.as_ref(), None, None);
            } else if matches!(
                self.active_view,
                ActiveView::NfcLive | ActiveView::NfcInspector
            ) {
                let nfc_guard = crate::sys::staging::NFC_SAVE_STAGING.lock().await;
                self.draw_frame(display, &layout, y, None, nfc_guard.as_ref(), None);
            } else if self.active_view == ActiveView::FileViewer {
                let vw_guard = crate::sys::staging::FILE_VIEWER_STAGING.lock().await;
                self.draw_frame(display, &layout, y, None, None, vw_guard.as_ref());
            } else if matches!(
                self.active_view,
                ActiveView::Nrf24Scanner
                    | ActiveView::Nrf24Sniffer
                    | ActiveView::ExtGps
                    | ActiveView::Wardriving
                    | ActiveView::WifiMonitor
                    | ActiveView::WifiProbeSniffer
                    | ActiveView::AudioSpectrum
                    | ActiveView::ExtSensors
                    | ActiveView::ExtI2cScan
                    | ActiveView::ExtCan
                    | ActiveView::ScriptRunner
            ) {
                self.draw_ext_frame(display, &layout, y).await;
            } else {
                self.draw_frame(display, &layout, y, None, None, None);
            }
            if display.flush_strip().await.is_err() {
                flush_ok = false;
            }
            y += STRIP_HEIGHT;
        }

        if flush_ok {
            self.dirty_status = false;
            self.dirty_body = false;
        }
    }


    #[cfg(target_arch = "xtensa")]
    fn draw_frame(
        &self,
        display: &mut impl DisplayPort,
        layout: &Layout,
        strip_y: u16,
        waterfall: Option<&crate::modules::rf::waterfall::PsramWaterfall>,
        nfc_dump: Option<&crate::modules::nfc::protocols::NfcDump>,
        viewer_win: Option<&crate::storage::flipper_fs::FileViewerWindow>,
    ) {
        let p = DrawPalette::from_theme(self.theme, layout, false);
        self.draw_header(display, layout, strip_y, &p);

        match self.active_view {
            ActiveView::Menu => self.draw_menu(display, layout, &p),
            ActiveView::SubGhzLive => self.draw_subghz_live(display, layout, &p),
            ActiveView::SubGhzAnalyzer => self.draw_subghz_analyzer(display, layout, &p),
            ActiveView::SubGhzWaterfall => self.draw_subghz_waterfall(display, layout, strip_y, waterfall, &p),
            ActiveView::SubGhzCustomTx => self.draw_subghz_custom_tx(display, layout, &p),
            ActiveView::IrLive => self.draw_ir_live(display, layout, &p),
            ActiveView::IrUniversal => self.draw_ir_universal(display, layout, &p),
            ActiveView::NfcLive => self.draw_nfc_live(display, layout, nfc_dump, &p),
            ActiveView::NfcInspector => self.draw_nfc_inspector(display, layout, nfc_dump, &p),
            ActiveView::IrTvBGone => self.draw_ir_tvbgone(display, layout, &p),
            ActiveView::WifiScan => self.draw_wifi_scan(display, layout, &p),
            ActiveView::WifiWebUi => self.draw_wifi_webui(display, layout, &p),
            ActiveView::WifiAttack => self.draw_wifi_attack(display, layout, &p),
            ActiveView::WifiDetail => self.draw_wifi_detail(display, layout, &p),
            ActiveView::BleLive { advert_mode } => self.draw_ble_live(display, layout, advert_mode, &p),
            ActiveView::BleDetail => self.draw_ble_detail(display, layout, &p),
            ActiveView::BleTrackerRadar => self.draw_ble_tracker_radar(display, layout, &p),
            ActiveView::UsbDucky => self.draw_usb_ducky(display, layout, &p),
            ActiveView::UsbRemote => self.draw_usb_remote(display, layout, &p),
            ActiveView::UsbMsc => self.draw_usb_msc(display, layout, &p),
            ActiveView::FileBrowser(_) => self.draw_file_browser(display, layout, &p),
            ActiveView::FileActions => self.draw_file_actions(display, layout, &p),
            ActiveView::FileViewer => self.draw_file_viewer(display, layout, viewer_win, &p),
            ActiveView::ConfirmDelete => self.draw_confirm_delete(display, layout, &p),
            ActiveView::AudioPlayer => self.draw_audio_player(display, layout, &p),
            ActiveView::AudioMic => self.draw_audio_mic(display, layout, &p),
            ActiveView::QwertyKeyboard => self.draw_qwerty_keyboard(display, layout, &p),
            ActiveView::FilePreview => self.draw_file_preview(display, layout, &p),
            ActiveView::SdInfo => self.draw_sd_info(display, layout, &p),
            ActiveView::BatteryPmic => self.draw_battery_pmic(display, layout, &p),
            ActiveView::DeviceInfo => self.draw_device_info(display, layout, &p),
            ActiveView::Nrf24Scanner
            | ActiveView::Nrf24Sniffer
            | ActiveView::ExtGps
            | ActiveView::Wardriving
            | ActiveView::WifiMonitor
            | ActiveView::WifiProbeSniffer
            | ActiveView::AudioSpectrum
            | ActiveView::ExtSensors
            | ActiveView::ExtI2cScan
            | ActiveView::ExtCan
            | ActiveView::ScriptRunner => {}
        }
        self.draw_footer(display, layout, strip_y, &p);
    }

    #[cfg(target_arch = "xtensa")]
    async fn draw_ext_frame(&self, display: &mut impl DisplayPort, layout: &Layout, strip_y: u16) {
        self.draw_frame(display, layout, strip_y, None, None, None);
        let p = DrawPalette::from_theme(self.theme, layout, true);
        match self.active_view {
            #[cfg(feature = "has-nrf24")]
            ActiveView::Nrf24Scanner => self.draw_nrf24_scanner(display, layout, &p).await,
            #[cfg(feature = "has-nrf24")]
            ActiveView::Nrf24Sniffer => self.draw_nrf24_sniffer(display, layout, &p).await,
            #[cfg(feature = "has-gps")]
            ActiveView::ExtGps => self.draw_ext_gps(display, layout, &p).await,
            #[cfg(feature = "has-gps")]
            ActiveView::Wardriving => self.draw_wardriving(display, layout, &p).await,
            #[cfg(feature = "has-wifi")]
            ActiveView::WifiMonitor => self.draw_wifi_monitor(display, layout, &p).await,
            #[cfg(feature = "has-wifi")]
            ActiveView::WifiProbeSniffer => self.draw_wifi_probe_sniffer(display, layout, &p).await,
            #[cfg(feature = "has-audio")]
            ActiveView::AudioSpectrum => self.draw_audio_spectrum(display, layout, &p).await,
            #[cfg(feature = "has-grove-sensors")]
            ActiveView::ExtSensors => self.draw_ext_sensors(display, layout, &p).await,
            #[cfg(feature = "has-grove-sensors")]
            ActiveView::ExtI2cScan => self.draw_ext_i2c_scan(display, layout, &p).await,
            #[cfg(feature = "has-grove-sensors")]
            ActiveView::ExtCan => self.draw_ext_can(display, layout, &p).await,
            ActiveView::ScriptRunner => self.draw_script_runner(display, layout, &p).await,
            _ => {}
        }
        self.draw_footer(display, layout, strip_y, &p);
    }
}
