#![cfg_attr(not(test), no_std)]
#![cfg_attr(not(test), no_main)]
#![cfg_attr(target_arch = "xtensa", feature(asm_experimental_arch))]

#[cfg(all(target_arch = "xtensa", has_board_feature))]
extern crate alloc;

#[cfg_attr(feature = "board-minimal-esp32s3", allow(dead_code, unused_imports))]
mod boards;
#[cfg_attr(feature = "board-minimal-esp32s3", allow(dead_code, unused_imports))]
#[cfg(has_board_feature)]
mod hal;
#[cfg_attr(feature = "board-minimal-esp32s3", allow(dead_code, unused_imports))]
#[cfg(has_board_feature)]
mod modules;
#[cfg_attr(feature = "board-minimal-esp32s3", allow(dead_code, unused_imports))]
#[cfg(has_board_feature)]
mod storage;
#[cfg(has_board_feature)]
#[path = "core/mod.rs"]
#[cfg_attr(feature = "board-minimal-esp32s3", allow(dead_code, unused_imports))]
mod sys;
#[cfg(all(target_arch = "xtensa", has_board_feature))]
#[cfg_attr(
    feature = "board-minimal-esp32s3",
    allow(dead_code, unused_imports, unused_variables)
)]
mod tasks;
#[cfg_attr(feature = "board-minimal-esp32s3", allow(dead_code, unused_imports))]
#[cfg(has_board_feature)]
mod ui;

#[cfg(all(target_arch = "xtensa", has_board_feature))]
use {
    crate::{
        boards::board::{BOARD_INFO, BoardStartup, init as init_board, initialize_board},
        modules::script::vm::ScriptVm,
        sys::{
            bus::{APP_CORE_RUNNING, SLEEP_READY, ShutdownMode},
            power_ctl::enter_deep_sleep_rtc,
            staging::{
                APP_CORE_EXECUTOR, APP_CORE_STACK, DASHBOARD_STATE, DISPLAY_STRIP_BUF,
                HP_EXECUTOR, SCRIPT_VM_STAGING, init_app_core_stack, init_script_vm,
            },
        },
        tasks::{cli::cli_task, input::input_task, script::script_task, system, ui::ui_task},
        ui::dashboard::DashboardState,
    },
    core::{
        cell::RefCell,
        sync::atomic::Ordering,
    },
    embassy_executor::Spawner,
    embassy_sync::blocking_mutex::{Mutex as BlockingMutex, raw::CriticalSectionRawMutex},
    embassy_time::{Duration, Timer},
    esp_backtrace as _,
    esp_hal::{
        clock::CpuClock,
        interrupt::{Priority, software::SoftwareInterruptControl},
        system::CpuControl,
        timer::timg::TimerGroup,
    },
    esp_hal_embassy::{Executor, InterruptExecutor},
    esp_println::println,
};

#[cfg(all(target_arch = "xtensa", has_board_feature, feature = "has-ir"))]
use crate::modules::ir_rmt::IrTransceiver;
#[cfg(all(target_arch = "xtensa", has_board_feature, feature = "has-cc1101"))]
use crate::modules::{rf::cc1101::Cc1101, subghz_rmt::RmtSubGhz};
#[cfg(all(target_arch = "xtensa", has_board_feature, feature = "has-power-hold"))]
use crate::sys::power_ctl::power_cut_immediate;
#[cfg(all(
    target_arch = "xtensa",
    has_board_feature,
    any(feature = "has-wifi", feature = "has-ble")
))]
use crate::sys::staging::ESP_WIFI_CTRL;
#[cfg(all(target_arch = "xtensa", has_board_feature, feature = "has-audio"))]
use crate::tasks::audio::audio_task;
#[cfg(all(target_arch = "xtensa", has_board_feature, feature = "has-ble"))]
use crate::tasks::ble::ble_task;
#[cfg(all(
    target_arch = "xtensa",
    has_board_feature,
    any(
        feature = "has-nrf24",
        feature = "has-gps",
        feature = "has-grove-sensors"
    )
))]
use crate::tasks::ext::ext_task;
#[cfg(all(target_arch = "xtensa", has_board_feature, feature = "has-ir"))]
use crate::tasks::ir::ir_task;
#[cfg(all(target_arch = "xtensa", has_board_feature, feature = "has-pn532"))]
use crate::tasks::nfc::nfc_task;
#[cfg(all(target_arch = "xtensa", has_board_feature, feature = "has-cc1101"))]
use crate::tasks::rf::rf_task;
#[cfg(all(target_arch = "xtensa", has_board_feature, feature = "has-sd"))]
use crate::tasks::storage::storage_task;
#[cfg(all(target_arch = "xtensa", has_board_feature, feature = "has-usb"))]
use crate::tasks::usb::usb_hid_task;
#[cfg(all(
    target_arch = "xtensa",
    has_board_feature,
    feature = "has-usb",
    feature = "has-sd"
))]
use crate::tasks::usb::dedicated_usb_storage_task;
#[cfg(all(target_arch = "xtensa", has_board_feature, feature = "has-wifi"))]
use crate::tasks::wifi::wifi_task;
#[cfg(all(
    target_arch = "xtensa",
    has_board_feature,
    any(feature = "has-wifi", feature = "has-ble")
))]
use esp_hal::rng::Rng;
#[cfg(all(
    target_arch = "xtensa",
    has_board_feature,
    feature = "has-battery-gauge"
))]
use crate::sys::bus::{POWER_COMMANDS, POWER_OFF_DONE, PowerCommand};
#[cfg(all(
    target_arch = "xtensa",
    has_board_feature,
    feature = "has-battery-gauge"
))]
use esp_hal::time::Duration as HalDuration;
#[cfg(all(
    target_arch = "xtensa",
    has_board_feature,
    feature = "has-battery-gauge"
))]
use esp_hal::timer::timg::MwdtStage;
#[cfg(all(
    target_arch = "xtensa",
    has_board_feature,
    any(feature = "has-wifi", feature = "has-ble")
))]
use esp_wifi::EspWifiController;

#[cfg(all(target_arch = "xtensa", has_board_feature))]
esp_bootloader_esp_idf::esp_app_desc!();

/// Custom halt hook invoked by `esp-backtrace` after printing any Rust panic or Xtensa CPU
/// exception backtrace. Reclaims `USB-Serial/JTAG`, waits 1.5 s so the host serial monitor
/// captures the full trace, and performs a clean software reset so the device never bricks.
#[cfg(all(target_arch = "xtensa", has_board_feature))]
#[unsafe(no_mangle)]
fn custom_halt() -> ! {
    esp_println::println!(
        "\r\n[panic] internal_free={} B - auto-rebooting in 1500ms...",
        esp_alloc::HEAP.free_caps(esp_alloc::MemoryCapability::Internal.into())
    );
    crate::sys::usb_config::restore_usb_serial_jtag_phy();
    esp_hal::delay::Delay::new().delay_millis(1500);
    esp_hal::system::software_reset();
}

#[cfg(all(target_arch = "xtensa", has_board_feature))]
struct Core1Tasks {
    display: crate::boards::board::DisplayDevice,
    strip_buf: &'static mut [u8],
    dash_state: &'static mut DashboardState,
    #[cfg(feature = "has-sd")]
    sdcard: crate::boards::board::SdCardDevice,
    script_vm: &'static mut ScriptVm,
}

// SAFETY: `Core1Tasks` is transferred once at boot into Core 1 (or recovered on Core 0 if
// `start_app_core` fails). `DisplayDevice` and `SdCardDevice` hold `&'static SharedSpiBus`
// (`Mutex<CriticalSectionRawMutex, SpiDmaBus<'static, Async>>`), where `esp_hal::Async` is
// `!Send` only due to `PhantomData<*const ()>`; all SPI2 access is strictly serialized across
// cores by `SPI_TRANSACTION_GATE` and `SPI_BUS` (`CriticalSectionRawMutex` hardware spinlock),
// and all other pins/buffers are exclusively owned by Core 1 tasks.
#[cfg(all(target_arch = "xtensa", has_board_feature))]
unsafe impl Send for Core1Tasks {}

#[cfg(all(target_arch = "xtensa", has_board_feature))]
static CORE1_HANDOFF: BlockingMutex<CriticalSectionRawMutex, RefCell<Option<Core1Tasks>>> =
    BlockingMutex::new(RefCell::new(None));

#[cfg(all(target_arch = "xtensa", has_board_feature))]
fn spawn_core1_tasks(spawner: Spawner, tasks: Core1Tasks) {
    #[cfg(feature = "has-sd")]
    if let Err(e) = spawner.spawn(storage_task(tasks.sdcard)) {
        println!("[boot] spawn storage_task failed: {:?}", e);
    }
    if let Err(e) = spawner.spawn(script_task(tasks.script_vm)) {
        println!("[boot] spawn script_task failed: {:?}", e);
    }
    if let Err(e) = spawner.spawn(ui_task(tasks.display, tasks.strip_buf, tasks.dash_state)) {
        println!("[boot] spawn ui_task failed: {:?}", e);
        esp_hal::system::software_reset();
    }
}

#[cfg(all(target_arch = "xtensa", has_board_feature))]
#[esp_hal_embassy::main]
async fn main(spawner: Spawner) {
    let config = esp_hal::Config::default().with_cpu_clock(CpuClock::max());
    let startup = init_board(esp_hal::init(config));
    // Release any ESP32-S3 RTC pad holds latched on GPIO15/GPIO21 during Deep Sleep before
    // `initialize_board` drives the peripheral rail and AW9364 backlight.
    crate::sys::power_ctl::release_deep_sleep_pin_holds();
    // Ensure internal USB PHY is routed back to hardware USB-Serial/JTAG after any prior USB-OTG session.
    crate::sys::usb_config::restore_usb_serial_jtag_phy();
    println!("[boot] ether-rs ({})", BOARD_INFO.name);
    let BoardStartup {
        board_resources,
        timg0,
        #[cfg(any(feature = "has-wifi", feature = "has-ble"))]
        timg1,
        #[cfg(any(feature = "has-wifi", feature = "has-ble"))]
        rng,
        sw_interrupt,
        #[cfg(feature = "has-wifi")]
        wifi,
        #[cfg(feature = "has-ble")]
        bt,
        psram,
        lpwr,
        sens,
        cpu_ctrl,
        ..
    } = startup;

    let timg0 = TimerGroup::new(timg0);
    esp_hal_embassy::init(timg0.timer0);

    let board = initialize_board(board_resources).await;

    #[cfg(feature = "has-power-hold")]
    let _aux_pins = board.aux_pins;
    #[cfg(feature = "has-power-hold")]
    let mut keep_power = board.power;
    #[cfg(feature = "has-power-hold")]
    keep_power.latch_on();

    // 71 KiB in reclaimed .dram2_uninit (dram2_seg is 73,744 B) + 40 KiB in primary dram_seg =
    // 111 KiB internal DRAM heap (registered first so esp-wifi / DMA / Dedicated MSC stay in
    // internal RAM), followed by external OPI PSRAM. Initialized before the Dedicated USB MSC
    // branch so Dedicated MSC can dynamically allocate 64 KiB batch buffers with 0 B `.bss` cost.
    esp_alloc::heap_allocator!(#[unsafe(link_section = ".dram2_uninit")] size: 71 * 1024);
    esp_alloc::heap_allocator!(size: 40 * 1024);
    let (_, psram_bytes) = esp_hal::psram::psram_raw_parts(&psram);
    if psram_bytes > 0 {
        esp_alloc::psram_allocator!(psram, esp_hal::psram);
    }
    let int_free_boot = esp_alloc::HEAP.free_caps(esp_alloc::MemoryCapability::Internal.into());
    println!(
        "[boot] Heap: internal_free={} KiB, PSRAM={} KiB",
        int_free_boot / 1024,
        psram_bytes / 1024
    );

    let usb_cfg = crate::sys::usb_config::load_from_flash();
    let reset_reason = esp_hal::system::reset_reason();
    let (skip_reg, skip_msc) = crate::sys::usb_config::take_skip_msc_once_with_raw();
    println!(
        "[boot] UsbConfig: msc={} cli={} skip_once={} (reg=0x{:08X} rst={:?})",
        usb_cfg.usb_msc_enabled, usb_cfg.serial_cli_enabled, skip_msc, skip_reg, reset_reason
    );
    #[cfg(all(feature = "has-usb", feature = "has-sd"))]
    if crate::sys::usb_config::should_enter_dedicated_msc(usb_cfg, skip_msc) {
        let strip_buf = crate::sys::staging::init_zeroed_aligned_array(&DISPLAY_STRIP_BUF);
        if let Err(e) = spawner.spawn(dedicated_usb_storage_task(
            board.display,
            strip_buf,
            board.encoder,
            board.sdcard,
            board.usb,
            reset_reason,
            skip_reg,
            skip_msc,
        )) {
            println!("[boot] spawn dedicated_usb_storage_task failed: {:?}", e);
            crate::sys::usb_config::set_skip_msc_once();
            esp_hal::system::software_reset();
        }
        loop {
            core::future::pending::<()>().await;
        }
    }

    #[cfg(feature = "has-battery-gauge")]
    let mut wdt0 = timg0.wdt;
    #[cfg(feature = "has-battery-gauge")]
    wdt0.set_timeout(MwdtStage::Stage0, HalDuration::from_secs(10));
    #[cfg(feature = "has-battery-gauge")]
    wdt0.enable();
    #[cfg(feature = "has-battery-gauge")]
    wdt0.feed();

    #[cfg(any(feature = "has-wifi", feature = "has-ble"))]
    let timg1 = TimerGroup::new(timg1);
    #[cfg(any(feature = "has-wifi", feature = "has-ble"))]
    let mut rng = Rng::new(rng);
    #[cfg(feature = "has-wifi")]
    crate::modules::wifi::webui::init_auth_token(rng.random());
    #[cfg(feature = "has-wifi")]
    crate::modules::wifi::webui::init_default_ap_config([
        rng.random(),
        rng.random(),
        rng.random(),
        rng.random(),
    ]);
    #[cfg(feature = "has-wifi")]
    let wifi_net_seed = ((rng.random() as u64) << 32) | (rng.random() as u64);
    #[cfg(any(feature = "has-wifi", feature = "has-ble"))]
    let wifi_ctrl: &'static EspWifiController<'static> =
        ESP_WIFI_CTRL.init(esp_wifi::init(timg1.timer0, rng).expect("esp-wifi init"));
    #[cfg(any(feature = "has-wifi", feature = "has-ble"))]
    println!(
        "[boot] esp-wifi init ok (internal_free={} B)",
        esp_alloc::HEAP.free_caps(esp_alloc::MemoryCapability::Internal.into())
    );

    let sw_int = SoftwareInterruptControl::new(sw_interrupt);
    let hp_exec = HP_EXECUTOR.init(InterruptExecutor::new(sw_int.software_interrupt0));
    let hp_spawner = hp_exec.start(Priority::Priority2);

    #[cfg(any(feature = "has-led", feature = "has-ir", feature = "has-cc1101"))]
    let crate::boards::board::RmtChannels {
        #[cfg(any(feature = "has-led", feature = "has-cc1101"))]
        shared_tx,
        #[cfg(feature = "has-ir")]
        ir_rx,
        #[cfg(feature = "has-cc1101")]
        cc1101_rx,
        #[cfg(feature = "has-ir")]
        ir_tx_pin,
        #[cfg(feature = "has-ir")]
        ir_rx_pin,
        #[cfg(feature = "has-ir")]
        ir_grove43_pin,
        #[cfg(feature = "has-ir")]
        ir_grove44_pin,
        #[cfg(feature = "has-led")]
        rgb_led_pin,
        ..
    } = board.rmt;

    #[cfg(feature = "has-cc1101")]
    let (cc1101_radio, gdo0_pin) = Cc1101::from_board(board.cc1101);
    #[cfg(all(feature = "has-cc1101", feature = "has-led"))]
    let rmt_subghz = RmtSubGhz::new(gdo0_pin, cc1101_rx);
    #[cfg(all(feature = "has-cc1101", not(feature = "has-led")))]
    let rmt_subghz = RmtSubGhz::new(gdo0_pin, cc1101_rx, shared_tx);
    #[cfg(feature = "has-ir")]
    let ir_txrx = IrTransceiver::new(ir_tx_pin, ir_rx_pin, ir_grove43_pin, ir_grove44_pin, ir_rx);

    // High-priority preemptive tasks (Priority2 InterruptExecutor)
    if let Err(e) = hp_spawner.spawn(input_task(board.encoder)) {
        println!("[boot] spawn input_task failed: {:?}", e);
        esp_hal::system::software_reset();
    }
    #[cfg(feature = "has-cc1101")]
    if let Err(e) = hp_spawner.spawn(rf_task(cc1101_radio, rmt_subghz)) {
        println!("[boot] spawn rf_task failed: {:?}", e);
    }

    let soc_temp = system::SocTempSensor::new(sens);

    // Thread-mode cooperative tasks
    #[cfg(feature = "has-battery-gauge")]
    if let Err(e) = spawner.spawn(system::power_gauge_task(board.power_gauge, wdt0, soc_temp)) {
        println!("[boot] spawn power_gauge_task failed: {:?}", e);
        esp_hal::system::software_reset();
    }
    #[cfg(not(feature = "has-battery-gauge"))]
    if let Err(e) = spawner.spawn(system::soc_temp_task(soc_temp)) {
        println!("[boot] spawn soc_temp_task failed: {:?}", e);
    }
    #[cfg(feature = "has-led")]
    if let Err(e) = spawner.spawn(system::rgb_led_task(rgb_led_pin, shared_tx)) {
        println!("[boot] spawn rgb_led_task failed: {:?}", e);
    }
    #[cfg(feature = "has-ir")]
    if let Err(e) = spawner.spawn(ir_task(ir_txrx)) {
        println!("[boot] spawn ir_task failed: {:?}", e);
    }
    #[cfg(feature = "has-pn532")]
    if let Err(e) = spawner.spawn(nfc_task(board.pn532)) {
        println!("[boot] spawn nfc_task failed: {:?}", e);
    }
    #[cfg(feature = "has-wifi")]
    if let Err(e) = spawner.spawn(wifi_task(wifi_ctrl, wifi, wifi_net_seed)) {
        println!("[boot] spawn wifi_task failed: {:?}", e);
    }
    #[cfg(feature = "has-ble")]
    if let Err(e) = spawner.spawn(ble_task(wifi_ctrl, bt, rng)) {
        println!("[boot] spawn ble_task failed: {:?}", e);
    }
    #[cfg(feature = "has-usb")]
    if let Err(e) = spawner.spawn(usb_hid_task(board.usb)) {
        println!("[boot] spawn usb_hid_task failed: {:?}", e);
    }
    #[cfg(feature = "has-audio")]
    if let Err(e) = spawner.spawn(audio_task(board.audio)) {
        println!("[boot] spawn audio_task failed: {:?}", e);
    }
    #[cfg(any(
        feature = "has-nrf24",
        feature = "has-gps",
        feature = "has-grove-sensors"
    ))]
    if let Err(e) = spawner.spawn(ext_task(board.ext)) {
        println!("[boot] spawn ext_task failed: {:?}", e);
    }
    if usb_cfg.serial_cli_enabled {
        // SAFETY: `USB_DEVICE` (USB-Serial/JTAG) is not moved into `BoardStartup` and is owned
        // exclusively by `cli_task` for the lifetime of Main Menu mode.
        let usb_device = unsafe { esp_hal::peripherals::USB_DEVICE::steal() };
        if let Err(e) = spawner.spawn(cli_task(usb_device)) {
            println!("[boot] spawn cli_task failed: {:?}", e);
        }
    }

    // Offload UI, Storage, and Script tasks to Core 1 (APP_CPU) with Core 0 fallback.
    let strip_buf = crate::sys::staging::init_zeroed_aligned_array(&DISPLAY_STRIP_BUF);
    let dash_state = DASHBOARD_STATE
        .take()
        .expect("DASHBOARD_STATE already taken");
    dash_state.init_defaults();
    let script_vm = init_script_vm(&SCRIPT_VM_STAGING);
    CORE1_HANDOFF.lock(|cell| {
        *cell.borrow_mut() = Some(Core1Tasks {
            display: board.display,
            strip_buf,
            dash_state,
            #[cfg(feature = "has-sd")]
            sdcard: board.sdcard,
            script_vm,
        });
    });

    let mut cpu_control = CpuControl::new(cpu_ctrl);
    let app_core_stack = init_app_core_stack(&APP_CORE_STACK);
    let app_core_guard = match cpu_control.start_app_core(app_core_stack, || {
        APP_CORE_RUNNING.store(true, Ordering::Release);
        let exec = APP_CORE_EXECUTOR.init(Executor::new());
        exec.run(|core1_spawner| {
            if let Some(tasks) = CORE1_HANDOFF.lock(|cell| cell.borrow_mut().take()) {
                spawn_core1_tasks(core1_spawner, tasks);
            }
        });
    }) {
        Ok(guard) => {
            println!("[boot] Core 1 (APP_CPU) started: ui, storage, script");
            Some(guard)
        }
        Err(e) => {
            println!(
                "[boot] Core 1 start failed ({:?}); falling back to Core 0",
                e
            );
            if let Some(tasks) = CORE1_HANDOFF.lock(|cell| cell.borrow_mut().take()) {
                spawn_core1_tasks(spawner, tasks);
            }
            None
        }
    };

    let shutdown_mode = SLEEP_READY.wait().await;
    // Allow Core 1's executor to finish returning `ui_task` to `Pending` and enter WFI
    // with no critical-section spinlocks held before stalling APP_CPU.
    Timer::after(Duration::from_millis(20)).await;
    drop(app_core_guard);
    APP_CORE_RUNNING.store(false, Ordering::Release);

    if shutdown_mode == ShutdownMode::PowerOff {
        println!("[power] Full power off: disabling BQ25896 BATFET & peripheral rail...");
        // Send BQ25896 ship-mode command BEFORE cutting GPIO15 so I2C0 peripherals cannot clamp
        // SDA/SCL through unpowered ESD diodes during the PMIC I2C write.
        #[cfg(feature = "has-battery-gauge")]
        {
            POWER_OFF_DONE.reset();
            if POWER_COMMANDS.try_send(PowerCommand::EnterShipMode).is_ok() {
                let _ = embassy_time::with_timeout(
                    Duration::from_millis(1500),
                    POWER_OFF_DONE.wait(),
                )
                .await;
            }
        }
        #[cfg(feature = "has-power-hold")]
        keep_power.power_off();
        #[cfg(feature = "has-power-hold")]
        power_cut_immediate();
        // On battery power, BQ25896 BATFET_DIS cuts VSYS immediately. Wait briefly before
        // assuming USB VBUS is keeping the SoC alive and falling back to Deep Sleep cleanly.
        Timer::after(Duration::from_millis(120)).await;
        println!("[power] USB VBUS present; falling back to Deep Sleep (wake: Back/GPIO6)");
    } else {
        println!("[power] Entering ESP32-S3 Deep Sleep (wake: Back/GPIO6)...");
        #[cfg(feature = "has-power-hold")]
        keep_power.power_off();
        #[cfg(feature = "has-power-hold")]
        power_cut_immediate();
    }

    #[cfg(feature = "has-power-hold")]
    keep_power.wait_for_power_button_release().await;
    Timer::after(Duration::from_millis(50)).await;
    enter_deep_sleep_rtc(lpwr);
}
