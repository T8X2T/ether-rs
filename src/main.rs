#![cfg_attr(not(test), no_std)]
#![cfg_attr(not(test), no_main)]

#[cfg(target_arch = "xtensa")]
extern crate alloc;

mod boards;
#[cfg(target_arch = "xtensa")]
#[path = "core/mod.rs"]
mod sys;
mod hal;
mod modules;
mod storage;
#[cfg(target_arch = "xtensa")]
mod tasks;
mod ui;

#[cfg(target_arch = "xtensa")]
use {
    crate::{
        boards::active::{BOARD_NAME, BoardResources, RmtChannels, init_board},
        sys::{
            bus::SLEEP_READY,
            power_ctl::{enter_deep_sleep_rtc, power_cut_immediate},
            staging::{
                DASHBOARD_STATE, DISPLAY_STRIP_BUF, ESP_WIFI_CTRL, HP_EXECUTOR, SCRIPT_VM_STAGING,
            },
        },
        hal::display::STRIP_BUF_BYTES,
        modules::{
            ir::rmt_ir::IrTransceiver,
            rf::{cc1101::Cc1101, rmt_subghz::RmtSubGhz},
            script::vm::ScriptVm,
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

#[cfg(target_arch = "xtensa")]
esp_bootloader_esp_idf::esp_app_desc!();

#[cfg(target_arch = "xtensa")]
#[esp_hal_embassy::main]
async fn main(spawner: Spawner) {
    let config = esp_hal::Config::default().with_cpu_clock(CpuClock::max());
    let peripherals = esp_hal::init(config);
    println!("[boot] ether-rs ({})", BOARD_NAME);

    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_hal_embassy::init(timg0.timer0);
    let mut wdt0 = timg0.wdt;
    wdt0.set_timeout(MwdtStage::Stage0, HalDuration::from_secs(10));
    wdt0.enable();
    wdt0.feed();

    // 64 KiB in reclaimed .dram2_uninit (dram2_seg is ~72 KiB) + 24 KiB in primary dram_seg = 88 KiB internal DRAM heap
    // (registered first so esp-wifi / DMA allocations stay in internal RAM), followed by external OPI PSRAM.
    esp_alloc::heap_allocator!(#[unsafe(link_section = ".dram2_uninit")] size: 64 * 1024);
    esp_alloc::heap_allocator!(size: 24 * 1024);
    let (_, psram_bytes) = esp_hal::psram::psram_raw_parts(&peripherals.PSRAM);
    if psram_bytes > 0 {
        esp_alloc::psram_allocator!(peripherals.PSRAM, esp_hal::psram);
    }
    println!("[boot] PSRAM: {} KiB", psram_bytes / 1024);

    let timg1 = TimerGroup::new(peripherals.TIMG1);
    let mut rng = Rng::new(peripherals.RNG);
    crate::modules::wifi::webui::init_auth_token(rng.random());
    let wifi_net_seed = ((rng.random() as u64) << 32) | (rng.random() as u64);
    let wifi_ctrl: &'static EspWifiController<'static> =
        ESP_WIFI_CTRL.init(esp_wifi::init(timg1.timer0, rng).expect("esp-wifi init"));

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
        i2s0: peripherals.I2S0,
        dma_ch1: peripherals.DMA_CH1,
        i2s_bclk: peripherals.GPIO46,
        i2s_ws_tft_rst: peripherals.GPIO40,
        i2s_dout: peripherals.GPIO7,
        i2s_mclk_mic_clk: peripherals.GPIO39,
        pdm_mic_data: peripherals.GPIO42,
        uart1: peripherals.UART1,
    })
    .await;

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

    // High-priority preemptive tasks (Priority2 InterruptExecutor)
    hp_spawner
        .spawn(input_task(board.encoder))
        .expect("spawn input_task");
    hp_spawner
        .spawn(rf_task(cc1101_radio, rmt_subghz))
        .expect("spawn rf_task");

    // Thread-mode cooperative tasks
    spawner
        .spawn(power_gauge_task(board.power_gauge, wdt0))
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
        .spawn(wifi_task(wifi_ctrl, peripherals.WIFI, wifi_net_seed))
        .expect("spawn wifi_task");
    spawner
        .spawn(ble_task(wifi_ctrl, peripherals.BT, rng))
        .expect("spawn ble_task");
    spawner
        .spawn(usb_hid_task(board.usb))
        .expect("spawn usb_hid_task");
    spawner
        .spawn(audio_task(board.audio))
        .expect("spawn audio_task");
    spawner
        .spawn(ext_task(board.ext))
        .expect("spawn ext_task");
    spawner
        .spawn(script_task(SCRIPT_VM_STAGING.init(ScriptVm::new())))
        .expect("spawn script_task");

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
    {
        let mut bk = esp_hal::gpio::Input::new(
            unsafe { esp_hal::peripherals::GPIO6::steal() },
            esp_hal::gpio::InputConfig::default().with_pull(esp_hal::gpio::Pull::Up),
        );
        if bk.is_low() {
            bk.wait_for_high().await;
        }
    }
    Timer::after(Duration::from_millis(50)).await;
    enter_deep_sleep_rtc(peripherals.LPWR);
}
