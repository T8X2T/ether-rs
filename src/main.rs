#![cfg_attr(not(test), no_std)]
#![cfg_attr(not(test), no_main)]

#[cfg(all(target_arch = "xtensa", has_board_feature))]
extern crate alloc;

mod boards;
#[cfg(has_board_feature)]
mod hal;
#[cfg(has_board_feature)]
mod modules;
#[cfg(has_board_feature)]
mod storage;
#[cfg(all(target_arch = "xtensa", has_board_feature))]
#[path = "core/mod.rs"]
mod sys;
#[cfg(all(target_arch = "xtensa", has_board_feature))]
mod tasks;
#[cfg(has_board_feature)]
mod ui;

#[cfg(all(target_arch = "xtensa", has_board_feature))]
use {
    crate::{
        boards::board::{
            BOARD_INFO, BoardStartup, RmtChannels, init as init_board, initialize_board,
        },
        modules::{
            ir::rmt_ir::IrTransceiver,
            rf::{cc1101::Cc1101, rmt_subghz::RmtSubGhz},
            script::vm::ScriptVm,
        },
        sys::{
            bus::SLEEP_READY,
            power_ctl::{enter_deep_sleep_rtc, power_cut_immediate},
            staging::{
                DASHBOARD_STATE, DISPLAY_STRIP_BUF, DISPLAY_STRIP_BUF_BYTES, ESP_WIFI_CTRL,
                HP_EXECUTOR, SCRIPT_VM_STAGING,
            },
        },
        tasks::{
            audio::audio_task,
            ble::ble_task,
            ext::ext_task,
            input::input_task,
            ir::ir_task,
            nfc::nfc_task,
            rf::rf_task,
            script::script_task,
            storage::storage_task,
            system::{power_gauge_task, rgb_led_task},
            ui::ui_task,
            usb::usb_hid_task,
            wifi::wifi_task,
        },
        ui::dashboard::DashboardState,
    },
    embassy_executor::Spawner,
    embassy_time::{Duration, Timer},
    esp_backtrace as _,
    esp_hal::{
        clock::CpuClock,
        interrupt::{Priority, software::SoftwareInterruptControl},
        rng::Rng,
        time::Duration as HalDuration,
        timer::timg::{MwdtStage, TimerGroup},
    },
    esp_hal_embassy::InterruptExecutor,
    esp_println::println,
    esp_wifi::EspWifiController,
};

#[cfg(all(target_arch = "xtensa", has_board_feature))]
esp_bootloader_esp_idf::esp_app_desc!();

#[cfg(all(target_arch = "xtensa", has_board_feature))]
#[esp_hal_embassy::main]
async fn main(spawner: Spawner) {
    let config = esp_hal::Config::default().with_cpu_clock(CpuClock::max());
    let startup = init_board(esp_hal::init(config));
    println!("[boot] ether-rs ({})", BOARD_INFO.name);
    let BoardStartup {
        board_resources,
        timg0,
        timg1,
        rng,
        sw_interrupt,
        wifi,
        bt,
        psram,
        lpwr,
    } = startup;

    let timg0 = TimerGroup::new(timg0);
    esp_hal_embassy::init(timg0.timer0);
    let mut wdt0 = timg0.wdt;
    wdt0.set_timeout(MwdtStage::Stage0, HalDuration::from_secs(10));
    wdt0.enable();
    wdt0.feed();

    // 64 KiB in reclaimed .dram2_uninit (dram2_seg is ~72 KiB) + 24 KiB in primary dram_seg = 88 KiB internal DRAM heap
    // (registered first so esp-wifi / DMA allocations stay in internal RAM), followed by external OPI PSRAM.
    esp_alloc::heap_allocator!(#[unsafe(link_section = ".dram2_uninit")] size: 64 * 1024);
    esp_alloc::heap_allocator!(size: 24 * 1024);
    let (_, psram_bytes) = esp_hal::psram::psram_raw_parts(&psram);
    if psram_bytes > 0 {
        esp_alloc::psram_allocator!(psram, esp_hal::psram);
    }
    println!("[boot] PSRAM: {} KiB", psram_bytes / 1024);

    let timg1 = TimerGroup::new(timg1);
    let mut rng = Rng::new(rng);
    crate::modules::wifi::webui::init_auth_token(rng.random());
    crate::modules::wifi::webui::init_default_ap_config([
        rng.random(),
        rng.random(),
        rng.random(),
        rng.random(),
    ]);
    let wifi_net_seed = ((rng.random() as u64) << 32) | (rng.random() as u64);
    let wifi_ctrl: &'static EspWifiController<'static> =
        ESP_WIFI_CTRL.init(esp_wifi::init(timg1.timer0, rng).expect("esp-wifi init"));

    let sw_int = SoftwareInterruptControl::new(sw_interrupt);
    let hp_exec = HP_EXECUTOR.init(InterruptExecutor::new(sw_int.software_interrupt0));
    let hp_spawner = hp_exec.start(Priority::Priority2);

    let board = initialize_board(board_resources).await;

    let RmtChannels {
        rgb_led_tx,
        ir_rx,
        cc1101_rx,
        ir_tx_pin,
        ir_rx_pin,
        ir_grove43_pin,
        ir_grove44_pin,
        rgb_led_pin,
    } = board.rmt;

    let (cc1101_radio, gdo0_pin) = Cc1101::from_board(board.cc1101);
    let rmt_subghz = RmtSubGhz::new(gdo0_pin, cc1101_rx);
    let ir_txrx = IrTransceiver::new(ir_tx_pin, ir_rx_pin, ir_grove43_pin, ir_grove44_pin, ir_rx);

    let _aux_pins = board.aux_pins;
    let mut keep_power = board.power;
    keep_power.latch_on();

    // High-priority preemptive tasks (Priority2 InterruptExecutor)
    if let Err(e) = hp_spawner.spawn(input_task(board.encoder)) {
        println!("[boot] spawn input_task failed: {:?}", e);
        esp_hal::system::software_reset();
    }
    if let Err(e) = hp_spawner.spawn(rf_task(cc1101_radio, rmt_subghz)) {
        println!("[boot] spawn rf_task failed: {:?}", e);
    }

    // Thread-mode cooperative tasks
    if let Err(e) = spawner.spawn(power_gauge_task(board.power_gauge, wdt0)) {
        println!("[boot] spawn power_gauge_task failed: {:?}", e);
        esp_hal::system::software_reset();
    }
    if let Err(e) = spawner.spawn(rgb_led_task(rgb_led_pin, rgb_led_tx)) {
        println!("[boot] spawn rgb_led_task failed: {:?}", e);
    }
    if let Err(e) = spawner.spawn(storage_task(board.sdcard)) {
        println!("[boot] spawn storage_task failed: {:?}", e);
    }
    if let Err(e) = spawner.spawn(ir_task(ir_txrx)) {
        println!("[boot] spawn ir_task failed: {:?}", e);
    }
    if let Err(e) = spawner.spawn(nfc_task(board.pn532)) {
        println!("[boot] spawn nfc_task failed: {:?}", e);
    }
    if let Err(e) = spawner.spawn(wifi_task(wifi_ctrl, wifi, wifi_net_seed)) {
        println!("[boot] spawn wifi_task failed: {:?}", e);
    }
    if let Err(e) = spawner.spawn(ble_task(wifi_ctrl, bt, rng)) {
        println!("[boot] spawn ble_task failed: {:?}", e);
    }
    if let Err(e) = spawner.spawn(usb_hid_task(board.usb)) {
        println!("[boot] spawn usb_hid_task failed: {:?}", e);
    }
    if let Err(e) = spawner.spawn(audio_task(board.audio)) {
        println!("[boot] spawn audio_task failed: {:?}", e);
    }
    if let Err(e) = spawner.spawn(ext_task(board.ext)) {
        println!("[boot] spawn ext_task failed: {:?}", e);
    }
    if let Err(e) = spawner.spawn(script_task(SCRIPT_VM_STAGING.init(ScriptVm::new()))) {
        println!("[boot] spawn script_task failed: {:?}", e);
    }

    let strip_buf = DISPLAY_STRIP_BUF.init([0u8; DISPLAY_STRIP_BUF_BYTES]);
    let dash_state = DASHBOARD_STATE.init(DashboardState::new());
    if let Err(e) = spawner.spawn(ui_task(board.display, strip_buf, dash_state)) {
        println!("[boot] spawn ui_task failed: {:?}", e);
        esp_hal::system::software_reset();
    }

    SLEEP_READY.wait().await;
    keep_power.power_off();
    power_cut_immediate();
    keep_power.wait_for_power_button_release().await;
    Timer::after(Duration::from_millis(50)).await;
    enter_deep_sleep_rtc(lpwr);
}
