#![cfg_attr(not(test), no_std)]
#![cfg_attr(not(test), no_main)]

mod hal;
mod modules;
mod storage;
mod ui;

#[cfg(target_arch = "xtensa")]
use embassy_executor::Spawner;
#[cfg(target_arch = "xtensa")]
use embassy_futures::select::{Either, Either6, select, select6};
#[cfg(target_arch = "xtensa")]
use embassy_sync::{
    blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel, mutex::Mutex, signal::Signal,
};
#[cfg(target_arch = "xtensa")]
use embassy_time::{Duration, Instant, Timer};
#[cfg(target_arch = "xtensa")]
use esp_backtrace as _;
#[cfg(target_arch = "xtensa")]
use esp_hal::{
    clock::CpuClock,
    gpio::Output,
    interrupt::{Priority, software::SoftwareInterruptControl},
    peripherals::GPIO6,
    rtc_cntl::{
        Rtc,
        sleep::{Ext0WakeupSource, WakeupLevel},
    },
    timer::timg::TimerGroup,
};
#[cfg(target_arch = "xtensa")]
use esp_hal_embassy::InterruptExecutor;
#[cfg(target_arch = "xtensa")]
use esp_println::println;
#[cfg(target_arch = "xtensa")]
use hal::{
    board::{
        BoardResources, DisplayDevice, EncoderInputs, Pn532Device, PowerGaugeDevices, RmtChannels,
        SdCardDevice, init_board,
    },
    display::St7789,
    input::{InputEvent, QuadratureDecoder},
    led::{LedStatus, Ws2812Ring},
    power::{BatteryMonitor, BatteryTelemetry, ChargeState},
};
#[cfg(target_arch = "xtensa")]
use heapless::{String, Vec};
#[cfg(target_arch = "xtensa")]
use modules::{
    ir::{
        protocols::IrFrame,
        rmt_ir::{IrTransceiver, MAX_IR_TIMINGS},
    },
    nfc::{
        pn532::Pn532,
        protocols::{NfcDeviceType, NfcDump},
    },
    rf::{
        cc1101::{Cc1101, ISM_SCAN_FREQS_MHZ, ModulationProfile},
        protocols::{DecodedSubGhz, decode_ook, encode_ook},
        rmt_subghz::{MAX_PULSE_TIMINGS, RmtSubGhz},
    },
};
#[cfg(target_arch = "xtensa")]
use static_cell::StaticCell;
#[cfg(target_arch = "xtensa")]
use storage::flipper_fs::StorageManager;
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
#[derive(Clone, Copy, Debug)]
pub enum RfCommand {
    SetFreq(f64),
    StartRx,
    StartAnalyzer,
    StopRx,
    TransmitRaw,
    Sleep,
}

#[cfg(target_arch = "xtensa")]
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

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Copy, Debug)]
pub enum IrCommand {
    StartRx,
    StopRx,
    SendNec { address: u16, command: u8 },
    SendFrame(IrFrame),
    SendRaw(u32),
}

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Copy, Debug)]
pub enum NfcCommand {
    StartPoll { dump: bool },
    StopPoll,
    PowerDown,
}

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Debug)]
pub enum NfcTelemetry {
    TagDetected {
        device_type: NfcDeviceType,
        uid: Vec<u8, 10>,
    },
}

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Debug)]
pub enum StorageCommand {
    SaveSubRaw { filename: String<12>, freq_hz: u32 },
    SaveSubDecoded {
        filename: String<12>,
        freq_hz: u32,
        decoded: DecodedSubGhz,
    },
    LoadAndTxSub(String<12>),
    SaveIrRaw { filename: String<12> },
    SaveIrParsed { filename: String<12>, frame: IrFrame },
    LoadAndTxIr(String<12>),
    SaveNfcDump { filename: String<12> },
    LoadNfcDump(String<12>),
}

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Copy, Debug)]
pub enum LedCommand {
    Status(LedStatus),
    Brightness(u8),
}

#[cfg(target_arch = "xtensa")]
static RF_TX_STAGING: Mutex<CriticalSectionRawMutex, Vec<i32, MAX_PULSE_TIMINGS>> =
    Mutex::new(Vec::new());
#[cfg(target_arch = "xtensa")]
static SUB_SAVE_STAGING: Mutex<CriticalSectionRawMutex, Vec<i32, MAX_PULSE_TIMINGS>> =
    Mutex::new(Vec::new());
#[cfg(target_arch = "xtensa")]
static IR_TX_STAGING: Mutex<CriticalSectionRawMutex, Vec<i32, MAX_IR_TIMINGS>> =
    Mutex::new(Vec::new());
#[cfg(target_arch = "xtensa")]
static IR_SAVE_STAGING: Mutex<CriticalSectionRawMutex, Vec<i32, MAX_IR_TIMINGS>> =
    Mutex::new(Vec::new());
#[cfg(target_arch = "xtensa")]
static NFC_DUMP_STAGING: Mutex<CriticalSectionRawMutex, Option<NfcDump>> = Mutex::new(None);

#[cfg(target_arch = "xtensa")]
static INPUT_EVENTS: Channel<CriticalSectionRawMutex, InputEvent, 8> = Channel::new();
#[cfg(target_arch = "xtensa")]
static RF_COMMANDS: Channel<CriticalSectionRawMutex, RfCommand, 2> = Channel::new();
#[cfg(target_arch = "xtensa")]
static RF_TELEMETRY: Channel<CriticalSectionRawMutex, RfTelemetry, 4> = Channel::new();
#[cfg(target_arch = "xtensa")]
static IR_COMMANDS: Channel<CriticalSectionRawMutex, IrCommand, 2> = Channel::new();
#[cfg(target_arch = "xtensa")]
static IR_TELEMETRY: Channel<CriticalSectionRawMutex, IrFrame, 4> = Channel::new();
#[cfg(target_arch = "xtensa")]
static NFC_COMMANDS: Channel<CriticalSectionRawMutex, NfcCommand, 2> = Channel::new();
#[cfg(target_arch = "xtensa")]
static NFC_TELEMETRY: Channel<CriticalSectionRawMutex, NfcTelemetry, 2> = Channel::new();
#[cfg(target_arch = "xtensa")]
static STORAGE_COMMANDS: Channel<CriticalSectionRawMutex, StorageCommand, 2> = Channel::new();
#[cfg(target_arch = "xtensa")]
static BATTERY_TELEMETRY: Channel<CriticalSectionRawMutex, BatteryTelemetry, 2> = Channel::new();
#[cfg(target_arch = "xtensa")]
static SD_STATUS: Signal<CriticalSectionRawMutex, bool> = Signal::new();
#[cfg(target_arch = "xtensa")]
static LED_COMMANDS: Channel<CriticalSectionRawMutex, LedCommand, 4> = Channel::new();
#[cfg(target_arch = "xtensa")]
static SLEEP_READY: Signal<CriticalSectionRawMutex, ()> = Signal::new();
#[cfg(target_arch = "xtensa")]
static RF_SLEEP_DONE: Signal<CriticalSectionRawMutex, ()> = Signal::new();
#[cfg(target_arch = "xtensa")]
static NFC_SLEEP_DONE: Signal<CriticalSectionRawMutex, ()> = Signal::new();

#[cfg(target_arch = "xtensa")]
#[embassy_executor::task]
async fn input_task(enc: EncoderInputs) {
    let mut decoder = QuadratureDecoder::new(enc.ina.is_high(), enc.inb.is_high());
    let mut sel_hold_ms: u32 = 0;
    let mut sel_long_sent = false;
    let mut back_hold_ms: u32 = 0;
    let mut last_countdown: u8 = 0;

    loop {
        let now_ms = Instant::now().as_millis();
        let step = decoder.update(enc.ina.is_high(), enc.inb.is_high(), now_ms);
        if step != 0 {
            let _ = INPUT_EVENTS.try_send(InputEvent::EncoderStep(step));
        }

        if enc.key.is_low() {
            sel_hold_ms = sel_hold_ms.saturating_add(5);
            if sel_hold_ms >= 600 && !sel_long_sent {
                sel_long_sent = true;
                let _ = INPUT_EVENTS.try_send(InputEvent::SelectLong);
            }
        } else {
            if sel_hold_ms >= 25 && !sel_long_sent {
                let _ = INPUT_EVENTS.try_send(InputEvent::SelectShort);
            }
            sel_hold_ms = 0;
            sel_long_sent = false;
        }

        if enc.back.is_low() {
            back_hold_ms = back_hold_ms.saturating_add(5);
            if back_hold_ms >= 500 {
                let sec = (((back_hold_ms - 500) / 1000) + 1).min(3) as u8;
                if sec != last_countdown {
                    last_countdown = sec;
                    let _ = INPUT_EVENTS.try_send(InputEvent::SleepCountdown(sec));
                }
            }
            if back_hold_ms >= 3000 {
                println!("[pwr] sleep");
                while enc.back.is_low() {
                    Timer::after(Duration::from_millis(20)).await;
                }
                Timer::after(Duration::from_millis(200)).await;
                let _ = INPUT_EVENTS.try_send(InputEvent::DeepSleepRequested);
                return;
            }
        } else {
            if (25..500).contains(&back_hold_ms) {
                let _ = INPUT_EVENTS.try_send(InputEvent::BackShort);
            }
            back_hold_ms = 0;
            last_countdown = 0;
        }

        Timer::after(Duration::from_millis(5)).await;
    }
}

#[cfg(target_arch = "xtensa")]
#[embassy_executor::task]
async fn power_gauge_task(devs: PowerGaugeDevices) {
    let mut mon = BatteryMonitor::new(devs);
    mon.init().await;
    Timer::after(Duration::from_millis(50)).await;
    let init = mon.read_telemetry().await;
    println!(
        "[bat] BQ27220 soc={}% v={}mV i={}mA chg={:?}",
        init.soc_pct, init.voltage_mv, init.current_ma, init.charge_state
    );
    let _ = BATTERY_TELEMETRY.try_send(init);
    let mut tick: u32 = 0;

    loop {
        Timer::after(Duration::from_secs(2)).await;
        tick = tick.wrapping_add(1);
        println!("[alive] tick={}", tick);
        let telem = mon.read_telemetry().await;
        let _ = BATTERY_TELEMETRY.try_send(telem);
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
async fn rf_task(mut radio: Cc1101, mut rmt: RmtSubGhz) {
    let _ = radio.reset().await;
    match radio.read_part_version().await {
        Ok((part, ver)) => println!("[rf] CC1101 part=0x{:02X} ver=0x{:02X}", part, ver),
        Err(_) => println!("[rf] CC1101 probe failed"),
    }
    let _ = radio.configure_profile(ModulationProfile::Ook650Khz).await;
    let _ = radio.set_frequency_mhz(433.92).await;

    let mut mode = RfMode::Idle;
    let mut total_pulses: u32 = 0;
    let mut pulse_buf: Vec<i32, MAX_PULSE_TIMINGS> = Vec::new();

    loop {
        match mode {
            RfMode::Rx => match select(RF_COMMANDS.receive(), rmt.capture_pulses(&mut pulse_buf)).await {
                Either::First(cmd) => {
                    mode = handle_rf_cmd(&mut radio, &mut rmt, cmd, mode).await;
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
            RfMode::Analyzer => match select(RF_COMMANDS.receive(), Timer::after(Duration::from_millis(20))).await {
                Either::First(cmd) => {
                    mode = handle_rf_cmd(&mut radio, &mut rmt, cmd, mode).await;
                }
                Either::Second(()) => {
                    let mut rssi = [-120i16; 7];
                    let mut peak_idx = 0usize;
                    let mut peak_dbm = -128i16;
                    for (i, &freq) in ISM_SCAN_FREQS_MHZ.iter().enumerate() {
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
            },
            RfMode::Idle => {
                let cmd = RF_COMMANDS.receive().await;
                mode = handle_rf_cmd(&mut radio, &mut rmt, cmd, mode).await;
            }
        }
    }
}

#[cfg(target_arch = "xtensa")]
async fn handle_rf_cmd(
    radio: &mut Cc1101,
    rmt: &mut RmtSubGhz,
    cmd: RfCommand,
    mode: RfMode,
) -> RfMode {
    match cmd {
        RfCommand::SetFreq(mhz) => {
            let _ = radio.set_frequency_mhz(mhz).await;
            if mode == RfMode::Rx {
                let _ = radio.enter_rx().await;
            }
            mode
        }
        RfCommand::StartRx => {
            let _ = radio.enter_rx().await;
            let _ = LED_COMMANDS.try_send(LedCommand::Status(LedStatus::RxActive));
            RfMode::Rx
        }
        RfCommand::StartAnalyzer => {
            let _ = LED_COMMANDS.try_send(LedCommand::Status(LedStatus::RxActive));
            RfMode::Analyzer
        }
        RfCommand::StopRx => {
            let _ = radio.set_idle().await;
            let _ = LED_COMMANDS.try_send(LedCommand::Status(LedStatus::Idle));
            RfMode::Idle
        }
        RfCommand::TransmitRaw => {
            let _ = LED_COMMANDS.try_send(LedCommand::Status(LedStatus::TxActive));
            let timings = { RF_TX_STAGING.lock().await.clone() };
            if radio.enter_tx().await.is_ok() {
                let _ = rmt.transmit_pulses(&timings).await;
                let _ = radio.set_idle().await;
            }
            if mode == RfMode::Rx {
                let _ = radio.enter_rx().await;
                let _ = LED_COMMANDS.try_send(LedCommand::Status(LedStatus::RxActive));
            } else {
                let _ = LED_COMMANDS.try_send(LedCommand::Status(LedStatus::Idle));
            }
            mode
        }
        RfCommand::Sleep => {
            let _ = radio.sleep().await;
            let _ = LED_COMMANDS.try_send(LedCommand::Status(LedStatus::Off));
            RF_SLEEP_DONE.signal(());
            RfMode::Idle
        }
    }
}

#[cfg(target_arch = "xtensa")]
#[embassy_executor::task]
async fn ir_task(mut ir: IrTransceiver) {
    let mut rx_active = false;
    let mut buf: Vec<i32, MAX_IR_TIMINGS> = Vec::new();

    loop {
        if rx_active {
            match select(IR_COMMANDS.receive(), ir.capture_raw(&mut buf)).await {
                Either::First(cmd) => {
                    rx_active = handle_ir_cmd(&mut ir, cmd, rx_active).await;
                }
                Either::Second(len) => {
                    if len > 0 {
                        if let Some(frame) = IrTransceiver::decode(&buf) {
                            let _ = IR_TELEMETRY.try_send(frame);
                        } else {
                            let mut staging = IR_SAVE_STAGING.lock().await;
                            staging.clear();
                            let _ = staging.extend_from_slice(&buf);
                        }
                    }
                }
            }
        } else {
            let cmd = IR_COMMANDS.receive().await;
            rx_active = handle_ir_cmd(&mut ir, cmd, rx_active).await;
        }
    }
}

#[cfg(target_arch = "xtensa")]
async fn handle_ir_cmd(ir: &mut IrTransceiver, cmd: IrCommand, rx_active: bool) -> bool {
    match cmd {
        IrCommand::StartRx => {
            let _ = LED_COMMANDS.try_send(LedCommand::Status(LedStatus::RxActive));
            true
        }
        IrCommand::StopRx => {
            let _ = LED_COMMANDS.try_send(LedCommand::Status(LedStatus::Idle));
            false
        }
        IrCommand::SendNec { address, command } => {
            let _ = LED_COMMANDS.try_send(LedCommand::Status(LedStatus::TxActive));
            let _ = ir.transmit_nec(address, command).await;
            let _ = LED_COMMANDS.try_send(LedCommand::Status(LedStatus::Idle));
            rx_active
        }
        IrCommand::SendFrame(frame) => {
            let _ = LED_COMMANDS.try_send(LedCommand::Status(LedStatus::TxActive));
            let _ = ir.transmit_frame(&frame).await;
            let _ = LED_COMMANDS.try_send(LedCommand::Status(LedStatus::Idle));
            rx_active
        }
        IrCommand::SendRaw(freq_hz) => {
            let _ = LED_COMMANDS.try_send(LedCommand::Status(LedStatus::TxActive));
            let timings = { IR_TX_STAGING.lock().await.clone() };
            let _ = ir.transmit_raw(freq_hz, &timings).await;
            let _ = LED_COMMANDS.try_send(LedCommand::Status(LedStatus::Idle));
            rx_active
        }
    }
}

#[cfg(target_arch = "xtensa")]
#[embassy_executor::task]
async fn nfc_task(dev: Pn532Device) {
    let mut pn532 = Pn532::new(dev);
    pn532.reset().await;
    if let Ok(fw) = pn532.get_firmware_version().await {
        println!("[nfc] PN532 IC=0x{:02X} fw={}.{}", fw.ic, fw.ver, fw.rev);
    }
    let _ = pn532.sam_configuration().await;

    let mut polling = false;
    let mut do_dump = false;
    loop {
        if polling {
            match select(NFC_COMMANDS.receive(), Timer::after(Duration::from_millis(250))).await {
                Either::First(cmd) => match cmd {
                    NfcCommand::StartPoll { dump } => {
                        polling = true;
                        do_dump = dump;
                    }
                    NfcCommand::StopPoll => {
                        polling = false;
                        let _ = LED_COMMANDS.try_send(LedCommand::Status(LedStatus::Idle));
                    }
                    NfcCommand::PowerDown => {
                        polling = false;
                        let _ = pn532.power_down().await;
                        NFC_SLEEP_DONE.signal(());
                    }
                },
                Either::Second(()) => {
                    if let Ok(Some(tag)) = pn532.in_list_passive_target().await {
                        let _ = LED_COMMANDS.try_send(LedCommand::Status(LedStatus::NfcSuccess));
                        let dump = if do_dump {
                            pn532.dump_tag(&tag).await
                        } else {
                            NfcDump::new(
                                modules::nfc::protocols::classify_iso14443a(
                                    tag.atqa, tag.sak, None,
                                ),
                                tag.uid.clone(),
                                tag.atqa,
                                tag.sak,
                            )
                        };
                        let dev_type = dump.device_type;
                        let uid = dump.uid.clone();
                        {
                            let mut st = NFC_DUMP_STAGING.lock().await;
                            *st = Some(dump);
                        }
                        let _ = NFC_TELEMETRY.try_send(NfcTelemetry::TagDetected {
                            device_type: dev_type,
                            uid,
                        });
                        polling = false;
                    }
                }
            }
        } else {
            match NFC_COMMANDS.receive().await {
                NfcCommand::StartPoll { dump } => {
                    polling = true;
                    do_dump = dump;
                    let _ = LED_COMMANDS.try_send(LedCommand::Status(LedStatus::RxActive));
                }
                NfcCommand::StopPoll => {
                    polling = false;
                }
                NfcCommand::PowerDown => {
                    polling = false;
                    let _ = pn532.power_down().await;
                    NFC_SLEEP_DONE.signal(());
                }
            }
        }
    }
}

#[cfg(target_arch = "xtensa")]
#[embassy_executor::task]
async fn storage_task(sdcard_dev: SdCardDevice) {
    let mut storage = StorageManager::new(sdcard_dev);
    let mut mounted = storage.init_dirs().is_ok();
    println!("[sd] mounted={}", mounted);
    SD_STATUS.signal(mounted);

    loop {
        let cmd = STORAGE_COMMANDS.receive().await;
        if !mounted {
            mounted = storage.init_dirs().is_ok();
            SD_STATUS.signal(mounted);
            if !mounted {
                continue;
            }
        }

        match cmd {
            StorageCommand::SaveSubRaw { filename, freq_hz } => {
                let raw = { SUB_SAVE_STAGING.lock().await.clone() };
                let _ = storage.save_sub_raw(&filename, freq_hz, &raw);
            }
            StorageCommand::SaveSubDecoded {
                filename,
                freq_hz,
                decoded,
            } => {
                let _ = storage.save_sub_decoded(&filename, freq_hz, &decoded);
            }
            StorageCommand::LoadAndTxSub(filename) => {
                if let Ok(sub) = storage.load_sub_raw(&filename) {
                    let freq_mhz = sub.frequency_hz as f64 / 1_000_000.0;
                    {
                        let mut staging = RF_TX_STAGING.lock().await;
                        staging.clear();
                        if !sub.raw_data.is_empty() {
                            let _ = staging.extend_from_slice(&sub.raw_data);
                        } else if let Some(proto) = sub.protocol {
                            let enc = encode_ook(&DecodedSubGhz {
                                protocol: proto,
                                key: sub.key,
                                bits: sub.bits,
                                te_us: sub.te_us,
                            });
                            let _ = staging.extend_from_slice(&enc);
                        }
                    }
                    let _ = RF_COMMANDS.try_send(RfCommand::SetFreq(freq_mhz));
                    let _ = RF_COMMANDS.try_send(RfCommand::TransmitRaw);
                }
            }
            StorageCommand::SaveIrRaw { filename } => {
                let raw = { IR_SAVE_STAGING.lock().await.clone() };
                let _ = storage.save_ir_raw(&filename, "capture", 38_000, &raw);
            }
            StorageCommand::SaveIrParsed { filename, frame } => {
                let _ = storage.save_ir_parsed(&filename, "btn", &frame);
            }
            StorageCommand::LoadAndTxIr(filename) => {
                if let Ok(sig) = storage.load_ir_signal(&filename) {
                    if sig.is_raw {
                        {
                            let mut staging = IR_TX_STAGING.lock().await;
                            staging.clear();
                            let _ = staging.extend_from_slice(&sig.raw_data);
                        }
                        let _ = IR_COMMANDS.try_send(IrCommand::SendRaw(sig.frequency_hz));
                    } else {
                        let _ = IR_COMMANDS.try_send(IrCommand::SendFrame(IrFrame {
                            protocol: sig.protocol,
                            address: sig.address,
                            command: sig.command,
                            repeat: false,
                        }));
                    }
                }
            }
            StorageCommand::SaveNfcDump { filename } => {
                let dump_opt = { NFC_DUMP_STAGING.lock().await.clone() };
                if let Some(dump) = dump_opt {
                    let _ = storage.save_nfc_dump(&filename, &dump);
                }
            }
            StorageCommand::LoadNfcDump(filename) => {
                if let Ok(dump) = storage.load_nfc_dump(&filename) {
                    let dev_type = dump.device_type;
                    let uid = dump.uid.clone();
                    {
                        let mut st = NFC_DUMP_STAGING.lock().await;
                        *st = Some(dump);
                    }
                    let _ = NFC_TELEMETRY.try_send(NfcTelemetry::TagDetected {
                        device_type: dev_type,
                        uid,
                    });
                }
            }
        }
    }
}

#[cfg(target_arch = "xtensa")]
#[embassy_executor::task]
async fn rgb_led_task(pin: Output<'static>) {
    let mut ring = Ws2812Ring::new(pin);
    let mut status = LedStatus::Idle;
    ring.set_status(status).await;

    loop {
        match LED_COMMANDS.receive().await {
            LedCommand::Status(s) => {
                status = s;
                ring.set_status(status).await;
            }
            LedCommand::Brightness(pct) => {
                let level = ((pct as u16 * 255) / 100) as u8;
                ring.set_brightness(level);
                ring.set_status(status).await;
            }
        }
    }
}

#[cfg(target_arch = "xtensa")]
#[embassy_executor::task]
async fn ui_task(display_dev: DisplayDevice) {
    let mut display = St7789::new(display_dev);
    display.init().await;

    let mut dash = DashboardState::new();
    dash.render_dirty(&mut display).await;

    loop {
        match select6(
            INPUT_EVENTS.receive(),
            RF_TELEMETRY.receive(),
            BATTERY_TELEMETRY.receive(),
            SD_STATUS.wait(),
            IR_TELEMETRY.receive(),
            NFC_TELEMETRY.receive(),
        )
        .await
        {
            Either6::First(event) => match event {
                InputEvent::EncoderStep(step) => {
                    dash.move_selection(step);
                }
                InputEvent::SelectShort => {
                    match dash.active_view {
                        ActiveView::SubGhzLive => {
                            let _ = RF_COMMANDS.try_send(RfCommand::TransmitRaw);
                        }
                        ActiveView::IrLive => {
                            if let Some(frame) = dash.last_ir {
                                let _ = IR_COMMANDS.try_send(IrCommand::SendFrame(frame));
                            }
                        }
                        _ => {
                            if let Some(action) = dash.select() {
                                match action {
                                    MenuAction::SubGhzRead => {
                                        let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                        let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                        let _ = RF_COMMANDS.try_send(RfCommand::StartRx);
                                    }
                                    MenuAction::SubGhzFreqAnalyzer => {
                                        let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                        let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                        let _ = RF_COMMANDS.try_send(RfCommand::StartAnalyzer);
                                    }
                                    MenuAction::SubGhzManualTx | MenuAction::SubGhzSaved => {
                                        let mut fname: String<12> = String::new();
                                        let _ = fname.push_str("CAP001.SUB");
                                        let _ = STORAGE_COMMANDS
                                            .try_send(StorageCommand::LoadAndTxSub(fname));
                                    }
                                    MenuAction::IrRead => {
                                        let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                        let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                        let _ = IR_COMMANDS.try_send(IrCommand::StartRx);
                                    }
                                    MenuAction::IrTvBGone => {
                                        let _ = IR_COMMANDS.try_send(IrCommand::SendNec {
                                            address: 0x0004,
                                            command: 0x08,
                                        });
                                    }
                                    MenuAction::IrSaved => {
                                        let mut fname: String<12> = String::new();
                                        let _ = fname.push_str("IR001.IR");
                                        let _ = STORAGE_COMMANDS
                                            .try_send(StorageCommand::LoadAndTxIr(fname));
                                    }
                                    MenuAction::NfcReadTag => {
                                        let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                        let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                        let _ = NFC_COMMANDS
                                            .try_send(NfcCommand::StartPoll { dump: false });
                                    }
                                    MenuAction::NfcMifareDump => {
                                        let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                        let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                        let _ = NFC_COMMANDS
                                            .try_send(NfcCommand::StartPoll { dump: true });
                                    }
                                    MenuAction::NfcSaved => {
                                        let mut fname: String<12> = String::new();
                                        let _ = fname.push_str("CARD01.NFC");
                                        let _ = STORAGE_COMMANDS
                                            .try_send(StorageCommand::LoadNfcDump(fname));
                                    }
                                    MenuAction::ConfigLedBrightness => {
                                        let _ = LED_COMMANDS.try_send(LedCommand::Brightness(
                                            dash.led_brightness_pct,
                                        ));
                                    }
                                    MenuAction::ConfigDeepSleep => {
                                        let _ = INPUT_EVENTS
                                            .try_send(InputEvent::DeepSleepRequested);
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                }
                InputEvent::SelectLong => match dash.active_view {
                    ActiveView::SubGhzLive => {
                        let mut fname: String<12> = String::new();
                        let _ = fname.push_str("CAP001.SUB");
                        let freq_hz = (dash.freq_mhz * 1_000_000.0) as u32;
                        if let Some(dec) = dash.last_decoded {
                            let _ = STORAGE_COMMANDS.try_send(StorageCommand::SaveSubDecoded {
                                filename: fname,
                                freq_hz,
                                decoded: dec,
                            });
                        } else {
                            let _ = STORAGE_COMMANDS.try_send(StorageCommand::SaveSubRaw {
                                filename: fname,
                                freq_hz,
                            });
                        }
                    }
                    ActiveView::IrLive => {
                        let mut fname: String<12> = String::new();
                        let _ = fname.push_str("IR001.IR");
                        if let Some(frame) = dash.last_ir {
                            let _ = STORAGE_COMMANDS
                                .try_send(StorageCommand::SaveIrParsed { filename: fname, frame });
                        } else {
                            let _ = STORAGE_COMMANDS
                                .try_send(StorageCommand::SaveIrRaw { filename: fname });
                        }
                    }
                    ActiveView::NfcLive => {
                        let mut fname: String<12> = String::new();
                        let _ = fname.push_str("CARD01.NFC");
                        let _ = STORAGE_COMMANDS
                            .try_send(StorageCommand::SaveNfcDump { filename: fname });
                    }
                    _ => {
                        let _ = RF_COMMANDS.try_send(RfCommand::SetFreq(433.92));
                    }
                },
                InputEvent::BackShort => {
                    let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                    let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                    let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                    dash.sleep_countdown = None;
                    dash.back();
                }
                InputEvent::SleepCountdown(sec) => {
                    dash.sleep_countdown = Some(sec);
                    dash.dirty_status = true;
                }
                InputEvent::DeepSleepRequested => {
                    let _ = RF_COMMANDS.try_send(RfCommand::Sleep);
                    let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                    let _ = NFC_COMMANDS.try_send(NfcCommand::PowerDown);
                    display.sleep().await;
                    let _ = embassy_time::with_timeout(
                        Duration::from_millis(250),
                        RF_SLEEP_DONE.wait(),
                    )
                    .await;
                    let _ = embassy_time::with_timeout(
                        Duration::from_millis(250),
                        NFC_SLEEP_DONE.wait(),
                    )
                    .await;
                    SLEEP_READY.signal(());
                }
            },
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
            }
            Either6::Fifth(frame) => {
                dash.last_ir = Some(frame);
                if dash.active_view == ActiveView::IrLive {
                    dash.dirty_body = true;
                }
            }
            Either6::Sixth(NfcTelemetry::TagDetected { device_type, uid }) => {
                dash.last_nfc_type = Some(device_type);
                dash.last_nfc_uid = uid;
                if dash.active_view == ActiveView::NfcLive {
                    dash.dirty_body = true;
                }
            }
        }

        dash.render_dirty(&mut display).await;
    }
}

#[cfg(target_arch = "xtensa")]
#[esp_hal_embassy::main]
async fn main(spawner: Spawner) {
    let config = esp_hal::Config::default().with_cpu_clock(CpuClock::max());
    let peripherals = esp_hal::init(config);
    println!("[boot] ether-rs esp32s3 init");

    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_hal_embassy::init(timg0.timer0);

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
        cc_cs: peripherals.GPIO12,
        cc_gdo0: peripherals.GPIO3,
        cc_gdo2: peripherals.GPIO38,
        cc_sw1: peripherals.GPIO47,
        cc_sw0: peripherals.GPIO48,
        sd_cs: peripherals.GPIO13,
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
    })
    .await;

    let RmtChannels {
        ir_tx,
        cc1101_tx,
        ir_rx,
        cc1101_rx,
        ir_tx_pin,
        ir_rx_pin,
    } = board.rmt;

    let (cc1101_radio, gdo0_pin) = Cc1101::from_board(board.cc1101);
    let rmt_subghz = RmtSubGhz::new(gdo0_pin, cc1101_rx, cc1101_tx);
    let ir_txrx = IrTransceiver::new(ir_tx_pin, ir_rx_pin, ir_tx, ir_rx);

    hp_spawner
        .spawn(input_task(board.encoder))
        .expect("spawn input_task");
    hp_spawner
        .spawn(rf_task(cc1101_radio, rmt_subghz))
        .expect("spawn rf_task");
    hp_spawner
        .spawn(ir_task(ir_txrx))
        .expect("spawn ir_task");

    spawner
        .spawn(power_gauge_task(board.power_gauge))
        .expect("spawn power_gauge_task");
    spawner
        .spawn(nfc_task(board.pn532))
        .expect("spawn nfc_task");
    spawner
        .spawn(storage_task(board.sdcard))
        .expect("spawn storage_task");
    spawner
        .spawn(rgb_led_task(board.rgb_led))
        .expect("spawn rgb_led_task");
    spawner
        .spawn(ui_task(board.display))
        .expect("spawn ui_task");

    let mut keep_power = board.power;
    keep_power.latch_on();

    SLEEP_READY.wait().await;
    keep_power.power_off();
    Timer::after(Duration::from_millis(50)).await;

    let mut rtc = Rtc::new(peripherals.LPWR);
    let ext0 = Ext0WakeupSource::new(unsafe { GPIO6::steal() }, WakeupLevel::Low);
    rtc.sleep_deep(&[&ext0]);
}
