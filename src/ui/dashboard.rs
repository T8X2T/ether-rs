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
    ext::gps::GpsBaud,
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
    BleLive { advert_mode: bool },
    BleDetail,
    UsbDucky,
    UsbRemote,
    UsbMsc,
    AudioPlayer,
    AudioMic,
    Nrf24Scanner,
    Nrf24Sniffer,
    ExtGps,
    ExtSensors,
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
    pub ir_signal_selected: usize,
    pub analyzer_rssi: [i16; 7],
    pub analyzer_peak_idx: usize,
    pub analyzer_peak_dbm: i16,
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
    pub battery_charging: bool,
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

impl DashboardState {
    pub fn new() -> Self {
        let mut rssi_history = Deque::new();
        let _ = rssi_history.push_back(-110);
        Self {
            nav: MenuNavigator::new(),
            active_view: ActiveView::Menu,
            active_title: MenuId::Root.title(),
            freq_mhz: 433.92,
            rssi_history,
            pulse_count: 0,
            last_decoded: None,
            last_ir: None,
            ir_raw_pulses: 0,
            tvbgone_sent: 0,
            tvbgone_total: 0,
            tvbgone_proto: "Ready",
            tvbgone_running: false,
            ir_pin_mode: IrPinMode::Onboard,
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
            dir_path: {
                let mut p = String::new();
                let _ = p.push('/');
                p
            },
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
            sd_cap_label: {
                let mut s = String::new();
                let _ = s.push_str("0 B");
                s
            },
            file_preview: FilePreview::empty(EtherFolder::SubGhz, ""),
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
            ir_signal_selected: 0,
            analyzer_rssi: [-120; 7],
            analyzer_peak_idx: 4,
            analyzer_peak_dbm: -120,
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
            battery_charging: false,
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

    pub fn set_dir_page(&mut self, page: DirPage) {
        self.dir_page = page;
        self.dir_loading = false;
        if self.dir_selected >= self.dir_page.entries.len() {
            self.dir_selected = 0;
        }
        if matches!(self.active_view, ActiveView::FileBrowser(_)) {
            self.dirty_body = true;
        }
    }

    pub fn set_file_preview(&mut self, preview: FilePreview) {
        self.file_preview = preview;
        self.ir_signal_selected = 0;
        self.active_view = ActiveView::FilePreview;
        self.active_title = "File Inspector";
        self.dirty_status = true;
        self.dirty_body = true;
    }

    pub fn selected_dir_entry(&self) -> Option<&DirEntry> {
        self.dir_page.entries.get(self.dir_selected)
    }

    pub fn navigate_selected_dir(&mut self) -> bool {
        let Some(entry) = self.selected_dir_entry().cloned() else {
            return false;
        };
        if !entry.is_dir {
            return false;
        }
        if entry.name.as_str() == ".." {
            pop_path_segment(&mut self.dir_path);
        } else {
            push_path_segment(&mut self.dir_path, entry.name.as_str());
        }
        self.dir_selected = 0;
        self.dir_loading = true;
        self.dirty_body = true;
        true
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

    pub fn record_input(&mut self, delta: i8, label: &'static str) {
        self.encoder_ticks = self.encoder_ticks.saturating_add(delta as i32);
        self.last_input_label = label;
        if self.active_view == ActiveView::DeviceInfo {
            self.dirty_body = true;
        }
    }

    pub fn move_selection(&mut self, delta: i8) {
        self.record_input(delta, if delta > 0 { "ENC CW" } else { "ENC CCW" });
        match self.active_view {
            ActiveView::Menu => {
                self.nav.move_by(delta);
                self.dirty_body = true;
            }
            ActiveView::FileBrowser(_) => {
                wrap_index(&mut self.dir_selected, self.dir_page.entries.len(), delta);
                self.lfn_marquee_tick = 0;
                self.dirty_body = true;
            }
            ActiveView::FileViewer => {
                let next = (self.viewer_scroll as isize + delta as isize).max(0) as usize;
                self.viewer_scroll = next;
                self.dirty_body = true;
            }
            ActiveView::FileActions => {
                let len = self.available_file_actions().len();
                wrap_index(&mut self.file_action_selected, len, delta);
                self.dirty_body = true;
            }
            ActiveView::ConfirmDelete => {
                if delta != 0 {
                    self.confirm_delete_yes = !self.confirm_delete_yes;
                    self.dirty_body = true;
                }
            }
            ActiveView::QwertyKeyboard => {
                self.qwerty.rotate(delta as i16);
                self.dirty_body = true;
            }
            ActiveView::AudioPlayer => {
                wrap_index(&mut self.audio_selected, BUILTIN_RTTTLS.len() + 2, delta);
                self.dirty_body = true;
            }
            ActiveView::IrUniversal => {
                // Row 0 = Category cycle, Row 1 = Auto-Sweep All, Rows 2.. = individual brand/action codes
                let total = self.ir_univ_category.codes().len() + 2;
                wrap_index(&mut self.ir_univ_selected, total, delta);
                self.dirty_body = true;
            }
            ActiveView::UsbRemote => {
                wrap_index(&mut self.usb_remote_selected, 9, delta);
                self.dirty_body = true;
            }
            ActiveView::Nrf24Sniffer => {
                let next = (self.nrf24_channel as isize + delta as isize).rem_euclid(126) as u8;
                self.nrf24_channel = next;
                self.dirty_body = true;
            }
            ActiveView::FilePreview if self.file_preview.ir_signals.len() > 1 => {
                wrap_index(
                    &mut self.ir_signal_selected,
                    self.file_preview.ir_signals.len(),
                    delta,
                );
                self.dirty_body = true;
            }
            ActiveView::NfcLive => {
                if self.last_nfc_type == Some(NfcDeviceType::EmvIsoDep) {
                    if delta != 0 {
                        self.nfc_emv_mask_pan = !self.nfc_emv_mask_pan;
                        self.dirty_body = true;
                    }
                } else if (self.nfc_blocks > 0 || self.nfc_pages > 0) && delta != 0 {
                    self.open_nfc_inspector(false);
                }
            }
            ActiveView::NfcInspector => {
                let next = (self.nfc_inspect_offset as isize + delta as isize).max(0) as usize;
                self.nfc_inspect_offset = next.min(512);
                self.dirty_body = true;
            }
            ActiveView::WifiScan => {
                wrap_index(
                    &mut self.wifi_selected,
                    self.wifi_aps.as_slice().len(),
                    delta,
                );
                self.dirty_body = true;
            }
            ActiveView::SubGhzWaterfall => {
                let mut cur = self.waterfall_cursor_bin as usize;
                wrap_index(&mut cur, WATERFALL_BINS, delta);
                self.waterfall_cursor_bin = cur as u8;
                self.dirty_body = true;
            }
            ActiveView::SubGhzCustomTx => {
                if !self.custom_tx_editing {
                    wrap_index(&mut self.custom_tx_row, 7, delta);
                } else {
                    match self.custom_tx_row {
                        0 => {
                            self.custom_tx_freq_mhz =
                                step_valid_cc1101_freq(self.custom_tx_freq_mhz, delta);
                        }
                        1 => {
                            if delta != 0 {
                                self.custom_tx_mod = self.custom_tx_mod.next();
                            }
                        }
                        2 => {
                            if delta != 0 {
                                self.custom_tx_proto = self.custom_tx_proto.next();
                            }
                        }
                        3 => {
                            // Adjust the selected hex nibble (0 = LSB .. 5 = MSB of 24-bit payload)
                            let shift = (self.custom_tx_digit % 6) * 4;
                            let nib = ((self.custom_tx_payload >> shift) & 0x0F) as i32;
                            let next_nib = (nib + delta as i32).rem_euclid(16) as u32;
                            self.custom_tx_payload = (self.custom_tx_payload & !(0x0Fu32 << shift))
                                | (next_nib << shift);
                        }
                        4 => {
                            let next = (self.custom_tx_btn as i32 + delta as i32).rem_euclid(16);
                            self.custom_tx_btn = next as u8;
                        }
                        5 => {
                            let next = (self.custom_tx_repeats as i32 + delta as i32).clamp(1, 10);
                            self.custom_tx_repeats = next as u8;
                        }
                        _ => {}
                    }
                }
                self.dirty_body = true;
            }
            ActiveView::BleLive { advert_mode: false } => {
                wrap_index(
                    &mut self.ble_selected,
                    self.ble_devices.as_slice().len(),
                    delta,
                );
                self.dirty_body = true;
            }
            _ => {}
        }
    }

    pub fn select(&mut self) -> Option<MenuAction> {
        let entry = self.nav.selected_item()?;
        match entry.action {
            MenuAction::OpenSubmenu(sub) => {
                self.nav.enter_submenu(sub);
                self.active_view = ActiveView::Menu;
                self.active_title = self.nav.list.title;
                self.dirty_status = true;
                self.dirty_body = true;
                None
            }
            MenuAction::SubGhzRead => {
                self.active_view = ActiveView::SubGhzLive;
                self.active_title = "Sub-GHz RX";
                self.pulse_count = 0;
                self.last_decoded = None;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::SubGhzFreqAnalyzer => {
                self.active_view = ActiveView::SubGhzAnalyzer;
                self.active_title = "Freq Analyzer";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::SubGhzWaterfall => {
                self.active_view = ActiveView::SubGhzWaterfall;
                self.active_title = "RF Waterfall";
                self.waterfall_cursor_bin = (WATERFALL_BINS / 2) as u8;
                self.waterfall_peak_bin = (WATERFALL_BINS / 2) as u8;
                self.waterfall_peak_dbm = -120;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::SubGhzCustomTx => {
                self.active_view = ActiveView::SubGhzCustomTx;
                self.active_title = "Custom RF TX";
                self.custom_tx_row = 0;
                self.custom_tx_editing = false;
                if band_for_freq(self.freq_mhz).is_some() {
                    self.custom_tx_freq_mhz = self.freq_mhz;
                }
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::SubGhzCycleFreq => {
                self.cycle_freq();
                Some(entry.action)
            }
            MenuAction::SubGhzSaved => {
                self.enter_file_browser(
                    EtherFolder::SubGhz,
                    EtherFolder::SubGhz.full_path(),
                    "Saved .sub",
                );
                Some(entry.action)
            }
            MenuAction::IrRead => {
                self.active_view = ActiveView::IrLive;
                self.active_title = "IR Receiver";
                self.last_ir = None;
                self.ir_raw_pulses = 0;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::IrTvBGone => {
                self.active_view = ActiveView::IrTvBGone;
                self.active_title = "IR TV-B-Gone";
                self.tvbgone_sent = 0;
                self.tvbgone_proto = "Starting";
                self.tvbgone_running = true;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::IrUniversal => {
                self.active_view = ActiveView::IrUniversal;
                self.active_title = "IR Universal";
                self.ir_univ_selected = 0;
                self.ir_univ_sweeping = false;
                self.ir_univ_sent = 0;
                self.ir_univ_total = self.ir_univ_category.codes().len() as u8;
                self.ir_univ_brand = "Ready";
                self.ir_univ_action = "";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::IrCyclePins => {
                self.ir_pin_mode = self.ir_pin_mode.next();
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::IrSaved => {
                self.enter_file_browser(
                    EtherFolder::Infrared,
                    EtherFolder::Infrared.full_path(),
                    "Saved .ir Files",
                );
                Some(entry.action)
            }
            MenuAction::NfcReadTag
            | MenuAction::NfcMifareDump
            | MenuAction::NfcEmvRead
            | MenuAction::NfcSrixRead => {
                self.active_view = ActiveView::NfcLive;
                self.active_title = match entry.action {
                    MenuAction::NfcMifareDump => "NFC Dump",
                    MenuAction::NfcEmvRead => "EMV Reader",
                    MenuAction::NfcSrixRead => "SRIX4K / ST25TB",
                    _ => "NFC Reader",
                };
                self.last_nfc_type = None;
                self.last_nfc_uid.clear();
                self.last_nfc_atqa = [0; 2];
                self.last_nfc_sak = 0;
                self.nfc_blocks = 0;
                self.nfc_pages = 0;
                self.nfc_emv_mask_pan = true;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::NfcSaved => {
                self.enter_file_browser(
                    EtherFolder::Nfc,
                    EtherFolder::Nfc.full_path(),
                    "Saved .nfc Files",
                );
                Some(entry.action)
            }
            MenuAction::WifiScanAps => {
                self.active_view = ActiveView::WifiScan;
                self.active_title = "Wi-Fi Scan";
                self.wifi_aps.clear();
                self.wifi_selected = 0;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::WifiToggleHopMode => {
                self.wifi_hop_all = !self.wifi_hop_all;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::WifiWebUi => {
                self.active_view = ActiveView::WifiWebUi;
                self.active_title = "Wi-Fi WebUI";
                self.webui_running = false;
                self.webui_clients = 0;
                self.webui_requests = 0;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::WifiEvilPortal => {
                self.active_view = ActiveView::WifiWebUi;
                self.active_title = "Evil Portal";
                self.webui_running = false;
                self.webui_clients = 0;
                self.webui_requests = 0;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::WifiEditApConfig => Some(entry.action),
            MenuAction::WifiStaConnect => {
                let init = self.wifi_sta_ssid.clone();
                self.open_qwerty(
                    KeyboardPurpose::WifiStaSsid,
                    init.as_str(),
                    ActiveView::Menu,
                    self.nav.current.title(),
                );
                Some(entry.action)
            }
            MenuAction::WifiBeaconSpam => {
                self.open_wifi_attack(WifiOpMode::BeaconSpam, [0; 6], 0);
                Some(entry.action)
            }
            MenuAction::WifiPcapCapture => {
                self.open_wifi_attack(WifiOpMode::PcapCapture, [0; 6], 0);
                Some(entry.action)
            }
            MenuAction::WifiDeauthSelected => {
                if let Some((bssid, channel)) = self.selected_wifi_ap() {
                    self.open_wifi_attack(WifiOpMode::Deauth, bssid, channel);
                    Some(entry.action)
                } else {
                    None
                }
            }
            MenuAction::BleScan => {
                self.active_view = ActiveView::BleLive { advert_mode: false };
                self.active_title = "BLE Scan";
                self.ble_devices.clear();
                self.ble_selected = 0;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::BleAdvertIBeacon => {
                self.active_view = ActiveView::BleLive { advert_mode: true };
                self.active_title = "BLE Advert";
                self.ble_advert_count = 0;
                self.ble_advert_label = "iBeacon (Apple)";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::BleAdvertSwiftPair => {
                self.active_view = ActiveView::BleLive { advert_mode: true };
                self.active_title = "BLE Advert";
                self.ble_advert_count = 0;
                self.ble_advert_label = "SwiftPair (Win11)";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::BleAdvertApple => {
                self.active_view = ActiveView::BleLive { advert_mode: true };
                self.active_title = "BLE Advert";
                self.ble_advert_count = 0;
                self.ble_advert_label = "Apple Continuity";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::BleAdvertFastPair => {
                self.active_view = ActiveView::BleLive { advert_mode: true };
                self.active_title = "BLE Advert";
                self.ble_advert_count = 0;
                self.ble_advert_label = "Android FastPair";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::BleAdvertSamsung => {
                self.active_view = ActiveView::BleLive { advert_mode: true };
                self.active_title = "BLE Advert";
                self.ble_advert_count = 0;
                self.ble_advert_label = "Samsung EasySetup";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::UsbRunScript => {
                self.enter_file_browser(
                    EtherFolder::Scripts,
                    EtherFolder::Scripts.full_path(),
                    "USB /scripts",
                );
                Some(entry.action)
            }
            MenuAction::UsbQuickTest => {
                self.enter_ducky_view("QUICK_TEST.TXT");
                Some(entry.action)
            }
            MenuAction::UsbRemote => {
                self.active_view = ActiveView::UsbRemote;
                self.active_title = "USB Remote";
                self.usb_remote_selected = 0;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::UsbMsc => {
                self.active_view = ActiveView::UsbMsc;
                self.active_title = "USB SD (MSC)";
                self.usb_msc_mounted = true;
                self.usb_msc_reads = 0;
                self.usb_msc_writes = 0;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::FilesRoot => {
                self.enter_file_browser(EtherFolder::SubGhz, "/", "SD Explorer /");
                Some(entry.action)
            }
            MenuAction::FilesSubghz => {
                self.enter_file_browser(
                    EtherFolder::SubGhz,
                    EtherFolder::SubGhz.full_path(),
                    "Files /subghz",
                );
                Some(entry.action)
            }
            MenuAction::FilesInfrared => {
                self.enter_file_browser(
                    EtherFolder::Infrared,
                    EtherFolder::Infrared.full_path(),
                    "Files /infrared",
                );
                Some(entry.action)
            }
            MenuAction::FilesNfc => {
                self.enter_file_browser(
                    EtherFolder::Nfc,
                    EtherFolder::Nfc.full_path(),
                    "Files /nfc",
                );
                Some(entry.action)
            }
            MenuAction::FilesScripts => {
                self.enter_file_browser(
                    EtherFolder::Scripts,
                    EtherFolder::Scripts.full_path(),
                    "Files /scripts",
                );
                Some(entry.action)
            }
            MenuAction::FilesAudio => {
                self.enter_file_browser(
                    EtherFolder::Audio,
                    EtherFolder::Audio.full_path(),
                    "Files /audio",
                );
                Some(entry.action)
            }
            MenuAction::AudioRtttlPlayer => {
                self.active_view = ActiveView::AudioPlayer;
                self.active_title = "I2S RTTTL Synth";
                self.audio_selected = 0;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::AudioMicRecorder => {
                self.active_view = ActiveView::AudioMic;
                self.active_title = "PDM Mic .WAV";
                self.audio_vu_pct = 0;
                self.audio_rec_secs = 0;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::Nrf24Scanner => {
                self.active_view = ActiveView::Nrf24Scanner;
                self.active_title = "nRF24 2.4G Scan";
                self.nrf24_detected = None;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::Nrf24Sniffer => {
                self.active_view = ActiveView::Nrf24Sniffer;
                self.active_title = "nRF24 ESB Monitor";
                self.nrf24_detected = None;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ExtGps => {
                self.active_view = ActiveView::ExtGps;
                self.active_title = "GPS NMEA";
                self.gps_logging = false;
                self.gps_points = 0;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ExtSensors => {
                self.active_view = ActiveView::ExtSensors;
                self.active_title = "Grove Sensors";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ScriptsBrowse => {
                self.enter_file_browser(
                    EtherFolder::Scripts,
                    EtherFolder::Scripts.full_path(),
                    "Scripts /scripts",
                );
                Some(entry.action)
            }
            MenuAction::ScriptRunBuiltin(_) => {
                self.enter_script_runner();
                Some(entry.action)
            }
            MenuAction::FilesSdInfo => {
                self.active_view = ActiveView::SdInfo;
                self.active_title = "SD Card Info";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigBatteryPmic => {
                self.active_view = ActiveView::BatteryPmic;
                self.active_title = "Battery & PMIC";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigDeviceInfo => {
                self.active_view = ActiveView::DeviceInfo;
                self.active_title = "Device Info";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigDisplayBrightness => {
                self.display_brightness = self.display_brightness.next();
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigTheme => {
                self.theme = self.theme.next();
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigRotation => {
                self.rotation = self.rotation.next();
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigScreenTimeout => {
                self.screen_timeout_s = self.screen_timeout_s.next();
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigBootApp => {
                self.boot_app = self.boot_app.next();
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigKeymap => {
                self.keymap = self.keymap.next();
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigVolume => {
                self.volume = if self.volume >= 100 {
                    0
                } else {
                    (self.volume + 10).min(100)
                };
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigOtgBoost => {
                self.otg_boost = !self.otg_boost;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigLedColor => {
                self.led_color = self.led_color.next();
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigLedBrightness => {
                self.led_brightness = self.led_brightness.next();
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigUsbStorage => {
                self.usb_msc_enabled = !self.usb_msc_enabled;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigSerialCli => {
                self.serial_cli_enabled = !self.serial_cli_enabled;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigDeepSleep => Some(entry.action),
        }
    }

    pub fn enter_file_browser(&mut self, folder: EtherFolder, path: &str, title: &'static str) {
        self.active_view = ActiveView::FileBrowser(folder);
        self.active_title = title;
        self.dir_path.clear();
        let _ = self.dir_path.push_str(path);
        self.dir_page.folder = folder;
        self.dir_page.entries.clear();
        self.dir_page.page = 0;
        self.dir_page.total_entries = 0;
        self.dir_page.available_entries = 0;
        self.dir_page.overflow = false;
        self.dir_selected = 0;
        self.dir_loading = true;
        self.dirty_status = true;
        self.dirty_body = true;
    }

    pub fn enter_ducky_view(&mut self, script_name: &str) {
        self.active_view = ActiveView::UsbDucky;
        self.active_title = "USB Ducky";
        self.ducky_script_name.clear();
        let _ = self.ducky_script_name.push_str(script_name);
        self.ducky_reports_sent = 0;
        self.ducky_lines = 0;
        self.ducky_running = true;
        self.dirty_status = true;
        self.dirty_body = true;
    }

    pub fn open_wifi_detail(&mut self) -> bool {
        let Some(ap) = self.wifi_aps.as_slice().get(self.wifi_selected) else {
            return false;
        };
        self.wifi_detail_bssid = ap.bssid;
        self.active_view = ActiveView::WifiDetail;
        self.active_title = "Wi-Fi AP Detail";
        self.dirty_status = true;
        self.dirty_body = true;
        true
    }

    /// `(bssid, channel)` of the currently selected/detail AP, if any.
    pub fn selected_wifi_ap(&self) -> Option<([u8; 6], u8)> {
        let ap = if self.active_view == ActiveView::WifiDetail {
            self.wifi_aps
                .as_slice()
                .iter()
                .find(|a| a.bssid == self.wifi_detail_bssid)
                .or_else(|| self.wifi_aps.as_slice().get(self.wifi_selected))
        } else {
            self.wifi_aps.as_slice().get(self.wifi_selected)
        }?;
        Some((ap.bssid, ap.channel))
    }

    pub fn open_wifi_attack(&mut self, op: WifiOpMode, bssid: [u8; 6], channel: u8) {
        self.wifi_op = op;
        self.wifi_attack_bssid = bssid;
        self.wifi_attack_channel = channel;
        self.wifi_tx_count = 0;
        self.wifi_pcap_eapol = 0;
        self.wifi_pcap_beacons = 0;
        self.wifi_pcap_channel = 0;
        self.active_view = ActiveView::WifiAttack;
        self.active_title = match op {
            WifiOpMode::Deauth => "Wi-Fi Deauth",
            WifiOpMode::BeaconSpam => "Beacon Spam",
            WifiOpMode::PcapCapture => "PCAP Capture",
            WifiOpMode::None => "Wi-Fi",
        };
        self.dirty_status = true;
        self.dirty_body = true;
    }

    /// Clears the active-op mode and all live counters immediately (on Stop).
    pub fn clear_wifi_op(&mut self) {
        self.wifi_op = WifiOpMode::None;
        self.wifi_tx_count = 0;
        self.wifi_pcap_eapol = 0;
        self.wifi_pcap_beacons = 0;
        self.wifi_pcap_channel = 0;
        self.dirty_body = true;
    }

    pub fn open_ble_detail(&mut self) -> bool {
        let Some(dev) = self.ble_devices.as_slice().get(self.ble_selected) else {
            return false;
        };
        self.ble_detail_mac = dev.mac;
        self.active_view = ActiveView::BleDetail;
        self.active_title = "BLE Dev Detail";
        self.dirty_status = true;
        self.dirty_body = true;
        true
    }

    pub fn available_file_actions(&self) -> Vec<FileActionItem, 9> {
        let mut items: Vec<FileActionItem, 9> = Vec::new();
        let has_target = !self.file_action_target.is_empty()
            && self.file_action_target.as_str() != "."
            && self.file_action_target.as_str() != "..";
        if has_target && !self.file_action_is_dir {
            if matches_ext(self.file_action_target.as_str(), "JS")
                || matches_ext(self.file_action_target.as_str(), "BJS")
                || matches_ext(self.file_action_display.as_str(), "JS")
                || matches_ext(self.file_action_display.as_str(), "BJS")
            {
                let _ = items.push(FileActionItem::RunScript);
            }
            let _ = items.push(FileActionItem::ViewTextHex);
        }
        if has_target {
            let _ = items.push(FileActionItem::Copy);
            let _ = items.push(FileActionItem::Move);
        }
        if self.clipboard.is_some() {
            let _ = items.push(FileActionItem::Paste);
        }
        let _ = items.push(FileActionItem::Mkdir);
        if has_target && !self.file_action_is_dir {
            let _ = items.push(FileActionItem::Rename);
            let _ = items.push(FileActionItem::Delete);
        }
        if self.dir_page.total_pages() > 1 {
            let _ = items.push(FileActionItem::NextPage);
        }
        items
    }

    pub fn enter_script_runner(&mut self) {
        self.active_view = ActiveView::ScriptRunner;
        self.active_title = "Script VM";
        self.dirty_status = true;
        self.dirty_body = true;
    }

    pub fn open_file_actions(&mut self, target: &str, is_dir: bool) {
        self.open_file_actions_with_display(target, target, is_dir);
    }

    pub fn open_file_actions_with_display(
        &mut self,
        short_target: &str,
        display_name: &str,
        is_dir: bool,
    ) {
        self.file_action_target.clear();
        let _ = self.file_action_target.push_str(short_target);
        self.file_action_display.clear();
        let _ = self.file_action_display.push_str(display_name);
        self.file_action_is_dir = is_dir;
        self.file_action_selected = 0;
        self.active_view = ActiveView::FileActions;
        self.active_title = "File Actions";
        self.dirty_status = true;
        self.dirty_body = true;
    }

    pub fn open_file_viewer(&mut self, total_size: u32) {
        self.viewer_hex_mode = false;
        self.viewer_scroll = 0;
        self.viewer_window_offset = 0;
        self.viewer_total_size = total_size;
        self.active_view = ActiveView::FileViewer;
        self.active_title = "Text / Hex View";
        self.dirty_status = true;
        self.dirty_body = true;
    }

    pub fn toggle_viewer_mode(&mut self) {
        self.viewer_hex_mode = !self.viewer_hex_mode;
        self.viewer_scroll = 0;
        self.dirty_body = true;
    }

    pub fn open_confirm_delete(&mut self) {
        self.confirm_delete_yes = false;
        self.active_view = ActiveView::ConfirmDelete;
        self.active_title = "Confirm Delete";
        self.dirty_status = true;
        self.dirty_body = true;
    }

    pub fn open_qwerty(
        &mut self,
        purpose: KeyboardPurpose,
        initial: &str,
        return_view: ActiveView,
        return_title: &'static str,
    ) {
        self.qwerty.open(purpose, initial);
        self.qwerty_return_view = return_view;
        self.qwerty_return_title = return_title;
        self.active_view = ActiveView::QwertyKeyboard;
        self.active_title = purpose.title();
        self.dirty_status = true;
        self.dirty_body = true;
    }

    pub fn close_qwerty(&mut self) {
        self.active_view = self.qwerty_return_view;
        self.active_title = self.qwerty_return_title;
        self.dirty_status = true;
        self.dirty_body = true;
    }

    pub fn open_subghz_hex_qwerty(&mut self) {
        let mut hex: String<8> = String::new();
        let _ = write!(hex, "{:06X}", self.custom_tx_payload & 0x00FF_FFFF);
        self.custom_tx_editing = false;
        self.open_qwerty(
            KeyboardPurpose::SubGhzHex,
            hex.as_str(),
            ActiveView::SubGhzCustomTx,
            "Custom RF TX",
        );
    }

    pub fn open_subghz_label_qwerty(&mut self) {
        let init = self.custom_tx_label.clone();
        self.custom_tx_editing = false;
        self.open_qwerty(
            KeyboardPurpose::SubGhzLabel,
            init.as_str(),
            ActiveView::SubGhzCustomTx,
            "Custom RF TX",
        );
    }

    pub fn waterfall_cursor_freq_mhz(&self) -> f64 {
        let band = &WATERFALL_BANDS[(self.waterfall_band_idx as usize) % WATERFALL_BANDS.len()];
        band.freq_for_bin(self.waterfall_cursor_bin as usize)
    }

    pub fn waterfall_cycle_band(&mut self) -> u8 {
        self.waterfall_band_idx = (self.waterfall_band_idx + 1) % (WATERFALL_BANDS.len() as u8);
        self.waterfall_cursor_bin = (WATERFALL_BINS / 2) as u8;
        self.waterfall_peak_bin = (WATERFALL_BINS / 2) as u8;
        self.waterfall_peak_dbm = -120;
        self.dirty_body = true;
        self.waterfall_band_idx
    }

    pub fn waterfall_jump_to_rx(&mut self) -> f64 {
        let freq = self.waterfall_cursor_freq_mhz();
        self.freq_mhz = freq;
        self.active_view = ActiveView::SubGhzLive;
        self.active_title = "Sub-GHz RX";
        self.pulse_count = 0;
        self.last_decoded = None;
        self.dirty_status = true;
        self.dirty_body = true;
        freq
    }

    /// Handles `SEL` in `SubGhzCustomTx`. Returns `true` when `[TX NOW]` is triggered.
    pub fn custom_tx_press_select(&mut self) -> bool {
        match self.custom_tx_row {
            1 => {
                self.custom_tx_mod = self.custom_tx_mod.next();
                self.custom_tx_editing = false;
                self.dirty_body = true;
                false
            }
            2 => {
                self.custom_tx_proto = self.custom_tx_proto.next();
                self.custom_tx_editing = false;
                self.dirty_body = true;
                false
            }
            3 => {
                self.open_subghz_hex_qwerty();
                false
            }
            6 => {
                self.custom_tx_editing = false;
                self.dirty_body = true;
                true
            }
            _ => {
                self.custom_tx_editing = !self.custom_tx_editing;
                self.dirty_body = true;
                false
            }
        }
    }

    /// Handles `HOLD SEL` in `SubGhzCustomTx`: cycles ISM presets on Freq row or opens TX Label QWERTY on Data row.
    pub fn custom_tx_hold_select(&mut self) {
        match self.custom_tx_row {
            0 => {
                self.custom_tx_freq_mhz = if (self.custom_tx_freq_mhz - 315.0).abs() < 1.0 {
                    433.92
                } else if (self.custom_tx_freq_mhz - 433.92).abs() < 1.0 {
                    868.35
                } else if (self.custom_tx_freq_mhz - 868.35).abs() < 1.0 {
                    915.00
                } else {
                    315.00
                };
                self.dirty_body = true;
            }
            3 => {
                self.open_subghz_label_qwerty();
            }
            _ => {}
        }
    }

    /// Builds the `DecodedSubGhz` (or `None` for Raw OOK) for the current Custom TX configuration.
    pub fn build_custom_tx_frame(&mut self) -> (Option<DecodedSubGhz>, u16) {
        match self.custom_tx_proto {
            CustomTxProtocol::RawOok => (None, (self.custom_tx_payload & 0xFFFF) as u16),
            CustomTxProtocol::Princeton24 => {
                let key = ((self.custom_tx_payload & 0x00FF_FFF0)
                    | (self.custom_tx_btn as u32 & 0x0F)) as u64;
                (
                    Some(DecodedSubGhz::fixed(
                        SubGhzProtocol::Princeton,
                        key,
                        24,
                        350,
                    )),
                    0,
                )
            }
            CustomTxProtocol::NiceFlo12 => {
                let key =
                    ((self.custom_tx_payload & 0x0FF0) | (self.custom_tx_btn as u32 & 0x0F)) as u64;
                (
                    Some(DecodedSubGhz::fixed(SubGhzProtocol::NiceFlo, key, 12, 700)),
                    0,
                )
            }
            CustomTxProtocol::SomfyRts => {
                let cnt = self.custom_tx_cnt;
                self.custom_tx_cnt = self.custom_tx_cnt.wrapping_add(1);
                let dec = DecodedSubGhz::somfy_telis(
                    0xA7,
                    self.custom_tx_btn & 0x0F,
                    cnt,
                    self.custom_tx_payload & 0x00FF_FFFF,
                    640,
                );
                (Some(dec), 0)
            }
        }
    }

    pub fn open_nfc_inspector(&mut self, from_file: bool) {
        self.active_view = ActiveView::NfcInspector;
        self.active_title = "NFC Inspector";
        self.nfc_inspect_offset = 0;
        self.nfc_inspect_from_file = from_file;
        self.dirty_status = true;
        self.dirty_body = true;
    }

    pub fn back(&mut self) -> bool {
        if self.active_view == ActiveView::NfcInspector {
            if self.nfc_inspect_from_file {
                self.active_view = ActiveView::FilePreview;
                self.active_title = "File Inspector";
            } else {
                self.active_view = ActiveView::NfcLive;
                self.active_title = "NFC Dump";
            }
            self.dirty_status = true;
            self.dirty_body = true;
            return true;
        }
        if self.active_view == ActiveView::SubGhzCustomTx && self.custom_tx_editing {
            self.custom_tx_editing = false;
            self.dirty_body = true;
            return true;
        }
        if self.active_view == ActiveView::WifiAttack {
            self.clear_wifi_op();
        }
        if self.active_view == ActiveView::WifiDetail {
            self.active_view = ActiveView::WifiScan;
            self.active_title = "Wi-Fi Scan";
            self.dirty_status = true;
            self.dirty_body = true;
            return true;
        }
        if self.active_view == ActiveView::BleDetail {
            self.active_view = ActiveView::BleLive { advert_mode: false };
            self.active_title = "BLE Scan";
            self.dirty_status = true;
            self.dirty_body = true;
            return true;
        }
        if self.active_view == ActiveView::FileViewer {
            let folder = self.dir_page.folder;
            self.active_view = ActiveView::FileBrowser(folder);
            self.active_title = "SD Explorer";
            self.dirty_status = true;
            self.dirty_body = true;
            return true;
        }
        if self.active_view == ActiveView::QwertyKeyboard {
            self.close_qwerty();
            return true;
        }
        if matches!(
            self.active_view,
            ActiveView::FilePreview | ActiveView::FileActions | ActiveView::ConfirmDelete
        ) {
            let folder = self.dir_page.folder;
            self.active_view = ActiveView::FileBrowser(folder);
            self.active_title = "SD Explorer";
            self.dirty_status = true;
            self.dirty_body = true;
            return true;
        }
        if matches!(self.active_view, ActiveView::FileBrowser(_))
            && pop_path_segment(&mut self.dir_path)
        {
            self.dir_selected = 0;
            self.dir_loading = true;
            self.dirty_body = true;
            return true;
        }
        if self.active_view != ActiveView::Menu {
            self.active_view = ActiveView::Menu;
            self.active_title = self.nav.current.title();
            self.dirty_status = true;
            self.dirty_body = true;
            return true;
        }
        if self.nav.pop() {
            self.active_title = self.nav.current.title();
            self.dirty_status = true;
            self.dirty_body = true;
            return true;
        }
        false
    }

    #[cfg(target_arch = "xtensa")]
    pub async fn render_dirty(&mut self, display: &mut impl DisplayPort) {
        let layout = Layout::active();
        let bg = Rgb565::BLACK;
        let y_start = if self.dirty_status {
            0
        } else {
            layout.y(20).max(0) as u16
        };
        let y_end = if self.dirty_body {
            layout.height()
        } else if self.dirty_status {
            (layout.y(30).max(0) as u16).min(layout.height())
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
                    | ActiveView::ExtSensors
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
        let ((pr, pg, pb), (dr, dg, db), (ar, ag, ab)) = self.theme.palette_rgb565();
        let pri = Rgb565::new(pr, pg, pb);
        let sec = Rgb565::WHITE;
        let dim = Rgb565::new(dr, dg, db);
        let warn = Rgb565::RED;
        let chg = Rgb565::new(ar, ag, ab);

        let font = match layout.font().char_width {
            4 => &FONT_4X6,
            8 => &FONT_8X13,
            _ => &FONT_6X10,
        };
        let text_pri = MonoTextStyle::new(font, pri);
        let text_sec = MonoTextStyle::new(font, sec);
        let text_sel = MonoTextStyle::new(font, Rgb565::BLACK);
        let text_warn = MonoTextStyle::new(font, warn);
        let text_chg = MonoTextStyle::new(font, chg);

        if strip_y < layout.header().bottom() {
            if let Some(sec_left) = self.sleep_countdown {
                let _ = Rectangle::new(layout.point(0, 0), layout.panel_size(0, 0, 22))
                    .into_styled(PrimitiveStyle::with_fill(warn))
                    .draw(display);
                let mut msg: String<32> = String::new();
                let _ = write!(msg, "DEEP SLEEP IN {}/3", sec_left);
                let _ = Text::new(&msg, layout.header_point(96), text_sel).draw(display);
            } else if let Some(toast) = self.toast_msg {
                let _ = Rectangle::new(layout.point(0, 0), layout.panel_size(0, 0, 22))
                    .into_styled(PrimitiveStyle::with_fill(pri))
                    .draw(display);
                let _ = Text::new(toast, layout.header_point(8), text_sel).draw(display);
            } else {
                let _ = Text::new(self.active_title, layout.header_point(6), text_pri)
                    .draw(display);

                if BOARD_CAPABILITIES.sd {
                    let sd_style = if self.sd_mounted { text_pri } else { text_warn };
                    let _ = Text::new(
                        if self.sd_mounted { "SD:OK" } else { "NO SD" },
                        layout.header_point(164),
                        sd_style,
                    )
                    .draw(display);
                }

                if BOARD_CAPABILITIES.battery_gauge {
                    let mut bat: String<24> = String::new();
                    format_battery_status(
                        self.battery_soc,
                        self.battery_mv,
                        self.battery_charging,
                        &mut bat,
                    );
                    let bat_style = if self.battery_charging {
                        text_chg
                    } else {
                        text_sec
                    };
                    let _ = Text::new(&bat, layout.header_point(204), bat_style).draw(display);
                }
            }

            let _ = Line::new(
                layout.point(0, 21),
                layout.point(DESIGN_WIDTH as i32 - 1, 21),
            )
            .into_styled(PrimitiveStyle::with_stroke(dim, 1))
            .draw(display);
        }

        match self.active_view {
            ActiveView::Menu => {
                let visible_rows = layout.visible_rows(28, 26, 22, false);
                let start = visible_window_start(self.nav.selected, visible_rows);
                for (row, entry) in self
                    .nav
                    .list
                    .as_slice()
                    .iter()
                    .enumerate()
                    .skip(start)
                    .take(visible_rows)
                {
                    let y = 28 + ((row - start) as i32 * 26);
                    let rect = Rectangle::new(layout.point(8, y), layout.panel_size(8, 8, 22));
                    if row == self.nav.selected {
                        let _ = rect
                            .into_styled(PrimitiveStyle::with_fill(pri))
                            .draw(display);
                        let _ = Text::new(entry.label, layout.point(16, y + 14), text_sel)
                            .draw(display);
                    } else {
                        let _ = rect
                            .into_styled(PrimitiveStyle::with_stroke(dim, 1))
                            .draw(display);
                        let _ = Text::new(entry.label, layout.point(16, y + 14), text_sec)
                            .draw(display);
                    }
                    if matches!(
                        entry.action,
                        MenuAction::ConfigDisplayBrightness
                            | MenuAction::ConfigOtgBoost
                            | MenuAction::ConfigUsbStorage
                            | MenuAction::ConfigSerialCli
                            | MenuAction::ConfigLedColor
                            | MenuAction::ConfigLedBrightness
                            | MenuAction::ConfigKeymap
                            | MenuAction::IrCyclePins
                            | MenuAction::SubGhzCycleFreq
                            | MenuAction::WifiToggleHopMode
                    ) {
                        let st = if row == self.nav.selected {
                            text_sel
                        } else {
                            text_pri
                        };
                        let mut badge: String<12> = String::new();
                        match entry.action {
                            MenuAction::ConfigDisplayBrightness => {
                                let _ = badge.push_str(self.display_brightness.label());
                            }
                            MenuAction::ConfigOtgBoost => {
                                let _ = badge.push_str(if self.otg_boost { "ON" } else { "OFF" });
                            }
                            MenuAction::ConfigUsbStorage => {
                                let _ = badge.push_str(if self.usb_msc_enabled {
                                    "ON"
                                } else {
                                    "OFF"
                                });
                            }
                            MenuAction::ConfigSerialCli => {
                                let _ = badge.push_str(if self.serial_cli_enabled {
                                    "ON"
                                } else {
                                    "OFF"
                                });
                            }
                            MenuAction::ConfigLedColor => {
                                let _ = badge.push_str(self.led_color.label());
                            }
                            MenuAction::ConfigLedBrightness => {
                                let _ = badge.push_str(self.led_brightness.label());
                            }
                            MenuAction::ConfigKeymap => {
                                let _ = badge.push_str(self.keymap.label());
                            }
                            MenuAction::IrCyclePins => {
                                let _ = badge.push_str(self.ir_pin_mode.short_pins());
                            }
                            MenuAction::SubGhzCycleFreq => {
                                let mhz_int = self.freq_mhz as u32;
                                let mhz_frac =
                                    ((self.freq_mhz - mhz_int as f64) * 100.0 + 0.5) as u32;
                                let _ = write!(badge, "{}.{:02}M", mhz_int, mhz_frac);
                            }
                            MenuAction::WifiToggleHopMode => {
                                let _ = badge.push_str(if self.wifi_hop_all {
                                    "ALL"
                                } else {
                                    "1/6/11"
                                });
                            }
                            _ => {}
                        }
                        let _ = Text::new(&badge, layout.point(242, y + 14), st).draw(display);
                    }
                }
            }
            ActiveView::SubGhzLive => {
                let mut hdr: String<40> = String::new();
                let mhz_int = self.freq_mhz as u32;
                let mhz_frac = ((self.freq_mhz - mhz_int as f64) * 100.0 + 0.5) as u32;
                let _ = write!(
                    hdr,
                    "Freq: {}.{:02} MHz   Pulses: {}",
                    mhz_int, mhz_frac, self.pulse_count
                );
                let _ = Text::new(&hdr, layout.point(10, 38), text_pri).draw(display);

                let latest_rssi = self.rssi_history.back().copied().unwrap_or(-120);
                let mut rssi_lbl: String<24> = String::new();
                let _ = write!(rssi_lbl, "RSSI: {} dBm", latest_rssi);
                let _ = Text::new(&rssi_lbl, layout.point(10, 54), text_sec).draw(display);

                let bar_w = (((latest_rssi.clamp(-120, -20) + 120) as i32)
                    * layout.panel_width(10, 14) as i32)
                    / 100;
                let _ = Rectangle::new(layout.point(10, 62), layout.size(bar_w.max(2) as u32, 8))
                    .into_styled(PrimitiveStyle::with_fill(pri))
                    .draw(display);

                let _ = Rectangle::new(layout.point(10, 74), layout.panel_size(10, 10, 48))
                    .into_styled(PrimitiveStyle::with_stroke(dim, 1))
                    .draw(display);

                let mut prev_pt: Option<Point> = None;
                for (i, &rssi) in self.rssi_history.iter().enumerate() {
                    let x = 14 + ((i as i32 * layout.panel_width(14, 14) as i32) / 63);
                    let norm = (rssi.clamp(-120, -20) + 120) as i32;
                    let y = 118 - ((norm * 40) / 100);
                    let pt = layout.point(x, y);
                    if let Some(p0) = prev_pt {
                        let _ = Line::new(p0, pt)
                            .into_styled(PrimitiveStyle::with_stroke(pri, 1))
                            .draw(display);
                    }
                    prev_pt = Some(pt);
                }

                if let Some(dec) = self.last_decoded {
                    let mut p_line: String<48> = String::new();
                    let mut k_line: String<48> = String::new();
                    match dec.protocol {
                        SubGhzProtocol::KeeLoq => {
                            let _ = write!(
                                p_line,
                                "KeeLoq 66b Ser:{:07X} Btn:{:X}",
                                dec.serial, dec.btn
                            );
                            let vl = if dec.keeloq_vlow() { "VL " } else { "" };
                            let rp = if dec.keeloq_repeat() { "RP " } else { "" };
                            let _ = write!(
                                k_line,
                                "Hop:{:08X} {}{}[SEL:TX H:Sv]",
                                dec.keeloq_hop(),
                                vl,
                                rp
                            );
                        }
                        SubGhzProtocol::SomfyTelis => {
                            let _ = write!(
                                p_line,
                                "Somfy {}b {}({:X}) Cnt:{:04X}",
                                dec.bits,
                                somfy_cmd_name(dec.btn),
                                dec.btn,
                                dec.cnt
                            );
                            let _ = write!(
                                k_line,
                                "Addr:{:06X} K:{:02X} [SEL:TX H:Sv]",
                                dec.serial, dec.extra
                            );
                        }
                        _ => {
                            let _ = write!(
                                p_line,
                                "{} {}b TE:{}us",
                                dec.protocol.flipper_name(),
                                dec.bits,
                                dec.te_us
                            );
                            let _ = write!(k_line, "Key: 0x{:X}  [SEL:TX HOLD:Save]", dec.key);
                        }
                    }
                    let _ = Text::new(&p_line, layout.point(10, 136), text_pri).draw(display);
                    let _ = Text::new(&k_line, layout.footer_point(10, 0), text_sec).draw(display);
                } else if self.pulse_count > 0 {
                    let _ = Text::new(
                        "RAW OOK Captured [SEL:TX HOLD:Save]",
                        layout.point(10, 144),
                        text_chg,
                    )
                    .draw(display);
                } else {
                    let _ = Text::new("Waiting OOK frame...", layout.point(10, 144), text_sec)
                        .draw(display);
                }
            }
            ActiveView::SubGhzAnalyzer => {
                const LABELS: [&str; 7] = ["300", "304", "315", "390", "434", "868", "915"];
                let peak_mhz = crate::modules::rf::cc1101::ISM_SCAN_FREQS_MHZ
                    .get(self.analyzer_peak_idx)
                    .copied()
                    .unwrap_or(crate::modules::rf::cc1101::ISM_SCAN_FREQS_MHZ[0]);
                let mut hdr: String<40> = String::new();
                let mhz_int = peak_mhz as u32;
                let mhz_frac = ((peak_mhz - mhz_int as f64) * 100.0 + 0.5) as u32;
                let peak_style = if self.analyzer_peak_dbm
                    > crate::modules::rf::cc1101::PEAK_RSSI_THRESHOLD_DBM
                {
                    text_warn
                } else {
                    text_pri
                };
                let _ = write!(
                    hdr,
                    "Peak: {}.{:02} MHz ({} dBm)",
                    mhz_int, mhz_frac, self.analyzer_peak_dbm
                );
                let _ = Text::new(&hdr, layout.point(10, 36), peak_style).draw(display);

                let peak_bar_idx = crate::modules::rf::cc1101::analyzer_bar_for_freq(peak_mhz);
                for (i, &rssi) in self.analyzer_rssi.iter().enumerate() {
                    let x = 14 + (i as i32 * 42);
                    let norm = (rssi.clamp(-120, -20) + 120) as i32;
                    let h = ((norm * 92) / 100).max(2);
                    let color = if i == peak_bar_idx
                        && self.analyzer_peak_dbm
                            > crate::modules::rf::cc1101::PEAK_RSSI_THRESHOLD_DBM
                    {
                        warn
                    } else {
                        pri
                    };
                    let _ = Rectangle::new(layout.point(x, 142 - h), layout.size(26, h as u32))
                        .into_styled(PrimitiveStyle::with_fill(color))
                        .draw(display);
                    let _ = Text::new(LABELS[i], layout.point(x + 3, 156), text_sec).draw(display);
                }
            }
            ActiveView::SubGhzWaterfall => {
                use crate::modules::rf::waterfall::{WATERFALL_ROWS, rssi_to_rgb565};
                let band =
                    &WATERFALL_BANDS[(self.waterfall_band_idx as usize) % WATERFALL_BANDS.len()];
                let pk_mhz = band.freq_for_bin(self.waterfall_peak_bin as usize);
                let pk_i = pk_mhz as u32;
                let pk_f = ((pk_mhz - pk_i as f64) * 100.0 + 0.5) as u32;
                let cur_mhz = band.freq_for_bin(self.waterfall_cursor_bin as usize);
                let cur_i = cur_mhz as u32;
                let cur_f = ((cur_mhz - cur_i as f64) * 100.0 + 0.5) as u32;

                let mut l1: String<48> = String::new();
                let _ = write!(
                    l1,
                    "{}  Pk:{}.{:02} ({}dBm)",
                    band.label, pk_i, pk_f, self.waterfall_peak_dbm
                );
                let _ = Text::new(&l1, layout.point(6, 33), text_pri).draw(display);

                let mut l2: String<48> = String::new();
                let _ = write!(
                    l2,
                    "Cur:{}.{:02} MHz  {}",
                    cur_i,
                    cur_f,
                    if self.waterfall_psram_ok {
                        "PSRAM 6K"
                    } else {
                        "NO PSRAM"
                    }
                );
                let _ = Text::new(&l2, layout.point(6, 44), text_sec).draw(display);

                // Waterfall plot region: y = 48..144 (96 rows), x = 0..320 (64 bins * 5px)
                const WF_TOP: i32 = 48;
                const WF_BOT: i32 = WF_TOP + WATERFALL_ROWS as i32;
                let wf_top = layout.y(WF_TOP) as u16;
                let wf_bottom = layout.y(WF_BOT) as u16;
                let strip_end = strip_y.saturating_add(STRIP_HEIGHT);
                if let Some(wf) = waterfall {
                    let y0 = wf_top.max(strip_y);
                    let y1 = wf_bottom.min(strip_end);
                    for py in y0..y1 {
                        let age = if wf_bottom > wf_top {
                            ((py - wf_top) as usize * WATERFALL_ROWS)
                                / (wf_bottom - wf_top) as usize
                        } else {
                            0
                        };
                        if let Some(row) = wf.row_at_age(age) {
                            for (bin, &dbm) in row.iter().enumerate() {
                                let col = rssi_to_rgb565(dbm);
                                let _ = waterfall_cell_rect(layout, bin, py)
                                    .into_styled(PrimitiveStyle::with_fill(col))
                                    .draw(display);
                            }
                        }
                    }
                    // Cursor crosshair & peak marker
                    let cur_x = (self.waterfall_cursor_bin as i32) * 5 + 2;
                    let _ = Line::new(
                        layout.point(cur_x, WF_TOP),
                        layout.point(cur_x, WF_BOT - 1),
                    )
                    .into_styled(PrimitiveStyle::with_stroke(sec, 1))
                    .draw(display);
                    let pk_x = (self.waterfall_peak_bin as i32) * 5 + 2;
                    let _ = Rectangle::new(layout.point(pk_x - 1, WF_TOP - 2), layout.size(3, 2))
                        .into_styled(PrimitiveStyle::with_fill(warn))
                        .draw(display);
                } else {
                    let _ = Text::new(
                        "PSRAM unavailable - Waterfall disabled",
                        layout.point(36, 96),
                        text_chg,
                    )
                    .draw(display);
                }

                let _ = Text::new(
                    "[ENC:Cursor  SEL:RX  HOLD:Band]",
                    layout.footer_point(6, 6),
                    text_sec,
                )
                .draw(display);
            }
            ActiveView::SubGhzCustomTx => {
                let f_i = self.custom_tx_freq_mhz as u32;
                let f_f = ((self.custom_tx_freq_mhz - f_i as f64) * 100.0 + 0.5) as u32;
                let mut rows: [String<48>; 7] = [
                    String::new(),
                    String::new(),
                    String::new(),
                    String::new(),
                    String::new(),
                    String::new(),
                    String::new(),
                ];
                let _ = write!(rows[0], "Freq:   {}.{:02} MHz (HOLD:Band)", f_i, f_f);
                let _ = write!(rows[1], "Mod:    {}", self.custom_tx_mod.label());
                let _ = write!(rows[2], "Proto:  {}", self.custom_tx_proto.label());
                if self.custom_tx_label.is_empty() {
                    let _ = write!(
                        rows[3],
                        "Data:   0x{:06X} (SEL:Hex HOLD:Lbl)",
                        self.custom_tx_payload & 0x00FF_FFFF
                    );
                } else {
                    let _ = write!(
                        rows[3],
                        "Data:   0x{:06X} [{}]",
                        self.custom_tx_payload & 0x00FF_FFFF,
                        self.custom_tx_label.as_str()
                    );
                }
                if self.custom_tx_proto == CustomTxProtocol::SomfyRts {
                    let _ = write!(
                        rows[4],
                        "Btn:    0x{:X} ({}) Cnt:{:04X}",
                        self.custom_tx_btn,
                        somfy_cmd_name(self.custom_tx_btn),
                        self.custom_tx_cnt
                    );
                } else {
                    let _ = write!(rows[4], "Btn:    0x{:X}", self.custom_tx_btn);
                }
                let _ = write!(rows[5], "Repeat: {}x burst", self.custom_tx_repeats);
                let _ = write!(rows[6], "[ TX NOW ]");

                for (idx, line) in rows.iter().enumerate() {
                    let y = 26 + (idx as i32) * 18;
                    let selected = idx == self.custom_tx_row;
                    if selected {
                        let fill = if self.custom_tx_editing { chg } else { pri };
                        let _ = Rectangle::new(layout.point(6, y), layout.panel_size(6, 6, 16))
                            .into_styled(PrimitiveStyle::with_fill(fill))
                            .draw(display);
                    }
                    let style = if selected { text_sel } else { text_sec };
                    let _ = Text::new(line.as_str(), layout.point(12, y + 11), style).draw(display);
                }
                let hint = if self.custom_tx_editing {
                    "[ENC:Edit  SEL:Done  HOLD:Digit]"
                } else {
                    "[ENC:Nav  SEL:Edit/TX  BACK:Exit]"
                };
                let _ = Text::new(hint, layout.footer_point(12, 10), text_pri).draw(display);
            }
            ActiveView::IrLive => {
                if let Some(ir) = self.last_ir {
                    let mut l1: String<40> = String::new();
                    let mut l2: String<40> = String::new();
                    let _ = write!(
                        l1,
                        "Proto: {} ({} kHz)",
                        ir.protocol.flipper_name(),
                        ir.protocol.carrier_hz() / 1000
                    );
                    let _ = write!(l2, "Addr: 0x{:04X}  Cmd: 0x{:02X}", ir.address, ir.command);
                    let _ = Text::new(&l1, layout.point(14, 52), text_pri).draw(display);
                    let _ = Text::new(&l2, layout.point(14, 74), text_sec).draw(display);
                    let _ = Text::new(
                        "[SEL: Replay  HOLD: Save .ir]",
                        layout.point(14, 118),
                        text_sec,
                    )
                    .draw(display);
                } else if self.ir_raw_pulses > 0 {
                    let mut l1: String<40> = String::new();
                    let _ = write!(l1, "RAW IR: {} pulses captured", self.ir_raw_pulses);
                    let _ = Text::new(&l1, layout.point(14, 54), text_chg).draw(display);
                    let _ = Text::new(
                        "[SEL: Replay  HOLD: Save .ir]",
                        layout.point(14, 118),
                        text_sec,
                    )
                    .draw(display);
                } else {
                    let mut wait_lbl: String<40> = String::new();
                    let _ = write!(
                        wait_lbl,
                        "Listening IR ({})...",
                        self.ir_pin_mode.short_pins()
                    );
                    let _ = Text::new(&wait_lbl, layout.point(14, 60), text_pri).draw(display);
                }
            }
            ActiveView::IrUniversal => {
                let codes = self.ir_univ_category.codes();
                let mut hdr: String<48> = String::new();
                let _ = write!(
                    hdr,
                    "Cat: {} ({} codes)  [{}]",
                    self.ir_univ_category.label(),
                    codes.len(),
                    self.ir_pin_mode.short_pins()
                );
                let _ = Text::new(&hdr, layout.point(8, 35), text_pri).draw(display);

                if self.ir_univ_sweeping {
                    let mut prog: String<48> = String::new();
                    let _ = write!(
                        prog,
                        "Sweeping {}/{}: {} {}",
                        self.ir_univ_sent,
                        self.ir_univ_total,
                        self.ir_univ_brand,
                        self.ir_univ_action
                    );
                    let _ = Text::new(&prog, layout.point(10, 62), text_chg).draw(display);

                    let _ = Rectangle::new(layout.point(10, 82), layout.panel_size(10, 10, 18))
                        .into_styled(PrimitiveStyle::with_stroke(dim, 1))
                        .draw(display);
                    let total = self.ir_univ_total.max(1) as u32;
                    let progress_width = layout.panel_width(12, 12);
                    let fill_w = ((self.ir_univ_sent as u32) * progress_width) / total;
                    if fill_w > 0 {
                        let _ = Rectangle::new(
                            layout.point(12, 84),
                            layout.size(fill_w.min(progress_width), 14),
                        )
                        .into_styled(PrimitiveStyle::with_fill(pri))
                        .draw(display);
                    }
                    let _ = Text::new("[BACK: Abort Sweep]", layout.point(10, 154), text_warn)
                        .draw(display);
                } else {
                    let rows = layout.visible_rows(52, 19, 17, true);
                    let total_items = codes.len() + 2;
                    let start = if self.ir_univ_selected >= rows {
                        self.ir_univ_selected + 1 - rows
                    } else {
                        0
                    };
                    for idx in start..(start + rows).min(total_items) {
                        let y = 52 + ((idx - start) as i32) * 19;
                        let rect =
                            Rectangle::new(layout.point(8, y - 12), layout.panel_size(8, 8, 17));
                        let st = if idx == self.ir_univ_selected {
                            let _ = rect
                                .into_styled(PrimitiveStyle::with_fill(pri))
                                .draw(display);
                            text_sel
                        } else {
                            text_sec
                        };
                        let mut line: String<48> = String::new();
                        if idx == 0 {
                            let _ = write!(
                                line,
                                "Category: {}  [SEL: Switch]",
                                self.ir_univ_category.label()
                            );
                        } else if idx == 1 {
                            let _ = write!(
                                line,
                                ">> AUTO SWEEP ALL {} ({} codes)",
                                self.ir_univ_category.short_label(),
                                codes.len()
                            );
                        } else {
                            let entry = &codes[idx - 2];
                            let _ = write!(
                                line,
                                "{:<10} {:<11} ({})",
                                entry.brand,
                                entry.action,
                                entry.frame.protocol.flipper_name()
                            );
                        }
                        let _ = Text::new(&line, layout.point(12, y), st).draw(display);
                    }
                    let _ = Text::new(
                        "[ENC:Pick  SEL:TX/Cat  HOLD:Sweep]",
                        layout.footer_point(8, 6),
                        text_chg,
                    )
                    .draw(display);
                }
            }
            ActiveView::NfcLive => {
                let irq_ch = if self.nfc_irq_low { 'L' } else { 'H' };
                let mut hw_line: String<40> = String::new();
                let hw_style = match self.nfc_hw_ok {
                    Some(true) => {
                        let _ = write!(
                            hw_line,
                            "PN532 OK (v{}.{})  IRQ:{}",
                            self.nfc_fw_ver.0, self.nfc_fw_ver.1, irq_ch
                        );
                        text_pri
                    }
                    Some(false) => {
                        let _ = write!(hw_line, "PN532 ERR (0x24)  IRQ:{}", irq_ch);
                        text_warn
                    }
                    None => {
                        let _ = write!(hw_line, "PN532 Probing...  IRQ:{}", irq_ch);
                        text_chg
                    }
                };
                let _ = Text::new(&hw_line, layout.point(14, 38), hw_style).draw(display);

                if let Some(dev_type) = self.last_nfc_type {
                    let mut l1: String<48> = String::new();
                    let mut l2: String<48> = String::new();
                    let mut l3: String<48> = String::new();
                    let mut l4: String<48> = String::new();
                    if dev_type == NfcDeviceType::EmvIsoDep {
                        if let Some(emv) = nfc_dump.and_then(|d| d.emv.as_ref()) {
                            let label = if !emv.app_label.is_empty() {
                                emv.app_label.as_str()
                            } else {
                                emv.brand_name()
                            };
                            let _ = write!(l1, "EMV: {} ({})", label, emv.brand_name());
                            let mut pan_str: String<24> = String::new();
                            emv.format_pan(self.nfc_emv_mask_pan, &mut pan_str);
                            let _ = write!(l2, "PAN: {}", pan_str.as_str());
                            let mut exp_str: String<8> = String::new();
                            emv.format_expiry(&mut exp_str);
                            if let Some(atc) = emv.atc {
                                let _ = write!(l3, "Exp: {}  ATC: {:04X}", exp_str.as_str(), atc);
                            } else {
                                let _ = write!(
                                    l3,
                                    "Exp: {}  SAK: {:02X}",
                                    exp_str.as_str(),
                                    self.last_nfc_sak
                                );
                            }
                            if !emv.cardholder.is_empty() {
                                let _ = write!(l4, "Name: {}", emv.cardholder.as_str());
                            } else {
                                let _ = write!(
                                    l4,
                                    "PAN Mode: {}  [ENC:Toggle]",
                                    if self.nfc_emv_mask_pan {
                                        "MASKED"
                                    } else {
                                        "FULL"
                                    }
                                );
                            }
                        } else {
                            let _ = write!(l1, "Type: EMV ISO-DEP");
                            let _ = write!(l2, "No EMV app responded");
                        }
                        let _ = Text::new(&l1, layout.point(10, 56), text_pri).draw(display);
                        let _ = Text::new(&l2, layout.point(10, 74), text_chg).draw(display);
                        let _ = Text::new(&l3, layout.point(10, 92), text_sec).draw(display);
                        let _ = Text::new(&l4, layout.point(10, 110), text_sec).draw(display);
                        let _ = Text::new(
                            "[ENC:Mask  SEL:Scan  HOLD:Save]",
                            layout.point(10, 144),
                            text_sec,
                        )
                        .draw(display);
                    } else if let Some(amiibo) = nfc_dump.and_then(|d| d.amiibo_info()) {
                        let _ = write!(
                            l1,
                            "NTAG215 (Amiibo) BCC:{}",
                            if amiibo.bcc_valid { "OK" } else { "ERR" }
                        );
                        let _ = l2.push_str("UID:");
                        for &b in &amiibo.uid {
                            let _ = write!(l2, " {:02X}", b);
                        }
                        let _ = write!(
                            l3,
                            "CharID: {:02X}{:02X}{:02X}{:02X} {:02X}{:02X}{:02X}{:02X}",
                            amiibo.char_game_id[0],
                            amiibo.char_game_id[1],
                            amiibo.char_game_id[2],
                            amiibo.char_game_id[3],
                            amiibo.char_game_id[4],
                            amiibo.char_game_id[5],
                            amiibo.char_game_id[6],
                            amiibo.char_game_id[7],
                        );
                        let _ = write!(
                            l4,
                            "135 pgs  Lock: {}",
                            if amiibo.is_locked() { "LOCKED" } else { "OPEN" }
                        );
                        let _ = Text::new(&l1, layout.point(10, 56), text_pri).draw(display);
                        let _ = Text::new(&l2, layout.point(10, 74), text_sec).draw(display);
                        let _ = Text::new(&l3, layout.point(10, 92), text_chg).draw(display);
                        let _ = Text::new(&l4, layout.point(10, 110), text_sec).draw(display);
                        let _ = Text::new(
                            "[ENC:Inspect SEL:Scan H:Save]",
                            layout.point(10, 144),
                            text_sec,
                        )
                        .draw(display);
                    } else {
                        let _ = write!(l1, "Type: {}", dev_type.flipper_name());
                        let _ = l2.push_str("UID :");
                        for &b in &self.last_nfc_uid {
                            let _ = write!(l2, " {:02X}", b);
                        }
                        let ats_len = nfc_dump.map(|d| d.ats.len()).unwrap_or(0);
                        if dev_type == NfcDeviceType::Srix4k {
                            let _ = write!(l3, "Proto: ISO14443-2B (ST25TB)");
                            let _ = write!(l4, "SRIX4K: {}x32b (OTP:0-6)", self.nfc_pages);
                        } else {
                            let _ = write!(
                                l3,
                                "ATQA:{:02X}{:02X} SAK:{:02X} ATS:{}B",
                                self.last_nfc_atqa[0],
                                self.last_nfc_atqa[1],
                                self.last_nfc_sak,
                                ats_len
                            );
                            let _ = write!(
                                l4,
                                "Dump: {} blks / {} pgs",
                                self.nfc_blocks, self.nfc_pages
                            );
                        }
                        let _ = Text::new(&l1, layout.point(10, 56), text_pri).draw(display);
                        let _ = Text::new(&l2, layout.point(10, 74), text_sec).draw(display);
                        let _ = Text::new(&l3, layout.point(10, 92), text_sec).draw(display);
                        let _ = Text::new(&l4, layout.point(10, 110), text_chg).draw(display);
                        let hint = if self.nfc_blocks > 0 || self.nfc_pages > 0 {
                            "[ENC:Inspect SEL:Scan H:Save]"
                        } else {
                            "[SEL: Rescan  HOLD: Save .nfc]"
                        };
                        let _ = Text::new(hint, layout.point(10, 144), text_sec).draw(display);
                    }
                } else {
                    let scan_msg = match self.active_title {
                        "EMV Reader" => "Scanning EMV ISO-DEP...",
                        "SRIX4K / ST25TB" => "Scanning ST25TB (Type-B)...",
                        _ => "Scanning ISO14443A...",
                    };
                    let _ = Text::new(scan_msg, layout.point(14, 70), text_sec).draw(display);
                    let _ = Text::new("Present tag to antenna", layout.point(14, 92), text_sec)
                        .draw(display);
                    let _ = Text::new("[SEL: Rescan  BACK: Menu]", layout.point(14, 138), text_sec)
                        .draw(display);
                }
            }
            ActiveView::NfcInspector => {
                if let Some(dump) = nfc_dump {
                    let mut hdr: String<52> = String::new();
                    let tag_label = if dump.amiibo_info().is_some() {
                        "NTAG215 Amiibo"
                    } else {
                        dump.device_type.flipper_name()
                    };
                    let _ = write!(
                        hdr,
                        "{} ({}b/{}p)",
                        tag_label,
                        dump.blocks.len(),
                        dump.pages.len()
                    );
                    let _ = Text::new(&hdr, layout.point(6, 33), text_pri).draw(display);

                    let mut meta: String<52> = String::new();
                    let _ = meta.push_str("UID:");
                    for &b in dump.uid.iter().take(7) {
                        let _ = write!(meta, "{:02X}", b);
                    }
                    let _ = write!(meta, " SAK:{:02X} ATS:{}B", dump.sak, dump.ats.len());
                    let _ = Text::new(&meta, layout.point(6, 45), text_sec).draw(display);

                    let visible_rows = layout.visible_rows(60, 15, 10, true);
                    if !dump.blocks.is_empty() {
                        // 2 rows (8 bytes each) per 16-byte MIFARE block
                        let total_rows = dump.blocks.len() * 2;
                        let start = self
                            .nfc_inspect_offset
                            .min(total_rows.saturating_sub(visible_rows));
                        for i in 0..visible_rows {
                            let row = start + i;
                            if row >= total_rows {
                                break;
                            }
                            let blk_i = row / 2;
                            let half = row % 2;
                            let slice = &dump.blocks[blk_i][half * 8..(half + 1) * 8];
                            let mut line: String<52> = String::new();
                            let _ =
                                write!(line, "{:03}{}:", blk_i, if half == 0 { 'a' } else { 'b' });
                            for &b in slice {
                                let _ = write!(line, " {:02X}", b);
                            }
                            let _ = line.push_str(" |");
                            for &b in slice {
                                let ch = if (0x20..=0x7E).contains(&b) {
                                    b as char
                                } else {
                                    '.'
                                };
                                let _ = line.push(ch);
                            }
                            let y = 60 + (i as i32) * 15;
                            let is_trailer =
                                !crate::modules::nfc::protocols::is_writable_mifare_block(
                                    blk_i as u8,
                                );
                            let style = if is_trailer { text_chg } else { text_sec };
                            let _ = Text::new(&line, layout.point(6, y), style).draw(display);
                        }
                    } else if !dump.pages.is_empty() {
                        let total_rows = dump.pages.len();
                        let start = self
                            .nfc_inspect_offset
                            .min(total_rows.saturating_sub(visible_rows));
                        let is_srix = dump.device_type == NfcDeviceType::Srix4k;
                        let is_amiibo = dump.amiibo_info().is_some();
                        for i in 0..visible_rows {
                            let pg_i = start + i;
                            if pg_i >= total_rows {
                                break;
                            }
                            let pg = dump.pages[pg_i];
                            let mut line: String<52> = String::new();
                            let pfx = if is_srix { 'B' } else { 'P' };
                            let _ = write!(
                                line,
                                "{}{:03}: {:02X} {:02X} {:02X} {:02X} |",
                                pfx, pg_i, pg[0], pg[1], pg[2], pg[3]
                            );
                            for &b in &pg {
                                let ch = if (0x20..=0x7E).contains(&b) {
                                    b as char
                                } else {
                                    '.'
                                };
                                let _ = line.push(ch);
                            }
                            let note = if is_srix {
                                match pg_i {
                                    0..=4 => " [OTP]",
                                    5..=6 => " [CNT]",
                                    _ => "",
                                }
                            } else {
                                match pg_i {
                                    0..=1 => " [UID]",
                                    2 => " [LOCK]",
                                    3 => " [CC]",
                                    21..=22 if is_amiibo => " [CHAR]",
                                    130..=134 if is_amiibo => " [CFG]",
                                    _ => "",
                                }
                            };
                            let _ = line.push_str(note);
                            let y = 60 + (i as i32) * 15;
                            let protected = !crate::modules::nfc::protocols::is_writable_ntag_page(
                                dump.device_type,
                                pg_i as u8,
                            );
                            let style = if protected { text_chg } else { text_sec };
                            let _ = Text::new(&line, layout.point(6, y), style).draw(display);
                        }
                    } else {
                        let _ =
                            Text::new("No blocks/pages in dump", layout.point(14, 88), text_sec)
                                .draw(display);
                    }
                    let _ = Text::new(
                        "[ENC:Scroll  SEL:Write  HOLD:Emu]",
                        layout.point(6, 160),
                        text_pri,
                    )
                    .draw(display);
                } else {
                    let _ = Text::new("No NFC dump staged", layout.point(14, 88), text_warn)
                        .draw(display);
                }
            }
            ActiveView::IrTvBGone => {
                let mut hdr: String<40> = String::new();
                let state_str = if self.tvbgone_running {
                    "SWEEPING"
                } else {
                    "DONE"
                };
                let _ = write!(hdr, "TV-B-Gone: {} ({})", self.tvbgone_proto, state_str);
                let _ = Text::new(&hdr, layout.point(14, 48), text_pri).draw(display);

                let total = self.tvbgone_total.max(1) as i32;
                let progress_width = layout.panel_width(15, 15) as i32;
                let fill_w = (((self.tvbgone_sent as i32) * progress_width) / total)
                    .clamp(2, progress_width);
                let _ = Rectangle::new(layout.point(14, 66), layout.panel_size(14, 14, 12))
                    .into_styled(PrimitiveStyle::with_stroke(dim, 1))
                    .draw(display);
                let _ = Rectangle::new(layout.point(15, 67), layout.size(fill_w as u32, 10))
                    .into_styled(PrimitiveStyle::with_fill(pri))
                    .draw(display);

                let mut prog: String<32> = String::new();
                let _ = write!(prog, "Code: {} / {}", self.tvbgone_sent, self.tvbgone_total);
                let _ = Text::new(&prog, layout.point(14, 102), text_sec).draw(display);
                let _ = Text::new("[BACK: Abort]", layout.point(14, 134), text_sec).draw(display);
            }
            ActiveView::WifiScan => {
                let aps = self.wifi_aps.as_slice();
                let mut hdr: String<40> = String::new();
                let hop_label = if self.wifi_hop_all {
                    "ALL 1-13"
                } else {
                    "ch 1/6/11"
                };
                let _ = write!(hdr, "Wi-Fi APs: {} ({})", aps.len(), hop_label);
                let _ = Text::new(&hdr, layout.point(10, 36), text_pri).draw(display);
                if aps.is_empty() {
                    let _ = Text::new("Passive scan waiting...", layout.point(10, 66), text_sec)
                        .draw(display);
                } else {
                    let rows = layout.visible_rows(54, 22, 18, true);
                    let start = if self.wifi_selected >= rows {
                        self.wifi_selected + 1 - rows
                    } else {
                        0
                    };
                    for (idx, ap) in aps.iter().enumerate().skip(start).take(rows) {
                        let y = 54 + ((idx - start) as i32 * 22);
                        let rect =
                            Rectangle::new(layout.point(8, y - 12), layout.panel_size(8, 8, 18));
                        let st = if idx == self.wifi_selected {
                            let _ = rect
                                .into_styled(PrimitiveStyle::with_fill(pri))
                                .draw(display);
                            text_sel
                        } else {
                            text_sec
                        };
                        let name = if ap.hidden_ssid {
                            "<hidden>"
                        } else {
                            ap.ssid.as_str()
                        };
                        let trunc_name = name
                            .char_indices()
                            .nth(16)
                            .map_or(name, |(idx, _)| &name[..idx]);
                        let mut line: String<52> = String::new();
                        let _ = write!(
                            line,
                            "{:<16} c{:02} {:>3} {}",
                            trunc_name,
                            ap.channel,
                            ap.rssi,
                            ap.auth.as_str()
                        );
                        let _ = Text::new(&line, layout.point(12, y), st).draw(display);
                    }
                }
                let _ = Text::new(
                    "[ENC: Scroll  SEL: Detail  BACK: Stop]",
                    layout.footer_point(10, 0),
                    text_sec,
                )
                .draw(display);
            }
            ActiveView::WifiWebUi => {
                let status_str = if self.webui_running {
                    "RUNNING"
                } else {
                    "STARTING..."
                };
                let status_style = if self.webui_running {
                    text_pri
                } else {
                    text_sec
                };
                let ap_cfg = crate::modules::wifi::webui::get_ap_config();
                let auth_tok = crate::modules::wifi::webui::format_auth_token();
                let mut l1: String<48> = String::new();
                let mut l2: String<48> = String::new();
                let mut l3: String<48> = String::new();
                let mut l4: String<48> = String::new();
                let _ = write!(l1, "Status : {}  (192.168.4.1)", status_str);
                let _ = write!(l2, "SSID   : {} (Ch 6)", ap_cfg.ssid.as_str());
                let _ = write!(l3, "Pass   : {}", ap_cfg.pass.as_str());
                let _ = write!(
                    l4,
                    "Tok: {}  Cli:{} Req:{}",
                    auth_tok.as_str(),
                    self.webui_clients,
                    self.webui_requests
                );
                let _ = Text::new(&l1, layout.point(14, 46), status_style).draw(display);
                let _ = Text::new(&l2, layout.point(14, 70), text_sec).draw(display);
                let _ = Text::new(&l3, layout.point(14, 94), text_chg).draw(display);
                let _ = Text::new(&l4, layout.point(14, 118), text_sec).draw(display);
                let _ = Text::new(
                    "[SEL: Edit AP  BACK: Stop SoftAP]",
                    layout.footer_point(14, 0),
                    text_sec,
                )
                .draw(display);
            }
            ActiveView::WifiAttack => {
                let mut l1: String<48> = String::new();
                let mut l2: String<48> = String::new();
                let mut l3: String<48> = String::new();
                match self.wifi_op {
                    WifiOpMode::Deauth => {
                        let _ = write!(
                            l1,
                            "Tgt: {:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
                            self.wifi_attack_bssid[0],
                            self.wifi_attack_bssid[1],
                            self.wifi_attack_bssid[2],
                            self.wifi_attack_bssid[3],
                            self.wifi_attack_bssid[4],
                            self.wifi_attack_bssid[5]
                        );
                        let _ = write!(
                            l2,
                            "Ch: {}   TX Deauth: {}",
                            self.wifi_attack_channel, self.wifi_tx_count
                        );
                        let _ = write!(l3, "Mode: Targeted (broadcast AP)");
                    }
                    WifiOpMode::BeaconSpam => {
                        let _ = write!(l1, "Mode: Funny Spam");
                        let _ = write!(l2, "TX Beacons: {}", self.wifi_tx_count);
                        let _ = write!(l3, "Channels: 1 / 6 / 11");
                    }
                    WifiOpMode::PcapCapture => {
                        let _ = write!(
                            l1,
                            "EAPOL: {}   Beacon: {}",
                            self.wifi_pcap_eapol, self.wifi_pcap_beacons
                        );
                        let _ = write!(l2, "Ch: {}", self.wifi_pcap_channel);
                        let _ = write!(l3, "Saving /ether/pcaps/CAP_*.PCA");
                    }
                    WifiOpMode::None => {
                        let _ = write!(l1, "Idle");
                    }
                }
                let _ = Text::new(&l1, layout.point(12, 44), text_pri).draw(display);
                let _ = Text::new(&l2, layout.point(12, 68), text_sec).draw(display);
                let _ = Text::new(&l3, layout.point(12, 92), text_chg).draw(display);
                let _ = Text::new("[SEL/BACK: Stop & Clear]", layout.point(12, 150), text_sec)
                    .draw(display);
            }
            ActiveView::WifiDetail => {
                let ap_opt = self
                    .wifi_aps
                    .as_slice()
                    .iter()
                    .find(|a| a.bssid == self.wifi_detail_bssid)
                    .or_else(|| self.wifi_aps.as_slice().get(self.wifi_selected));
                if let Some(ap) = ap_opt {
                    let mut l1: String<44> = String::new();
                    let mut l2: String<44> = String::new();
                    let mut l3: String<44> = String::new();
                    let mut l4: String<44> = String::new();
                    let ssid = if ap.hidden_ssid {
                        "<hidden>"
                    } else {
                        ap.ssid.as_str()
                    };
                    let _ = write!(l1, "SSID : {}", ssid);
                    let _ = write!(
                        l2,
                        "BSSID: {:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
                        ap.bssid[0],
                        ap.bssid[1],
                        ap.bssid[2],
                        ap.bssid[3],
                        ap.bssid[4],
                        ap.bssid[5]
                    );
                    let _ = write!(l3, "Ch   : {}   RSSI: {} dBm", ap.channel, ap.rssi);
                    let _ = write!(
                        l4,
                        "Auth : {}   Type: {}",
                        ap.auth.as_str(),
                        if ap.is_probe_resp {
                            "ProbeRsp"
                        } else {
                            "Beacon"
                        }
                    );
                    let _ = Text::new(&l1, layout.point(12, 44), text_pri).draw(display);
                    let _ = Text::new(&l2, layout.point(12, 68), text_sec).draw(display);
                    let _ = Text::new(&l3, layout.point(12, 92), text_sec).draw(display);
                    let _ = Text::new(&l4, layout.point(12, 116), text_chg).draw(display);
                } else {
                    let _ = Text::new("AP no longer in table", layout.point(12, 68), text_warn)
                        .draw(display);
                }
                let _ = Text::new(
                    "[SEL: Join STA  HOLD: Deauth  BACK: Scan]",
                    layout.point(12, 150),
                    text_sec,
                )
                .draw(display);
            }
            ActiveView::BleLive { advert_mode } => {
                if advert_mode {
                    let _ = Text::new("BLE Advertising Active", layout.point(14, 48), text_pri)
                        .draw(display);
                    let _ = Text::new(self.ble_advert_label, layout.point(14, 72), text_sec)
                        .draw(display);
                    let mut cnt: String<32> = String::new();
                    let _ = write!(cnt, "Adv PDUs: {}", self.ble_advert_count);
                    let _ = Text::new(&cnt, layout.point(14, 96), text_sec).draw(display);
                    let _ = Text::new("[BACK: Stop Advert]", layout.point(14, 134), text_sec)
                        .draw(display);
                } else {
                    let devs = self.ble_devices.as_slice();
                    let mut hdr: String<32> = String::new();
                    let _ = write!(hdr, "BLE Devices: {}", devs.len());
                    let _ = Text::new(&hdr, layout.point(10, 36), text_pri).draw(display);
                    if devs.is_empty() {
                        let _ = Text::new("Listening ADV_IND...", layout.point(10, 66), text_sec)
                            .draw(display);
                    } else {
                        let rows = layout.visible_rows(54, 22, 18, true);
                        let start = if self.ble_selected >= rows {
                            self.ble_selected + 1 - rows
                        } else {
                            0
                        };
                        for (idx, dev) in devs.iter().enumerate().skip(start).take(rows) {
                            let y = 54 + ((idx - start) as i32 * 22);
                            let rect = Rectangle::new(
                                layout.point(8, y - 12),
                                layout.panel_size(8, 8, 18),
                            );
                            let st = if idx == self.ble_selected {
                                let _ = rect
                                    .into_styled(PrimitiveStyle::with_fill(pri))
                                    .draw(display);
                                text_sel
                            } else {
                                text_sec
                            };
                            let dev_name = if dev.name.is_empty() {
                                "<unnamed>"
                            } else {
                                dev.name.as_str()
                            };
                            let trunc = dev_name
                                .char_indices()
                                .nth(16)
                                .map_or(dev_name, |(idx, _)| &dev_name[..idx]);
                            let mut line: String<52> = String::new();
                            let _ = write!(
                                line,
                                "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X} {:>3} {}",
                                dev.mac[0],
                                dev.mac[1],
                                dev.mac[2],
                                dev.mac[3],
                                dev.mac[4],
                                dev.mac[5],
                                dev.rssi,
                                trunc
                            );
                            let _ = Text::new(&line, layout.point(12, y), st).draw(display);
                        }
                    }
                    let _ = Text::new(
                        "[ENC: Scroll  SEL: Detail  BACK: Stop]",
                        layout.footer_point(10, 0),
                        text_sec,
                    )
                    .draw(display);
                }
            }
            ActiveView::BleDetail => {
                let dev_opt = self
                    .ble_devices
                    .as_slice()
                    .iter()
                    .find(|d| d.mac == self.ble_detail_mac)
                    .or_else(|| self.ble_devices.as_slice().get(self.ble_selected));
                if let Some(dev) = dev_opt {
                    let mut l1: String<44> = String::new();
                    let mut l2: String<44> = String::new();
                    let mut l3: String<44> = String::new();
                    let mut l4: String<48> = String::new();
                    let name = if dev.name.is_empty() {
                        "<unnamed>"
                    } else {
                        dev.name.as_str()
                    };
                    let _ = write!(l1, "Name: {}", name);
                    let addr_lbl = match dev.addr_type {
                        0 => "Public",
                        1 => "Random",
                        2 => "PubID",
                        3 => "RndID",
                        _ => "Other",
                    };
                    let _ = write!(
                        l2,
                        "MAC : {:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X} ({})",
                        dev.mac[0],
                        dev.mac[1],
                        dev.mac[2],
                        dev.mac[3],
                        dev.mac[4],
                        dev.mac[5],
                        addr_lbl
                    );
                    let _ = write!(l3, "RSSI: {} dBm", dev.rssi);
                    if let Some(tx) = dev.tx_power {
                        let _ = write!(l3, "  TX: {}dBm", tx);
                    }
                    if let Some(fl) = dev.flags {
                        let _ = write!(l3, "  Fl:0x{:02X}", fl);
                    }
                    if let Some(mid) = dev.manufacturer_id {
                        let vendor = match mid {
                            0x004C => "Apple",
                            0x0006 => "MSFT",
                            0x0075 => "Samsung",
                            0x00E0 => "Google",
                            _ => "Mfr",
                        };
                        let _ = write!(l4, "{}(0x{:04X}):", vendor, mid);
                        for &b in dev.manufacturer_data.iter().take(6) {
                            let _ = write!(l4, " {:02X}", b);
                        }
                    } else if let Some(uuid) = dev.service_uuid16 {
                        let _ = write!(l4, "Service UUID16: 0x{:04X}", uuid);
                    } else {
                        let _ = l4.push_str("Adv: No MFR / UUID16 data");
                    }
                    let _ = Text::new(&l1, layout.point(10, 44), text_pri).draw(display);
                    let _ = Text::new(&l2, layout.point(10, 68), text_sec).draw(display);
                    let _ = Text::new(&l3, layout.point(10, 92), text_sec).draw(display);
                    let _ = Text::new(&l4, layout.point(10, 116), text_chg).draw(display);
                } else {
                    let _ = Text::new("Device no longer in table", layout.point(12, 68), text_warn)
                        .draw(display);
                }
                let _ = Text::new("[BACK: Return to Scan]", layout.point(10, 150), text_sec)
                    .draw(display);
            }
            ActiveView::UsbDucky => {
                let mut l1: String<48> = String::new();
                let mut l2: String<40> = String::new();
                let mut l3: String<40> = String::new();
                let _ = write!(
                    l1,
                    "Script: {} [{}]",
                    self.ducky_script_name,
                    self.keymap.label()
                );
                let _ = write!(
                    l2,
                    "State : {}",
                    if self.ducky_running {
                        "RUNNING"
                    } else {
                        "DONE / IDLE"
                    }
                );
                let _ = write!(
                    l3,
                    "Lines : {}  HID Reports: {}",
                    self.ducky_lines, self.ducky_reports_sent
                );
                let _ = Text::new(&l1, layout.point(14, 48), text_pri).draw(display);
                let _ = Text::new(&l2, layout.point(14, 72), text_chg).draw(display);
                let _ = Text::new(&l3, layout.point(14, 96), text_sec).draw(display);
                let _ = Text::new("[SEL: Re-Run  BACK: Menu]", layout.point(14, 134), text_sec)
                    .draw(display);
            }
            ActiveView::UsbRemote => {
                const REMOTE_ITEMS: [&str; 9] = [
                    "Mouse Jiggler",
                    "Mouse Left Click",
                    "Mouse Right Click",
                    "Media: Volume +",
                    "Media: Volume -",
                    "Media: Mute",
                    "Media: Play / Pause",
                    "Media: Next Track",
                    "Media: Prev Track",
                ];
                let mut hdr: String<48> = String::new();
                let _ = write!(
                    hdr,
                    "USB HID Remote  Jiggler: {}",
                    if self.usb_jiggler_on { "ON" } else { "OFF" }
                );
                let _ = Text::new(&hdr, layout.point(10, 35), text_pri).draw(display);

                let rows = layout.visible_rows(52, 19, 17, true);
                let start = if self.usb_remote_selected >= rows {
                    self.usb_remote_selected + 1 - rows
                } else {
                    0
                };
                for (offset, &item_label) in REMOTE_ITEMS
                    .iter()
                    .enumerate()
                    .skip(start)
                    .take(rows)
                {
                    let idx = offset;
                    let y = 52 + ((idx - start) as i32) * 19;
                    let rect = Rectangle::new(layout.point(8, y - 12), layout.panel_size(8, 8, 17));
                    let st = if idx == self.usb_remote_selected {
                        let _ = rect
                            .into_styled(PrimitiveStyle::with_fill(pri))
                            .draw(display);
                        text_sel
                    } else {
                        text_sec
                    };
                    let mut line: String<44> = String::new();
                    if idx == 0 {
                        let _ = write!(
                            line,
                            "Mouse Jiggler (+/-4px/4s): {}",
                            if self.usb_jiggler_on { "ON" } else { "OFF" }
                        );
                    } else {
                        let _ = line.push_str(item_label);
                    }
                    let _ = Text::new(&line, layout.point(14, y), st).draw(display);
                }
                let _ = Text::new(
                    "[ENC:Pick  SEL:Send/Toggle  BACK:Exit]",
                    layout.footer_point(10, 6),
                    text_chg,
                )
                .draw(display);
            }
            ActiveView::UsbMsc => {
                let st_lbl = if self.usb_msc_mounted {
                    "USB MSC: MOUNTED ON HOST PC"
                } else {
                    "USB MSC: EJECTED / STANDBY"
                };
                let st_style = if self.usb_msc_mounted {
                    text_chg
                } else {
                    text_pri
                };
                let _ = Text::new(st_lbl, layout.point(12, 42), st_style).draw(display);

                let mut l1: String<48> = String::new();
                let mut l2: String<48> = String::new();
                let _ = write!(
                    l1,
                    "SD Card: {} ({})",
                    if self.sd_mounted { "OK" } else { "NO SD" },
                    self.sd_cap_label.as_str()
                );
                let _ = write!(
                    l2,
                    "Sectors: RD {}  WR {} (512B)",
                    self.usb_msc_reads, self.usb_msc_writes
                );
                let _ = Text::new(&l1, layout.point(12, 68), text_sec).draw(display);
                let _ = Text::new(&l2, layout.point(12, 92), text_pri).draw(display);
                let _ = Text::new(
                    "Local SD writes paused while mounted",
                    layout.point(12, 118),
                    text_sec,
                )
                .draw(display);
                let _ = Text::new(
                    "[SEL: Mount/Eject   BACK: Eject & Exit]",
                    layout.point(12, 148),
                    text_chg,
                )
                .draw(display);
            }
            ActiveView::FileBrowser(_) => {
                let mut hdr: String<52> = String::new();
                let _ = write!(
                    hdr,
                    "{} [{}] {}/{}",
                    self.dir_path,
                    if self.sd_mounted {
                        self.sd_cap_label.as_str()
                    } else {
                        "NO SD"
                    },
                    self.dir_page.page + 1,
                    self.dir_page.total_pages()
                );
                let _ = Text::new(&hdr, layout.point(10, 36), text_pri).draw(display);
                if self.dir_loading {
                    let _ = Text::new("Reading FAT32 directory...", layout.point(10, 68), text_sec)
                        .draw(display);
                } else if self.dir_page.entries.is_empty() {
                    let msg = if self.sd_mounted {
                        "Empty folder"
                    } else {
                        "NO SD card mounted"
                    };
                    let _ = Text::new(msg, layout.point(10, 68), text_warn).draw(display);
                } else {
                    let rows = layout.visible_rows(54, 22, 18, true);
                    let start = if self.dir_selected >= rows {
                        self.dir_selected + 1 - rows
                    } else {
                        0
                    };
                    for (idx, item) in self
                        .dir_page
                        .entries
                        .iter()
                        .enumerate()
                        .skip(start)
                        .take(rows)
                    {
                        let y = 54 + ((idx - start) as i32 * 22);
                        let rect =
                            Rectangle::new(layout.point(8, y - 12), layout.panel_size(8, 8, 18));
                        let is_sel = idx == self.dir_selected;
                        let st = if is_sel {
                            let _ = rect
                                .into_styled(PrimitiveStyle::with_fill(pri))
                                .draw(display);
                            text_sel
                        } else {
                            text_sec
                        };
                        let mut disp_nm: String<40> = String::new();
                        let max_cols = if item.is_dir { 38 } else { 32 };
                        format_lfn_display(
                            item.display_name(),
                            max_cols,
                            is_sel,
                            self.lfn_marquee_tick,
                            &mut disp_nm,
                        );
                        let mut line: String<56> = String::new();
                        if item.is_dir {
                            let _ = write!(line, "[DIR] {}", disp_nm);
                        } else {
                            let _ = write!(line, "{} ({}B)", disp_nm, item.size_bytes);
                        }
                        let _ = Text::new(&line, layout.point(12, y), st).draw(display);
                    }
                    let hint = if self.dir_page.total_pages() > 1 {
                        "[SEL: Open  HOLD: Actions/Pg  BACK: Up]"
                    } else {
                        "[SEL: Open  HOLD: Actions  BACK: Up]"
                    };
                    let _ = Text::new(hint, layout.footer_point(10, 0), text_sec).draw(display);
                }
            }
            ActiveView::FileActions => {
                let mut hdr: String<52> = String::new();
                if self.file_action_target.is_empty() {
                    let _ = write!(hdr, "Dir: {}", self.dir_path);
                } else {
                    let mut disp_nm: String<36> = String::new();
                    let label_src = if self.file_action_display.is_empty() {
                        self.file_action_target.as_str()
                    } else {
                        self.file_action_display.as_str()
                    };
                    format_lfn_display(label_src, 34, false, 0, &mut disp_nm);
                    let _ = write!(hdr, "Target: {}", disp_nm);
                }
                let _ = Text::new(&hdr, layout.point(10, 36), text_pri).draw(display);

                let actions = self.available_file_actions();
                let visible_actions = layout.visible_rows(56, 22, 18, true);
                let start = if self.file_action_selected >= visible_actions {
                    self.file_action_selected + 1 - visible_actions
                } else {
                    0
                };
                for (idx, act) in actions.iter().enumerate().skip(start).take(visible_actions) {
                    let y = 56 + ((idx - start) as i32 * 22);
                    let rect = Rectangle::new(layout.point(8, y - 12), layout.panel_size(8, 8, 18));
                    let st = if idx == self.file_action_selected {
                        let _ = rect
                            .into_styled(PrimitiveStyle::with_fill(pri))
                            .draw(display);
                        text_sel
                    } else if *act == FileActionItem::Delete {
                        text_warn
                    } else {
                        text_sec
                    };
                    let _ = Text::new(act.label(), layout.point(16, y), st).draw(display);
                }
                let _ = Text::new(
                    "[ENC: Pick  SEL: Run  BACK: Cancel]",
                    layout.footer_point(10, 0),
                    text_sec,
                )
                .draw(display);
            }
            ActiveView::FileViewer => {
                if let Some(win) = viewer_win {
                    let mut disp_nm: String<28> = String::new();
                    format_lfn_display(win.name.as_str(), 24, false, 0, &mut disp_nm);
                    let mode_lbl = if self.viewer_hex_mode { "HEX" } else { "TEXT" };
                    let mut hdr: String<52> = String::new();
                    let _ = write!(
                        hdr,
                        "[{}] {} (@{}/{}B)",
                        mode_lbl, disp_nm, win.window_offset, win.total_size
                    );
                    let _ = Text::new(&hdr, layout.point(6, 35), text_pri).draw(display);

                    let rows = layout.visible_rows(52, 16, 10, true);
                    let (lines, total_rows) = if self.viewer_hex_mode {
                        format_viewer_hex_page(
                            win.slice(),
                            win.window_offset,
                            self.viewer_scroll,
                            rows,
                        )
                    } else {
                        format_viewer_text_page(
                            win.slice(),
                            self.viewer_scroll,
                            layout.text_columns(layout.body().inset(16)),
                            rows,
                        )
                    };
                    for (i, line) in lines.iter().enumerate() {
                        let y = 52 + (i as i32) * 16;
                        let _ =
                            Text::new(line.as_str(), layout.point(6, y), text_sec).draw(display);
                    }
                    let mut foot: String<52> = String::new();
                    let _ = write!(
                        foot,
                        "Row {}/{}  [ENC:Scroll SEL:Mode BACK:Exit]",
                        (self.viewer_scroll + 1).min(total_rows.max(1)),
                        total_rows.max(1)
                    );
                    let _ = Text::new(&foot, layout.footer_point(6, 6), text_chg).draw(display);
                } else {
                    let _ = Text::new("Loading file window...", layout.point(12, 84), text_sec)
                        .draw(display);
                }
            }
            ActiveView::ConfirmDelete => {
                let mut msg: String<52> = String::new();
                let _ = write!(msg, "Delete {}?", self.file_action_target);
                let _ = Text::new(&msg, layout.point(14, 48), text_warn).draw(display);
                let _ = Text::new("This cannot be undone.", layout.point(14, 68), text_sec)
                    .draw(display);

                let cancel_rect = Rectangle::new(layout.point(24, 92), layout.size(120, 24));
                let del_rect = Rectangle::new(layout.point(172, 92), layout.size(120, 24));
                if !self.confirm_delete_yes {
                    let _ = cancel_rect
                        .into_styled(PrimitiveStyle::with_fill(pri))
                        .draw(display);
                    let _ = Text::new("Cancel", layout.point(62, 108), text_sel).draw(display);
                    let _ = del_rect
                        .into_styled(PrimitiveStyle::with_stroke(warn, 1))
                        .draw(display);
                    let _ = Text::new("DELETE", layout.point(212, 108), text_warn).draw(display);
                } else {
                    let _ = cancel_rect
                        .into_styled(PrimitiveStyle::with_stroke(dim, 1))
                        .draw(display);
                    let _ = Text::new("Cancel", layout.point(62, 108), text_sec).draw(display);
                    let _ = del_rect
                        .into_styled(PrimitiveStyle::with_fill(warn))
                        .draw(display);
                    let _ = Text::new("DELETE", layout.point(212, 108), text_sel).draw(display);
                }
                let _ = Text::new(
                    "[ENC: Toggle  SEL: Confirm  BACK: Cancel]",
                    layout.point(10, 150),
                    text_sec,
                )
                .draw(display);
            }
            ActiveView::AudioPlayer => {
                let wave_lbl = if self.audio_sine_wave {
                    "Sine"
                } else {
                    "Square"
                };
                let mut hdr: String<48> = String::new();
                let _ = write!(hdr, "I2S Speaker (Vol:{}%  Wave:{})", self.volume, wave_lbl);
                let _ = Text::new(&hdr, layout.point(10, 35), text_pri).draw(display);

                let total_items = BUILTIN_RTTTLS.len() + 2;
                let rows = layout.visible_rows(52, 19, 17, true);
                let start = if self.audio_selected >= rows {
                    self.audio_selected + 1 - rows
                } else {
                    0
                };
                for idx in start..(start + rows).min(total_items) {
                    let y = 52 + ((idx - start) as i32) * 19;
                    let rect = Rectangle::new(layout.point(8, y - 12), layout.panel_size(8, 8, 17));
                    let st = if idx == self.audio_selected {
                        let _ = rect
                            .into_styled(PrimitiveStyle::with_fill(pri))
                            .draw(display);
                        text_sel
                    } else {
                        text_sec
                    };
                    let mut line: String<48> = String::new();
                    if let Some(&(title, _)) = BUILTIN_RTTTLS.get(idx) {
                        let _ = write!(line, "Play RTTTL: {}", title);
                    } else if idx == BUILTIN_RTTTLS.len() {
                        let _ = write!(line, "Waveform  : {} (SEL: Toggle)", wave_lbl);
                    } else {
                        let _ = write!(line, "Browse SD : /ether/audio (.WAV/.RTTTL)");
                    }
                    let _ = Text::new(&line, layout.point(14, y), st).draw(display);
                }
                let _ = Text::new(
                    "[ENC:Select  SEL:Play/Open  BACK:Stop]",
                    layout.point(10, 156),
                    text_chg,
                )
                .draw(display);
            }
            ActiveView::AudioMic => {
                let st_lbl = if self.audio_busy {
                    "RECORDING -> /ether/audio/REC_*.WAV"
                } else {
                    "IDLE - Press SEL to Record .WAV"
                };
                let st_style = if self.audio_busy { text_warn } else { text_pri };
                let _ = Text::new(st_lbl, layout.point(12, 42), st_style).draw(display);

                let mut info: String<48> = String::new();
                let _ = write!(
                    info,
                    "16kHz 16-bit Mono   Time: {:02}s / 60s   VU: {:>3}%",
                    self.audio_rec_secs, self.audio_vu_pct
                );
                let _ = Text::new(&info, layout.point(12, 66), text_sec).draw(display);

                // Live VU meter bar.
                let _ = Rectangle::new(layout.point(12, 86), layout.panel_size(12, 12, 18))
                    .into_styled(PrimitiveStyle::with_stroke(dim, 1))
                    .draw(display);
                let meter_width = layout.panel_width(14, 14);
                let warning_width = (meter_width * 220) / 292;
                let fill_w = ((self.audio_vu_pct.min(100) as u32) * meter_width) / 100;
                if fill_w > 0 {
                    let normal_w = fill_w.min(warning_width);
                    let _ = Rectangle::new(layout.point(14, 88), layout.size(normal_w, 14))
                        .into_styled(PrimitiveStyle::with_fill(pri))
                        .draw(display);
                    if fill_w > warning_width {
                        let _ = Rectangle::new(
                            layout.point(14 + warning_width as i32, 88),
                            layout.size(fill_w - warning_width, 14),
                        )
                        .into_styled(PrimitiveStyle::with_fill(warn))
                        .draw(display);
                    }
                }
                let _ =
                    Text::new("PDM Mic: available", layout.point(12, 124), text_chg).draw(display);
                let _ = Text::new(
                    "[SEL: Rec / Stop   BACK: Save & Exit]",
                    layout.footer_point(12, 0),
                    text_sec,
                )
                .draw(display);
            }
            ActiveView::QwertyKeyboard => {
                // Input field box (y = 22..40)
                let _ = Rectangle::new(layout.point(6, 22), layout.panel_size(6, 6, 18))
                    .into_styled(PrimitiveStyle::with_stroke(pri, 1))
                    .draw(display);
                if !self.qwerty.error_msg.is_empty() {
                    let _ = Text::new(self.qwerty.error_msg, layout.point(10, 34), text_warn)
                        .draw(display);
                } else {
                    let mut line: String<52> = String::new();
                    let s = self.qwerty.buf.as_str();
                    let char_cnt = s.chars().count();
                    let skip = char_cnt.saturating_sub(36);
                    let _ = line.push_str("> ");
                    for ch in s.chars().skip(skip) {
                        let _ = line.push(ch);
                    }
                    let _ = line.push('_');
                    let _ = Text::new(&line, layout.point(10, 34), text_pri).draw(display);
                }

                // 5-row Full On-Screen QWERTY Keyboard (y = 43..160)
                for idx in 0..super::keyboard::QWERTY_KEY_COUNT {
                    let (kx, ky, kw): (i32, i32, u32) = match idx {
                        0..=9 => (6 + (idx as i32) * 31, 43, 29),
                        10..=19 => (6 + ((idx - 10) as i32) * 31, 67, 29),
                        20..=28 => (21 + ((idx - 20) as i32) * 31, 91, 29),
                        KEY_SHIFT => (6, 115, 40),
                        30..=36 => (49 + ((idx - 30) as i32) * 31, 115, 29),
                        KEY_BKSP => (268, 115, 46),
                        KEY_SYM => (6, 139, 52),
                        KEY_SPACE => (62, 139, 124),
                        KEY_OK => (190, 139, 58),
                        _ => (252, 139, 62), // KEY_CANCEL
                    };
                    let rect = Rectangle::new(layout.point(kx, ky), layout.size(kw, 21));
                    let selected = idx == self.qwerty.cursor;
                    let toggled = (idx == KEY_SHIFT && self.qwerty.shifted)
                        || (idx == KEY_SYM && self.qwerty.sym_mode);
                    let st = if selected {
                        let _ = rect
                            .into_styled(PrimitiveStyle::with_fill(pri))
                            .draw(display);
                        text_sel
                    } else if toggled {
                        let _ = rect
                            .into_styled(PrimitiveStyle::with_fill(chg))
                            .draw(display);
                        text_sel
                    } else {
                        let _ = rect
                            .into_styled(PrimitiveStyle::with_stroke(dim, 1))
                            .draw(display);
                        text_sec
                    };

                    let mut lbl: String<6> = String::new();
                    match self.qwerty.key_at(idx) {
                        QwertyKey::Char(c) => {
                            let _ = lbl.push(c);
                        }
                        QwertyKey::Shift => {
                            let _ = lbl.push_str("SHF");
                        }
                        QwertyKey::Bksp => {
                            let _ = lbl.push_str("DEL");
                        }
                        QwertyKey::Sym => {
                            let _ = lbl.push_str("SYM");
                        }
                        QwertyKey::Space => {
                            let _ = lbl.push_str("SPACE");
                        }
                        QwertyKey::Ok => {
                            let _ = lbl.push_str("OK");
                        }
                        QwertyKey::Cancel => {
                            let _ = lbl.push_str("ESC");
                        }
                    }
                    let text_w = (lbl.len() as i32) * 6;
                    let tx = kx + ((kw as i32 - text_w) / 2).max(2);
                    let _ = Text::new(&lbl, layout.point(tx, ky + 14), st).draw(display);
                }
            }
            ActiveView::FilePreview => {
                let mut hdr: String<52> = String::new();
                if self.file_preview.ir_signals.len() > 1 {
                    let _ = write!(
                        hdr,
                        "{} ({} buttons)",
                        self.file_preview.name,
                        self.file_preview.ir_signals.len()
                    );
                } else {
                    let _ = write!(
                        hdr,
                        "{} ({}B, {} lines)",
                        self.file_preview.name,
                        self.file_preview.size_bytes,
                        self.file_preview.line_count
                    );
                }
                let _ = Text::new(&hdr, layout.point(10, 38), text_pri).draw(display);
                if self.file_preview.ir_signals.len() > 1 {
                    let rows = layout.visible_rows(58, 21, 18, true);
                    let start = if self.ir_signal_selected >= rows {
                        self.ir_signal_selected + 1 - rows
                    } else {
                        0
                    };
                    for (idx, sig) in self
                        .file_preview
                        .ir_signals
                        .iter()
                        .enumerate()
                        .skip(start)
                        .take(rows)
                    {
                        let y = 58 + ((idx - start) as i32 * 21);
                        let rect =
                            Rectangle::new(layout.point(8, y - 12), layout.panel_size(8, 8, 18));
                        let st = if idx == self.ir_signal_selected {
                            let _ = rect
                                .into_styled(PrimitiveStyle::with_fill(pri))
                                .draw(display);
                            text_sel
                        } else {
                            text_sec
                        };
                        let mut line: String<48> = String::new();
                        let _ = write!(
                            line,
                            "{:<20} {} {}kHz",
                            sig.name.as_str(),
                            if sig.is_raw { "RAW" } else { "PAR" },
                            sig.frequency_hz / 1000
                        );
                        let _ = Text::new(&line, layout.point(12, y), st).draw(display);
                    }
                    let _ = Text::new(
                        "[ENC: Button  SEL: TX IR  BACK: Dir]",
                        layout.footer_point(10, 0),
                        text_chg,
                    )
                    .draw(display);
                } else {
                    if self.file_preview.lines.is_empty() {
                        let _ =
                            Text::new("<Empty file>", layout.point(10, 64), text_sec).draw(display);
                    } else {
                        for (i, line) in self
                            .file_preview
                            .lines
                            .iter()
                            .take(layout.visible_rows(62, 20, 10, true).min(4))
                            .enumerate()
                        {
                            let y = 62 + (i as i32 * 20);
                            let _ = Text::new(line.as_str(), layout.point(10, y), text_sec)
                                .draw(display);
                        }
                    }
                    let footer = if matches_ext(self.file_preview.name.as_str(), "SUB") {
                        "[SEL: TX RF  HOLD: Actions  BACK: Dir]"
                    } else if matches_ext(self.file_preview.name.as_str(), "IR") {
                        "[SEL: TX IR  HOLD: Actions  BACK: Dir]"
                    } else if matches_ext(self.file_preview.name.as_str(), "NFC") {
                        "[SEL: Write  HOLD: Emulate  BACK: Dir]"
                    } else if matches_ext(self.file_preview.name.as_str(), "WAV") {
                        "[SEL: Play WAV  HOLD: Actions  BACK: Stop]"
                    } else if matches_ext(self.file_preview.name.as_str(), "RTTTL")
                        || (matches_ext(self.file_preview.name.as_str(), "TXT")
                            && self.dir_path.as_str().contains("audio"))
                    {
                        "[SEL: Play RTTTL  HOLD: Actions  BACK: Stop]"
                    } else if matches_ext(self.file_preview.name.as_str(), "TXT")
                        && self.dir_path.as_str().contains("scripts")
                    {
                        "[SEL: Run HID  HOLD: Actions  BACK: Dir]"
                    } else {
                        "[SEL: Text/Hex  HOLD: Actions  BACK: Dir]"
                    };
                    let _ = Text::new(footer, layout.footer_point(10, 0), text_chg).draw(display);
                }
            }
            ActiveView::SdInfo => {
                let mut status: String<48> = String::new();
                if !BOARD_CAPABILITIES.sd {
                    let _ = status.push_str("SD storage not supported");
                } else if self.sd_mounted {
                    let _ = write!(status, "SD Status : MOUNTED ({})", self.sd_cap_label);
                } else {
                    let _ = status.push_str("SD Status : NO SD / MOUNT FAIL");
                }
                let st = if self.sd_mounted && BOARD_CAPABILITIES.sd {
                    text_pri
                } else {
                    text_warn
                };
                let _ = Text::new(&status, layout.point(12, 46), st).draw(display);
                let mut board_line: String<52> = String::new();
                let _ = write!(board_line, "Board : {}", BOARD_INFO.name);
                let _ = Text::new(&board_line, layout.point(12, 68), text_sec).draw(display);
                let _ = Text::new(
                    "Root Dirs : /ether/{subghz,ir,nfc,scripts}",
                    layout.point(12, 90),
                    text_sec,
                )
                .draw(display);
                let _ = Text::new(
                    "[SEL: Remount  BACK: Menu]",
                    layout.point(12, 146),
                    text_chg,
                )
                .draw(display);
            }
            ActiveView::BatteryPmic => {
                if !BOARD_CAPABILITIES.battery_gauge {
                    let _ = Text::new("Battery gauge unavailable", layout.point(14, 48), text_warn)
                        .draw(display);
                } else {
                    let mut line1: String<40> = String::new();
                    let mut line2: String<40> = String::new();
                    let mut line3: String<40> = String::new();
                    let _ = write!(line1, "Battery SoC : {}%", self.battery_soc);
                    let _ = write!(line2, "Voltage     : {} mV", self.battery_mv);
                    let _ = write!(line3, "Current     : {} mA", self.battery_ma);
                    let _ = Text::new(&line1, layout.point(14, 48), text_pri).draw(display);
                    let _ = Text::new(&line2, layout.point(14, 70), text_sec).draw(display);
                    let _ = Text::new(&line3, layout.point(14, 92), text_sec).draw(display);
                    let chg_str = if self.battery_charging {
                        "Charge      : CHARGING"
                    } else {
                        "Charge      : DISCHARGING"
                    };
                    let _ = Text::new(chg_str, layout.point(14, 114), text_chg).draw(display);
                }
            }
            ActiveView::DeviceInfo => {
                let mut board_line: String<52> = String::new();
                let _ = write!(board_line, "Board : {}", BOARD_INFO.name);
                let _ = Text::new(&board_line, layout.point(14, 42), text_pri).draw(display);
                let mut soc_line: String<44> = String::new();
                let _ = write!(soc_line, "SoC   : {}", BOARD_INFO.soc);
                let _ = Text::new(&soc_line, layout.point(14, 58), text_sec).draw(display);
                let mut ui_line: String<48> = String::new();
                let _ = write!(
                    ui_line,
                    "UI    : {} {} TO:{}",
                    self.theme.label(),
                    self.rotation.label(),
                    self.screen_timeout_s.label()
                );
                let _ = Text::new(&ui_line, layout.point(14, 76), text_sec).draw(display);
                let mut cfg_line: String<48> = String::new();
                let _ = write!(
                    cfg_line,
                    "Cfg   : Boot:{} KB:{} Vol:{}%",
                    self.boot_app.label(),
                    self.keymap.label(),
                    self.volume
                );
                let _ = Text::new(&cfg_line, layout.point(14, 94), text_sec).draw(display);
                let mut io_line: String<44> = String::new();
                let _ = write!(
                    io_line,
                    "Input : {} (ticks: {})",
                    self.last_input_label, self.encoder_ticks
                );
                let _ = Text::new(&io_line, layout.point(14, 112), text_chg).draw(display);
                let mut hardware: String<42> = String::new();
                let mut radios: String<42> = String::new();
                let _ = hardware.push_str("HW:");
                let _ = radios.push_str("EXT:");
                if BOARD_CAPABILITIES.cc1101 {
                    let _ = hardware.push_str(" CC");
                }
                if BOARD_CAPABILITIES.pn532 {
                    let _ = hardware.push_str(" NFC");
                }
                if BOARD_CAPABILITIES.ir {
                    let _ = hardware.push_str(" IR");
                }
                if BOARD_CAPABILITIES.sd {
                    let _ = hardware.push_str(" SD");
                }
                if BOARD_CAPABILITIES.audio {
                    let _ = hardware.push_str(" AUD");
                }
                if BOARD_CAPABILITIES.led {
                    let _ = hardware.push_str(" LED");
                }
                if BOARD_CAPABILITIES.battery_gauge {
                    let _ = hardware.push_str(" BAT");
                }
                if BOARD_CAPABILITIES.nrf24 {
                    let _ = radios.push_str(" N24");
                }
                if BOARD_CAPABILITIES.gps {
                    let _ = radios.push_str(" GPS");
                }
                if BOARD_CAPABILITIES.usb {
                    let _ = radios.push_str(" USB");
                }
                if BOARD_CAPABILITIES.wifi {
                    let _ = radios.push_str(" WIFI");
                }
                if BOARD_CAPABILITIES.ble {
                    let _ = radios.push_str(" BLE");
                }
                if BOARD_CAPABILITIES.power_hold {
                    let _ = radios.push_str(" PWR");
                }
                if BOARD_CAPABILITIES.grove_sensors {
                    let _ = radios.push_str(" GRV");
                }
                if hardware.len() == 3 {
                    let _ = hardware.push_str(" none");
                }
                if radios.len() == 4 {
                    let _ = radios.push_str(" none");
                }
                let _ = Text::new(&hardware, layout.point(14, 132), text_sec).draw(display);
                let _ = Text::new(&radios, layout.point(14, 148), text_sec).draw(display);
            }
            ActiveView::Nrf24Scanner
            | ActiveView::Nrf24Sniffer
            | ActiveView::ExtGps
            | ActiveView::ExtSensors
            | ActiveView::ScriptRunner => {}
        }
    }

    #[cfg(target_arch = "xtensa")]
    async fn draw_ext_frame(&self, display: &mut impl DisplayPort, layout: &Layout, strip_y: u16) {
        self.draw_frame(display, layout, strip_y, None, None, None);

        let ((pr, pg, pb), _dim_rgb, (ar, ag, ab)) = self.theme.palette_rgb565();
        let pri = Rgb565::new(pr, pg, pb);
        let sec = Rgb565::WHITE;
        #[cfg(feature = "has-nrf24")]
        let dim = Rgb565::new(_dim_rgb.0, _dim_rgb.1, _dim_rgb.2);
        #[cfg(any(feature = "has-nrf24", feature = "has-gps"))]
        let warn = Rgb565::RED;
        let chg = Rgb565::new(ar, ag, ab);

        let font = match layout.font().char_width {
            4 => &FONT_4X6,
            8 => &FONT_8X13,
            _ => &FONT_6X10,
        };
        let text_pri = MonoTextStyle::new(font, pri);
        let text_sec = MonoTextStyle::new(font, sec);
        #[cfg(any(feature = "has-nrf24", feature = "has-gps"))]
        let text_warn = MonoTextStyle::new(font, warn);
        let text_chg = MonoTextStyle::new(&FONT_6X10, chg);

        match self.active_view {
            #[cfg(feature = "has-nrf24")]
            ActiveView::Nrf24Scanner => {
                if self.nrf24_detected == Some(false) {
                    let _ = Text::new("nRF24 NOT DETECTED", layout.point(16, 56), text_warn)
                        .draw(display);
                    let _ = Text::new(
                        "Check board nRF24 pins and SPI",
                        layout.point(16, 80),
                        text_sec,
                    )
                    .draw(display);
                    let _ = Text::new("Ensure IR Pins = Onboard", layout.point(16, 102), text_chg)
                        .draw(display);
                    let _ =
                        Text::new("[BACK: Menu]", layout.point(16, 148), text_sec).draw(display);
                    return;
                }
                let spec = crate::sys::staging::NRF24_SPECTRUM_STAGING.lock().await;
                let (pk_ch, pk_lvl) = spec.peak_channel();
                let mut hdr: String<52> = String::new();
                let _ = write!(
                    hdr,
                    "Peak: Ch {} ({} MHz)  Lvl:{}  Sw:{}",
                    pk_ch,
                    2400u16 + pk_ch as u16,
                    pk_lvl,
                    spec.sweeps
                );
                let _ = Text::new(&hdr, layout.point(6, 35), text_pri).draw(display);

                let _ = Rectangle::new(layout.point(34, 44), layout.panel_size(34, 32, 92))
                    .into_styled(PrimitiveStyle::with_stroke(dim, 1))
                    .draw(display);
                for ch in 0..crate::modules::nrf24::driver::NRF24_CHANNELS {
                    let lvl = spec.levels[ch] as i32;
                    if lvl > 0 {
                        let h = ((lvl * 86) / 255).max(2);
                        let x = 35 + (ch as i32 * 2);
                        let col = if ch as u8 == pk_ch && pk_lvl > 40 {
                            warn
                        } else {
                            pri
                        };
                        let _ = Rectangle::new(layout.point(x, 134 - h), layout.size(2, h as u32))
                            .into_styled(PrimitiveStyle::with_fill(col))
                            .draw(display);
                    }
                }
                let _ = Text::new(
                    "2400      2440      2480     2525MHz",
                    layout.point(34, 148),
                    text_sec,
                )
                .draw(display);
                let _ = Text::new(
                    "[BACK: Stop & Park CS44/CE43]",
                    layout.footer_point(34, 10),
                    text_chg,
                )
                .draw(display);
            }
            #[cfg(feature = "has-nrf24")]
            ActiveView::Nrf24Sniffer => {
                if self.nrf24_detected == Some(false) {
                    let _ = Text::new("nRF24 NOT DETECTED", layout.point(16, 56), text_warn)
                        .draw(display);
                    let _ = Text::new(
                        "Check board nRF24 pins and SPI",
                        layout.point(16, 80),
                        text_sec,
                    )
                    .draw(display);
                    let _ =
                        Text::new("[BACK: Menu]", layout.point(16, 148), text_sec).draw(display);
                    return;
                }
                let mut hdr: String<52> = String::new();
                let _ = write!(
                    hdr,
                    "ESB Monitor  Ch:{} ({}MHz)  Rate:{}",
                    self.nrf24_channel,
                    2400u16 + self.nrf24_channel as u16,
                    self.nrf24_rate.label()
                );
                let _ = Text::new(&hdr, layout.point(6, 35), text_pri).draw(display);

                let tbl = crate::sys::staging::NRF24_SNIFF_STAGING.lock().await;
                if tbl.items.is_empty() {
                    let _ = Text::new(
                        "Listening passive 2.4G ESB...",
                        layout.point(12, 74),
                        text_sec,
                    )
                    .draw(display);
                } else {
                    let rows = layout.visible_rows(54, 19, 10, true);
                    for (i, dev) in tbl.items.iter().take(rows).enumerate() {
                        let y = 54 + (i as i32) * 19;
                        let mut line: String<52> = String::new();
                        let _ = write!(
                            line,
                            "{:02X}{:02X}{:02X}{:02X}{:02X} {:<8} Ch{:>3} #{}",
                            dev.addr[0],
                            dev.addr[1],
                            dev.addr[2],
                            dev.addr[3],
                            dev.addr[4],
                            dev.vendor.label(),
                            dev.channel,
                            dev.packets
                        );
                        let _ = Text::new(&line, layout.point(8, y), text_sec).draw(display);
                    }
                }
                let _ = Text::new(
                    "[ENC:Ch  SEL:Rate  BACK:Stop]",
                    layout.footer_point(8, 6),
                    text_chg,
                )
                .draw(display);
            }
            #[cfg(feature = "has-gps")]
            ActiveView::ExtGps => {
                let fix = *crate::sys::staging::GPS_FIX_STAGING.lock().await;
                let mut l1: String<52> = String::new();
                let mut l2: String<52> = String::new();
                let mut l3: String<52> = String::new();
                let mut l4: String<52> = String::new();
                let utc = core::str::from_utf8(&fix.utc_hhmmss)
                    .ok()
                    .filter(|s| s.is_ascii() && s.len() >= 6)
                    .unwrap_or("000000");
                let _ = write!(
                    l1,
                    "Fix: {}  Sats:{}  UTC:{}:{}:{}",
                    if fix.valid { "VALID" } else { "NO FIX" },
                    fix.sats,
                    &utc[0..2],
                    &utc[2..4],
                    &utc[4..6]
                );
                let _ = write!(l2, "Lat: {:.6}   Lon: {:.6}", fix.lat_deg, fix.lon_deg);
                let _ = write!(
                    l3,
                    "Alt: {:.1}m  Spd: {:.1}km/h  NMEA:{}",
                    fix.alt_m, fix.speed_kmh, fix.sentences_rx
                );
                let _ = write!(
                    l4,
                    "GPS {}bps  GPX:{} ({})",
                    self.gps_baud.label(),
                    if self.gps_logging { "REC" } else { "OFF" },
                    self.gps_points
                );
                let st1 = if fix.valid { text_pri } else { text_warn };
                let _ = Text::new(&l1, layout.point(8, 42), st1).draw(display);
                let _ = Text::new(&l2, layout.point(8, 66), text_sec).draw(display);
                let _ = Text::new(&l3, layout.point(8, 90), text_sec).draw(display);
                let _ = Text::new(&l4, layout.point(8, 116), text_chg).draw(display);
                let _ = Text::new(
                    "[SEL: GPX Log  HOLD: Baud  BACK: Exit]",
                    layout.footer_point(8, 0),
                    text_sec,
                )
                .draw(display);
            }
            #[cfg(feature = "has-grove-sensors")]
            ActiveView::ExtSensors => {
                let s = *crate::sys::staging::EXT_SENSORS_STAGING.lock().await;
                let mut l1: String<52> = String::new();
                let mut l2: String<52> = String::new();
                let mut l3: String<52> = String::new();
                let mut l4: String<52> = String::new();
                if s.has_bme280 || s.has_bmp280 {
                    let name = if s.has_bme280 { "BME280" } else { "BMP280" };
                    let t_i = s.temp_c_x100 / 100;
                    let t_f = (s.temp_c_x100 % 100).abs();
                    let p_i = s.press_hpa_x10 / 10;
                    let p_f = s.press_hpa_x10 % 10;
                    if s.has_bme280 {
                        let _ = write!(
                            l1,
                            "{}(0x{:02X}): {}.{:02}C {}.{}hPa {}%",
                            name,
                            s.bme_addr,
                            t_i,
                            t_f,
                            p_i,
                            p_f,
                            s.hum_pct_x100 / 100
                        );
                    } else {
                        let _ = write!(
                            l1,
                            "{}(0x{:02X}): {}.{:02}C {}.{}hPa",
                            name, s.bme_addr, t_i, t_f, p_i, p_f
                        );
                    }
                } else {
                    let _ = l1.push_str("BMP/BME280 (0x76/77): Not found");
                }
                if s.has_bh1750 {
                    let _ = write!(
                        l2,
                        "BH1750(0x{:02X}): {}.{} lux",
                        s.bh1750_addr,
                        s.lux_x10 / 10,
                        s.lux_x10 % 10
                    );
                } else {
                    let _ = l2.push_str("BH1750 (0x23/5C)    : Not found");
                }
                if s.has_ina219 {
                    let _ = write!(
                        l3,
                        "INA219(0x40) : {} mV  {} mA",
                        s.ina_bus_mv, s.ina_shunt_ma
                    );
                } else {
                    let _ = l3.push_str("INA219 (0x40)       : Not found");
                }
                if s.grove_gpio_valid {
                    let _ = write!(
                        l4,
                        "Grove GPIO: A={}  B={}",
                        if s.grove_a_high { "HIGH" } else { "LOW" },
                        if s.grove_b_high { "HIGH" } else { "LOW" }
                    );
                } else {
                    let _ = l4.push_str("Grove GPIO: Reserved (IR Grove active)");
                }
                let _ = Text::new(
                    &l1,
                    layout.point(8, 42),
                    if s.has_bme280 || s.has_bmp280 {
                        text_pri
                    } else {
                        text_sec
                    },
                )
                .draw(display);
                let _ = Text::new(
                    &l2,
                    layout.point(8, 66),
                    if s.has_bh1750 { text_pri } else { text_sec },
                )
                .draw(display);
                let _ = Text::new(
                    &l3,
                    layout.point(8, 90),
                    if s.has_ina219 { text_pri } else { text_sec },
                )
                .draw(display);
                let _ = Text::new(&l4, layout.point(8, 116), text_chg).draw(display);
                let _ = Text::new(
                    "[I2C0 Auto-Probe 1Hz   BACK: Menu]",
                    layout.footer_point(8, 0),
                    text_sec,
                )
                .draw(display);
            }
            ActiveView::ScriptRunner => {
                let slot = crate::sys::staging::SCRIPT_CANVAS_STAGING.lock().await;
                if let Some(canvas) = slot.as_ref() {
                    let mut hdr: String<52> = String::new();
                    let _ = write!(
                        hdr,
                        "{} [{}]",
                        canvas.script_name.as_str(),
                        canvas.status_msg.as_str()
                    );
                    let hdr_style = if canvas.running { text_pri } else { text_chg };
                    let _ = Text::new(&hdr, layout.point(6, 33), hdr_style).draw(display);

                    for op in &canvas.draw_ops {
                        match op {
                            crate::modules::script::api::ScriptDrawOp::Rect { x, y, w, h } => {
                                let rx = (*x as i32).clamp(0, DESIGN_WIDTH as i32 - 1);
                                let ry = (*y as i32).clamp(24, DESIGN_HEIGHT as i32 - 18);
                                let rw = (*w as u32).min(DESIGN_WIDTH as u32);
                                let rh = (*h as u32).min(DESIGN_HEIGHT as u32);
                                let _ = layout
                                    .clipped_rect(rx, ry, rw, rh)
                                    .into_styled(PrimitiveStyle::with_stroke(pri, 1))
                                    .draw(display);
                            }
                            crate::modules::script::api::ScriptDrawOp::Text { x, y, text } => {
                                let tx = (*x as i32).clamp(0, DESIGN_WIDTH as i32 - 6);
                                let ty = (*y as i32).clamp(32, DESIGN_HEIGHT as i32 - 16);
                                let _ = Text::new(text.as_str(), layout.point(tx, ty), text_pri)
                                    .draw(display);
                            }
                        }
                    }

                    if canvas.draw_ops.is_empty() {
                        let rows = layout.visible_rows(48, 13, 10, true);
                        for (i, line) in canvas.console.iter().take(rows).enumerate() {
                            let y = 48 + (i as i32) * 13;
                            let _ = Text::new(line.as_str(), layout.point(8, y), text_sec)
                                .draw(display);
                        }
                    }

                    let footer = if canvas.running {
                        "[ENC/SEL: Input   BACK: Abort]"
                    } else {
                        "[DONE   BACK: Exit]"
                    };
                    let _ = Text::new(footer, layout.footer_point(8, 10), text_chg).draw(display);
                } else {
                    let _ = Text::new("Loading script...", layout.point(12, 64), text_sec)
                        .draw(display);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::flipper_fs::build_preview_from_text;

    #[test]
    fn hierarchical_menu_enter_back_and_wrap() {
        let mut dash = DashboardState::new();
        assert_eq!(dash.nav.current, MenuId::Root);
        assert_eq!(dash.nav.selected, 0);

        dash.move_selection(-1);
        assert_eq!(dash.nav.selected, 12);
        assert_eq!(dash.nav.selected_item().unwrap().label, "Config / Info");

        assert_eq!(dash.select(), None);
        assert_eq!(dash.nav.current, MenuId::Config);
        assert_eq!(dash.nav.selected, 0);

        assert_eq!(dash.select(), Some(MenuAction::ConfigBatteryPmic));
        assert_eq!(dash.active_view, ActiveView::BatteryPmic);

        assert!(dash.back());
        assert_eq!(dash.active_view, ActiveView::Menu);
        assert_eq!(dash.nav.current, MenuId::Config);

        assert!(dash.back());
        assert_eq!(dash.nav.current, MenuId::Root);
        assert_eq!(dash.nav.selected, 12);
        assert!(!dash.back());
    }

    #[test]
    fn led_color_and_brightness_cycle_independently() {
        let mut dash = DashboardState::new();
        assert_eq!(dash.led_color, LedColor::Teal);
        assert_eq!(dash.led_brightness, LedBrightness::Pct25);

        dash.move_selection(7);
        assert_eq!(dash.select(), Some(MenuAction::ConfigLedColor));
        assert_eq!(dash.led_color, LedColor::Purple);
        assert_eq!(dash.select(), Some(MenuAction::ConfigLedColor));
        assert_eq!(dash.led_color, LedColor::Amber);

        dash.move_selection(1);
        assert_eq!(dash.select(), Some(MenuAction::ConfigLedBrightness));
        assert_eq!(dash.led_brightness, LedBrightness::Pct50);
        assert_eq!(dash.select(), Some(MenuAction::ConfigLedBrightness));
        assert_eq!(dash.led_brightness, LedBrightness::Pct75);
        assert_eq!(dash.select(), Some(MenuAction::ConfigLedBrightness));
        assert_eq!(dash.led_brightness, LedBrightness::Pct100);
        assert_eq!(dash.select(), Some(MenuAction::ConfigLedBrightness));
        assert_eq!(dash.led_brightness, LedBrightness::Pct0);
    }

    #[test]
    fn sd_explorer_arbitrary_path_capacity_and_preview() {
        let mut dash = DashboardState::new();
        dash.set_sd_capacity(32 * 1_073_741_824);
        assert_eq!(dash.sd_cap_label.as_str(), "32.0 GB");

        dash.move_selection(6);
        assert_eq!(dash.select(), None);
        assert_eq!(dash.nav.current, MenuId::Files);

        assert_eq!(dash.select(), Some(MenuAction::FilesRoot));
        assert_eq!(
            dash.active_view,
            ActiveView::FileBrowser(EtherFolder::SubGhz)
        );
        assert_eq!(dash.dir_path.as_str(), "/");

        let mut root_entries = Vec::new();
        let _ = root_entries.push(DirEntry::new("ether", true, 0).unwrap());
        let _ = root_entries.push(DirEntry::new("NOTES.TXT", false, 42).unwrap());
        dash.set_dir_page(DirPage {
            folder: EtherFolder::SubGhz,
            entries: root_entries,
            page: 0,
            page_size: 16,
            total_entries: 2,
            available_entries: 2,
            overflow: false,
        });
        assert!(dash.navigate_selected_dir());
        assert_eq!(dash.dir_path.as_str(), "/ether");

        let mut ether_entries = Vec::new();
        let _ = ether_entries.push(DirEntry::new("..", true, 0).unwrap());
        let _ = ether_entries.push(DirEntry::new("CAP001.SUB", false, 128).unwrap());
        dash.set_dir_page(DirPage {
            folder: EtherFolder::SubGhz,
            entries: ether_entries,
            page: 0,
            page_size: 16,
            total_entries: 2,
            available_entries: 2,
            overflow: false,
        });
        dash.move_selection(1);
        assert_eq!(
            dash.selected_dir_entry().unwrap().name.as_str(),
            "CAP001.SUB"
        );

        let preview = build_preview_from_text(
            EtherFolder::SubGhz,
            "CAP001.SUB",
            128,
            "Frequency: 433920000\nProtocol: Princeton\nBit: 24\nKey: 00A55A\nTE: 350\n",
        );
        dash.set_file_preview(preview);
        assert_eq!(dash.active_view, ActiveView::FilePreview);
        assert!(dash.back());
        assert_eq!(
            dash.active_view,
            ActiveView::FileBrowser(EtherFolder::SubGhz)
        );
        assert_eq!(dash.dir_path.as_str(), "/ether");

        assert!(dash.back());
        assert_eq!(dash.dir_path.as_str(), "/");
        assert_eq!(
            dash.active_view,
            ActiveView::FileBrowser(EtherFolder::SubGhz)
        );

        assert!(dash.back());
        assert_eq!(dash.active_view, ActiveView::Menu);
        assert_eq!(dash.nav.current, MenuId::Files);
    }

    #[test]
    fn subghz_menu_and_freq_cycle() {
        let mut dash = DashboardState::new();
        assert_eq!(dash.select(), None);
        assert_eq!(dash.nav.current, MenuId::SubGhz);

        assert_eq!(dash.select(), Some(MenuAction::SubGhzRead));
        assert_eq!(dash.active_view, ActiveView::SubGhzLive);
        assert!(dash.back());

        dash.move_selection(1);
        assert_eq!(dash.select(), Some(MenuAction::SubGhzFreqAnalyzer));
        assert_eq!(dash.active_view, ActiveView::SubGhzAnalyzer);
        assert!(dash.back());

        dash.move_selection(3);
        assert_eq!(dash.select(), Some(MenuAction::SubGhzCycleFreq));
        assert!((dash.freq_mhz - 868.35).abs() < 0.01);
        assert_eq!(dash.select(), Some(MenuAction::SubGhzCycleFreq));
        assert!((dash.freq_mhz - 915.00).abs() < 0.01);
        assert_eq!(dash.select(), Some(MenuAction::SubGhzCycleFreq));
        assert!((dash.freq_mhz - 315.00).abs() < 0.01);
        assert_eq!(dash.select(), Some(MenuAction::SubGhzCycleFreq));
        assert!((dash.freq_mhz - 433.92).abs() < 0.01);
    }

    #[test]
    fn rssi_ring_buffer_evicts_oldest() {
        let mut dash = DashboardState::new();
        for i in 0..70 {
            dash.push_rssi(-100 + i);
        }
        assert_eq!(dash.rssi_history.len(), 64);
        assert_eq!(dash.rssi_history.front().copied(), Some(-94));
        assert_eq!(dash.rssi_history.back().copied(), Some(-31));
    }

    #[test]
    fn interactive_views_select_scroll_and_back() {
        let mut dash = DashboardState::new();
        dash.nav.enter_submenu(MenuId::Wifi);
        assert_eq!(dash.select(), Some(MenuAction::WifiScanAps));
        assert_eq!(dash.active_view, ActiveView::WifiScan);
        assert!(dash.back());
        assert_eq!(dash.active_view, ActiveView::Menu);
        dash.move_selection(1);
        assert!(!dash.wifi_hop_all);
        assert_eq!(dash.select(), Some(MenuAction::WifiToggleHopMode));
        assert!(dash.wifi_hop_all);
        assert!(dash.back());

        dash.nav.enter_submenu(MenuId::Ble);
        assert_eq!(dash.select(), Some(MenuAction::BleScan));
        assert_eq!(dash.active_view, ActiveView::BleLive { advert_mode: false });
        assert!(dash.back());
        dash.move_selection(1);
        assert_eq!(dash.select(), Some(MenuAction::BleAdvertIBeacon));
        assert_eq!(dash.active_view, ActiveView::BleLive { advert_mode: true });
        assert_eq!(dash.ble_advert_label, "iBeacon (Apple)");
        assert!(dash.back());
        dash.move_selection(1);
        assert_eq!(dash.select(), Some(MenuAction::BleAdvertSwiftPair));
        assert_eq!(dash.active_view, ActiveView::BleLive { advert_mode: true });
        assert_eq!(dash.ble_advert_label, "SwiftPair (Win11)");
        assert!(dash.back());
        assert!(dash.back());

        dash.nav.enter_submenu(MenuId::UsbHid);
        assert_eq!(dash.select(), Some(MenuAction::UsbRunScript));
        assert_eq!(
            dash.active_view,
            ActiveView::FileBrowser(EtherFolder::Scripts)
        );
        assert_eq!(dash.dir_path.as_str(), "/ether/scripts");
        assert!(dash.back());
        assert_eq!(dash.dir_path.as_str(), "/ether");
        assert!(dash.back());
        assert_eq!(dash.dir_path.as_str(), "/");
        assert!(dash.back());
        assert_eq!(dash.active_view, ActiveView::Menu);
        dash.move_selection(1);
        assert_eq!(dash.select(), Some(MenuAction::UsbQuickTest));
        assert_eq!(dash.active_view, ActiveView::UsbDucky);
        assert_eq!(dash.ducky_script_name.as_str(), "QUICK_TEST.TXT");
        assert!(dash.ducky_running);
        assert!(dash.back());
        assert!(dash.back());

        dash.nav.enter_submenu(MenuId::Files);
        dash.move_selection(6);
        assert_eq!(dash.select(), Some(MenuAction::FilesSdInfo));
        assert_eq!(dash.active_view, ActiveView::SdInfo);
        assert!(dash.back());
        assert!(dash.back());

        dash.nav.enter_submenu(MenuId::Audio);
        assert_eq!(dash.select(), Some(MenuAction::AudioRtttlPlayer));
        assert_eq!(dash.active_view, ActiveView::AudioPlayer);
        assert!(dash.back());
        dash.move_selection(1);
        assert_eq!(dash.select(), Some(MenuAction::AudioMicRecorder));
        assert_eq!(dash.active_view, ActiveView::AudioMic);
        assert!(dash.back());
        assert!(dash.back());
    }

    #[test]
    fn ir_and_nfc_menus_open_live_and_saved_views() {
        let mut dash = DashboardState::new();
        dash.move_selection(1);
        assert_eq!(dash.select(), None);
        assert_eq!(dash.nav.current, MenuId::Infrared);

        assert_eq!(dash.select(), Some(MenuAction::IrRead));
        assert_eq!(dash.active_view, ActiveView::IrLive);
        assert!(dash.back());

        dash.move_selection(1);
        assert_eq!(dash.select(), Some(MenuAction::IrTvBGone));
        assert_eq!(dash.active_view, ActiveView::IrTvBGone);
        assert!(dash.back());

        dash.move_selection(1);
        assert_eq!(dash.select(), Some(MenuAction::IrUniversal));
        assert_eq!(dash.active_view, ActiveView::IrUniversal);
        assert!(dash.back());

        dash.move_selection(1);
        assert_eq!(dash.select(), Some(MenuAction::IrCyclePins));
        assert_eq!(dash.ir_pin_mode, IrPinMode::Grove4344);

        dash.move_selection(1);
        assert_eq!(dash.select(), Some(MenuAction::IrSaved));
        assert_eq!(
            dash.active_view,
            ActiveView::FileBrowser(EtherFolder::Infrared)
        );
        assert_eq!(dash.dir_path.as_str(), "/ether/infrared");
        assert!(dash.back());
        assert_eq!(dash.dir_path.as_str(), "/ether");
        assert!(dash.back());
        assert_eq!(dash.dir_path.as_str(), "/");
        assert!(dash.back());
        assert_eq!(dash.active_view, ActiveView::Menu);
        assert!(dash.back());

        dash.move_selection(1);
        assert_eq!(dash.select(), None);
        assert_eq!(dash.nav.current, MenuId::Nfc);
        assert_eq!(dash.select(), Some(MenuAction::NfcReadTag));
        assert_eq!(dash.active_view, ActiveView::NfcLive);
        assert_eq!(dash.nfc_hw_ok, None);
        assert_eq!(dash.nfc_fw_ver, (0, 0));
        assert!(!dash.nfc_irq_low);
        assert_eq!(dash.last_nfc_atqa, [0, 0]);
        assert_eq!(dash.last_nfc_sak, 0);
        assert!(dash.back());

        dash.move_selection(2);
        assert_eq!(dash.select(), Some(MenuAction::NfcEmvRead));
        assert_eq!(dash.active_view, ActiveView::NfcLive);
        assert!(dash.back());

        dash.move_selection(1);
        assert_eq!(dash.select(), Some(MenuAction::NfcSrixRead));
        assert_eq!(dash.active_view, ActiveView::NfcLive);
        assert!(dash.back());

        dash.move_selection(1);
        assert_eq!(dash.select(), Some(MenuAction::NfcSaved));
        assert_eq!(dash.active_view, ActiveView::FileBrowser(EtherFolder::Nfc));
        assert_eq!(dash.dir_path.as_str(), "/ether/nfc");
    }

    #[test]
    fn wifi_ble_detail_and_sd_file_actions_picker() {
        let mut dash = DashboardState::new();
        // Wi-Fi detail view
        let ap = crate::modules::wifi::scan::WifiApRecord {
            bssid: [0x11, 0x22, 0x33, 0x44, 0x55, 0x66],
            ssid: String::try_from("TestAP").unwrap(),
            hidden_ssid: false,
            channel: 6,
            rssi: -52,
            auth: crate::modules::wifi::scan::WifiAuthMode::Wpa2,
            is_probe_resp: false,
        };
        dash.wifi_aps.upsert(ap);
        dash.active_view = ActiveView::WifiScan;
        assert!(dash.open_wifi_detail());
        assert_eq!(dash.active_view, ActiveView::WifiDetail);
        assert_eq!(dash.wifi_detail_bssid, [0x11, 0x22, 0x33, 0x44, 0x55, 0x66]);
        assert!(dash.back());
        assert_eq!(dash.active_view, ActiveView::WifiScan);

        // BLE detail view
        let dev = crate::modules::ble::advert::parse_ble_adv(
            [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF],
            1,
            -60,
            &[0x02, 0x01, 0x06],
        )
        .unwrap();
        dash.ble_devices.upsert(dev);
        dash.active_view = ActiveView::BleLive { advert_mode: false };
        assert!(dash.open_ble_detail());
        assert_eq!(dash.active_view, ActiveView::BleDetail);
        assert!(dash.back());
        assert_eq!(dash.active_view, ActiveView::BleLive { advert_mode: false });

        // File actions + Copy/Move/Paste + ConfirmDelete + TextInput
        dash.enter_file_browser(EtherFolder::SubGhz, "/ether/subghz", "Files");
        dash.open_file_actions("CAP001.SUB", false);
        assert_eq!(dash.active_view, ActiveView::FileActions);
        let acts = dash.available_file_actions();
        assert_eq!(
            acts.as_slice(),
            &[
                FileActionItem::ViewTextHex,
                FileActionItem::Copy,
                FileActionItem::Move,
                FileActionItem::Mkdir,
                FileActionItem::Rename,
                FileActionItem::Delete,
            ]
        );
        dash.open_file_actions("DEMO.BJS", false);
        assert_eq!(dash.available_file_actions()[0], FileActionItem::RunScript);

        // Directory actions allow Copy/Move/Mkdir (+ Paste when clipboard set) and hide Rename/Delete/ViewTextHex
        dash.clipboard = Some(ClipboardEntry {
            src_path: String::try_from("/ether/subghz").unwrap(),
            src_name: String::try_from("CAP001.SUB").unwrap(),
            is_dir: false,
            is_move: false,
        });
        dash.open_file_actions("subghz", true);
        assert_eq!(
            dash.available_file_actions().as_slice(),
            &[
                FileActionItem::Copy,
                FileActionItem::Move,
                FileActionItem::Paste,
                FileActionItem::Mkdir,
            ]
        );
        dash.clipboard = None;
        dash.open_file_actions("CAP001.SUB", false);

        // Text/Hex viewer mode toggle
        dash.open_file_viewer(128);
        assert_eq!(dash.active_view, ActiveView::FileViewer);
        assert!(!dash.viewer_hex_mode);
        dash.toggle_viewer_mode();
        assert!(dash.viewer_hex_mode);
        assert!(dash.back());
        assert_eq!(
            dash.active_view,
            ActiveView::FileBrowser(EtherFolder::SubGhz)
        );

        dash.open_confirm_delete();
        assert!(!dash.confirm_delete_yes);
        dash.move_selection(1);
        assert!(dash.confirm_delete_yes);
        assert!(dash.back());
        assert_eq!(
            dash.active_view,
            ActiveView::FileBrowser(EtherFolder::SubGhz)
        );

        dash.open_qwerty(
            KeyboardPurpose::Mkdir,
            "",
            ActiveView::FileBrowser(EtherFolder::SubGhz),
            "SD Explorer",
        );
        assert_eq!(dash.active_view, ActiveView::QwertyKeyboard);
        // Cursor starts at 10 ('Q'); pick 'Q', move +1 to 'W', pick 'W', submit
        assert_eq!(
            dash.qwerty.press_select(),
            super::super::keyboard::QwertyOutcome::Editing
        );
        dash.move_selection(1);
        assert_eq!(
            dash.qwerty.press_select(),
            super::super::keyboard::QwertyOutcome::Editing
        );
        assert_eq!(dash.qwerty.buf.as_str(), "QW");
        assert_eq!(
            dash.qwerty.try_submit(),
            super::super::keyboard::QwertyOutcome::Submitted(KeyboardPurpose::Mkdir)
        );
        dash.close_qwerty();
        assert_eq!(
            dash.active_view,
            ActiveView::FileBrowser(EtherFolder::SubGhz)
        );

        dash.open_qwerty(
            KeyboardPurpose::RenameFile,
            "CAP001.SUB",
            ActiveView::FileBrowser(EtherFolder::SubGhz),
            "SD Explorer",
        );
        assert_eq!(dash.qwerty.buf.as_str(), "CAP001.SUB");
        assert_eq!(
            dash.qwerty.try_submit(),
            super::super::keyboard::QwertyOutcome::Submitted(KeyboardPurpose::RenameFile)
        );
        dash.close_qwerty();
        assert_eq!(
            dash.active_view,
            ActiveView::FileBrowser(EtherFolder::SubGhz)
        );

        // Status-bar toast lifecycle
        dash.dirty_status = false;
        dash.show_toast("SAVED .SUB");
        assert_eq!(dash.toast_msg, Some("SAVED .SUB"));
        assert!(dash.dirty_status);
        dash.dirty_status = false;
        dash.clear_toast();
        assert_eq!(dash.toast_msg, None);
        assert!(dash.dirty_status);
    }

    #[test]
    fn subghz_waterfall_and_custom_tx_builder_flow() {
        // CC1101 frequency stepping skips PLL gaps cleanly
        assert_eq!(step_valid_cc1101_freq(350.0, 1), 387.0);
        assert_eq!(step_valid_cc1101_freq(468.0, 1), 779.0);
        assert_eq!(step_valid_cc1101_freq(928.0, 1), 300.0);
        assert_eq!(step_valid_cc1101_freq(387.0, -1), 350.0);

        let mut dash = DashboardState::new();
        // Enter Sub-GHz -> Spectrum Waterfall (index 2)
        assert_eq!(dash.select(), None);
        dash.move_selection(2);
        assert_eq!(dash.select(), Some(MenuAction::SubGhzWaterfall));
        assert_eq!(dash.active_view, ActiveView::SubGhzWaterfall);
        let f0 = dash.waterfall_cursor_freq_mhz();
        dash.move_selection(3);
        assert!(dash.waterfall_cursor_freq_mhz() > f0);
        let rx_freq = dash.waterfall_jump_to_rx();
        assert_eq!(dash.active_view, ActiveView::SubGhzLive);
        assert!((dash.freq_mhz - rx_freq).abs() < 0.001);

        // Return to Sub-GHz menu -> Custom TX Builder (index 3)
        assert!(dash.back());
        dash.move_selection(1);
        assert_eq!(dash.select(), Some(MenuAction::SubGhzCustomTx));
        assert_eq!(dash.active_view, ActiveView::SubGhzCustomTx);
        // Select Proto row (2) and cycle to SomfyRts
        dash.move_selection(2);
        assert!(!dash.custom_tx_press_select()); // NiceFlo12
        assert!(!dash.custom_tx_press_select()); // SomfyRts
        assert_eq!(dash.custom_tx_proto, CustomTxProtocol::SomfyRts);
        let (dec_opt, _) = dash.build_custom_tx_frame();
        let dec = dec_opt.expect("Somfy RTS frame");
        assert_eq!(dec.protocol, SubGhzProtocol::SomfyTelis);
        assert_eq!(dec.cnt, 1);
        // Rolling counter increments on next TX
        let (dec2, _) = dash.build_custom_tx_frame();
        assert_eq!(dec2.unwrap().cnt, 2);
    }

    #[test]
    fn waterfall_cell_rect_preserves_physical_y_and_nonzero_size_on_compact_displays() {
        use crate::ui::layout::{FontMetrics, Layout};

        let font_6x10 = FontMetrics {
            char_width: 6,
            line_height: 10,
        };
        let font_4x6 = FontMetrics {
            char_width: 4,
            line_height: 6,
        };

        // Native 320x170 display: physical y is preserved verbatim, 5x1 cell.
        let native = Layout::new(320, 170, font_6x10);
        let r_native = waterfall_cell_rect(&native, 10, 62);
        assert_eq!(r_native.top_left.x, 50);
        assert_eq!(r_native.top_left.y, 62);
        assert_eq!(r_native.size.width, 5);
        assert_eq!(r_native.size.height, 1);

        // Compact 128x64 display (< 170px): py is NOT double-scaled and size is non-zero.
        let compact = Layout::new(128, 64, font_4x6);
        let py = compact.y(48) as u16;
        let r_compact = waterfall_cell_rect(&compact, 7, py);
        assert_eq!(r_compact.top_left.y, py as i32);
        assert!(r_compact.size.width >= 1);
        assert_eq!(r_compact.size.height, 1);
    }

    #[test]
    fn visible_window_start_and_battery_status_formatting() {
        assert_eq!(visible_window_start(0, 5), 0);
        assert_eq!(visible_window_start(4, 5), 0);
        assert_eq!(visible_window_start(5, 5), 1);
        assert_eq!(visible_window_start(9, 5), 5);
        assert_eq!(visible_window_start(3, 0), 0);

        let mut bat: String<24> = String::new();
        format_battery_status(87, 4125, true, &mut bat);
        assert_eq!(bat.as_str(), "+87% 4.12V");
        format_battery_status(42, 3705, false, &mut bat);
        assert_eq!(bat.as_str(), "42% 3.70V");
    }
}
