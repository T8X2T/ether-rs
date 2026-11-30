#![cfg_attr(not(test), no_std)]
#![cfg_attr(not(test), no_main)]

mod hal;
mod modules;
mod storage;
mod ui;

#[cfg(target_arch = "xtensa")]
use core::fmt::Write as _;
#[cfg(target_arch = "xtensa")]
use embassy_executor::Spawner;
#[cfg(target_arch = "xtensa")]
use embassy_futures::{
    join::join,
    select::{Either, Either5, Either6, select, select5, select6},
};
#[cfg(target_arch = "xtensa")]
use embassy_sync::{
    blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel, mutex::Mutex, signal::Signal,
};
#[cfg(target_arch = "xtensa")]
use embassy_time::{Duration, Instant, Timer};
#[cfg(target_arch = "xtensa")]
use embassy_usb::class::hid::HidWriter;
#[cfg(target_arch = "xtensa")]
use esp_backtrace as _;
#[cfg(target_arch = "xtensa")]
use esp_hal::{
    Async,
    clock::CpuClock,
    gpio::{Level, Output, OutputConfig},
    interrupt::{Priority, software::SoftwareInterruptControl},
    otg_fs::asynch::Driver as OtgDriver,
    peripherals::{BT, GPIO6, GPIO14, GPIO15, GPIO21, LPWR, WIFI},
    rmt::ChannelCreator,
    rng::Rng,
    rtc_cntl::{
        Rtc,
        sleep::{Ext0WakeupSource, WakeupLevel},
    },
    system::software_reset,
    timer::timg::TimerGroup,
};
#[cfg(target_arch = "xtensa")]
use esp_hal_embassy::InterruptExecutor;
#[cfg(target_arch = "xtensa")]
use esp_println::println;
#[cfg(target_arch = "xtensa")]
use esp_wifi::EspWifiController;
#[cfg(target_arch = "xtensa")]
use hal::{
    board::{
        BoardResources, DisplayDevice, EncoderInputs, Pn532Device, PowerGaugeDevices, RmtChannels,
        SPI_FREQ_SD_DATA_KHZ, SPI_FREQ_SD_INIT_KHZ, SPI_TRANSACTION_GATE, SdCardDevice,
        UsbOtgResources, init_board, recover_i2c0_runtime, set_spi_freq_khz,
    },
    display::{STRIP_BUF_BYTES, St7789},
    input::{InputEvent, QuadratureDecoder, RapidPressTracker},
    led::{LedBrightness, LedColor, Rgb, Ws2812Ring},
    power::{BatteryMonitor, BatteryTelemetry, ChargeState},
};
#[cfg(target_arch = "xtensa")]
use heapless::{String, Vec};
#[cfg(target_arch = "xtensa")]
use modules::{
    ble::{
        advert::{BleScanRecord, build_ibeacon_adv, build_swiftpair_adv},
        hci::BleRadio,
    },
    ir::{
        protocols::{IrFrame, TVBGONE_CODES, encode_ir},
        rmt_ir::{IrTransceiver, MAX_IR_TIMINGS},
    },
    nfc::{
        pn532::Pn532,
        protocols::{NfcDeviceType, NfcDump, classify_iso14443a},
    },
    rf::{
        cc1101::{Cc1101, ISM_SCAN_FREQS_MHZ, ModulationProfile},
        protocols::{DecodedSubGhz, decode_ook, encode_ook},
        rmt_subghz::{MAX_PULSE_TIMINGS, RmtSubGhz},
    },
    usb::{
        ducky::{DuckyEvent, DuckyParser, RELEASE_REPORT},
        hid::{UsbHidKeyboard, init_usb_hid},
    },
    wifi::{
        scan::{WIFI_ALL_CHANNELS, WIFI_PRIORITY_CHANNELS, WifiApRecord},
        sniffer::{WIFI_SNIFFER_QUEUE, WifiScanner},
    },
};
#[cfg(target_arch = "xtensa")]
use static_cell::StaticCell;
#[cfg(target_arch = "xtensa")]
use storage::{
    flipper_fs::{DeviceConfig, FilePreview, StorageManager},
    sd_browser::{DirPage, matches_ext},
};
#[cfg(target_arch = "xtensa")]
use ui::{
    dashboard::{ActiveView, DashboardState},
    menu::MenuAction,
};

#[cfg(target_arch = "xtensa")]
esp_bootloader_esp_idf::esp_app_desc!();

#[cfg(target_arch = "xtensa")]
static HP_EXECUTOR: StaticCell<InterruptExecutor<0>> = StaticCell::new();
#[cfg(target_arch = "xtensa")]
static ESP_WIFI_CTRL: StaticCell<EspWifiController<'static>> = StaticCell::new();
#[cfg(target_arch = "xtensa")]
static DISPLAY_STRIP_BUF: StaticCell<[u8; STRIP_BUF_BYTES]> = StaticCell::new();
#[cfg(target_arch = "xtensa")]
static DASHBOARD_STATE: StaticCell<DashboardState> = StaticCell::new();

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Copy, Debug)]
enum LedCommand {
    SetUser {
        color: LedColor,
        brightness: LedBrightness,
    },
    SetOverride(Rgb),
    RestoreUser,
    ReleaseForTx,
}

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Copy, Debug)]
enum RfCommand {
    SetFreq(f64),
    StartRx,
    StartAnalyzer,
    StopRx,
    TransmitRaw,
    TransmitTempFreq(f64),
    Sleep,
}

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Copy, Debug)]
enum RfTelemetry {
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

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Copy, Debug)]
enum IrCommand {
    StartRx,
    StopRx,
    StartTvBGone,
    SendFrame(IrFrame),
    SendRaw { freq_hz: u32 },
}

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Copy, Debug)]
struct IrTelemetry {
    frame: Option<IrFrame>,
    raw_pulses: u16,
}

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Copy, Debug)]
enum NfcCommand {
    StartPoll { dump: bool },
    StopPoll,
    PowerDown,
}

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Copy, Debug)]
enum WifiCommand {
    StartScan { hop_all: bool },
    SetHopMode(bool),
    StopScan,
}

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Copy, Debug)]
enum BleCommand {
    StartScan,
    StartAdvertIBeacon,
    StartAdvertSwiftPair,
    Stop,
}

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Copy, Debug)]
enum UsbCommand {
    RunQuickTest,
    RunStaged { lines: u16 },
    Abort,
}

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Debug)]
enum StorageCommand {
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
    SaveConfig(DeviceConfig),
}

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Copy, Debug)]
enum PowerCommand {
    SetOtg(bool),
}

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Debug)]
enum AppEvent {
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
    BleDevice(BleScanRecord),
    BleAdvertTick,
    UsbProgress {
        lines: u16,
        reports: u32,
        running: bool,
    },
}

#[cfg(target_arch = "xtensa")]
struct SendCh0(ChannelCreator<Async, 0>);
#[cfg(target_arch = "xtensa")]
unsafe impl Send for SendCh0 {}

#[cfg(target_arch = "xtensa")]
static INPUT_EVENTS: Channel<CriticalSectionRawMutex, InputEvent, 16> = Channel::new();
#[cfg(target_arch = "xtensa")]
static BATTERY_TELEMETRY: Channel<CriticalSectionRawMutex, BatteryTelemetry, 4> = Channel::new();
#[cfg(target_arch = "xtensa")]
static POWER_COMMANDS: Channel<CriticalSectionRawMutex, PowerCommand, 4> = Channel::new();
#[cfg(target_arch = "xtensa")]
static LED_COMMANDS: Channel<CriticalSectionRawMutex, LedCommand, 4> = Channel::new();
#[cfg(target_arch = "xtensa")]
static RF_COMMANDS: Channel<CriticalSectionRawMutex, RfCommand, 8> = Channel::new();
#[cfg(target_arch = "xtensa")]
static RF_TELEMETRY: Channel<CriticalSectionRawMutex, RfTelemetry, 8> = Channel::new();
#[cfg(target_arch = "xtensa")]
static IR_COMMANDS: Channel<CriticalSectionRawMutex, IrCommand, 8> = Channel::new();
#[cfg(target_arch = "xtensa")]
static IR_TELEMETRY: Channel<CriticalSectionRawMutex, IrTelemetry, 4> = Channel::new();
#[cfg(target_arch = "xtensa")]
static NFC_COMMANDS: Channel<CriticalSectionRawMutex, NfcCommand, 4> = Channel::new();
#[cfg(target_arch = "xtensa")]
static WIFI_COMMANDS: Channel<CriticalSectionRawMutex, WifiCommand, 8> = Channel::new();
#[cfg(target_arch = "xtensa")]
static BLE_COMMANDS: Channel<CriticalSectionRawMutex, BleCommand, 8> = Channel::new();
#[cfg(target_arch = "xtensa")]
static USB_COMMANDS: Channel<CriticalSectionRawMutex, UsbCommand, 8> = Channel::new();
#[cfg(target_arch = "xtensa")]
static STORAGE_COMMANDS: Channel<CriticalSectionRawMutex, StorageCommand, 8> = Channel::new();
#[cfg(target_arch = "xtensa")]
static SD_STATUS: Signal<CriticalSectionRawMutex, bool> = Signal::new();
#[cfg(target_arch = "xtensa")]
static APP_EVENTS: Channel<CriticalSectionRawMutex, AppEvent, 32> = Channel::new();

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum RmtBorrowState {
    Idle,
    Requested,
    Granted,
}

#[cfg(target_arch = "xtensa")]
static RMT_TX_BORROW_GATE: Mutex<CriticalSectionRawMutex, ()> = Mutex::new(());
#[cfg(target_arch = "xtensa")]
static RMT_BORROW_STATE: Mutex<CriticalSectionRawMutex, RmtBorrowState> =
    Mutex::new(RmtBorrowState::Idle);
#[cfg(target_arch = "xtensa")]
static LED_RMT_RELEASED: Signal<CriticalSectionRawMutex, SendCh0> = Signal::new();
#[cfg(target_arch = "xtensa")]
static LED_RMT_RETURN: Signal<CriticalSectionRawMutex, SendCh0> = Signal::new();
#[cfg(target_arch = "xtensa")]
static INPUT_STOP: Signal<CriticalSectionRawMutex, ()> = Signal::new();
#[cfg(target_arch = "xtensa")]
static INPUT_STOPPED: Signal<CriticalSectionRawMutex, ()> = Signal::new();
#[cfg(target_arch = "xtensa")]
static RF_SLEEP_DONE: Signal<CriticalSectionRawMutex, ()> = Signal::new();
#[cfg(target_arch = "xtensa")]
static NFC_SLEEP_DONE: Signal<CriticalSectionRawMutex, ()> = Signal::new();
#[cfg(target_arch = "xtensa")]
static SLEEP_READY: Signal<CriticalSectionRawMutex, ()> = Signal::new();

#[cfg(target_arch = "xtensa")]
static DIR_PAGE_STAGING: Mutex<CriticalSectionRawMutex, Option<DirPage>> = Mutex::new(None);
#[cfg(target_arch = "xtensa")]
static FILE_PREVIEW_STAGING: Mutex<CriticalSectionRawMutex, Option<FilePreview>> = Mutex::new(None);
#[cfg(target_arch = "xtensa")]
static RF_TX_STAGING: Mutex<CriticalSectionRawMutex, Vec<i32, MAX_PULSE_TIMINGS>> =
    Mutex::new(Vec::new());
#[cfg(target_arch = "xtensa")]
static SUB_SAVE_STAGING: Mutex<CriticalSectionRawMutex, Vec<i32, MAX_PULSE_TIMINGS>> =
    Mutex::new(Vec::new());
#[cfg(target_arch = "xtensa")]
static IR_RAW_STAGING: Mutex<CriticalSectionRawMutex, Vec<i32, MAX_IR_TIMINGS>> =
    Mutex::new(Vec::new());
#[cfg(target_arch = "xtensa")]
static NFC_SAVE_STAGING: Mutex<CriticalSectionRawMutex, Option<NfcDump>> = Mutex::new(None);
#[cfg(target_arch = "xtensa")]
static DUCKY_STAGING: Mutex<CriticalSectionRawMutex, Vec<DuckyEvent, 512>> = Mutex::new(Vec::new());
#[cfg(target_arch = "xtensa")]
static UI_FIRST_FRAME: Signal<CriticalSectionRawMutex, ()> = Signal::new();
#[cfg(target_arch = "xtensa")]
static LED_CONFIG_READY: Signal<CriticalSectionRawMutex, DeviceConfig> = Signal::new();
#[cfg(target_arch = "xtensa")]
static UI_CONFIG_READY: Signal<CriticalSectionRawMutex, DeviceConfig> = Signal::new();

/// Immediately cuts display backlight (`GPIO21` LOW) and board power latch (`GPIO15` LOW).
/// Safe to invoke directly from `Priority2` even if Thread-Mode tasks are frozen.
#[cfg(target_arch = "xtensa")]
fn power_cut_immediate() {
    // SAFETY: One-way terminal shutdown path; drives TFT_BL and BOARD_PWR_EN LOW directly.
    let _bl = Output::new(unsafe { GPIO21::steal() }, Level::Low, OutputConfig::default());
    let _pwr = Output::new(unsafe { GPIO15::steal() }, Level::Low, OutputConfig::default());
}

/// Shared terminal deep-sleep entry with EXT0 wakeup on `BK_BTN` (`GPIO6` LOW).
/// Caller must ensure `EncoderInputs` (`GPIO6`) has been dropped before calling.
#[cfg(target_arch = "xtensa")]
fn enter_deep_sleep_rtc(lpwr: LPWR<'static>) -> ! {
    let mut rtc = Rtc::new(lpwr);
    let ext0 = Ext0WakeupSource::new(unsafe { GPIO6::steal() }, WakeupLevel::Low);
    rtc.sleep_deep(&[&ext0]);
}

#[cfg(target_arch = "xtensa")]
#[embassy_executor::task]
async fn input_task(mut enc: EncoderInputs) {
    let mut decoder = QuadratureDecoder::new(enc.ina.is_high(), enc.inb.is_high());
    let mut reset_tracker = RapidPressTracker::new(5, 600);
    let mut sel_down_ms: Option<u64> = None;
    let mut sel_long_sent = false;
    let mut sel_suppressed = false;

    loop {
        if enc.back.is_low() {
            // Hang-proof active 3-second hold race: runs on Priority2 without Thread-Mode cooperation.
            let hold_start = Instant::now();
            let mut last_cd: u8 = 0;
            let held_3s = loop {
                let elapsed = hold_start.elapsed();
                if elapsed >= Duration::from_secs(3) {
                    break true;
                }
                if elapsed >= Duration::from_millis(500) {
                    let sec = (((elapsed.as_millis() - 500) / 1000) + 1).min(3) as u8;
                    if sec != last_cd {
                        last_cd = sec;
                        let _ = INPUT_EVENTS.try_send(InputEvent::SleepCountdown(sec));
                    }
                }
                let remaining = Duration::from_secs(3) - elapsed;
                let tick = remaining.min(Duration::from_millis(100));
                match select(enc.back.wait_for_high(), Timer::after(tick)).await {
                    Either::First(()) => break false,
                    Either::Second(()) => {}
                }
            };

            if held_3s {
                // Immediately shut off backlight and board power latch right at 3.0 s.
                power_cut_immediate();
                // Wait for finger release + debounce so USB-powered boards do not EXT0 wake-loop.
                if enc.back.is_low() {
                    enc.back.wait_for_high().await;
                }
                Timer::after(Duration::from_millis(50)).await;
                drop(enc);
                // SAFETY: Terminal deep sleep from Priority2; LPWR is exclusively used for sleep.
                enter_deep_sleep_rtc(unsafe { LPWR::steal() });
            } else {
                let held_ms = hold_start.elapsed().as_millis();
                if last_cd != 0 {
                    let _ = INPUT_EVENTS.try_send(InputEvent::SleepCountdown(0));
                }
                if (12..500).contains(&held_ms) {
                    if reset_tracker.record_press(Instant::now().as_millis()) {
                        software_reset();
                    }
                    let _ = INPUT_EVENTS.try_send(InputEvent::BackShort);
                } else {
                    reset_tracker.reset();
                }
            }
            continue;
        }

        if enc.key.is_high() {
            let ev = select5(
                enc.ina.wait_for_any_edge(),
                enc.inb.wait_for_any_edge(),
                enc.key.wait_for_any_edge(),
                enc.back.wait_for_any_edge(),
                INPUT_STOP.wait(),
            )
            .await;
            if matches!(ev, Either5::Fifth(())) {
                drop(enc);
                INPUT_STOPPED.signal(());
                return;
            }

            let now_ms = Instant::now().as_millis();
            let step = decoder.update(enc.ina.is_high(), enc.inb.is_high(), now_ms);
            if step != 0 {
                let _ = INPUT_EVENTS.try_send(InputEvent::EncoderStep(step));
            }
            if enc.key.is_low() && sel_down_ms.is_none() {
                sel_suppressed = decoder.is_sel_locked(now_ms);
                sel_down_ms = Some(now_ms);
                sel_long_sent = false;
            }
        } else {
            let ev = select6(
                enc.ina.wait_for_any_edge(),
                enc.inb.wait_for_any_edge(),
                enc.key.wait_for_any_edge(),
                enc.back.wait_for_any_edge(),
                Timer::after(Duration::from_millis(20)),
                INPUT_STOP.wait(),
            )
            .await;
            if matches!(ev, Either6::Sixth(())) {
                drop(enc);
                INPUT_STOPPED.signal(());
                return;
            }

            let now_ms = Instant::now().as_millis();
            let step = decoder.update(enc.ina.is_high(), enc.inb.is_high(), now_ms);
            if step != 0 {
                let _ = INPUT_EVENTS.try_send(InputEvent::EncoderStep(step));
            }

            if enc.key.is_low() {
                let down = *sel_down_ms.get_or_insert(now_ms);
                if !sel_suppressed
                    && !sel_long_sent
                    && now_ms.saturating_sub(down) >= 600
                {
                    sel_long_sent = true;
                    let _ = INPUT_EVENTS.try_send(InputEvent::SelectLong);
                }
            } else if let Some(down) = sel_down_ms.take() {
                if !sel_suppressed && !sel_long_sent && now_ms.saturating_sub(down) >= 12 {
                    let _ = INPUT_EVENTS.try_send(InputEvent::SelectShort);
                }
                sel_long_sent = false;
                sel_suppressed = false;
            }
        }
    }
}

#[cfg(target_arch = "xtensa")]
#[embassy_executor::task]
async fn power_gauge_task(devs: PowerGaugeDevices) {
    let mut mon = BatteryMonitor::new(devs);
    let _ = mon.init().await;
    Timer::after(Duration::from_millis(50)).await;
    if let Ok(init) = mon.read_telemetry().await {
        println!(
            "[bat] BQ27220 soc={}% v={}mV i={}mA chg={:?}",
            init.soc_pct, init.voltage_mv, init.current_ma, init.charge_state
        );
        let _ = BATTERY_TELEMETRY.try_send(init);
    }

    let mut consecutive_i2c_errs: u8 = 0;

    loop {
        match select(
            Timer::after(Duration::from_secs(2)),
            POWER_COMMANDS.receive(),
        )
        .await
        {
            Either::First(()) => match mon.read_telemetry().await {
                Ok(telem) => {
                    consecutive_i2c_errs = 0;
                    let _ = BATTERY_TELEMETRY.try_send(telem);
                }
                Err(()) => {
                    consecutive_i2c_errs = consecutive_i2c_errs.saturating_add(1);
                    if consecutive_i2c_errs >= 3 {
                        recover_i2c0_runtime(mon.i2c_bus()).await;
                        let _ = mon.init().await;
                        consecutive_i2c_errs = 0;
                    }
                }
            },
            Either::Second(PowerCommand::SetOtg(enable)) => {
                if mon.set_otg_boost(enable).await.is_err() {
                    consecutive_i2c_errs = consecutive_i2c_errs.saturating_add(1);
                    if consecutive_i2c_errs >= 3 {
                        recover_i2c0_runtime(mon.i2c_bus()).await;
                        let _ = mon.init().await;
                        consecutive_i2c_errs = 0;
                    }
                } else {
                    consecutive_i2c_errs = 0;
                }
            }
        }
    }
}

#[cfg(target_arch = "xtensa")]
#[embassy_executor::task]
async fn rgb_led_task(pin: GPIO14<'static>, tx_creator: ChannelCreator<Async, 0>) {
    let mut ring = Ws2812Ring::new(pin, tx_creator);
    let mut user_color = LedColor::Teal;
    let mut user_brightness = LedBrightness::Pct25;
    let mut override_rgb: Option<Rgb> = None;

    Timer::after(Duration::from_millis(10)).await;
    // Keep WS2812B ring dark at boot until /ether/CONFIG.CFG is loaded (avoids default Teal flash).
    let _ = ring
        .set_rgb(Rgb { r: 0, g: 0, b: 0 }, LedBrightness::Pct0)
        .await;

    if let Ok(cfg) =
        embassy_time::with_timeout(Duration::from_millis(1200), LED_CONFIG_READY.wait()).await
    {
        user_color = cfg.led_color;
        user_brightness = cfg.led_brightness;
    }

    if ring.set_color(user_color, user_brightness).await {
        println!("[led] init ok (8x WS2812B on GPIO14)");
    }

    loop {
        match LED_COMMANDS.receive().await {
            LedCommand::SetUser { color, brightness } => {
                user_color = color;
                user_brightness = brightness;
                override_rgb = None;
                let _ = ring.set_color(user_color, user_brightness).await;
            }
            LedCommand::SetOverride(rgb) => {
                override_rgb = Some(rgb);
                let _ = ring.set_rgb(rgb, user_brightness).await;
            }
            LedCommand::RestoreUser => {
                override_rgb = None;
                let _ = ring.set_color(user_color, user_brightness).await;
            }
            LedCommand::ReleaseForTx => {
                let wanted = { *RMT_BORROW_STATE.lock().await == RmtBorrowState::Requested };
                if !wanted {
                    continue;
                }
                let _ = ring
                    .set_rgb(LedColor::Red.base_color(), user_brightness)
                    .await;
                let released = {
                    let mut st = RMT_BORROW_STATE.lock().await;
                    if *st == RmtBorrowState::Requested {
                        if let Some(ch0) = ring.release_channel() {
                            *st = RmtBorrowState::Granted;
                            LED_RMT_RELEASED.signal(SendCh0(ch0));
                            true
                        } else {
                            *st = RmtBorrowState::Idle;
                            false
                        }
                    } else {
                        false
                    }
                };
                if released {
                    let SendCh0(ch0) = LED_RMT_RETURN.wait().await;
                    ring.reattach(ch0);
                }
                if let Some(ov) = override_rgb {
                    let _ = ring.set_rgb(ov, user_brightness).await;
                } else {
                    let _ = ring.set_color(user_color, user_brightness).await;
                }
            }
        }
    }
}

#[cfg(target_arch = "xtensa")]
#[embassy_executor::task]
async fn storage_task(dev: SdCardDevice) {
    Timer::after(Duration::from_millis(200)).await;
    let spi_bus = dev.spi_bus;
    let mut storage = StorageManager::new(dev);
    let mut sub_seq: u16 = 1;
    let mut ir_seq: u16 = 1;
    let mut nfc_seq: u16 = 1;

    {
        let _gate = SPI_TRANSACTION_GATE.lock().await;
        set_spi_freq_khz(spi_bus, SPI_FREQ_SD_INIT_KHZ).await;
        match storage.init_dirs() {
            Ok(()) => {
                set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                let cap = storage.query_capacity_bytes().unwrap_or(0);
                sub_seq = storage
                    .next_capture_seq(storage::sd_browser::EtherFolder::SubGhz, "CAP", ".SUB")
                    .unwrap_or(sub_seq);
                ir_seq = storage
                    .next_capture_seq(storage::sd_browser::EtherFolder::Infrared, "IR", ".IR")
                    .unwrap_or(ir_seq);
                nfc_seq = storage
                    .next_capture_seq(storage::sd_browser::EtherFolder::Nfc, "NFC", ".NFC")
                    .unwrap_or(nfc_seq);
                println!("[sd] mounted ok cap={}B", cap);
                SD_STATUS.signal(true);
                let _ = APP_EVENTS.try_send(AppEvent::SdCapacity(cap));
                let cfg = storage.load_config().unwrap_or_default();
                LED_CONFIG_READY.signal(cfg);
                UI_CONFIG_READY.signal(cfg);
            }
            Err(_) => {
                println!("[sd] not mounted");
                SD_STATUS.signal(false);
                let cfg = DeviceConfig::default();
                LED_CONFIG_READY.signal(cfg);
                UI_CONFIG_READY.signal(cfg);
            }
        }
    }

    loop {
        match STORAGE_COMMANDS.receive().await {
            StorageCommand::MountRefresh => {
                let _gate = SPI_TRANSACTION_GATE.lock().await;
                set_spi_freq_khz(spi_bus, SPI_FREQ_SD_INIT_KHZ).await;
                if storage.init_dirs().is_ok() {
                    set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                    let cap = storage.query_capacity_bytes().unwrap_or(0);
                    sub_seq = storage
                        .next_capture_seq(storage::sd_browser::EtherFolder::SubGhz, "CAP", ".SUB")
                        .unwrap_or(sub_seq);
                    ir_seq = storage
                        .next_capture_seq(storage::sd_browser::EtherFolder::Infrared, "IR", ".IR")
                        .unwrap_or(ir_seq);
                    nfc_seq = storage
                        .next_capture_seq(storage::sd_browser::EtherFolder::Nfc, "NFC", ".NFC")
                        .unwrap_or(nfc_seq);
                    println!("[sd] refresh ok cap={}B", cap);
                    SD_STATUS.signal(true);
                    let _ = APP_EVENTS.try_send(AppEvent::SdCapacity(cap));
                    if let Ok(cfg) = storage.load_config() {
                        let _ = APP_EVENTS.try_send(AppEvent::ConfigLoaded(cfg));
                    }
                } else {
                    println!("[sd] refresh fail");
                    SD_STATUS.signal(false);
                    let _ = APP_EVENTS.try_send(AppEvent::SdCapacity(0));
                }
            }
            StorageCommand::ListPath { path, page } => {
                {
                    let mut slot = DIR_PAGE_STAGING.lock().await;
                    let _gate = SPI_TRANSACTION_GATE.lock().await;
                    set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                    *slot = Some(match storage.list_path(path.as_str(), page, 16) {
                        Ok(p) => {
                            SD_STATUS.signal(true);
                            p
                        }
                        Err(_) => {
                            SD_STATUS.signal(false);
                            DirPage {
                                folder: storage::sd_browser::EtherFolder::SubGhz,
                                entries: Vec::new(),
                                page: 0,
                                page_size: 16,
                                total_entries: 0,
                            }
                        }
                    });
                }
                let _ = APP_EVENTS.try_send(AppEvent::DirReady);
            }
            StorageCommand::InspectPath { path, filename } => {
                {
                    let mut slot = FILE_PREVIEW_STAGING.lock().await;
                    let _gate = SPI_TRANSACTION_GATE.lock().await;
                    set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                    *slot = Some(
                        storage
                            .inspect_path(path.as_str(), filename.as_str())
                            .unwrap_or_else(|_| {
                                FilePreview::empty(
                                    storage::flipper_fs::folder_for_path_and_name(
                                        path.as_str(),
                                        filename.as_str(),
                                    ),
                                    filename.as_str(),
                                )
                            }),
                    );
                }
                let _ = APP_EVENTS.try_send(AppEvent::PreviewReady);
            }
            StorageCommand::LoadSubForTx { path, filename } => {
                let mut tx_buf = RF_TX_STAGING.lock().await;
                let _gate = SPI_TRANSACTION_GATE.lock().await;
                set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                if let Ok(sub) = storage.load_sub_at_path(path.as_str(), filename.as_str()) {
                    tx_buf.clear();
                    if !sub.raw_data.is_empty() {
                        let _ = tx_buf.extend_from_slice(&sub.raw_data);
                    } else if let Some(proto) = sub.protocol {
                        let dec = DecodedSubGhz {
                            protocol: proto,
                            key: sub.key,
                            bits: sub.bits.max(12),
                            te_us: sub.te_us.max(150),
                        };
                        let encoded = encode_ook(&dec);
                        let _ = tx_buf.extend_from_slice(&encoded);
                    }
                    if !tx_buf.is_empty() {
                        let freq_mhz = sub.frequency_hz as f64 / 1_000_000.0;
                        let _ = RF_COMMANDS.try_send(RfCommand::TransmitTempFreq(freq_mhz));
                    }
                }
            }
            StorageCommand::LoadIrForTx { path, filename } => {
                let mut raw = IR_RAW_STAGING.lock().await;
                let _gate = SPI_TRANSACTION_GATE.lock().await;
                set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                if let Ok(sig) = storage.load_ir_at_path(path.as_str(), filename.as_str()) {
                    if sig.is_raw && !sig.raw_data.is_empty() {
                        raw.clear();
                        let _ = raw.extend_from_slice(&sig.raw_data);
                        let _ = IR_COMMANDS.try_send(IrCommand::SendRaw {
                            freq_hz: sig.frequency_hz,
                        });
                    } else {
                        let frame = IrFrame {
                            protocol: sig.protocol,
                            address: sig.address,
                            command: sig.command,
                            repeat: false,
                        };
                        let _ = IR_COMMANDS.try_send(IrCommand::SendFrame(frame));
                    }
                }
            }
            StorageCommand::LoadDuckyForHid { path, filename } => {
                let res = {
                    let mut slot = DUCKY_STAGING.lock().await;
                    slot.clear();
                    let _gate = SPI_TRANSACTION_GATE.lock().await;
                    set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                    storage.stream_ducky_at_path(path.as_str(), filename.as_str(), |ev| {
                        let _ = slot.push(ev);
                    })
                };
                match res {
                    Ok(lines) => {
                        println!("[sd] ducky {} lines={}", filename.as_str(), lines);
                        let _ = USB_COMMANDS.try_send(UsbCommand::RunStaged { lines });
                    }
                    Err(_) => {
                        println!("[sd] ducky load failed {}", filename.as_str());
                        let _ = APP_EVENTS.try_send(AppEvent::UsbProgress {
                            lines: 0,
                            reports: 0,
                            running: false,
                        });
                    }
                }
            }
            StorageCommand::SaveSubCapture { freq_hz, decoded } => {
                let guard = SUB_SAVE_STAGING.lock().await;
                if guard.is_empty() && decoded.is_none() {
                    continue;
                }
                let mut fname: String<16> = String::new();
                let _ = write!(fname, "CAP{:03}.SUB", sub_seq);
                sub_seq = sub_seq.saturating_add(1);
                let saved = {
                    let _gate = SPI_TRANSACTION_GATE.lock().await;
                    set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                    if let Some(dec) = decoded {
                        storage.save_sub_decoded(fname.as_str(), freq_hz, &dec)
                    } else {
                        storage.save_sub_raw(fname.as_str(), freq_hz, &guard)
                    }
                };
                if saved.is_ok() {
                    println!("[sd] saved {}", fname.as_str());
                    let _ = APP_EVENTS.try_send(AppEvent::SavedFile("SAVED .SUB"));
                }
            }
            StorageCommand::SaveIrCapture { frame } => {
                let guard = IR_RAW_STAGING.lock().await;
                if frame.is_none() && guard.is_empty() {
                    continue;
                }
                let mut fname: String<16> = String::new();
                let _ = write!(fname, "IR{:03}.IR", ir_seq);
                ir_seq = ir_seq.saturating_add(1);
                let saved = {
                    let _gate = SPI_TRANSACTION_GATE.lock().await;
                    set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                    if let Some(f) = frame {
                        storage.save_ir_parsed(fname.as_str(), "Captured", &f)
                    } else {
                        storage.save_ir_raw(fname.as_str(), "RawCapture", 38_000, &guard)
                    }
                };
                if saved.is_ok() {
                    println!("[sd] saved {}", fname.as_str());
                    let _ = APP_EVENTS.try_send(AppEvent::SavedFile("SAVED .IR"));
                }
            }
            StorageCommand::SaveNfcCapture => {
                let guard = NFC_SAVE_STAGING.lock().await;
                let Some(dump) = guard.as_ref() else {
                    continue;
                };
                let mut fname: String<16> = String::new();
                let _ = write!(fname, "NFC{:03}.NFC", nfc_seq);
                nfc_seq = nfc_seq.saturating_add(1);
                let saved = {
                    let _gate = SPI_TRANSACTION_GATE.lock().await;
                    set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                    storage.save_nfc_dump(fname.as_str(), dump)
                };
                if saved.is_ok() {
                    println!("[sd] saved {}", fname.as_str());
                    let _ = APP_EVENTS.try_send(AppEvent::SavedFile("SAVED .NFC"));
                }
            }
            StorageCommand::SaveConfig(cfg) => {
                let _gate = SPI_TRANSACTION_GATE.lock().await;
                set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                let _ = storage.save_config(&cfg);
            }
        }
    }
}

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum RfMode {
    Idle,
    Rx,
    Analyzer,
}

#[cfg(target_arch = "xtensa")]
#[embassy_executor::task]
async fn rf_task(mut radio: Cc1101, mut rmt_rf: RmtSubGhz) {
    let _ = radio.reset().await;
    let _ = radio.read_part_version().await;
    let _ = radio.configure_profile(ModulationProfile::Ook650Khz).await;
    let mut active_freq_mhz: f64 = 433.92;
    let _ = radio.set_frequency_mhz(active_freq_mhz).await;

    let mut mode = RfMode::Idle;
    let mut total_pulses: u32 = 0;
    let mut pulse_buf: Vec<i32, MAX_PULSE_TIMINGS> = Vec::new();

    loop {
        match mode {
            RfMode::Rx => match select(RF_COMMANDS.receive(), rmt_rf.capture_pulses(&mut pulse_buf)).await {
                Either::First(cmd) => {
                    mode = handle_rf_cmd(&mut radio, &mut rmt_rf, &mut active_freq_mhz, cmd, mode)
                        .await;
                }
                Either::Second(count) => {
                    if count > 0 {
                        total_pulses = total_pulses.saturating_add(count as u32);
                        let rssi_dbm = radio.rssi_dbm().await.unwrap_or(-120);
                        let decoded = decode_ook(&pulse_buf);
                        {
                            let mut tx_buf = RF_TX_STAGING.lock().await;
                            tx_buf.clear();
                            let _ = tx_buf.extend_from_slice(&pulse_buf);
                        }
                        {
                            let mut save_buf = SUB_SAVE_STAGING.lock().await;
                            save_buf.clear();
                            let _ = save_buf.extend_from_slice(&pulse_buf);
                        }
                        let _ = RF_TELEMETRY.try_send(RfTelemetry::Sniffed {
                            rssi_dbm,
                            pulse_count: total_pulses,
                            decoded,
                        });
                    }
                }
            },
            RfMode::Analyzer => {
                match select(
                    RF_COMMANDS.receive(),
                    Timer::after(Duration::from_millis(20)),
                )
                .await
                {
                    Either::First(cmd) => {
                        mode = handle_rf_cmd(
                            &mut radio,
                            &mut rmt_rf,
                            &mut active_freq_mhz,
                            cmd,
                            mode,
                        )
                        .await;
                    }
                    Either::Second(()) => {
                        let mut rssi = [-120i16; 7];
                        let mut peak_idx = 0usize;
                        let mut peak_dbm = -128i16;
                        for (i, &freq) in ISM_SCAN_FREQS_MHZ.iter().enumerate() {
                            if !RF_COMMANDS.is_empty() {
                                break;
                            }
                            if radio.set_frequency_mhz(freq).await.is_ok()
                                && radio.enter_rx().await.is_ok()
                            {
                                Timer::after(Duration::from_millis(4)).await;
                                let val = radio.rssi_dbm().await.unwrap_or(-120);
                                rssi[i] = val;
                                if val > peak_dbm {
                                    peak_dbm = val;
                                    peak_idx = i;
                                }
                            }
                        }
                        let _ = RF_TELEMETRY.try_send(RfTelemetry::AnalyzerSweep {
                            rssi,
                            peak_idx,
                            peak_dbm,
                        });
                    }
                }
            }
            RfMode::Idle => {
                let cmd = RF_COMMANDS.receive().await;
                mode =
                    handle_rf_cmd(&mut radio, &mut rmt_rf, &mut active_freq_mhz, cmd, mode).await;
            }
        }
    }
}

#[cfg(target_arch = "xtensa")]
async fn acquire_led_ch0() -> Option<ChannelCreator<Async, 0>> {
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

#[cfg(target_arch = "xtensa")]
async fn release_led_ch0(ch0: ChannelCreator<Async, 0>) {
    {
        let mut st = RMT_BORROW_STATE.lock().await;
        *st = RmtBorrowState::Idle;
    }
    LED_RMT_RETURN.signal(SendCh0(ch0));
}

#[cfg(target_arch = "xtensa")]
async fn transmit_ook_borrowed(
    radio: &mut Cc1101,
    rmt_rf: &mut RmtSubGhz,
    tx_freq_mhz: f64,
    restore_freq_mhz: f64,
    return_to_rx: bool,
) {
    let _tx_gate = RMT_TX_BORROW_GATE.lock().await;
    let pulses = RF_TX_STAGING.lock().await;
    if pulses.is_empty() {
        return;
    }

    let Some(mut ch0) = acquire_led_ch0().await else {
        return;
    };

    let ch6 = rmt_rf.release_rx();
    if radio.set_frequency_mhz(tx_freq_mhz).await.is_ok() && radio.enter_tx().await.is_ok() {
        let (_, returned_ch0) = rmt_rf.transmit_with_ch0(ch0, &pulses, 3).await;
        ch0 = returned_ch0;
    }
    drop(pulses);

    let _ = radio.set_frequency_mhz(restore_freq_mhz).await;
    if return_to_rx {
        let _ = radio.enter_rx().await;
    }

    if let Some(ch6) = ch6 {
        rmt_rf.reattach_rx(ch6);
    }
    release_led_ch0(ch0).await;
}

#[cfg(target_arch = "xtensa")]
async fn handle_rf_cmd(
    radio: &mut Cc1101,
    rmt_rf: &mut RmtSubGhz,
    active_freq_mhz: &mut f64,
    cmd: RfCommand,
    mode: RfMode,
) -> RfMode {
    match cmd {
        RfCommand::SetFreq(mhz) => {
            *active_freq_mhz = mhz;
            let _ = radio.set_frequency_mhz(mhz).await;
            if mode == RfMode::Rx {
                let _ = radio.enter_rx().await;
            }
            mode
        }
        RfCommand::StartRx => {
            let _ = radio.set_frequency_mhz(*active_freq_mhz).await;
            let _ = radio.enter_rx().await;
            let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                r: 0,
                g: 180,
                b: 255,
            }));
            RfMode::Rx
        }
        RfCommand::StartAnalyzer => {
            let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                r: 0,
                g: 180,
                b: 255,
            }));
            RfMode::Analyzer
        }
        RfCommand::StopRx => {
            let _ = radio.set_idle().await;
            let _ = radio.set_frequency_mhz(*active_freq_mhz).await;
            let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
            RfMode::Idle
        }
        RfCommand::TransmitRaw => {
            transmit_ook_borrowed(
                radio,
                rmt_rf,
                *active_freq_mhz,
                *active_freq_mhz,
                mode == RfMode::Rx,
            )
            .await;
            mode
        }
        RfCommand::TransmitTempFreq(temp_mhz) => {
            transmit_ook_borrowed(
                radio,
                rmt_rf,
                temp_mhz,
                *active_freq_mhz,
                mode == RfMode::Rx,
            )
            .await;
            mode
        }
        RfCommand::Sleep => {
            let _ = radio.sleep().await;
            RF_SLEEP_DONE.signal(());
            RfMode::Idle
        }
    }
}

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum IrMode {
    Idle,
    Rx,
}

#[cfg(target_arch = "xtensa")]
async fn transmit_ir_borrowed(ir: &mut IrTransceiver, freq_hz: u32, timings: &[i32]) {
    if timings.is_empty() {
        return;
    }
    let _tx_gate = RMT_TX_BORROW_GATE.lock().await;
    let Some(ch0) = acquire_led_ch0().await else {
        return;
    };
    let (_, ch0) = ir.transmit_raw_with_ch0(ch0, freq_hz, timings).await;
    release_led_ch0(ch0).await;
}

#[cfg(target_arch = "xtensa")]
async fn run_tvbgone(ir: &mut IrTransceiver) -> Option<IrCommand> {
    let total = TVBGONE_CODES.len() as u8;
    let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb { r: 220, g: 24, b: 0 }));

    for (idx, frame) in TVBGONE_CODES.iter().enumerate() {
        if let Ok(cmd) = IR_COMMANDS.try_receive() {
            let _ = APP_EVENTS.try_send(AppEvent::TvBGoneProgress {
                sent: idx as u8,
                total,
                proto: "Aborted",
                done: true,
            });
            let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
            return Some(cmd);
        }

        let encoded = encode_ir(frame);
        transmit_ir_borrowed(ir, frame.protocol.carrier_hz(), &encoded).await;

        let _ = APP_EVENTS.try_send(AppEvent::TvBGoneProgress {
            sent: (idx + 1) as u8,
            total,
            proto: frame.protocol.flipper_name(),
            done: false,
        });

        match select(IR_COMMANDS.receive(), Timer::after(Duration::from_millis(65))).await {
            Either::First(cmd) => {
                let _ = APP_EVENTS.try_send(AppEvent::TvBGoneProgress {
                    sent: (idx + 1) as u8,
                    total,
                    proto: "Aborted",
                    done: true,
                });
                let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                return Some(cmd);
            }
            Either::Second(()) => {}
        }
    }

    let _ = APP_EVENTS.try_send(AppEvent::TvBGoneProgress {
        sent: total,
        total,
        proto: "Complete",
        done: true,
    });
    let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
    None
}

#[cfg(target_arch = "xtensa")]
#[embassy_executor::task]
async fn ir_task(mut ir: IrTransceiver) {
    let mut mode = IrMode::Idle;
    let mut ir_buf: Vec<i32, MAX_IR_TIMINGS> = Vec::new();
    let mut pending_cmd: Option<IrCommand> = None;

    loop {
        let cmd = if let Some(c) = pending_cmd.take() {
            c
        } else {
            match mode {
                IrMode::Rx => match select(IR_COMMANDS.receive(), ir.capture_raw(&mut ir_buf)).await {
                    Either::First(c) => c,
                    Either::Second(count) => {
                        if count > 0 {
                            let frame = IrTransceiver::decode(&ir_buf);
                            {
                                let mut raw = IR_RAW_STAGING.lock().await;
                                raw.clear();
                                let _ = raw.extend_from_slice(&ir_buf);
                            }
                            let _ = IR_TELEMETRY.try_send(IrTelemetry {
                                frame,
                                raw_pulses: count as u16,
                            });
                        }
                        continue;
                    }
                },
                IrMode::Idle => IR_COMMANDS.receive().await,
            }
        };

        match cmd {
            IrCommand::StartRx => {
                mode = IrMode::Rx;
                let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                    r: 160,
                    g: 0,
                    b: 255,
                }));
            }
            IrCommand::StopRx => {
                mode = IrMode::Idle;
                let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
            }
            IrCommand::StartTvBGone => {
                mode = IrMode::Idle;
                pending_cmd = run_tvbgone(&mut ir).await;
            }
            IrCommand::SendFrame(frame) => {
                let encoded = encode_ir(&frame);
                transmit_ir_borrowed(&mut ir, frame.protocol.carrier_hz(), &encoded).await;
            }
            IrCommand::SendRaw { freq_hz } => {
                let raw = {
                    let guard = IR_RAW_STAGING.lock().await;
                    guard.clone()
                };
                transmit_ir_borrowed(&mut ir, freq_hz, &raw).await;
            }
        }
    }
}

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum NfcMode {
    Idle,
    Poll { dump: bool },
}

#[cfg(target_arch = "xtensa")]
async fn probe_and_configure_pn532(pn532: &mut Pn532) -> Option<(u8, u8)> {
    pn532.reset().await;
    match pn532.get_firmware_version().await {
        Ok(fw) => {
            let sam_ok = pn532.sam_configuration().await.is_ok();
            let irq_low = pn532.irq_is_low();
            println!(
                "[nfc] PN532 fw=0x{:02X} v{}.{} irq={} sam={}",
                fw.ic, fw.ver, fw.rev, irq_low as u8, sam_ok as u8
            );
            let _ = APP_EVENTS.try_send(AppEvent::NfcStatus {
                ok: sam_ok,
                ver: fw.ver,
                rev: fw.rev,
                irq_low,
            });
            sam_ok.then_some((fw.ver, fw.rev))
        }
        Err(_) => {
            let irq_low = pn532.irq_is_low();
            println!("[nfc] PN532 probe failed irq={}", irq_low as u8);
            let _ = APP_EVENTS.try_send(AppEvent::NfcStatus {
                ok: false,
                ver: 0,
                rev: 0,
                irq_low,
            });
            None
        }
    }
}

#[cfg(target_arch = "xtensa")]
#[embassy_executor::task]
async fn nfc_task(dev: Pn532Device) {
    let mut pn532 = Pn532::new(dev);
    let mut fw_info = probe_and_configure_pn532(&mut pn532).await;
    let mut mode = NfcMode::Idle;
    let mut armed = false;
    let mut idle_ticks: u16 = 0;
    let mut consecutive_i2c_errs: u8 = 0;

    loop {
        match mode {
            NfcMode::Idle => match NFC_COMMANDS.receive().await {
                NfcCommand::StartPoll { dump } => {
                    if fw_info.is_none() || pn532.sam_configuration().await.is_err() {
                        fw_info = probe_and_configure_pn532(&mut pn532).await;
                    }
                    armed = fw_info.is_some() && pn532.start_passive_target_detection().await.is_ok();
                    if let Some((ver, rev)) = fw_info {
                        let _ = APP_EVENTS.try_send(AppEvent::NfcStatus {
                            ok: true,
                            ver,
                            rev,
                            irq_low: pn532.irq_is_low(),
                        });
                    }
                    idle_ticks = 0;
                    let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                        r: 255,
                        g: 128,
                        b: 0,
                    }));
                    mode = NfcMode::Poll { dump };
                }
                NfcCommand::StopPoll => {
                    armed = false;
                    let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                }
                NfcCommand::PowerDown => {
                    armed = false;
                    let _ = pn532.power_down().await;
                    NFC_SLEEP_DONE.signal(());
                }
            },
            NfcMode::Poll { dump } => {
                if !armed {
                    match select(NFC_COMMANDS.receive(), Timer::after(Duration::from_millis(250))).await {
                        Either::First(cmd) => match cmd {
                            NfcCommand::StartPoll { dump: d } => mode = NfcMode::Poll { dump: d },
                            NfcCommand::StopPoll => {
                                let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                                mode = NfcMode::Idle;
                            }
                            NfcCommand::PowerDown => {
                                let _ = pn532.power_down().await;
                                NFC_SLEEP_DONE.signal(());
                                mode = NfcMode::Idle;
                            }
                        },
                        Either::Second(()) => {
                            if fw_info.is_none() || pn532.sam_configuration().await.is_err() {
                                fw_info = probe_and_configure_pn532(&mut pn532).await;
                            }
                            armed =
                                fw_info.is_some() && pn532.start_passive_target_detection().await.is_ok();
                            if armed {
                                consecutive_i2c_errs = 0;
                            } else {
                                consecutive_i2c_errs = consecutive_i2c_errs.saturating_add(1);
                                if consecutive_i2c_errs >= 3 {
                                    recover_i2c0_runtime(pn532.i2c_bus()).await;
                                    fw_info = probe_and_configure_pn532(&mut pn532).await;
                                    consecutive_i2c_errs = 0;
                                }
                            }
                            idle_ticks = 0;
                        }
                    }
                    continue;
                }

                match select(NFC_COMMANDS.receive(), pn532.wait_irq_low_or_tick(15)).await {
                    Either::First(cmd) => match cmd {
                        NfcCommand::StartPoll { dump: d } => {
                            armed =
                                fw_info.is_some() && pn532.start_passive_target_detection().await.is_ok();
                            idle_ticks = 0;
                            mode = NfcMode::Poll { dump: d };
                        }
                        NfcCommand::StopPoll => {
                            armed = false;
                            let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                            mode = NfcMode::Idle;
                        }
                        NfcCommand::PowerDown => {
                            armed = false;
                            let _ = pn532.power_down().await;
                            NFC_SLEEP_DONE.signal(());
                            mode = NfcMode::Idle;
                        }
                    },
                    Either::Second(irq_ready) => {
                        let ready = irq_ready || pn532.poll_i2c_ready().await;
                        if ready {
                            armed = false;
                            if let Ok(Some(tag)) = pn532.read_detected_passive_target().await {
                                let atqa = tag.atqa;
                                let sak = tag.sak;
                                let tag_dump = if dump {
                                    pn532.dump_tag(&tag).await
                                } else {
                                    let dev_type = classify_iso14443a(atqa, sak, None);
                                    NfcDump::new(dev_type, tag.uid, atqa, sak)
                                };
                                let blocks = tag_dump.blocks.len() as u16;
                                let pages = tag_dump.pages.len() as u16;
                                let device_type = tag_dump.device_type;
                                let uid = tag_dump.uid.clone();
                                {
                                    let mut slot = NFC_SAVE_STAGING.lock().await;
                                    *slot = Some(tag_dump);
                                }
                                let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                                    r: 0,
                                    g: 220,
                                    b: 48,
                                }));
                                let _ = APP_EVENTS.try_send(AppEvent::NfcTag {
                                    device_type,
                                    uid,
                                    atqa,
                                    sak,
                                    blocks,
                                    pages,
                                });
                                mode = NfcMode::Idle;
                            } else {
                                Timer::after(Duration::from_millis(20)).await;
                                armed = pn532.start_passive_target_detection().await.is_ok();
                                idle_ticks = 0;
                            }
                        } else {
                            idle_ticks = idle_ticks.saturating_add(1);
                            // Refresh InListPassiveTarget after ~900 ms idle (matching SAM 1s timeout).
                            if idle_ticks >= 60 {
                                idle_ticks = 0;
                                armed = pn532.start_passive_target_detection().await.is_ok();
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(target_arch = "xtensa")]
#[embassy_executor::task]
async fn wifi_task(wifi_ctrl: &'static EspWifiController<'static>, mut wifi: WIFI<'static>) {
    loop {
        match WIFI_COMMANDS.receive().await {
            WifiCommand::StartScan { mut hop_all } => {
                while WIFI_SNIFFER_QUEUE.try_receive().is_ok() {}
                match WifiScanner::start(wifi_ctrl, wifi.reborrow()).await {
                    Ok(mut scanner) => {
                        let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                            r: 0,
                            g: 32,
                            b: 220,
                        }));
                        let mut ch_idx: usize = 0;
                        'scan: loop {
                            let channels: &[u8] = if hop_all {
                                &WIFI_ALL_CHANNELS
                            } else {
                                &WIFI_PRIORITY_CHANNELS
                            };
                            let ch = channels[ch_idx % channels.len()];
                            ch_idx = ch_idx.wrapping_add(1);

                            match select(scanner.dwell_channel(ch), WIFI_COMMANDS.receive()).await {
                                Either::First(()) => {
                                    while let Ok(ap) = WIFI_SNIFFER_QUEUE.try_receive() {
                                        let _ = APP_EVENTS.try_send(AppEvent::WifiAp(ap));
                                    }
                                    while let Ok(cmd) = WIFI_COMMANDS.try_receive() {
                                        match cmd {
                                            WifiCommand::StopScan => break 'scan,
                                            WifiCommand::SetHopMode(h) => {
                                                hop_all = h;
                                                ch_idx = 0;
                                            }
                                            WifiCommand::StartScan { hop_all: h } => {
                                                hop_all = h;
                                                ch_idx = 0;
                                            }
                                        }
                                    }
                                }
                                Either::Second(cmd) => match cmd {
                                    WifiCommand::StopScan => break 'scan,
                                    WifiCommand::SetHopMode(h) => {
                                        hop_all = h;
                                        ch_idx = 0;
                                    }
                                    WifiCommand::StartScan { hop_all: h } => {
                                        hop_all = h;
                                        ch_idx = 0;
                                    }
                                },
                            }
                        }
                        scanner.stop().await;
                        while WIFI_SNIFFER_QUEUE.try_receive().is_ok() {}
                        let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                    }
                    Err(e) => {
                        println!("[wifi] start error: {:?}", e);
                    }
                }
            }
            WifiCommand::SetHopMode(_) | WifiCommand::StopScan => {}
        }
    }
}

#[cfg(target_arch = "xtensa")]
#[embassy_executor::task]
async fn ble_task(wifi_ctrl: &'static EspWifiController<'static>, mut bt: BT<'static>) {
    loop {
        match BLE_COMMANDS.receive().await {
            BleCommand::StartScan => {
                let mut radio = BleRadio::new(wifi_ctrl, bt.reborrow());
                if radio.init_controller().await.is_ok() && radio.start_scan().await.is_ok() {
                    let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                        r: 0,
                        g: 32,
                        b: 220,
                    }));
                    'scan: loop {
                        let mut batch: Vec<BleScanRecord, 8> = Vec::new();
                        match select(
                            radio.poll_adv_reports(&mut batch),
                            BLE_COMMANDS.receive(),
                        )
                        .await
                        {
                            Either::First(()) => {
                                for dev in batch {
                                    let _ = APP_EVENTS.try_send(AppEvent::BleDevice(dev));
                                }
                            }
                            Either::Second(cmd) => match cmd {
                                BleCommand::Stop => break 'scan,
                                BleCommand::StartScan => {}
                                other => {
                                    let _ = BLE_COMMANDS.try_send(other);
                                    break 'scan;
                                }
                            },
                        }
                    }
                    if radio.stop_scan().await.is_err() {
                        println!("[ble] stop_scan failed");
                    }
                    let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                } else {
                    println!("[ble] scan init failed");
                }
            }
            cmd @ (BleCommand::StartAdvertIBeacon | BleCommand::StartAdvertSwiftPair) => {
                let adv = match cmd {
                    BleCommand::StartAdvertIBeacon => build_ibeacon_adv(1, 1),
                    BleCommand::StartAdvertSwiftPair => build_swiftpair_adv("Ether-RS HID"),
                    _ => unreachable!(),
                };
                let mut radio = BleRadio::new(wifi_ctrl, bt.reborrow());
                if radio.init_controller().await.is_ok()
                    && radio.start_advertising(&adv).await.is_ok()
                {
                    let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                        r: 0,
                        g: 32,
                        b: 220,
                    }));
                    let _ = APP_EVENTS.try_send(AppEvent::BleAdvertTick);
                    'adv: loop {
                        match select(
                            Timer::after(Duration::from_millis(250)),
                            BLE_COMMANDS.receive(),
                        )
                        .await
                        {
                            Either::First(()) => {
                                let _ = APP_EVENTS.try_send(AppEvent::BleAdvertTick);
                            }
                            Either::Second(next_cmd) => match next_cmd {
                                BleCommand::Stop => break 'adv,
                                other => {
                                    let _ = BLE_COMMANDS.try_send(other);
                                    break 'adv;
                                }
                            },
                        }
                    }
                    if radio.stop_advertising().await.is_err() {
                        println!("[ble] stop_advertising failed");
                    }
                    let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                } else {
                    println!("[ble] advert init failed");
                }
            }
            BleCommand::Stop => {}
        }
    }
}

#[cfg(target_arch = "xtensa")]
async fn send_ducky_event<'d>(
    writer: &mut HidWriter<'d, OtgDriver<'d>, 8>,
    ev: DuckyEvent,
    reports_sent: &mut u32,
) -> bool {
    match ev {
        DuckyEvent::Report(rep) => {
            let io = async {
                writer.ready().await;
                let _ = writer.write(&rep).await;
            };
            match select(
                embassy_time::with_timeout(Duration::from_millis(250), io),
                USB_COMMANDS.receive(),
            )
            .await
            {
                Either::First(_) => {
                    *reports_sent = reports_sent.saturating_add(1);
                    Timer::after(Duration::from_millis(5)).await;
                    false
                }
                Either::Second(cmd) => {
                    if !matches!(cmd, UsbCommand::Abort) {
                        let _ = USB_COMMANDS.try_send(cmd);
                    }
                    true
                }
            }
        }
        DuckyEvent::DelayMs(ms) => {
            match select(
                Timer::after(Duration::from_millis(ms as u64)),
                USB_COMMANDS.receive(),
            )
            .await
            {
                Either::First(()) => false,
                Either::Second(cmd) => {
                    if !matches!(cmd, UsbCommand::Abort) {
                        let _ = USB_COMMANDS.try_send(cmd);
                    }
                    true
                }
            }
        }
    }
}

#[cfg(target_arch = "xtensa")]
#[embassy_executor::task]
async fn usb_hid_task(usb_res: UsbOtgResources) {
    UI_FIRST_FRAME.wait().await;

    let first_cmd = loop {
        match USB_COMMANDS.receive().await {
            UsbCommand::Abort => continue,
            cmd => break cmd,
        }
    };

    let UsbHidKeyboard {
        mut device,
        mut writer,
    } = init_usb_hid(usb_res);

    let hid_fut = async move {
        // Give host OS time to enumerate and bind the HID boot keyboard driver.
        let _ = embassy_time::with_timeout(Duration::from_millis(2500), writer.ready()).await;
        Timer::after(Duration::from_millis(150)).await;

        let mut pending = Some(first_cmd);
        loop {
            let cmd = match pending.take() {
                Some(c) => c,
                None => USB_COMMANDS.receive().await,
            };
            let (lines, total_events): (u16, usize) = match cmd {
                UsbCommand::Abort => continue,
                UsbCommand::RunQuickTest => {
                    const QUICK_LINES: [&str; 3] = [
                        "DELAY 300",
                        "STRING Ether-RS T-Embed HID OK",
                        "ENTER",
                    ];
                    let mut parser = DuckyParser::new();
                    let mut slot = DUCKY_STAGING.lock().await;
                    slot.clear();
                    let mut count: u16 = 0;
                    for line in QUICK_LINES {
                        if parser
                            .parse_line_with(line, |ev| {
                                let _ = slot.push(ev);
                            })
                            .is_ok()
                        {
                            count = count.saturating_add(1);
                        }
                    }
                    (count, slot.len())
                }
                UsbCommand::RunStaged { lines } => {
                    let len = DUCKY_STAGING.lock().await.len();
                    (lines, len)
                }
            };

            let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                r: 0,
                g: 220,
                b: 32,
            }));
            let mut reports: u32 = 0;
            let _ = APP_EVENTS.try_send(AppEvent::UsbProgress {
                lines,
                reports,
                running: true,
            });

            let mut aborted = false;
            for idx in 0..total_events {
                let Some(ev) = DUCKY_STAGING.lock().await.get(idx).copied() else {
                    break;
                };
                if send_ducky_event(&mut writer, ev, &mut reports).await {
                    aborted = true;
                    break;
                }
                if idx & 7 == 7 {
                    let _ = APP_EVENTS.try_send(AppEvent::UsbProgress {
                        lines,
                        reports,
                        running: true,
                    });
                }
            }
            DUCKY_STAGING.lock().await.clear();

            if aborted {
                let release = async {
                    writer.ready().await;
                    let _ = writer.write(&RELEASE_REPORT).await;
                };
                let _ = embassy_time::with_timeout(Duration::from_millis(100), release).await;
            }

            let _ = APP_EVENTS.try_send(AppEvent::UsbProgress {
                lines,
                reports,
                running: false,
            });
            let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
        }
    };

    let _ = join(device.run(), hid_fut).await;
}

#[cfg(target_arch = "xtensa")]
fn current_device_config(dash: &DashboardState) -> DeviceConfig {
    DeviceConfig {
        display_brightness: dash.display_brightness,
        led_color: dash.led_color,
        led_brightness: dash.led_brightness,
        rf_freq_mhz_x100: (dash.freq_mhz * 100.0 + 0.5) as u32,
        wifi_hop_all: dash.wifi_hop_all,
    }
}

#[cfg(target_arch = "xtensa")]
async fn handle_input_event(
    event: InputEvent,
    dash: &mut DashboardState,
    display: &mut St7789,
) {
    match event {
        InputEvent::EncoderStep(step) => {
            dash.move_selection(step);
        }
        InputEvent::SelectShort => {
            dash.record_input(0, "SEL");
            match dash.active_view {
                ActiveView::SubGhzLive => {
                    let _ = RF_COMMANDS.try_send(RfCommand::TransmitRaw);
                }
                ActiveView::IrLive => {
                    if let Some(frame) = dash.last_ir {
                        let _ = IR_COMMANDS.try_send(IrCommand::SendFrame(frame));
                    } else if dash.ir_raw_pulses > 0 {
                        let _ = IR_COMMANDS.try_send(IrCommand::SendRaw { freq_hz: 38_000 });
                    }
                }
                ActiveView::NfcLive => {
                    dash.last_nfc_type = None;
                    dash.last_nfc_uid.clear();
                    dash.last_nfc_atqa = [0; 2];
                    dash.last_nfc_sak = 0;
                    dash.nfc_blocks = 0;
                    dash.nfc_pages = 0;
                    dash.dirty_body = true;
                    let dump = dash.active_title == "NFC Dump";
                    let _ = NFC_COMMANDS.try_send(NfcCommand::StartPoll { dump });
                }
                ActiveView::FileBrowser(_) => {
                    if let Some(entry) = dash.selected_dir_entry().cloned() {
                        if entry.is_dir {
                            if dash.navigate_selected_dir() {
                                let _ = STORAGE_COMMANDS.try_send(StorageCommand::ListPath {
                                    path: dash.dir_path.clone(),
                                    page: 0,
                                });
                            }
                        } else {
                            let _ = STORAGE_COMMANDS.try_send(StorageCommand::InspectPath {
                                path: dash.dir_path.clone(),
                                filename: entry.name,
                            });
                        }
                    }
                }
                ActiveView::UsbDucky => {
                    dash.ducky_reports_sent = 0;
                    dash.ducky_lines = 0;
                    dash.ducky_running = true;
                    dash.dirty_body = true;
                    if dash.ducky_script_name.as_str() == "QUICK_TEST.TXT" {
                        let _ = USB_COMMANDS.try_send(UsbCommand::RunQuickTest);
                    } else if let Ok(fname) =
                        String::<64>::try_from(dash.ducky_script_name.as_str())
                    {
                        let _ = STORAGE_COMMANDS.try_send(StorageCommand::LoadDuckyForHid {
                            path: dash.dir_path.clone(),
                            filename: fname,
                        });
                    }
                }
                ActiveView::FilePreview => {
                    if matches_ext(dash.file_preview.name.as_str(), "SUB") {
                        dash.last_input_label = "TX .SUB";
                        let _ = STORAGE_COMMANDS.try_send(StorageCommand::LoadSubForTx {
                            path: dash.dir_path.clone(),
                            filename: dash.file_preview.name.clone(),
                        });
                    } else if matches_ext(dash.file_preview.name.as_str(), "IR") {
                        dash.last_input_label = "TX .IR";
                        let _ = STORAGE_COMMANDS.try_send(StorageCommand::LoadIrForTx {
                            path: dash.dir_path.clone(),
                            filename: dash.file_preview.name.clone(),
                        });
                    } else if matches_ext(dash.file_preview.name.as_str(), "TXT") {
                        dash.last_input_label = "RUN HID";
                        let fname = dash.file_preview.name.clone();
                        let fpath = dash.dir_path.clone();
                        dash.enter_ducky_view(fname.as_str());
                        let _ = STORAGE_COMMANDS.try_send(StorageCommand::LoadDuckyForHid {
                            path: fpath,
                            filename: fname,
                        });
                    }
                }
                ActiveView::SdInfo => {
                    let _ = STORAGE_COMMANDS.try_send(StorageCommand::MountRefresh);
                }
                ActiveView::Menu => {
                    if let Some(action) = dash.select() {
                        match action {
                            MenuAction::SubGhzRead => {
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::StopScan);
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = RF_COMMANDS.try_send(RfCommand::StartRx);
                            }
                            MenuAction::SubGhzFreqAnalyzer => {
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::StopScan);
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = RF_COMMANDS.try_send(RfCommand::StartAnalyzer);
                            }
                            MenuAction::SubGhzCycleFreq => {
                                let _ = RF_COMMANDS.try_send(RfCommand::SetFreq(dash.freq_mhz));
                                let _ = STORAGE_COMMANDS
                                    .try_send(StorageCommand::SaveConfig(current_device_config(dash)));
                            }
                            MenuAction::IrRead => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::StopScan);
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = IR_COMMANDS.try_send(IrCommand::StartRx);
                            }
                            MenuAction::IrTvBGone => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::StopScan);
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                dash.tvbgone_total = TVBGONE_CODES.len() as u8;
                                let _ = IR_COMMANDS.try_send(IrCommand::StartTvBGone);
                            }
                            MenuAction::NfcReadTag => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::StopScan);
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = NFC_COMMANDS
                                    .try_send(NfcCommand::StartPoll { dump: false });
                            }
                            MenuAction::NfcMifareDump => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::StopScan);
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StartPoll { dump: true });
                            }
                            MenuAction::WifiScanAps => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::StartScan {
                                    hop_all: dash.wifi_hop_all,
                                });
                            }
                            MenuAction::WifiToggleHopMode => {
                                let _ = WIFI_COMMANDS
                                    .try_send(WifiCommand::SetHopMode(dash.wifi_hop_all));
                                let _ = STORAGE_COMMANDS
                                    .try_send(StorageCommand::SaveConfig(current_device_config(dash)));
                            }
                            MenuAction::BleScan => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::StopScan);
                                let _ = BLE_COMMANDS.try_send(BleCommand::StartScan);
                            }
                            MenuAction::BleAdvertIBeacon => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::StopScan);
                                let _ = BLE_COMMANDS.try_send(BleCommand::StartAdvertIBeacon);
                            }
                            MenuAction::BleAdvertSwiftPair => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::StopScan);
                                let _ = BLE_COMMANDS.try_send(BleCommand::StartAdvertSwiftPair);
                            }
                            MenuAction::UsbQuickTest => {
                                let _ = USB_COMMANDS.try_send(UsbCommand::RunQuickTest);
                            }
                            MenuAction::ConfigDisplayBrightness => {
                                display.set_brightness(dash.display_brightness);
                                let _ = STORAGE_COMMANDS
                                    .try_send(StorageCommand::SaveConfig(current_device_config(dash)));
                            }
                            MenuAction::ConfigOtgBoost => {
                                let _ =
                                    POWER_COMMANDS.try_send(PowerCommand::SetOtg(dash.otg_boost));
                            }
                            MenuAction::ConfigLedColor | MenuAction::ConfigLedBrightness => {
                                let _ = LED_COMMANDS.try_send(LedCommand::SetUser {
                                    color: dash.led_color,
                                    brightness: dash.led_brightness,
                                });
                                let _ = STORAGE_COMMANDS
                                    .try_send(StorageCommand::SaveConfig(current_device_config(dash)));
                            }
                            MenuAction::FilesRoot
                            | MenuAction::FilesSubghz
                            | MenuAction::FilesInfrared
                            | MenuAction::FilesNfc
                            | MenuAction::FilesScripts
                            | MenuAction::IrSaved
                            | MenuAction::NfcSaved
                            | MenuAction::UsbRunScript => {
                                let _ = STORAGE_COMMANDS.try_send(StorageCommand::ListPath {
                                    path: dash.dir_path.clone(),
                                    page: 0,
                                });
                            }
                            MenuAction::FilesSdInfo => {
                                let _ = STORAGE_COMMANDS.try_send(StorageCommand::MountRefresh);
                            }
                            MenuAction::ConfigDeepSleep => {
                                let _ = INPUT_EVENTS.try_send(InputEvent::DeepSleepRequested);
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        InputEvent::SelectLong => {
            dash.record_input(0, "SEL LONG");
            match dash.active_view {
                ActiveView::SubGhzLive => {
                    let freq_hz = (dash.freq_mhz * 1_000_000.0) as u32;
                    let _ = STORAGE_COMMANDS.try_send(StorageCommand::SaveSubCapture {
                        freq_hz,
                        decoded: dash.last_decoded,
                    });
                }
                ActiveView::IrLive => {
                    let _ = STORAGE_COMMANDS.try_send(StorageCommand::SaveIrCapture {
                        frame: dash.last_ir,
                    });
                }
                ActiveView::NfcLive => {
                    let _ = STORAGE_COMMANDS.try_send(StorageCommand::SaveNfcCapture);
                }
                ActiveView::FileBrowser(_) if dash.dir_page.total_pages() > 1 => {
                    let next_page = (dash.dir_page.page + 1) % dash.dir_page.total_pages();
                    dash.dir_loading = true;
                    dash.dirty_body = true;
                    let _ = STORAGE_COMMANDS.try_send(StorageCommand::ListPath {
                        path: dash.dir_path.clone(),
                        page: next_page,
                    });
                }
                _ => {}
            }
        }
        InputEvent::BackShort => {
            dash.record_input(0, "BACK");
            dash.sleep_countdown = None;
            match dash.active_view {
                ActiveView::SubGhzLive | ActiveView::SubGhzAnalyzer => {
                    let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                }
                ActiveView::IrLive | ActiveView::IrTvBGone => {
                    let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                }
                ActiveView::NfcLive => {
                    let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                }
                ActiveView::WifiScan => {
                    let _ = WIFI_COMMANDS.try_send(WifiCommand::StopScan);
                }
                ActiveView::BleLive { .. } => {
                    let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                }
                ActiveView::UsbDucky => {
                    let _ = USB_COMMANDS.try_send(UsbCommand::Abort);
                }
                _ => {}
            }
            let was_browser = matches!(dash.active_view, ActiveView::FileBrowser(_));
            dash.back();
            if was_browser && matches!(dash.active_view, ActiveView::FileBrowser(_)) {
                let _ = STORAGE_COMMANDS.try_send(StorageCommand::ListPath {
                    path: dash.dir_path.clone(),
                    page: 0,
                });
            }
        }
        InputEvent::SleepCountdown(sec) => {
            dash.sleep_countdown = if sec == 0 { None } else { Some(sec) };
            dash.dirty_status = true;
        }
        InputEvent::DeepSleepRequested => {
            INPUT_STOP.signal(());
            let _ = RF_COMMANDS.try_send(RfCommand::Sleep);
            let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
            let _ = NFC_COMMANDS.try_send(NfcCommand::PowerDown);
            let _ = WIFI_COMMANDS.try_send(WifiCommand::StopScan);
            let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
            let _ = USB_COMMANDS.try_send(UsbCommand::Abort);
            let _ = embassy_time::with_timeout(Duration::from_millis(250), INPUT_STOPPED.wait())
                .await;
            let _ = embassy_time::with_timeout(Duration::from_millis(250), RF_SLEEP_DONE.wait())
                .await;
            let _ = embassy_time::with_timeout(Duration::from_millis(250), NFC_SLEEP_DONE.wait())
                .await;
            Timer::after(Duration::from_millis(80)).await;
            let _ = LED_COMMANDS.try_send(LedCommand::SetUser {
                color: dash.led_color,
                brightness: LedBrightness::Pct0,
            });
            Timer::after(Duration::from_millis(25)).await;
            display.sleep().await;
            SLEEP_READY.signal(());
        }
    }
}

#[cfg(target_arch = "xtensa")]
async fn handle_app_event(
    app_ev: AppEvent,
    dash: &mut DashboardState,
    display: &mut St7789,
    idle_stage: u8,
) {
    match app_ev {
        AppEvent::DirReady => {
            let page_opt = { DIR_PAGE_STAGING.lock().await.take() };
            if let Some(page) = page_opt {
                dash.set_dir_page(page);
            }
        }
        AppEvent::PreviewReady => {
            let preview_opt = { FILE_PREVIEW_STAGING.lock().await.take() };
            if let Some(preview) = preview_opt {
                dash.set_file_preview(preview);
            }
        }
        AppEvent::SdCapacity(bytes) => {
            dash.set_sd_capacity(bytes);
        }
        AppEvent::ConfigLoaded(cfg) => {
            dash.display_brightness = cfg.display_brightness;
            dash.led_color = cfg.led_color;
            dash.led_brightness = cfg.led_brightness;
            dash.freq_mhz = cfg.rf_freq_mhz_x100 as f64 / 100.0;
            dash.wifi_hop_all = cfg.wifi_hop_all;
            dash.dirty_body = true;
            if idle_stage == 0 {
                display.set_brightness(dash.display_brightness);
            }
            let _ = LED_COMMANDS.try_send(LedCommand::SetUser {
                color: dash.led_color,
                brightness: dash.led_brightness,
            });
            let _ = RF_COMMANDS.try_send(RfCommand::SetFreq(dash.freq_mhz));
            let _ = WIFI_COMMANDS.try_send(WifiCommand::SetHopMode(dash.wifi_hop_all));
        }
        AppEvent::SavedFile(lbl) => {
            dash.last_input_label = lbl;
        }
        AppEvent::TvBGoneProgress {
            sent,
            total,
            proto,
            done,
        } => {
            dash.tvbgone_sent = sent;
            dash.tvbgone_total = total;
            dash.tvbgone_proto = proto;
            dash.tvbgone_running = !done;
            if dash.active_view == ActiveView::IrTvBGone {
                dash.dirty_body = true;
            }
        }
        AppEvent::NfcStatus {
            ok,
            ver,
            rev,
            irq_low,
        } => {
            dash.nfc_hw_ok = Some(ok);
            dash.nfc_fw_ver = (ver, rev);
            dash.nfc_irq_low = irq_low;
            if dash.active_view == ActiveView::NfcLive {
                dash.dirty_body = true;
            }
        }
        AppEvent::NfcTag {
            device_type,
            uid,
            atqa,
            sak,
            blocks,
            pages,
        } => {
            dash.last_nfc_type = Some(device_type);
            dash.last_nfc_uid = uid;
            dash.last_nfc_atqa = atqa;
            dash.last_nfc_sak = sak;
            dash.nfc_blocks = blocks;
            dash.nfc_pages = pages;
            if dash.active_view == ActiveView::NfcLive {
                dash.dirty_body = true;
            }
        }
        AppEvent::WifiAp(ap) => {
            dash.wifi_aps.upsert(ap);
            dash.wifi_aps.sort_by_rssi();
            if dash.active_view == ActiveView::WifiScan {
                dash.dirty_body = true;
            }
        }
        AppEvent::BleDevice(dev) => {
            dash.ble_devices.upsert(dev);
            dash.ble_devices.sort_by_rssi();
            if dash.active_view == (ActiveView::BleLive { advert_mode: false }) {
                dash.dirty_body = true;
            }
        }
        AppEvent::BleAdvertTick => {
            dash.ble_advert_count = dash.ble_advert_count.saturating_add(1);
            if dash.active_view == (ActiveView::BleLive { advert_mode: true }) {
                dash.dirty_body = true;
            }
        }
        AppEvent::UsbProgress {
            lines,
            reports,
            running,
        } => {
            dash.ducky_lines = lines;
            dash.ducky_reports_sent = reports;
            dash.ducky_running = running;
            if dash.active_view == ActiveView::UsbDucky {
                dash.dirty_body = true;
            }
        }
    }
}

#[cfg(target_arch = "xtensa")]
#[embassy_executor::task]
async fn ui_task(
    display_dev: DisplayDevice,
    strip_buf: &'static mut [u8; STRIP_BUF_BYTES],
    dash: &'static mut DashboardState,
) {
    let mut display = St7789::new(display_dev, strip_buf);
    display.init().await;

    // Apply persisted config before illuminating the backlight (avoids default brightness flash).
    if let Ok(cfg) =
        embassy_time::with_timeout(Duration::from_millis(1200), UI_CONFIG_READY.wait()).await
    {
        dash.display_brightness = cfg.display_brightness;
        dash.led_color = cfg.led_color;
        dash.led_brightness = cfg.led_brightness;
        dash.freq_mhz = cfg.rf_freq_mhz_x100 as f64 / 100.0;
        dash.wifi_hop_all = cfg.wifi_hop_all;
        let _ = RF_COMMANDS.try_send(RfCommand::SetFreq(dash.freq_mhz));
        let _ = WIFI_COMMANDS.try_send(WifiCommand::SetHopMode(dash.wifi_hop_all));
    }

    dash.render_dirty(&mut display).await;
    display.set_brightness(dash.display_brightness);
    UI_FIRST_FRAME.signal(());

    let mut last_activity = Instant::now();
    // 0 = active, 1 = dimmed (>=30s), 2 = off (>=60s)
    let mut idle_stage: u8 = 0;

    loop {
        match select6(
            INPUT_EVENTS.receive(),
            RF_TELEMETRY.receive(),
            BATTERY_TELEMETRY.receive(),
            SD_STATUS.wait(),
            IR_TELEMETRY.receive(),
            APP_EVENTS.receive(),
        )
        .await
        {
            Either6::First(ev) => {
                let is_user_input = matches!(
                    ev,
                    InputEvent::EncoderStep(_)
                        | InputEvent::SelectShort
                        | InputEvent::SelectLong
                        | InputEvent::BackShort
                );
                if is_user_input {
                    last_activity = Instant::now();
                    if idle_stage > 0 {
                        // Wake screen immediately and consume the waking event to prevent accidental clicks.
                        display.set_brightness(dash.display_brightness);
                        idle_stage = 0;
                        while INPUT_EVENTS.try_receive().is_ok() {}
                        continue;
                    }
                }
                handle_input_event(ev, dash, &mut display).await;
                while let Ok(queued) = INPUT_EVENTS.try_receive() {
                    if matches!(
                        queued,
                        InputEvent::EncoderStep(_)
                            | InputEvent::SelectShort
                            | InputEvent::SelectLong
                            | InputEvent::BackShort
                    ) {
                        last_activity = Instant::now();
                    }
                    handle_input_event(queued, dash, &mut display).await;
                }
            }
            Either6::Second(telem) => match telem {
                RfTelemetry::Sniffed {
                    rssi_dbm,
                    pulse_count,
                    decoded,
                } => {
                    dash.push_rssi(rssi_dbm);
                    dash.pulse_count = pulse_count;
                    if decoded.is_some() {
                        dash.last_decoded = decoded;
                    }
                }
                RfTelemetry::AnalyzerSweep {
                    rssi,
                    peak_idx,
                    peak_dbm,
                } => {
                    dash.analyzer_rssi = rssi;
                    dash.analyzer_peak_idx = peak_idx;
                    dash.analyzer_peak_dbm = peak_dbm;
                    if dash.active_view == ActiveView::SubGhzAnalyzer {
                        dash.dirty_body = true;
                    }
                }
            },
            Either6::Third(bat) => {
                dash.battery_soc = bat.soc_pct;
                dash.battery_mv = bat.voltage_mv;
                dash.battery_ma = bat.current_ma;
                dash.battery_charging = matches!(
                    bat.charge_state,
                    ChargeState::PreCharge | ChargeState::FastCharging
                );
                dash.dirty_status = true;
                if dash.active_view == ActiveView::BatteryPmic {
                    dash.dirty_body = true;
                }
            }
            Either6::Fourth(mounted) => {
                dash.sd_mounted = mounted;
                dash.dirty_status = true;
                if matches!(
                    dash.active_view,
                    ActiveView::SdInfo | ActiveView::FileBrowser(_)
                ) {
                    dash.dirty_body = true;
                }
            }
            Either6::Fifth(ir_ev) => {
                dash.last_ir = ir_ev.frame;
                dash.ir_raw_pulses = ir_ev.raw_pulses;
                if dash.active_view == ActiveView::IrLive {
                    dash.dirty_body = true;
                }
            }
            Either6::Sixth(app_ev) => {
                handle_app_event(app_ev, dash, &mut display, idle_stage).await;
                while let Ok(queued) = APP_EVENTS.try_receive() {
                    handle_app_event(queued, dash, &mut display, idle_stage).await;
                }
            }
        }

        // Idle screen dimmer (30 s) and screen-off (60 s), polled on every 2 s telemetry tick.
        let idle = last_activity.elapsed();
        if idle >= Duration::from_secs(60) {
            if idle_stage < 2 {
                display.set_backlight_off();
                idle_stage = 2;
            }
        } else if idle >= Duration::from_secs(30) && idle_stage < 1 {
            display.set_backlight_dim();
            idle_stage = 1;
        }

        if idle_stage < 2 {
            dash.render_dirty(&mut display).await;
        }
    }
}

#[cfg(target_arch = "xtensa")]
#[esp_hal_embassy::main]
async fn main(spawner: Spawner) {
    let config = esp_hal::Config::default().with_cpu_clock(CpuClock::max());
    let peripherals = esp_hal::init(config);
    println!("[boot] ether-rs esp32s3 phase5 init");

    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_hal_embassy::init(timg0.timer0);

    // 64 KiB in reclaimed .dram2_uninit (dram2_seg is ~72 KiB) + 24 KiB in primary dram_seg = 88 KiB total heap.
    esp_alloc::heap_allocator!(#[unsafe(link_section = ".dram2_uninit")] size: 64 * 1024);
    esp_alloc::heap_allocator!(size: 24 * 1024);

    let timg1 = TimerGroup::new(peripherals.TIMG1);
    let rng = Rng::new(peripherals.RNG);
    let wifi_ctrl: &'static EspWifiController<'static> = ESP_WIFI_CTRL.init(
        esp_wifi::init(timg1.timer0, rng).expect("esp-wifi init"),
    );

    let sw_int = SoftwareInterruptControl::new(peripherals.SW_INTERRUPT);
    let hp_exec = HP_EXECUTOR.init(InterruptExecutor::new(sw_int.software_interrupt0));
    let hp_spawner = hp_exec.start(Priority::Priority2);

    let board = init_board(BoardResources {
        spi2: peripherals.SPI2,
        dma_ch0: peripherals.DMA_CH0,
        sck: peripherals.GPIO11,
        miso: peripherals.GPIO10,
        mosi: peripherals.GPIO9,
        tft_cs: peripherals.GPIO41,
        tft_dc: peripherals.GPIO16,
        tft_bl: peripherals.GPIO21,
        ledc: peripherals.LEDC,
        cc_cs: peripherals.GPIO12,
        cc_gdo0: peripherals.GPIO3,
        cc_gdo2: peripherals.GPIO38,
        cc_sw1: peripherals.GPIO47,
        cc_sw0: peripherals.GPIO48,
        sd_cs: peripherals.GPIO13,
        nrf24_cs: peripherals.GPIO44,
        nrf24_ce: peripherals.GPIO43,
        i2c0: peripherals.I2C0,
        sda: peripherals.GPIO8,
        scl: peripherals.GPIO18,
        pn532_irq: peripherals.GPIO17,
        pn532_rst: peripherals.GPIO45,
        enc_a: peripherals.GPIO4,
        enc_b: peripherals.GPIO5,
        enc_key: peripherals.GPIO0,
        back_btn: peripherals.GPIO6,
        power_on: peripherals.GPIO15,
        rmt: peripherals.RMT,
        ir_tx: peripherals.GPIO2,
        ir_rx: peripherals.GPIO1,
        rgb_led: peripherals.GPIO14,
        usb0: peripherals.USB0,
        usb_dp: peripherals.GPIO20,
        usb_dm: peripherals.GPIO19,
    })
    .await;

    let RmtChannels {
        rgb_led_tx,
        ir_rx,
        cc1101_rx,
        ir_tx_pin,
        ir_rx_pin,
        rgb_led_pin,
    } = board.rmt;

    let (cc1101_radio, gdo0_pin) = Cc1101::from_board(board.cc1101);
    let rmt_subghz = RmtSubGhz::new(gdo0_pin, cc1101_rx);
    let ir_txrx = IrTransceiver::new(ir_tx_pin, ir_rx_pin, ir_rx);

    hp_spawner
        .spawn(input_task(board.encoder))
        .expect("spawn input_task");
    hp_spawner
        .spawn(rf_task(cc1101_radio, rmt_subghz))
        .expect("spawn rf_task");

    spawner
        .spawn(power_gauge_task(board.power_gauge))
        .expect("spawn power_gauge_task");
    spawner
        .spawn(rgb_led_task(rgb_led_pin, rgb_led_tx))
        .expect("spawn rgb_led_task");
    spawner
        .spawn(storage_task(board.sdcard))
        .expect("spawn storage_task");
    spawner
        .spawn(ir_task(ir_txrx))
        .expect("spawn ir_task");
    spawner
        .spawn(nfc_task(board.pn532))
        .expect("spawn nfc_task");
    spawner
        .spawn(wifi_task(wifi_ctrl, peripherals.WIFI))
        .expect("spawn wifi_task");
    spawner
        .spawn(ble_task(wifi_ctrl, peripherals.BT))
        .expect("spawn ble_task");
    spawner
        .spawn(usb_hid_task(board.usb))
        .expect("spawn usb_hid_task");
    let strip_buf = DISPLAY_STRIP_BUF.init([0u8; STRIP_BUF_BYTES]);
    let dash_state = DASHBOARD_STATE.init(DashboardState::new());
    spawner
        .spawn(ui_task(board.display, strip_buf, dash_state))
        .expect("spawn ui_task");

    let _aux_pins = board.aux_pins;
    let mut keep_power = board.power;
    keep_power.latch_on();

    SLEEP_READY.wait().await;
    keep_power.power_off();
    power_cut_immediate();
    Timer::after(Duration::from_millis(50)).await;
    enter_deep_sleep_rtc(peripherals.LPWR);
}
