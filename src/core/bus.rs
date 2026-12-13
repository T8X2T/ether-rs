//! Shared IPC command/telemetry types, channels, signals, and RMT CH0 borrow helpers.

use crate::{
    hal::{
        input::InputEvent,
        led::{LedBrightness, LedColor, Rgb},
        power::{BatteryTelemetry, ChargeState},
    },
    modules::{
        ble::advert::BleScanRecord,
        ir::protocols::IrFrame,
        nfc::protocols::NfcDeviceType,
        rf::{cc1101::ModulationProfile, protocols::DecodedSubGhz},
        usb::ducky::DuckyEvent,
        wifi::{attacks::BeaconSpamMode, scan::WifiApRecord},
    },
    storage::flipper_fs::DeviceConfig,
};
use core::sync::atomic::{AtomicU32, AtomicU8, Ordering};
use embassy_sync::{
    blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel, mutex::Mutex, signal::Signal,
};
use embassy_time::Duration;
use esp_hal::{Async, rmt::ChannelCreator};
use heapless::{String, Vec};

#[derive(Clone, Copy, Debug)]
pub enum LedCommand {
    SetUser {
        color: LedColor,
        brightness: LedBrightness,
    },
    SetOverride(Rgb),
    RestoreUser,
    ReleaseForTx,
}

#[derive(Clone, Copy, Debug)]
pub enum RfCommand {
    SetFreq(f64),
    StartRx,
    StartAnalyzer,
    StopRx,
    TransmitRaw,
    TransmitTempFreq {
        freq_mhz: f64,
        preset: ModulationProfile,
    },
    Sleep,
}

#[derive(Clone, Copy, Debug)]
pub enum RfTelemetry {
    Sniffed {
        rssi_dbm: i16,
        pulse_count: u32,
        decoded: Option<DecodedSubGhz>,
    },
    AnalyzerSweep {
        rssi: [i16; 7],
        peak_idx: usize,
        peak_dbm: i16,
    },
}

#[derive(Clone, Copy, Debug)]
pub enum IrCommand {
    StartRx,
    StopRx,
    StartTvBGone,
    SendFrame(IrFrame),
    SendRaw { freq_hz: u32 },
}

#[derive(Clone, Copy, Debug)]
pub struct IrTelemetry {
    pub frame: Option<IrFrame>,
    pub raw_pulses: u16,
}

#[derive(Clone, Copy, Debug)]
pub enum NfcCommand {
    StartPoll { dump: bool },
    StartWrite,
    StartEmulate,
    StopPoll,
    PowerDown,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub enum WifiCommand {
    StartScan {
        hop_all: bool,
    },
    SetHopMode(bool),
    StopScan,
    StartWebUi,
    StartAp {
        ssid: String<32>,
        password: String<64>,
        channel: u8,
    },
    StartSta {
        ssid: String<32>,
        password: String<64>,
    },
    StartDeauth {
        ap: [u8; 6],
        client: Option<[u8; 6]>,
        channel: u8,
    },
    StartBeaconSpam {
        mode: BeaconSpamMode,
    },
    StartPcapCapture {
        hop_all: bool,
    },
    Stop,
}

#[derive(Clone, Debug)]
pub enum WebUiSdRequest {
    ListDir {
        path: String<128>,
    },
    FileLength {
        path: String<128>,
        filename: String<64>,
    },
    ReadChunk {
        path: String<128>,
        filename: String<64>,
        offset: u32,
        max_len: u16,
    },
    WriteChunk {
        path: String<128>,
        filename: String<64>,
        len: u16,
        truncate: bool,
    },
    DeleteEntry {
        path: String<128>,
        filename: String<64>,
    },
}

#[derive(Clone, Copy, Debug)]
pub enum WebUiSdResponse {
    DirListed { ok: bool },
    FileLength(Option<u32>),
    ChunkRead { len: u16, eof: bool, ok: bool },
    Ok(bool),
}

#[derive(Clone, Copy, Debug)]
pub struct DeviceTelemetrySnapshot {
    pub voltage_mv: u16,
    pub current_ma: i16,
    pub soc_pct: u8,
    pub charge_state: ChargeState,
    pub sd_mounted: bool,
    pub sd_capacity_bytes: u64,
}

impl DeviceTelemetrySnapshot {
    pub const fn new() -> Self {
        Self {
            voltage_mv: 0,
            current_ma: 0,
            soc_pct: 0,
            charge_state: ChargeState::NotCharging,
            sd_mounted: false,
            sd_capacity_bytes: 0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum BleCommand {
    StartScan,
    StartAdvertIBeacon,
    StartAdvertSwiftPair,
    StartAdvertApple,
    StartAdvertFastPair,
    StartAdvertSamsung,
    Stop,
}

#[derive(Clone, Copy, Debug)]
pub enum UsbCommand {
    RunQuickTest,
    RunStream,
    Abort,
}

#[derive(Clone, Copy, Debug)]
pub enum DuckyStreamMsg {
    Event(DuckyEvent),
    LineDone,
    EndOfScript,
}

#[derive(Clone, Debug)]
pub enum StorageCommand {
    MountRefresh,
    ListPath {
        path: String<128>,
        page: usize,
    },
    InspectPath {
        path: String<128>,
        filename: String<64>,
    },
    LoadSubForTx {
        path: String<128>,
        filename: String<64>,
    },
    LoadIrForTx {
        path: String<128>,
        filename: String<64>,
        signal_idx: usize,
    },
    LoadDuckyForHid {
        path: String<128>,
        filename: String<64>,
    },
    SaveSubCapture {
        freq_hz: u32,
        decoded: Option<DecodedSubGhz>,
    },
    SaveIrCapture {
        frame: Option<IrFrame>,
    },
    SaveNfcCapture,
    LoadNfcForAction {
        path: String<128>,
        filename: String<64>,
        emulate: bool,
    },
    DeleteEntry {
        path: String<128>,
        name: String<64>,
        page: usize,
    },
    RenameFile {
        path: String<128>,
        old_name: String<64>,
        new_name: String<16>,
        page: usize,
    },
    MakeDir {
        path: String<128>,
        dirname: String<16>,
        page: usize,
    },
    SaveConfig(DeviceConfig),
}

#[derive(Clone, Copy, Debug)]
pub enum PowerCommand {
    SetOtg(bool),
}

#[derive(Clone, Debug)]
pub enum AppEvent {
    DirReady,
    PreviewReady,
    SdCapacity(u64),
    ConfigLoaded(DeviceConfig),
    SavedFile(&'static str),
    TvBGoneProgress {
        sent: u8,
        total: u8,
        proto: &'static str,
        done: bool,
    },
    NfcStatus {
        ok: bool,
        ver: u8,
        rev: u8,
        irq_low: bool,
    },
    NfcTag {
        device_type: NfcDeviceType,
        uid: Vec<u8, 10>,
        atqa: [u8; 2],
        sak: u8,
        blocks: u16,
        pages: u16,
    },
    WifiAp(WifiApRecord),
    WebUiStatus {
        running: bool,
        clients: u8,
        requests: u32,
    },
    BleDevice(BleScanRecord),
    BleAdvertTick,
    UsbProgress {
        lines: u16,
        reports: u32,
        running: bool,
    },
}

pub struct SendCh0(pub ChannelCreator<Async, 0>);
unsafe impl Send for SendCh0 {}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RmtBorrowState {
    Idle,
    Requested,
    Granted,
}

pub static INPUT_EVENTS: Channel<CriticalSectionRawMutex, InputEvent, 16> = Channel::new();
pub static BATTERY_TELEMETRY: Channel<CriticalSectionRawMutex, BatteryTelemetry, 4> =
    Channel::new();
pub static POWER_COMMANDS: Channel<CriticalSectionRawMutex, PowerCommand, 4> = Channel::new();
pub static LED_COMMANDS: Channel<CriticalSectionRawMutex, LedCommand, 4> = Channel::new();
pub static RF_COMMANDS: Channel<CriticalSectionRawMutex, RfCommand, 8> = Channel::new();
pub static RF_TELEMETRY: Channel<CriticalSectionRawMutex, RfTelemetry, 8> = Channel::new();
pub static IR_COMMANDS: Channel<CriticalSectionRawMutex, IrCommand, 8> = Channel::new();
pub static IR_TELEMETRY: Channel<CriticalSectionRawMutex, IrTelemetry, 4> = Channel::new();
pub static NFC_COMMANDS: Channel<CriticalSectionRawMutex, NfcCommand, 4> = Channel::new();
pub static WIFI_COMMANDS: Channel<CriticalSectionRawMutex, WifiCommand, 8> = Channel::new();
pub static BLE_COMMANDS: Channel<CriticalSectionRawMutex, BleCommand, 8> = Channel::new();
pub static USB_COMMANDS: Channel<CriticalSectionRawMutex, UsbCommand, 8> = Channel::new();
pub static DUCKY_STREAM: Channel<CriticalSectionRawMutex, DuckyStreamMsg, 32> = Channel::new();
pub static DUCKY_ABORT: Signal<CriticalSectionRawMutex, ()> = Signal::new();
pub static STORAGE_COMMANDS: Channel<CriticalSectionRawMutex, StorageCommand, 8> = Channel::new();
pub static WEBUI_SD_REQ: Channel<CriticalSectionRawMutex, WebUiSdRequest, 1> = Channel::new();
pub static WEBUI_SD_RESP: Signal<CriticalSectionRawMutex, WebUiSdResponse> = Signal::new();
pub static TELEMETRY_SNAPSHOT: Mutex<CriticalSectionRawMutex, DeviceTelemetrySnapshot> =
    Mutex::new(DeviceTelemetrySnapshot::new());
pub static SD_STATUS: Signal<CriticalSectionRawMutex, bool> = Signal::new();
pub static APP_EVENTS: Channel<CriticalSectionRawMutex, AppEvent, 32> = Channel::new();

/// Live Wi-Fi attack/PCAP counters (reset on `WifiCommand::Stop` via `wifi_task`).
pub static WIFI_TX_DEAUTH_COUNT: AtomicU32 = AtomicU32::new(0);
pub static WIFI_TX_BEACON_COUNT: AtomicU32 = AtomicU32::new(0);
pub static WIFI_PCAP_EAPOL_COUNT: AtomicU32 = AtomicU32::new(0);
pub static WIFI_PCAP_BEACON_COUNT: AtomicU32 = AtomicU32::new(0);
/// Channel currently being captured by PCAP mode (`0` = idle).
pub static WIFI_PCAP_ACTIVE_CHANNEL: AtomicU8 = AtomicU8::new(0);

pub fn reset_wifi_attack_counters() {
    WIFI_TX_DEAUTH_COUNT.store(0, Ordering::Relaxed);
    WIFI_TX_BEACON_COUNT.store(0, Ordering::Relaxed);
    WIFI_PCAP_EAPOL_COUNT.store(0, Ordering::Relaxed);
    WIFI_PCAP_BEACON_COUNT.store(0, Ordering::Relaxed);
    WIFI_PCAP_ACTIVE_CHANNEL.store(0, Ordering::Relaxed);
}

pub static RMT_TX_BORROW_GATE: Mutex<CriticalSectionRawMutex, ()> = Mutex::new(());
pub static RMT_BORROW_STATE: Mutex<CriticalSectionRawMutex, RmtBorrowState> =
    Mutex::new(RmtBorrowState::Idle);
pub static LED_RMT_RELEASED: Signal<CriticalSectionRawMutex, SendCh0> = Signal::new();
pub static LED_RMT_RETURN: Signal<CriticalSectionRawMutex, SendCh0> = Signal::new();

pub static INPUT_STOP: Signal<CriticalSectionRawMutex, ()> = Signal::new();
pub static INPUT_STOPPED: Signal<CriticalSectionRawMutex, ()> = Signal::new();
pub static RF_SLEEP_DONE: Signal<CriticalSectionRawMutex, ()> = Signal::new();
pub static NFC_SLEEP_DONE: Signal<CriticalSectionRawMutex, ()> = Signal::new();
pub static SLEEP_READY: Signal<CriticalSectionRawMutex, ()> = Signal::new();

pub static UI_FIRST_FRAME: Signal<CriticalSectionRawMutex, ()> = Signal::new();
pub static LED_CONFIG_READY: Signal<CriticalSectionRawMutex, DeviceConfig> = Signal::new();
pub static UI_CONFIG_READY: Signal<CriticalSectionRawMutex, DeviceConfig> = Signal::new();

/// Borrows RMT `CH0` from `rgb_led_task` with a 200 ms timeout and race-free cancellation.
pub async fn acquire_led_ch0() -> Option<ChannelCreator<Async, 0>> {
    {
        let mut st = RMT_BORROW_STATE.lock().await;
        *st = RmtBorrowState::Requested;
    }
    LED_RMT_RELEASED.reset();
    LED_RMT_RETURN.reset();
    LED_COMMANDS.send(LedCommand::ReleaseForTx).await;

    match embassy_time::with_timeout(Duration::from_millis(200), LED_RMT_RELEASED.wait()).await {
        Ok(SendCh0(ch0)) => Some(ch0),
        Err(_) => {
            let granted = {
                let mut st = RMT_BORROW_STATE.lock().await;
                let was_granted = *st == RmtBorrowState::Granted;
                *st = RmtBorrowState::Idle;
                was_granted
            };
            if granted {
                let ch0 = LED_RMT_RELEASED.wait().await;
                LED_RMT_RETURN.signal(ch0);
            }
            None
        }
    }
}

/// Returns RMT `CH0` back to `rgb_led_task`.
pub async fn release_led_ch0(ch0: ChannelCreator<Async, 0>) {
    {
        let mut st = RMT_BORROW_STATE.lock().await;
        *st = RmtBorrowState::Idle;
    }
    LED_RMT_RETURN.signal(SendCh0(ch0));
}
