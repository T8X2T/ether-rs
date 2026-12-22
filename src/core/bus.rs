//! Shared IPC command/telemetry types, channels, signals, and RMT CH0 borrow helpers.

use crate::{
    hal::{
        input::InputEvent,
        led::{LedBrightness, LedColor, Rgb},
        power::{BatteryTelemetry, ChargeState},
    },
    modules::{
        ble::advert::BleScanRecord,
        ext::{
            can::{CanBitrate, CanBusMode, CanFrameRecord},
            gps::GpsBaud,
        },
        ir::{protocols::IrFrame, types::IrPinMode, universal::IrUniversalCategory},
        nfc::protocols::NfcDeviceType,
        nrf24::driver::Nrf24DataRate,
        rf::{cc1101::ModulationProfile, protocols::DecodedSubGhz},
        script::api::ScriptInput,
        usb::ducky::{DuckyEvent, HidConsumerReport, HidMouseReport},
        wifi::{attacks::BeaconSpamMode, scan::WifiApRecord},
    },
    storage::flipper_fs::KeymapLayout,
};
use core::sync::atomic::{AtomicBool, AtomicI16, AtomicU8, AtomicU32, Ordering};
use embassy_sync::{
    blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel, mutex::Mutex, signal::Signal,
};
use embassy_time::{Duration, Instant, with_timeout};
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
    StartWaterfall {
        band_idx: u8,
    },
    SetWaterfallBand(u8),
    StopRx,
    TransmitRaw,
    TransmitTempFreq {
        freq_mhz: f64,
        preset: ModulationProfile,
    },
    TransmitCustom {
        freq_mhz: f64,
        preset: ModulationProfile,
        decoded: Option<DecodedSubGhz>,
        raw_pattern: u16,
        repeats: u8,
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
    WaterfallRow {
        peak_bin: u8,
        peak_dbm: i16,
    },
}

#[derive(Clone, Copy, Debug)]
pub enum IrCommand {
    StartRx,
    StopRx,
    StartTvBGone,
    StartUniversalSweep { category: IrUniversalCategory },
    SetPinMode(IrPinMode),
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
    StartEmv,
    StartSrix,
    StartWrite,
    StartWriteNdef,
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
    StartMonitor,
    StartProbeSniffer,
    StartEvilPortal,
    Stop,
}

/// Streaming chunk size for WebUI HTTP uploads and downloads (allocated on-demand, 0 B `.bss`).
pub const WEBUI_STREAM_CHUNK: usize = 4096;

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
    OpenStreamRead {
        path: String<128>,
        filename: String<64>,
    },
    ReadStreamChunk {
        max_len: u16,
    },
    OpenStreamWrite {
        path: String<128>,
        filename: String<64>,
        truncate: bool,
    },
    WriteStreamChunk {
        len: u16,
    },
    CloseStream,
    DeleteEntry {
        path: String<128>,
        filename: String<64>,
    },
    NextAudioSeq,
    NextGpsSeq,
    PatchWavHeader {
        filename: String<16>,
        header: [u8; 44],
    },
}

#[derive(Clone, Copy, Debug)]
pub enum WebUiSdResponse {
    DirListed { ok: bool },
    FileLength(Option<u32>),
    StreamOpened { size: u32, ok: bool },
    ChunkRead { len: u16, eof: bool, ok: bool },
    Seq(u16),
    Ok(bool),
}

#[derive(Clone, Debug)]
pub struct TaggedWebUiSdRequest {
    pub req_id: u32,
    pub req: WebUiSdRequest,
}

#[derive(Clone, Copy, Debug)]
pub struct TaggedWebUiSdResponse {
    pub req_id: u32,
    pub resp: WebUiSdResponse,
}
#[derive(Clone, Copy, Debug)]
pub struct DeviceTelemetrySnapshot {
    pub voltage_mv: u16,
    pub current_ma: i16,
    pub soc_pct: u8,
    pub charge_state: ChargeState,
    pub sd_mounted: bool,
    pub sd_capacity_bytes: u64,
    pub soc_temp_c_x10: Option<i16>,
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
            soc_temp_c_x10: None,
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
    SetKeymap(KeymapLayout),
    SendMouse(HidMouseReport),
    SendConsumer(HidConsumerReport),
    StartJiggler,
    StopJiggler,
    StartMsc,
    StopMsc,
    Abort,
}

#[derive(Clone, Copy, Debug)]
pub enum MscSdRequest {
    QueryBlocks,
    ReadSector { lba: u32 },
    WriteSector { lba: u32 },
}

#[derive(Clone, Copy, Debug)]
pub struct TaggedMscSdRequest {
    pub req_id: u32,
    pub req: MscSdRequest,
}

#[derive(Clone, Copy, Debug)]
pub enum MscSdResponse {
    Blocks(u32),
    Ok(bool),
}

#[derive(Clone, Copy, Debug)]
pub struct TaggedMscSdResponse {
    pub req_id: u32,
    pub resp: MscSdResponse,
}

#[derive(Clone, Copy, Debug)]
pub enum Nrf24Command {
    StartScanner,
    StartSniffer { channel: u8, rate: Nrf24DataRate },
    SetChannel(u8),
    SetRate(Nrf24DataRate),
    Stop,
}

#[derive(Clone, Copy, Debug)]
pub enum ExtCommand {
    StartGps { baud: GpsBaud },
    ToggleGpsLog,
    StartSensors,
    StartI2cScan,
    StartCan { bitrate: CanBitrate, mode: CanBusMode },
    ReplayCanFrame(CanFrameRecord),
    StopCan,
    Stop,
    Quiesce { generation: u32 },
}

#[derive(Clone, Copy, Debug)]
pub enum ScriptCommand {
    RunBuiltin { idx: u8, cancel_epoch: u32 },
    RunStaged { cancel_epoch: u32 },
}

#[derive(Clone, Debug)]
pub enum AudioCommand {
    PlayBuiltinRtttl {
        idx: u8,
        sine: bool,
    },
    PlayRtttlInline {
        rtttl: String<128>,
        sine: bool,
    },
    PlayTone {
        freq_hz: u16,
        duration_ms: u16,
    },
    PlayRtttlFile {
        path: String<128>,
        filename: String<64>,
        sine: bool,
    },
    PlayWav {
        path: String<128>,
        filename: String<64>,
    },
    StartMicRec,
    StartSpectrum,
    SetVolume(u8),
    Stop,
}

#[derive(Clone, Copy, Debug)]
pub enum DuckyStreamMsg {
    Event(DuckyEvent),
    LineDone,
    EndOfScript,
}

/// Truncates `s` to at most `N` bytes on a valid UTF-8 char boundary into a `heapless::String<N>`.
pub fn trunc_string<const N: usize>(s: &str) -> String<N> {
    let mut out: String<N> = String::new();
    for ch in s.chars() {
        if out.push(ch).is_err() {
            break;
        }
    }
    out
}

/// Staged payload for `StorageCommand::RunCopyMove` (stored in `.bss` `COPY_MOVE_REQ_STAGING`
/// instead of inflating every `StorageCommand` channel slot by ~356 bytes).
#[derive(Clone, Debug)]
pub struct CopyMoveReq {
    pub src_path: String<128>,
    pub src_name: String<64>,
    pub dst_path: String<128>,
    pub dst_name: String<16>,
    pub page: usize,
    pub is_move: bool,
}

#[derive(Clone, Debug)]
pub enum StorageCommand {
    MountRefresh,
    ListPath {
        path: String<64>,
        page: usize,
    },
    InspectPath {
        path: String<64>,
        filename: String<40>,
    },
    LoadViewerWindow {
        path: String<64>,
        filename: String<40>,
        offset: u32,
    },
    LoadSubForTx {
        path: String<64>,
        filename: String<40>,
    },
    LoadIrForTx {
        path: String<64>,
        filename: String<40>,
        signal_idx: usize,
    },
    LoadDuckyForHid {
        path: String<64>,
        filename: String<40>,
    },
    LoadScriptForVm {
        path: String<64>,
        filename: String<40>,
        cancel_epoch: u32,
    },
    Quiesce {
        generation: u32,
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
        path: String<64>,
        filename: String<40>,
        emulate: bool,
    },
    DeleteEntry {
        path: String<64>,
        name: String<40>,
        page: usize,
    },
    RenameFile {
        path: String<64>,
        old_name: String<24>,
        new_name: String<16>,
        page: usize,
    },
    MakeDir {
        path: String<64>,
        dirname: String<16>,
        page: usize,
    },
    /// Executes the copy/move descriptor staged in `COPY_MOVE_REQ_STAGING`.
    RunCopyMove,
    SaveConfig,
    WardriveStart,
    WardriveLogWifi(WifiApRecord),
    WardriveLogBle(BleScanRecord),
    WardriveStop,
}

const _: () = assert!(core::mem::size_of::<StorageCommand>() <= 128);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShutdownMode {
    DeepSleep,
    PowerOff,
}

#[derive(Clone, Copy, Debug)]
pub enum PowerCommand {
    SetOtg(bool),
    #[cfg(feature = "has-battery-gauge")]
    EnterShipMode,
}

#[derive(Clone, Debug)]
pub enum AppEvent {
    DirReady,
    PreviewReady,
    ViewerReady,
    SdCapacity(u64),
    ConfigLoaded,
    SavedFile(&'static str),
    TvBGoneProgress {
        sent: u8,
        total: u8,
        proto: &'static str,
        done: bool,
    },
    IrUniversalProgress {
        sent: u8,
        total: u8,
        brand: &'static str,
        action: &'static str,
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
    WifiMonitorUpdated,
    WifiProbesUpdated,
    WifiOpError(&'static str),
    WebUiStatus {
        running: bool,
        clients: u8,
        requests: u32,
    },
    BleDevice(BleScanRecord),
    BleAdvertTick,
    BleOpError(&'static str),
    UsbProgress {
        lines: u16,
        reports: u32,
        running: bool,
    },
    AudioStatus(&'static str),
    AudioSpectrumUpdated,
    Nrf24Status {
        detected: bool,
    },
    Nrf24SpectrumReady,
    Nrf24SniffReady,
    GpsUpdate {
        logging: bool,
        points: u32,
    },
    WardriveStatus {
        active: bool,
        wifi_logged: u32,
        ble_logged: u32,
        rows_written: u32,
        filename: String<16>,
    },
    ExtSensorsReady,
    I2cScanUpdated,
    CanUpdated,
    ScriptUpdated,
}

pub use super::bus_logic::{
    RmtBorrowState, bus_timeout_backoff_ms, i2c_recovery_backoff_ticks, match_rpc_response,
    sd_rpc_allowed,
};

pub struct SendCh0(pub crate::boards::board::LedTxChannel);
// SAFETY: `LedTxChannel` is a unique hardware token for RMT CH0 transferred exclusively
// between tasks via `LED_RMT_RELEASED` / `LED_RMT_RETURN` under `RMT_TX_BORROW_GATE`.
unsafe impl Send for SendCh0 {}

pub static INPUT_EVENTS: Channel<CriticalSectionRawMutex, InputEvent, 32> = Channel::new();
pub static BATTERY_TELEMETRY: Channel<CriticalSectionRawMutex, BatteryTelemetry, 4> =
    Channel::new();
pub static POWER_COMMANDS: Channel<CriticalSectionRawMutex, PowerCommand, 4> = Channel::new();
pub static LED_COMMANDS: Channel<CriticalSectionRawMutex, LedCommand, 8> = Channel::new();
pub static RF_COMMANDS: Channel<CriticalSectionRawMutex, RfCommand, 8> = Channel::new();
pub static RF_TELEMETRY: Channel<CriticalSectionRawMutex, RfTelemetry, 8> = Channel::new();
pub static IR_COMMANDS: Channel<CriticalSectionRawMutex, IrCommand, 8> = Channel::new();
pub static IR_TELEMETRY: Channel<CriticalSectionRawMutex, IrTelemetry, 4> = Channel::new();
pub static NFC_COMMANDS: Channel<CriticalSectionRawMutex, NfcCommand, 4> = Channel::new();
pub static WIFI_COMMANDS: Channel<CriticalSectionRawMutex, WifiCommand, 8> = Channel::new();
pub static BLE_COMMANDS: Channel<CriticalSectionRawMutex, BleCommand, 8> = Channel::new();
pub static USB_COMMANDS: Channel<CriticalSectionRawMutex, UsbCommand, 8> = Channel::new();
pub static AUDIO_COMMANDS: Channel<CriticalSectionRawMutex, AudioCommand, 4> = Channel::new();
pub static NRF24_COMMANDS: Channel<CriticalSectionRawMutex, Nrf24Command, 4> = Channel::new();
pub static EXT_COMMANDS: Channel<CriticalSectionRawMutex, ExtCommand, 4> = Channel::new();
pub static SCRIPT_COMMANDS: Channel<CriticalSectionRawMutex, ScriptCommand, 4> = Channel::new();
pub static SCRIPT_INPUT: Channel<CriticalSectionRawMutex, ScriptInput, 4> = Channel::new();
pub static SCRIPT_CANCEL_EPOCH: AtomicU32 = AtomicU32::new(0);
pub static SCRIPT_RUNNING: AtomicBool = AtomicBool::new(false);

/// Arbitrates board-provided alternate pins shared by IR, nRF24, GPS, and sensors.
pub static GROVE_PINS_LOCK: Mutex<CriticalSectionRawMutex, ()> = Mutex::new(());
pub static IR_ALT_PINS_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Shared synchronization state for the selected board's audio/display mux.
pub static AUDIO_DISPLAY_LOCK: Mutex<CriticalSectionRawMutex, ()> = Mutex::new(());
pub static AUDIO_SPEAKER_ACTIVE: AtomicBool = AtomicBool::new(false);
pub static DISPLAY_REINIT_NEEDED: Signal<CriticalSectionRawMutex, ()> = Signal::new();
pub static AUDIO_BUSY: AtomicBool = AtomicBool::new(false);
pub static AUDIO_VU_PCT: AtomicU8 = AtomicU8::new(0);
pub static AUDIO_REC_SECS: AtomicU32 = AtomicU32::new(0);
pub static DUCKY_STREAM: Channel<CriticalSectionRawMutex, DuckyStreamMsg, 32> = Channel::new();
pub static DUCKY_ABORT: Signal<CriticalSectionRawMutex, ()> = Signal::new();
pub static ACTIVE_KEYMAP: AtomicU8 = AtomicU8::new(0);
pub static USB_MSC_ACTIVE: AtomicBool = AtomicBool::new(false);
pub static USB_MSC_READ_SECTORS: AtomicU32 = AtomicU32::new(0);
pub static USB_MSC_WRITE_SECTORS: AtomicU32 = AtomicU32::new(0);
pub static USB_JIGGLER_ACTIVE: AtomicBool = AtomicBool::new(false);
pub static MSC_SD_REQ_SEQ: AtomicU32 = AtomicU32::new(1);
pub static MSC_SD_REQ: Channel<CriticalSectionRawMutex, TaggedMscSdRequest, 1> = Channel::new();
pub static MSC_SD_RESP: Signal<CriticalSectionRawMutex, TaggedMscSdResponse> = Signal::new();

pub fn set_active_keymap(km: KeymapLayout) {
    let code = match km {
        KeymapLayout::Us => 0,
        KeymapLayout::Tr => 1,
        KeymapLayout::De => 2,
        KeymapLayout::Uk => 3,
    };
    ACTIVE_KEYMAP.store(code, Ordering::Relaxed);
}

pub fn active_keymap() -> KeymapLayout {
    match ACTIVE_KEYMAP.load(Ordering::Relaxed) {
        1 => KeymapLayout::Tr,
        2 => KeymapLayout::De,
        3 => KeymapLayout::Uk,
        _ => KeymapLayout::Us,
    }
}

pub static MSC_SD_RPC_GATE: Mutex<CriticalSectionRawMutex, ()> = Mutex::new(());
pub static SD_QUIESCING: AtomicBool = AtomicBool::new(false);

pub static MSC_SD_CONSECUTIVE_TIMEOUTS: AtomicU8 = AtomicU8::new(0);
pub static WEBUI_SD_CONSECUTIVE_TIMEOUTS: AtomicU8 = AtomicU8::new(0);

async fn msc_sd_rpc_locked(req: MscSdRequest) -> Option<MscSdResponse> {
    if !sd_rpc_allowed(SD_QUIESCING.load(Ordering::Acquire), false, false) {
        return None;
    }
    let req_id = MSC_SD_REQ_SEQ.fetch_add(1, Ordering::Relaxed);
    while MSC_SD_REQ.try_receive().is_ok() {}
    MSC_SD_RESP.reset();
    if with_timeout(
        Duration::from_secs(2),
        MSC_SD_REQ.send(TaggedMscSdRequest { req_id, req }),
    )
    .await
    .is_err()
    {
        while MSC_SD_REQ.try_receive().is_ok() {}
        MSC_SD_RESP.reset();
        let n = MSC_SD_CONSECUTIVE_TIMEOUTS
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        embassy_time::Timer::after(Duration::from_millis(bus_timeout_backoff_ms(n))).await;
        return None;
    }

    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let now = Instant::now();
        if now >= deadline {
            while MSC_SD_REQ.try_receive().is_ok() {}
            MSC_SD_RESP.reset();
            let n = MSC_SD_CONSECUTIVE_TIMEOUTS
                .fetch_add(1, Ordering::Relaxed)
                .saturating_add(1);
            embassy_time::Timer::after(Duration::from_millis(bus_timeout_backoff_ms(n))).await;
            return None;
        }
        let Ok(msg) = with_timeout(deadline - now, MSC_SD_RESP.wait()).await else {
            while MSC_SD_REQ.try_receive().is_ok() {}
            MSC_SD_RESP.reset();
            let n = MSC_SD_CONSECUTIVE_TIMEOUTS
                .fetch_add(1, Ordering::Relaxed)
                .saturating_add(1);
            embassy_time::Timer::after(Duration::from_millis(bus_timeout_backoff_ms(n))).await;
            return None;
        };
        if let Some(resp) =
            crate::modules::usb::msc::match_msc_rpc_response(req_id, msg.req_id, msg.resp)
        {
            MSC_SD_CONSECUTIVE_TIMEOUTS.store(0, Ordering::Relaxed);
            return Some(resp);
        }
    }
}

pub async fn msc_sd_block_count() -> u32 {
    let _gate = MSC_SD_RPC_GATE.lock().await;
    match msc_sd_rpc_locked(MscSdRequest::QueryBlocks).await {
        Some(MscSdResponse::Blocks(n)) => n,
        _ => 0,
    }
}

pub async fn msc_sd_read_sector(lba: u32, out: &mut [u8; 512]) -> bool {
    let _gate = MSC_SD_RPC_GATE.lock().await;
    match msc_sd_rpc_locked(MscSdRequest::ReadSector { lba }).await {
        Some(MscSdResponse::Ok(true)) => {
            let guard = crate::sys::staging::MSC_SECTOR_BUF.lock().await;
            out.copy_from_slice(&*guard);
            true
        }
        _ => false,
    }
}

pub async fn msc_sd_write_sector(lba: u32, data: &[u8; 512]) -> bool {
    let _gate = MSC_SD_RPC_GATE.lock().await;
    if SD_QUIESCING.load(Ordering::Acquire) {
        return false;
    }
    {
        let mut guard = crate::sys::staging::MSC_SECTOR_BUF.lock().await;
        guard.copy_from_slice(data);
    }
    matches!(
        msc_sd_rpc_locked(MscSdRequest::WriteSector { lba }).await,
        Some(MscSdResponse::Ok(true))
    )
}
pub static STORAGE_COMMANDS: Channel<CriticalSectionRawMutex, StorageCommand, 8> = Channel::new();
pub static WEBUI_SD_RPC_GATE: Mutex<CriticalSectionRawMutex, ()> = Mutex::new(());
pub static WEBUI_SD_REQ_SEQ: AtomicU32 = AtomicU32::new(1);
pub static WEBUI_SD_REQ: Channel<CriticalSectionRawMutex, TaggedWebUiSdRequest, 1> = Channel::new();
pub static WEBUI_SD_RESP: Signal<CriticalSectionRawMutex, TaggedWebUiSdResponse> = Signal::new();

async fn webui_sd_rpc_locked(req: WebUiSdRequest) -> Option<WebUiSdResponse> {
    if !sd_rpc_allowed(
        SD_QUIESCING.load(Ordering::Acquire),
        USB_MSC_ACTIVE.load(Ordering::Acquire),
        true,
    ) {
        return None;
    }
    let req_id = WEBUI_SD_REQ_SEQ.fetch_add(1, Ordering::Relaxed);
    while WEBUI_SD_REQ.try_receive().is_ok() {}
    WEBUI_SD_RESP.reset();
    if with_timeout(
        Duration::from_secs(5),
        WEBUI_SD_REQ.send(TaggedWebUiSdRequest { req_id, req }),
    )
    .await
    .is_err()
    {
        while WEBUI_SD_REQ.try_receive().is_ok() {}
        WEBUI_SD_RESP.reset();
        let n = WEBUI_SD_CONSECUTIVE_TIMEOUTS
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        embassy_time::Timer::after(Duration::from_millis(bus_timeout_backoff_ms(n))).await;
        return None;
    }

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let now = Instant::now();
        if now >= deadline {
            while WEBUI_SD_REQ.try_receive().is_ok() {}
            WEBUI_SD_RESP.reset();
            let n = WEBUI_SD_CONSECUTIVE_TIMEOUTS
                .fetch_add(1, Ordering::Relaxed)
                .saturating_add(1);
            embassy_time::Timer::after(Duration::from_millis(bus_timeout_backoff_ms(n))).await;
            return None;
        }
        let Ok(msg) = with_timeout(deadline - now, WEBUI_SD_RESP.wait()).await else {
            while WEBUI_SD_REQ.try_receive().is_ok() {}
            WEBUI_SD_RESP.reset();
            let n = WEBUI_SD_CONSECUTIVE_TIMEOUTS
                .fetch_add(1, Ordering::Relaxed)
                .saturating_add(1);
            embassy_time::Timer::after(Duration::from_millis(bus_timeout_backoff_ms(n))).await;
            return None;
        };
        if let Some(resp) = match_rpc_response(req_id, msg.req_id, msg.resp) {
            WEBUI_SD_CONSECUTIVE_TIMEOUTS.store(0, Ordering::Relaxed);
            return Some(resp);
        }
    }
}

/// Serialized, cancel-safe SD RPC over `WEBUI_SD_REQ` / `WEBUI_SD_RESP`.
#[inline(never)]
pub async fn webui_sd_rpc(req: WebUiSdRequest) -> Option<WebUiSdResponse> {
    let _gate = WEBUI_SD_RPC_GATE.lock().await;
    webui_sd_rpc_locked(req).await
}

/// Serialized SD write-chunk RPC that populates `WEBUI_SD_BUF` under `WEBUI_SD_RPC_GATE`
/// so a timed-out or cancelled caller can never be clobbered by a subsequent write.
#[inline(never)]
pub async fn webui_sd_rpc_write(data: &[u8], req: WebUiSdRequest) -> Option<WebUiSdResponse> {
    let _gate = WEBUI_SD_RPC_GATE.lock().await;
    if SD_QUIESCING.load(Ordering::Acquire) || USB_MSC_ACTIVE.load(Ordering::Acquire) {
        return None;
    }
    {
        let mut guard = crate::sys::staging::WEBUI_SD_BUF.lock().await;
        let n = data.len().min(guard.len());
        guard[..n].copy_from_slice(&data[..n]);
    }
    webui_sd_rpc_locked(req).await
}

/// Serialized SD read-chunk RPC that copies `WEBUI_SD_BUF` into `out` before releasing
/// `WEBUI_SD_RPC_GATE`.
#[inline(never)]
pub async fn webui_sd_rpc_read(req: WebUiSdRequest, out: &mut [u8]) -> Option<(usize, bool)> {
    let _gate = WEBUI_SD_RPC_GATE.lock().await;
    match webui_sd_rpc_locked(req).await {
        Some(WebUiSdResponse::ChunkRead { len, eof, ok: true }) => {
            let guard = crate::sys::staging::WEBUI_SD_BUF.lock().await;
            let n = (len as usize).min(out.len()).min(guard.len());
            if n > 0 {
                out[..n].copy_from_slice(&guard[..n]);
            }
            Some((n, eof))
        }
        _ => None,
    }
}
/// Allocates a zeroed `Box<[u8; N]>` fallibly without constructing an `N`-byte temporary on stack.
/// On ESP32-S3 (`xtensa`), prefers external OPI PSRAM (`MemoryCapability::External`) first so
/// CPU-only staging and TCP buffers preserve internal DRAM headroom for `esp-wifi` and DMA,
/// falling back to the default internal DRAM heap when PSRAM is unavailable.
pub fn alloc_zeroed_boxed_bytes<const N: usize>() -> Option<alloc::boxed::Box<[u8; N]>> {
    if N == 0 {
        return None;
    }
    let layout = core::alloc::Layout::new::<[u8; N]>();
    #[cfg(target_arch = "xtensa")]
    // SAFETY: `N > 0`, `layout` matches `[u8; N]`, all `layout.size()` bytes are zero-initialized
    // before returning, and `esp_alloc::HEAP` is the global allocator so `Box::drop` cleanly frees
    // both External (PSRAM) and Internal allocations.
    unsafe {
        let mut raw = esp_alloc::HEAP.alloc_caps(esp_alloc::MemoryCapability::External.into(), layout);
        if raw.is_null() {
            raw = alloc::alloc::alloc(layout);
        }
        if raw.is_null() {
            return None;
        }
        core::ptr::write_bytes(raw, 0, layout.size());
        Some(alloc::boxed::Box::from_raw(raw.cast::<[u8; N]>()))
    }
    #[cfg(not(target_arch = "xtensa"))]
    // SAFETY: `N > 0`, all-zero bytes are valid for `[u8; N]`, and we check for null before
    // transferring ownership to `Box::from_raw`.
    unsafe {
        let raw = alloc::alloc::alloc_zeroed(layout) as *mut [u8; N];
        if raw.is_null() {
            return None;
        }
        Some(alloc::boxed::Box::from_raw(raw))
    }
}

/// Opens a persistent streaming read handle on `storage_task` and allocates the 4 KiB stream buffer.
#[inline(never)]
pub async fn webui_sd_stream_open_read(path: String<128>, filename: String<64>) -> Option<u32> {
    let _gate = WEBUI_SD_RPC_GATE.lock().await;
    if SD_QUIESCING.load(Ordering::Acquire) || USB_MSC_ACTIVE.load(Ordering::Acquire) {
        return None;
    }
    {
        let mut guard = crate::sys::staging::WEBUI_STREAM_BUF.lock().await;
        if guard.is_none() {
            let buf = alloc_zeroed_boxed_bytes::<WEBUI_STREAM_CHUNK>()?;
            *guard = Some(buf);
        }
    }
    match webui_sd_rpc_locked(WebUiSdRequest::OpenStreamRead { path, filename }).await {
        Some(WebUiSdResponse::StreamOpened { size, ok: true }) => Some(size),
        _ => {
            *crate::sys::staging::WEBUI_STREAM_BUF.lock().await = None;
            None
        }
    }
}

/// Reads the next sequential chunk (up to `WEBUI_STREAM_CHUNK` = 4 KiB) from the open read stream.
#[inline(never)]
pub async fn webui_sd_stream_read(out: &mut [u8]) -> Option<(usize, bool)> {
    let _gate = WEBUI_SD_RPC_GATE.lock().await;
    let max_len = out.len().min(WEBUI_STREAM_CHUNK) as u16;
    match webui_sd_rpc_locked(WebUiSdRequest::ReadStreamChunk { max_len }).await {
        Some(WebUiSdResponse::ChunkRead { len, eof, ok: true }) => {
            let guard = crate::sys::staging::WEBUI_STREAM_BUF.lock().await;
            let buf = guard.as_deref()?;
            let n = (len as usize).min(out.len()).min(buf.len());
            if n > 0 {
                out[..n].copy_from_slice(&buf[..n]);
            }
            Some((n, eof))
        }
        _ => None,
    }
}

/// Opens a persistent streaming write handle on `storage_task` and allocates the 4 KiB stream buffer.
#[inline(never)]
pub async fn webui_sd_stream_open_write(
    path: String<128>,
    filename: String<64>,
    truncate: bool,
) -> bool {
    let _gate = WEBUI_SD_RPC_GATE.lock().await;
    if SD_QUIESCING.load(Ordering::Acquire) || USB_MSC_ACTIVE.load(Ordering::Acquire) {
        return false;
    }
    {
        let mut guard = crate::sys::staging::WEBUI_STREAM_BUF.lock().await;
        if guard.is_none() {
            let Some(buf) = alloc_zeroed_boxed_bytes::<WEBUI_STREAM_CHUNK>() else {
                return false;
            };
            *guard = Some(buf);
        }
    }
    let ok = matches!(
        webui_sd_rpc_locked(WebUiSdRequest::OpenStreamWrite {
            path,
            filename,
            truncate,
        })
        .await,
        Some(WebUiSdResponse::Ok(true))
    );
    if !ok {
        *crate::sys::staging::WEBUI_STREAM_BUF.lock().await = None;
    }
    ok
}

/// Writes up to `WEBUI_STREAM_CHUNK` (4 KiB) to the open streaming write handle.
#[inline(never)]
pub async fn webui_sd_stream_write(data: &[u8]) -> bool {
    let _gate = WEBUI_SD_RPC_GATE.lock().await;
    if SD_QUIESCING.load(Ordering::Acquire) || USB_MSC_ACTIVE.load(Ordering::Acquire) {
        return false;
    }
    let n = {
        let mut guard = crate::sys::staging::WEBUI_STREAM_BUF.lock().await;
        let Some(buf) = guard.as_deref_mut() else {
            return false;
        };
        let n = data.len().min(buf.len());
        buf[..n].copy_from_slice(&data[..n]);
        n
    };
    matches!(
        webui_sd_rpc_locked(WebUiSdRequest::WriteStreamChunk { len: n as u16 }).await,
        Some(WebUiSdResponse::Ok(true))
    )
}

/// Flushes and closes any open WebUI streaming handle and releases the 4 KiB staging buffer.
#[inline(never)]
pub async fn webui_sd_stream_close() -> bool {
    let _gate = WEBUI_SD_RPC_GATE.lock().await;
    let ok = matches!(
        webui_sd_rpc_locked(WebUiSdRequest::CloseStream).await,
        Some(WebUiSdResponse::Ok(true))
    );
    *crate::sys::staging::WEBUI_STREAM_BUF.lock().await = None;
    ok
}

pub static TELEMETRY_SNAPSHOT: Mutex<CriticalSectionRawMutex, DeviceTelemetrySnapshot> =
    Mutex::new(DeviceTelemetrySnapshot::new());

/// Set to `true` once Core 1 (`APP_CPU`) starts its Embassy executor for UI/Storage/Script tasks.
pub static APP_CORE_RUNNING: AtomicBool = AtomicBool::new(false);

/// Negotiated Main-Menu SD card SPI2 data clock in kHz (`20_000`, `16_000`, or `0` when unmounted).
pub static MAIN_MENU_SD_KHZ: AtomicU32 = AtomicU32::new(0);

const SOC_TEMP_UNAVAILABLE: i16 = i16::MIN;
static SOC_TEMP_C_X10: AtomicI16 = AtomicI16::new(SOC_TEMP_UNAVAILABLE);

#[inline]
pub fn store_soc_temp_c_x10(temp: Option<i16>) {
    let raw = match temp {
        Some(v) if v != SOC_TEMP_UNAVAILABLE => v,
        _ => SOC_TEMP_UNAVAILABLE,
    };
    SOC_TEMP_C_X10.store(raw, Ordering::Release);
}

#[inline]
pub fn load_soc_temp_c_x10() -> Option<i16> {
    let raw = SOC_TEMP_C_X10.load(Ordering::Acquire);
    (raw != SOC_TEMP_UNAVAILABLE).then_some(raw)
}
/// Authoritative cross-core SD card mount status updated by `storage_task` and read by `ui_task`.
pub static SD_MOUNTED: AtomicBool = AtomicBool::new(false);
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
static RMT_BORROW_OP_LOCK: Mutex<CriticalSectionRawMutex, ()> = Mutex::new(());
pub static RMT_BORROW_STATE: Mutex<CriticalSectionRawMutex, RmtBorrowState> =
    Mutex::new(RmtBorrowState::Idle);
pub static LED_RMT_RELEASED: Signal<CriticalSectionRawMutex, SendCh0> = Signal::new();
pub static LED_RMT_RETURN: Signal<CriticalSectionRawMutex, SendCh0> = Signal::new();

pub static INPUT_STOP: Signal<CriticalSectionRawMutex, ()> = Signal::new();
pub static INPUT_STOPPED: Signal<CriticalSectionRawMutex, ()> = Signal::new();
pub static RF_SLEEP_DONE: Signal<CriticalSectionRawMutex, ()> = Signal::new();
pub static NFC_SLEEP_DONE: Signal<CriticalSectionRawMutex, ()> = Signal::new();
pub static SLEEP_QUIESCE_SEQ: AtomicU32 = AtomicU32::new(1);
pub static EXT_SLEEP_DONE: AtomicU32 = AtomicU32::new(0);
pub static STORAGE_SLEEP_DONE: AtomicU32 = AtomicU32::new(0);
pub static SLEEP_READY: Signal<CriticalSectionRawMutex, ShutdownMode> = Signal::new();
#[cfg(feature = "has-battery-gauge")]
pub static POWER_OFF_DONE: Signal<CriticalSectionRawMutex, bool> = Signal::new();

pub static UI_FIRST_FRAME_USB: Signal<CriticalSectionRawMutex, ()> = Signal::new();
pub static UI_FIRST_FRAME_EXT: Signal<CriticalSectionRawMutex, ()> = Signal::new();
pub static LED_CONFIG_READY: Signal<CriticalSectionRawMutex, (LedColor, LedBrightness)> =
    Signal::new();
pub static UI_CONFIG_READY: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// Cooperative watchdog feed request signaled by long-running tasks (e.g. SD copy/move)
/// so `power_gauge_task` feeds `TIMG0` WDT0 immediately on the next executor poll.
pub static WDT_FEED_SIGNAL: Signal<CriticalSectionRawMutex, ()> = Signal::new();

pub fn request_wdt_feed() {
    WDT_FEED_SIGNAL.signal(());
}

/// Borrows RMT `CH0` from `rgb_led_task` with a 200 ms timeout and race-free cancellation.
pub async fn acquire_led_ch0() -> Option<crate::boards::board::LedTxChannel> {
    let _op = RMT_BORROW_OP_LOCK.lock().await;
    let deadline = Instant::now() + Duration::from_millis(200);
    // Reset signals BEFORE publishing `Requested` so a concurrent release cannot be erased.
    LED_RMT_RELEASED.reset();
    LED_RMT_RETURN.reset();
    {
        let mut st = RMT_BORROW_STATE.lock().await;
        st.begin_request();
    }
    if with_timeout(
        Duration::from_millis(200),
        LED_COMMANDS.send(LedCommand::ReleaseForTx),
    )
    .await
    .is_err()
    {
        let granted = {
            let mut st = RMT_BORROW_STATE.lock().await;
            st.cancel_or_timeout()
        };
        if granted
            && let Ok(ch0) = with_timeout(Duration::from_millis(50), LED_RMT_RELEASED.wait()).await
        {
            LED_RMT_RETURN.signal(ch0);
        }
        LED_RMT_RELEASED.reset();
        return None;
    }

    let now = Instant::now();
    let rem = if deadline > now {
        deadline - now
    } else {
        Duration::from_millis(1)
    };
    match with_timeout(rem, LED_RMT_RELEASED.wait()).await {
        Ok(SendCh0(ch0)) => Some(ch0),
        Err(_) => {
            let granted = {
                let mut st = RMT_BORROW_STATE.lock().await;
                st.cancel_or_timeout()
            };
            if granted
                && let Ok(ch0) =
                    with_timeout(Duration::from_millis(50), LED_RMT_RELEASED.wait()).await
            {
                LED_RMT_RETURN.signal(ch0);
            }
            LED_RMT_RELEASED.reset();
            None
        }
    }
}

/// Returns RMT `CH0` back to `rgb_led_task`.
pub async fn release_led_ch0(ch0: crate::boards::board::LedTxChannel) {
    {
        let mut st = RMT_BORROW_STATE.lock().await;
        *st = RmtBorrowState::Idle;
    }
    LED_RMT_RETURN.signal(SendCh0(ch0));
}
