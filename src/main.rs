#![cfg_attr(not(test), no_std)]
#![cfg_attr(not(test), no_main)]

mod hal;
mod modules;
mod storage;
mod ui;

#[cfg(target_arch = "xtensa")]
use embassy_executor::Spawner;
#[cfg(target_arch = "xtensa")]
use embassy_futures::select::{Either4, select4};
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
    Async,
    clock::CpuClock,
    interrupt::{Priority, software::SoftwareInterruptControl},
    peripherals::{GPIO6, GPIO14},
    rmt::ChannelCreator,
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
        BoardResources, DisplayDevice, EncoderInputs, PowerGaugeDevices, RmtChannels,
        SPI_TRANSACTION_GATE, SdCardDevice, init_board,
    },
    display::St7789,
    input::{InputEvent, QuadratureDecoder},
    led::{LedBrightness, LedColor, Ws2812Ring},
    power::{BatteryMonitor, BatteryTelemetry, ChargeState},
};
#[cfg(target_arch = "xtensa")]
use heapless::{String, Vec};
#[cfg(target_arch = "xtensa")]
use static_cell::StaticCell;
#[cfg(target_arch = "xtensa")]
use storage::{
    flipper_fs::{FilePreview, StorageManager},
    sd_browser::{DirPage, EtherFolder},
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
#[derive(Clone, Copy, Debug)]
enum LedCommand {
    Set {
        color: LedColor,
        brightness: LedBrightness,
    },
}

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Debug)]
enum StorageCommand {
    MountRefresh,
    ListDir {
        folder: EtherFolder,
        page: usize,
    },
    InspectFile {
        folder: EtherFolder,
        filename: String<64>,
    },
}

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Copy, Debug)]
enum AppEvent {
    DirReady,
    PreviewReady,
}

#[cfg(target_arch = "xtensa")]
static INPUT_EVENTS: Channel<CriticalSectionRawMutex, InputEvent, 16> = Channel::new();
#[cfg(target_arch = "xtensa")]
static BATTERY_TELEMETRY: Channel<CriticalSectionRawMutex, BatteryTelemetry, 4> = Channel::new();
#[cfg(target_arch = "xtensa")]
static LED_COMMANDS: Channel<CriticalSectionRawMutex, LedCommand, 4> = Channel::new();
#[cfg(target_arch = "xtensa")]
static STORAGE_COMMANDS: Channel<CriticalSectionRawMutex, StorageCommand, 8> = Channel::new();
#[cfg(target_arch = "xtensa")]
static SD_STATUS: Signal<CriticalSectionRawMutex, bool> = Signal::new();
#[cfg(target_arch = "xtensa")]
static APP_EVENTS: Channel<CriticalSectionRawMutex, AppEvent, 8> = Channel::new();
#[cfg(target_arch = "xtensa")]
static DIR_PAGE_STAGING: Mutex<CriticalSectionRawMutex, Option<DirPage>> = Mutex::new(None);
#[cfg(target_arch = "xtensa")]
static FILE_PREVIEW_STAGING: Mutex<CriticalSectionRawMutex, Option<FilePreview>> = Mutex::new(None);
#[cfg(target_arch = "xtensa")]
static SLEEP_READY: Signal<CriticalSectionRawMutex, ()> = Signal::new();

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
#[embassy_executor::task]
async fn rgb_led_task(pin: GPIO14<'static>, tx_creator: ChannelCreator<Async, 0>) {
    let mut ring = Ws2812Ring::new(pin, tx_creator);
    // Hold idle LOW briefly after RMT channel setup so WS2812B resets cleanly before first frame.
    Timer::after(Duration::from_millis(10)).await;
    if ring
        .set_color(LedColor::Teal, LedBrightness::Pct25)
        .await
    {
        println!("[led] init ok (8x WS2812B on GPIO14)");
    }

    loop {
        match LED_COMMANDS.receive().await {
            LedCommand::Set { color, brightness } => {
                if ring.set_color(color, brightness).await {
                    println!("[led] {} @ {}", color.label(), brightness.label());
                }
            }
        }
    }
}

#[cfg(target_arch = "xtensa")]
#[embassy_executor::task]
async fn storage_task(dev: SdCardDevice) {
    // Allow ST7789 initialization sequence to finish before probing SD on shared SPI2.
    Timer::after(Duration::from_millis(200)).await;
    let mut storage = StorageManager::new(dev);

    {
        let _gate = SPI_TRANSACTION_GATE.lock().await;
        match storage.init_dirs() {
            Ok(()) => {
                println!("[sd] mounted ok (/ether ready)");
                SD_STATUS.signal(true);
            }
            Err(_) => {
                println!("[sd] not mounted");
                SD_STATUS.signal(false);
            }
        }
    }

    loop {
        match STORAGE_COMMANDS.receive().await {
            StorageCommand::MountRefresh => {
                let _gate = SPI_TRANSACTION_GATE.lock().await;
                let ok = storage.init_dirs().is_ok();
                println!("[sd] refresh={}", ok);
                SD_STATUS.signal(ok);
            }
            StorageCommand::ListDir { folder, page } => {
                let page_res = {
                    let _gate = SPI_TRANSACTION_GATE.lock().await;
                    storage.list_ether_folder(folder, page, 16)
                };
                let dir_page = match page_res {
                    Ok(p) => {
                        SD_STATUS.signal(true);
                        p
                    }
                    Err(_) => {
                        SD_STATUS.signal(false);
                        DirPage {
                            folder,
                            entries: Vec::new(),
                            page: 0,
                            page_size: 16,
                            total_entries: 0,
                        }
                    }
                };
                {
                    let mut slot = DIR_PAGE_STAGING.lock().await;
                    *slot = Some(dir_page);
                }
                let _ = APP_EVENTS.try_send(AppEvent::DirReady);
            }
            StorageCommand::InspectFile { folder, filename } => {
                let preview = {
                    let _gate = SPI_TRANSACTION_GATE.lock().await;
                    storage
                        .inspect_file(folder, filename.as_str())
                        .unwrap_or_else(|_| FilePreview::empty(folder, filename.as_str()))
                };
                {
                    let mut slot = FILE_PREVIEW_STAGING.lock().await;
                    *slot = Some(preview);
                }
                let _ = APP_EVENTS.try_send(AppEvent::PreviewReady);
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
        match select4(
            INPUT_EVENTS.receive(),
            BATTERY_TELEMETRY.receive(),
            SD_STATUS.wait(),
            APP_EVENTS.receive(),
        )
        .await
        {
            Either4::First(event) => match event {
                InputEvent::EncoderStep(step) => {
                    dash.move_selection(step);
                }
                InputEvent::SelectShort => {
                    dash.record_input(0, "SEL");
                    match dash.active_view {
                        ActiveView::FileBrowser(folder) => {
                            if let Some(entry) = dash.selected_dir_entry().cloned()
                                && !entry.is_dir
                            {
                                let _ = STORAGE_COMMANDS.try_send(StorageCommand::InspectFile {
                                    folder,
                                    filename: entry.name,
                                });
                            }
                        }
                        ActiveView::SdInfo => {
                            let _ = STORAGE_COMMANDS.try_send(StorageCommand::MountRefresh);
                        }
                        ActiveView::Menu => {
                            if let Some(action) = dash.select() {
                                match action {
                                    MenuAction::ConfigLedColor
                                    | MenuAction::ConfigLedBrightness => {
                                        let _ = LED_COMMANDS.try_send(LedCommand::Set {
                                            color: dash.led_color,
                                            brightness: dash.led_brightness,
                                        });
                                    }
                                    MenuAction::FilesSubghz => {
                                        let _ = STORAGE_COMMANDS.try_send(
                                            StorageCommand::ListDir {
                                                folder: EtherFolder::SubGhz,
                                                page: 0,
                                            },
                                        );
                                    }
                                    MenuAction::FilesInfrared => {
                                        let _ = STORAGE_COMMANDS.try_send(
                                            StorageCommand::ListDir {
                                                folder: EtherFolder::Infrared,
                                                page: 0,
                                            },
                                        );
                                    }
                                    MenuAction::FilesNfc => {
                                        let _ = STORAGE_COMMANDS.try_send(
                                            StorageCommand::ListDir {
                                                folder: EtherFolder::Nfc,
                                                page: 0,
                                            },
                                        );
                                    }
                                    MenuAction::FilesScripts => {
                                        let _ = STORAGE_COMMANDS.try_send(
                                            StorageCommand::ListDir {
                                                folder: EtherFolder::Scripts,
                                                page: 0,
                                            },
                                        );
                                    }
                                    MenuAction::FilesSdInfo => {
                                        let _ =
                                            STORAGE_COMMANDS.try_send(StorageCommand::MountRefresh);
                                    }
                                    MenuAction::ConfigDeepSleep => {
                                        let _ = INPUT_EVENTS
                                            .try_send(InputEvent::DeepSleepRequested);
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
                    if let ActiveView::FileBrowser(folder) = dash.active_view
                        && dash.dir_page.total_pages() > 1
                    {
                        let next_page = (dash.dir_page.page + 1) % dash.dir_page.total_pages();
                        dash.dir_loading = true;
                        dash.dirty_body = true;
                        let _ = STORAGE_COMMANDS.try_send(StorageCommand::ListDir {
                            folder,
                            page: next_page,
                        });
                    }
                }
                InputEvent::BackShort => {
                    dash.record_input(0, "BACK");
                    dash.sleep_countdown = None;
                    dash.back();
                }
                InputEvent::SleepCountdown(sec) => {
                    dash.sleep_countdown = Some(sec);
                    dash.dirty_status = true;
                }
                InputEvent::DeepSleepRequested => {
                    let _ = LED_COMMANDS.try_send(LedCommand::Set {
                        color: dash.led_color,
                        brightness: LedBrightness::Pct0,
                    });
                    Timer::after(Duration::from_millis(25)).await;
                    display.sleep().await;
                    SLEEP_READY.signal(());
                }
            },
            Either4::Second(bat) => {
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
            Either4::Third(mounted) => {
                dash.sd_mounted = mounted;
                dash.dirty_status = true;
                if matches!(
                    dash.active_view,
                    ActiveView::SdInfo | ActiveView::FileBrowser(_)
                ) {
                    dash.dirty_body = true;
                }
            }
            Either4::Fourth(app_ev) => match app_ev {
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
            },
        }

        dash.render_dirty(&mut display).await;
    }
}

#[cfg(target_arch = "xtensa")]
#[esp_hal_embassy::main]
async fn main(spawner: Spawner) {
    let config = esp_hal::Config::default().with_cpu_clock(CpuClock::max());
    let peripherals = esp_hal::init(config);
    println!("[boot] ether-rs esp32s3 phase2 hal+sd init");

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
        rgb_led_tx,
        rgb_led_pin,
    } = board.rmt;

    hp_spawner
        .spawn(input_task(board.encoder))
        .expect("spawn input_task");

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
