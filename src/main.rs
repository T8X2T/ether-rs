#![cfg_attr(not(test), no_std)]
#![cfg_attr(not(test), no_main)]

#[cfg(target_arch = "xtensa")]
mod board;
mod ir;
#[cfg(target_arch = "xtensa")]
mod nfc;
#[cfg(target_arch = "xtensa")]
mod power;
mod rf;
mod storage;
mod ui;

#[cfg(target_arch = "xtensa")]
use board::{
    BoardResources, DisplayDevice, EncoderInputs, Pn532Device, PowerGaugeDevices, RmtChannels,
    SdCardDevice, init_board,
};
#[cfg(target_arch = "xtensa")]
use embassy_executor::Spawner;
#[cfg(target_arch = "xtensa")]
use embassy_futures::select::{Either, Either3, select, select3};
#[cfg(target_arch = "xtensa")]
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel, mutex::Mutex};
#[cfg(target_arch = "xtensa")]
use embassy_time::{Duration, Timer};
#[cfg(target_arch = "xtensa")]
use esp_backtrace as _;
#[cfg(target_arch = "xtensa")]
use esp_hal::{
    Async,
    clock::CpuClock,
    interrupt::{Priority, software::SoftwareInterruptControl},
    peripherals::GPIO14,
    rmt::ChannelCreator,
    timer::timg::TimerGroup,
};
#[cfg(target_arch = "xtensa")]
use esp_hal_embassy::InterruptExecutor;
#[cfg(target_arch = "xtensa")]
use esp_println::println;
#[cfg(target_arch = "xtensa")]
use heapless::{String, Vec};
#[cfg(target_arch = "xtensa")]
use ir::rmt_ir::{IrTransceiver, MAX_IR_TIMINGS};
#[cfg(target_arch = "xtensa")]
use nfc::pn532::Pn532;
#[cfg(target_arch = "xtensa")]
use power::battery::{BatteryMonitor, BatteryTelemetry, ChargeState};
#[cfg(target_arch = "xtensa")]
use rf::{
    cc1101::{Cc1101, ModulationProfile},
    rmt_subghz::{MAX_PULSE_TIMINGS, RmtSubGhz},
};
#[cfg(target_arch = "xtensa")]
use static_cell::StaticCell;
#[cfg(target_arch = "xtensa")]
use storage::flipper_fs::StorageManager;
#[cfg(target_arch = "xtensa")]
use ui::{
    dashboard::{DashboardState, MenuItem},
    rgb_led::{LedStatus, RgbLedRing},
    st7789::St7789,
};

#[cfg(target_arch = "xtensa")]
esp_bootloader_esp_idf::esp_app_desc!();

#[cfg(target_arch = "xtensa")]
static HP_EXECUTOR: StaticCell<InterruptExecutor<0>> = StaticCell::new();

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Copy, Debug)]
pub enum InputEvent {
    EncoderStep(i8),
    SelectPressed,
    BackPressed,
}

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Copy, Debug)]
pub enum RfCommand {
    SetFreq(f64),
    StartRx,
    StopRx,
    TransmitRaw,
}

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Copy, Debug)]
pub struct RfTelemetry {
    pub rssi_dbm: i16,
    pub pulse_count: u32,
}

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Copy, Debug)]
pub enum IrCommand {
    StartRx,
    StopRx,
    SendNec { address: u16, command: u8 },
    SendRaw,
}

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Copy, Debug)]
pub enum NfcCommand {
    StartPoll,
    StopPoll,
}

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Debug)]
pub enum StorageCommand {
    SaveSubRaw {
        filename: String<12>,
        freq_hz: u32,
    },
    LoadAndTxSub(String<12>),
    SaveIrRaw {
        filename: String<12>,
    },
    SaveIrNec {
        filename: String<12>,
        address: u16,
        command: u8,
    },
    LoadAndTxIr(String<12>),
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
static INPUT_EVENTS: Channel<CriticalSectionRawMutex, InputEvent, 8> = Channel::new();
#[cfg(target_arch = "xtensa")]
static RF_COMMANDS: Channel<CriticalSectionRawMutex, RfCommand, 2> = Channel::new();
#[cfg(target_arch = "xtensa")]
static RF_TELEMETRY: Channel<CriticalSectionRawMutex, RfTelemetry, 4> = Channel::new();
#[cfg(target_arch = "xtensa")]
static IR_COMMANDS: Channel<CriticalSectionRawMutex, IrCommand, 2> = Channel::new();
#[cfg(target_arch = "xtensa")]
static NFC_COMMANDS: Channel<CriticalSectionRawMutex, NfcCommand, 2> = Channel::new();
#[cfg(target_arch = "xtensa")]
static STORAGE_COMMANDS: Channel<CriticalSectionRawMutex, StorageCommand, 2> = Channel::new();
#[cfg(target_arch = "xtensa")]
static BATTERY_TELEMETRY: Channel<CriticalSectionRawMutex, BatteryTelemetry, 2> = Channel::new();
#[cfg(target_arch = "xtensa")]
static LED_STATUS: Channel<CriticalSectionRawMutex, LedStatus, 4> = Channel::new();

#[cfg(target_arch = "xtensa")]
#[embassy_executor::task]
async fn input_task(enc: EncoderInputs) {
    let mut prev_a = enc.ina.is_high();
    let mut prev_key = enc.key.is_high();
    let mut prev_back = enc.back.is_high();

    loop {
        let a = enc.ina.is_high();
        if a != prev_a {
            let b = enc.inb.is_high();
            let dir = if a != b { 1 } else { -1 };
            let _ = INPUT_EVENTS.try_send(InputEvent::EncoderStep(dir));
            prev_a = a;
        }

        let key = enc.key.is_high();
        if prev_key && !key {
            let _ = INPUT_EVENTS.try_send(InputEvent::SelectPressed);
        }
        prev_key = key;

        let back = enc.back.is_high();
        if prev_back && !back {
            let _ = INPUT_EVENTS.try_send(InputEvent::BackPressed);
        }
        prev_back = back;

        Timer::after(Duration::from_millis(5)).await;
    }
}

#[cfg(target_arch = "xtensa")]
#[embassy_executor::task]
async fn power_gauge_task(devs: PowerGaugeDevices) {
    let mut mon = BatteryMonitor::new(devs);
    let init = mon.read_telemetry().await;
    println!(
        "[bat] BQ27220 soc={}% v={}mV i={}mA chg={:?}",
        init.soc_pct, init.voltage_mv, init.current_ma, init.charge_state
    );
    let _ = BATTERY_TELEMETRY.try_send(init);

    loop {
        Timer::after(Duration::from_secs(2)).await;
        let telem = mon.read_telemetry().await;
        let _ = BATTERY_TELEMETRY.try_send(telem);
    }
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

    let mut rx_active = false;
    let mut total_pulses: u32 = 0;
    let mut pulse_buf: Vec<i32, MAX_PULSE_TIMINGS> = Vec::new();

    loop {
        if rx_active {
            match select(RF_COMMANDS.receive(), rmt.capture_pulses(&mut pulse_buf)).await {
                Either::First(cmd) => {
                    rx_active = handle_rf_cmd(&mut radio, &mut rmt, cmd, rx_active).await;
                }
                Either::Second(count) => {
                    if count > 0 {
                        total_pulses = total_pulses.saturating_add(count as u32);
                        let rssi_dbm = radio.rssi_dbm().await.unwrap_or(-120);
                        let _ = RF_TELEMETRY.try_send(RfTelemetry {
                            rssi_dbm,
                            pulse_count: total_pulses,
                        });
                        if count >= 12 {
                            {
                                let mut staging = SUB_SAVE_STAGING.lock().await;
                                staging.clear();
                                let _ = staging.extend_from_slice(&pulse_buf);
                            }
                            let mut fname: String<12> = String::new();
                            let _ = fname.push_str("CAP001.SUB");
                            let _ = STORAGE_COMMANDS.try_send(StorageCommand::SaveSubRaw {
                                filename: fname,
                                freq_hz: 433_920_000,
                            });
                        }
                    }
                }
            }
        } else {
            let cmd = RF_COMMANDS.receive().await;
            rx_active = handle_rf_cmd(&mut radio, &mut rmt, cmd, rx_active).await;
        }
    }
}

#[cfg(target_arch = "xtensa")]
async fn handle_rf_cmd(
    radio: &mut Cc1101,
    rmt: &mut RmtSubGhz,
    cmd: RfCommand,
    rx_active: bool,
) -> bool {
    match cmd {
        RfCommand::SetFreq(mhz) => {
            let _ = radio.set_frequency_mhz(mhz).await;
            if rx_active {
                let _ = radio.enter_rx().await;
            }
            rx_active
        }
        RfCommand::StartRx => {
            let _ = radio.enter_rx().await;
            let _ = LED_STATUS.try_send(LedStatus::RfRx);
            true
        }
        RfCommand::StopRx => {
            let _ = radio.set_idle().await;
            let _ = LED_STATUS.try_send(LedStatus::IdleDim);
            false
        }
        RfCommand::TransmitRaw => {
            let _ = LED_STATUS.try_send(LedStatus::RfTx);
            let timings = { RF_TX_STAGING.lock().await.clone() };
            if radio.enter_tx().await.is_ok() {
                let _ = rmt.transmit_pulses(&timings).await;
                let _ = radio.set_idle().await;
            }
            if rx_active {
                let _ = radio.enter_rx().await;
                let _ = LED_STATUS.try_send(LedStatus::RfRx);
            } else {
                let _ = LED_STATUS.try_send(LedStatus::IdleDim);
            }
            rx_active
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
                        if let Some(nec) = IrTransceiver::decode_nec(&buf) {
                            println!(
                                "[ir] NEC addr=0x{:04X} cmd=0x{:02X} rep={}",
                                nec.address, nec.command, nec.repeat
                            );
                            if !nec.repeat {
                                let mut fname: String<12> = String::new();
                                let _ = fname.push_str("NEC001.IR");
                                let _ = STORAGE_COMMANDS.try_send(StorageCommand::SaveIrNec {
                                    filename: fname,
                                    address: nec.address,
                                    command: nec.command,
                                });
                            }
                        } else {
                            {
                                let mut staging = IR_SAVE_STAGING.lock().await;
                                staging.clear();
                                let _ = staging.extend_from_slice(&buf);
                            }
                            let mut fname: String<12> = String::new();
                            let _ = fname.push_str("IR001.IR");
                            let _ = STORAGE_COMMANDS.try_send(StorageCommand::SaveIrRaw {
                                filename: fname,
                            });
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
            let _ = LED_STATUS.try_send(LedStatus::IrActive);
            true
        }
        IrCommand::StopRx => {
            let _ = LED_STATUS.try_send(LedStatus::IdleDim);
            false
        }
        IrCommand::SendNec { address, command } => {
            let _ = ir.transmit_nec(address, command).await;
            rx_active
        }
        IrCommand::SendRaw => {
            let timings = { IR_TX_STAGING.lock().await.clone() };
            let _ = ir.transmit_raw(&timings).await;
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
    loop {
        if polling {
            match select(NFC_COMMANDS.receive(), Timer::after(Duration::from_millis(250))).await {
                Either::First(cmd) => {
                    polling = matches!(cmd, NfcCommand::StartPoll);
                    if !polling {
                        let _ = LED_STATUS.try_send(LedStatus::IdleDim);
                    }
                }
                Either::Second(()) => {
                    if let Ok(Some(tag)) = pn532.in_list_passive_target().await {
                        println!(
                            "[nfc] tag ATQA={:02X}{:02X} SAK={:02X} UID={:02X?}",
                            tag.atqa[0],
                            tag.atqa[1],
                            tag.sak,
                            tag.uid.as_slice()
                        );
                    }
                }
            }
        } else {
            let cmd = NFC_COMMANDS.receive().await;
            polling = matches!(cmd, NfcCommand::StartPoll);
            if polling {
                let _ = LED_STATUS.try_send(LedStatus::NfcPoll);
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

    loop {
        let cmd = STORAGE_COMMANDS.receive().await;
        if !mounted {
            mounted = storage.init_dirs().is_ok();
            if !mounted {
                continue;
            }
        }

        match cmd {
            StorageCommand::SaveSubRaw { filename, freq_hz } => {
                let raw = { SUB_SAVE_STAGING.lock().await.clone() };
                let _ = storage.save_sub_raw(&filename, freq_hz, &raw);
            }
            StorageCommand::LoadAndTxSub(filename) => {
                if let Ok(sub) = storage.load_sub_raw(&filename) {
                    let freq_mhz = sub.frequency_hz as f64 / 1_000_000.0;
                    {
                        let mut staging = RF_TX_STAGING.lock().await;
                        staging.clear();
                        let _ = staging.extend_from_slice(&sub.raw_data);
                    }
                    let _ = RF_COMMANDS.try_send(RfCommand::SetFreq(freq_mhz));
                    let _ = RF_COMMANDS.try_send(RfCommand::TransmitRaw);
                }
            }
            StorageCommand::SaveIrRaw { filename } => {
                let raw = { IR_SAVE_STAGING.lock().await.clone() };
                let _ = storage.save_ir_raw(&filename, "capture", 38_000, &raw);
            }
            StorageCommand::SaveIrNec {
                filename,
                address,
                command,
            } => {
                let _ = storage.save_ir_nec(&filename, "nec", address, command);
            }
            StorageCommand::LoadAndTxIr(filename) => {
                if let Ok(sig) = storage.load_ir_signal(&filename) {
                    if sig.is_raw {
                        {
                            let mut staging = IR_TX_STAGING.lock().await;
                            staging.clear();
                            let _ = staging.extend_from_slice(&sig.raw_data);
                        }
                        let _ = IR_COMMANDS.try_send(IrCommand::SendRaw);
                    } else {
                        let _ = IR_COMMANDS.try_send(IrCommand::SendNec {
                            address: sig.address,
                            command: sig.command,
                        });
                    }
                }
            }
        }
    }
}

#[cfg(target_arch = "xtensa")]
#[embassy_executor::task]
async fn rgb_led_task(pin: GPIO14<'static>, ch: ChannelCreator<Async, 2>) {
    let mut ring = RgbLedRing::new(pin, ch);
    ring.set_status(LedStatus::IdleDim).await;

    loop {
        let status = LED_STATUS.receive().await;
        ring.set_status(status).await;
    }
}

#[cfg(target_arch = "xtensa")]
#[embassy_executor::task]
async fn ui_task(display_dev: DisplayDevice) {
    let mut display = St7789::new(display_dev);
    display.init().await;

    let mut dash = DashboardState::new();
    dash.render(&mut display).await;
    let _ = RF_COMMANDS.try_send(RfCommand::StartRx);

    loop {
        let dirty = match select3(
            INPUT_EVENTS.receive(),
            RF_TELEMETRY.receive(),
            BATTERY_TELEMETRY.receive(),
        )
        .await
        {
            Either3::First(event) => match event {
                InputEvent::EncoderStep(step) => {
                    dash.move_selection(step);
                    true
                }
                InputEvent::SelectPressed => {
                    dash.active_mode = dash.selected_item();
                    match dash.active_mode {
                        MenuItem::SubGhzRx => {
                            let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                            let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                            let _ = RF_COMMANDS.try_send(RfCommand::StartRx);
                        }
                        MenuItem::SubGhzTx => {
                            let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                            let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                            let mut fname: String<12> = String::new();
                            let _ = fname.push_str("CAP001.SUB");
                            let _ = STORAGE_COMMANDS.try_send(StorageCommand::LoadAndTxSub(fname));
                        }
                        MenuItem::Ir => {
                            let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                            let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                            let _ = IR_COMMANDS.try_send(IrCommand::StartRx);
                        }
                        MenuItem::Nfc => {
                            let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                            let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                            let _ = NFC_COMMANDS.try_send(NfcCommand::StartPoll);
                        }
                        MenuItem::Settings => {
                            let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                            let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                            let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                        }
                    }
                    true
                }
                InputEvent::BackPressed => {
                    let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                    let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                    let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                    true
                }
            },
            Either3::Second(telem) => {
                dash.push_rssi(telem.rssi_dbm);
                dash.pulse_count = telem.pulse_count;
                true
            }
            Either3::Third(bat) => {
                dash.battery_soc = bat.soc_pct;
                dash.battery_charging = matches!(
                    bat.charge_state,
                    ChargeState::PreCharge | ChargeState::FastCharging
                );
                true
            }
        };

        if dirty {
            dash.render(&mut display).await;
        }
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
        tft_rst: peripherals.GPIO40,
        tft_bl: peripherals.GPIO21,
        ledc: peripherals.LEDC,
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
        rgb_led_tx,
        ir_rx,
        cc1101_rx,
        ir_tx_pin,
        ir_rx_pin,
        rgb_led_pin,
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
        .spawn(rgb_led_task(rgb_led_pin, rgb_led_tx))
        .expect("spawn rgb_led_task");
    spawner
        .spawn(ui_task(board.display))
        .expect("spawn ui_task");

    let mut keep_power = board.power;
    keep_power.latch_on();

    loop {
        Timer::after(Duration::from_secs(60)).await;
    }
}
