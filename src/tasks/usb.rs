//! Composite USB OTG FS task: HID (Keyboard + Mouse + Consumer Control) & USB Mass Storage (MSC).

#[cfg(feature = "has-sd")]
use crate::{
    boards::board::{
        DisplayDevice, DisplayDriver, EncoderInputs, SCREEN_HEIGHT, STRIP_HEIGHT, SdCardDevice,
    },
    hal::{
        bus::{SPI_TRANSACTION_GATE, set_spi_freq_khz},
        display::DisplayBrightness,
    },
    modules::usb::msc::{
        MSC_BATCH_BLOCKS, msc_io_error_count, reset_usb_msc_state, wait_usb_msc_configured,
    },
    modules::usb_hid::{UsbMscOnlyDevice, init_usb_msc_only},
    storage::sd_spi::EspSdCard,
};
use crate::{
    hal::{board::UsbOtgResources, led::Rgb},
    modules::usb::ducky::{
        DuckyEvent, DuckyParser, HidConsumerReport, HidMouseReport, RELEASE_REPORT,
        keyboard_report_to_wire,
    },
    modules::usb_hid::{UsbCompositeDevice, init_usb_composite},
    sys::bus::{
        APP_EVENTS, AppEvent, DUCKY_ABORT, DUCKY_STREAM, DuckyStreamMsg, LED_COMMANDS, LedCommand,
        STORAGE_COMMANDS, StorageCommand, UI_FIRST_FRAME_USB, USB_COMMANDS, USB_JIGGLER_ACTIVE,
        USB_MSC_ACTIVE, USB_MSC_READ_SECTORS, USB_MSC_WRITE_SECTORS, UsbCommand, active_keymap,
        set_active_keymap,
    },
};
#[cfg(feature = "has-sd")]
use core::fmt::Write as _;
use core::sync::atomic::Ordering;
use embassy_futures::{
    join::join3,
    select::{Either, select},
};
#[cfg(feature = "has-sd")]
use embassy_time::Instant;
use embassy_time::{Duration, Timer};
use embassy_usb::class::hid::HidWriter;
use embassy_usb::driver::EndpointError;
#[cfg(feature = "has-sd")]
use embedded_graphics::{
    mono_font::{
        MonoTextStyle,
        ascii::{FONT_6X10, FONT_9X15_BOLD},
    },
    pixelcolor::Rgb565,
    prelude::*,
    primitives::{PrimitiveStyle, PrimitiveStyleBuilder, Rectangle, RoundedRectangle},
    text::Text,
};
use esp_hal::otg_fs::asynch::Driver as OtgDriver;
#[cfg(feature = "has-sd")]
use heapless::String;
use heapless::Vec;
#[cfg(feature = "has-sd")]
use static_cell::StaticCell;

/// Stable SD SPI clock for Boot-Time USB Storage Mode (16 MHz on T-Embed shared SPI2 bus).
#[cfg(feature = "has-sd")]
pub const DEDICATED_MSC_SD_KHZ: u32 = 16_000;

#[cfg(feature = "has-sd")]
static MSC_BATCH_BUF: StaticCell<[[u8; 512]; MSC_BATCH_BLOCKS]> = StaticCell::new();

#[cfg(feature = "has-sd")]
async fn draw_usb_storage_screen(
    display: &mut DisplayDriver,
    connected: bool,
    selftest_line: &str,
    io_errs: u32,
) {
    let bg = Rgb565::new(2, 4, 6);
    let body_fill = Rgb565::new(6, 12, 16);
    let border = Rgb565::new(0, 48, 28);
    let tip_color = if connected {
        Rgb565::new(0, 56, 8) // GREEN when configured by host PC
    } else {
        Rgb565::new(28, 6, 4) // RED when disconnected
    };
    let text_pri = MonoTextStyle::new(&FONT_9X15_BOLD, Rgb565::WHITE);
    let text_sub = MonoTextStyle::new(&FONT_6X10, tip_color);
    let text_dim = MonoTextStyle::new(&FONT_6X10, Rgb565::new(18, 40, 22));
    let text_err = MonoTextStyle::new(&FONT_6X10, Rgb565::new(28, 12, 6));
    let text_exit = MonoTextStyle::new(&FONT_6X10, Rgb565::BLACK);

    let mut err_label: String<24> = String::new();
    if io_errs > 0 {
        let _ = write!(err_label, "IO ERR: {}", io_errs);
    }

    let mut y = 0u16;
    while y < SCREEN_HEIGHT {
        display.begin_strip(y, bg);

        // Top bar: EXIT indicator + title
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(Point::new(8, 6), Size::new(54, 20)),
            Size::new(4, 4),
        )
        .into_styled(PrimitiveStyle::with_fill(Rgb565::new(28, 36, 4)))
        .draw(display);
        let _ = Text::new("EXIT", Point::new(22, 19), text_exit).draw(display);
        let _ = Text::new("USB STORAGE", Point::new(104, 20), text_pri).draw(display);

        // Center: USB Flash Drive body
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(Point::new(92, 48), Size::new(104, 54)),
            Size::new(8, 8),
        )
        .into_styled(
            PrimitiveStyleBuilder::new()
                .fill_color(body_fill)
                .stroke_color(border)
                .stroke_width(2)
                .build(),
        )
        .draw(display);
        let _ = Rectangle::new(Point::new(108, 69), Size::new(52, 12))
            .into_styled(PrimitiveStyle::with_fill(border))
            .draw(display);

        // USB Flash Drive connector tip (RED = disconnected, GREEN = connected)
        let _ = Rectangle::new(Point::new(196, 58), Size::new(34, 34))
            .into_styled(PrimitiveStyle::with_fill(tip_color))
            .draw(display);
        let _ = Rectangle::new(Point::new(208, 65), Size::new(12, 6))
            .into_styled(PrimitiveStyle::with_fill(bg))
            .draw(display);
        let _ = Rectangle::new(Point::new(208, 79), Size::new(12, 6))
            .into_styled(PrimitiveStyle::with_fill(bg))
            .draw(display);

        // Connection status line
        let (status, status_x) = if connected {
            ("CONNECTED  (BACK/OK TO EXIT)", 74)
        } else {
            ("DISCONNECTED  (BACK/OK TO EXIT)", 65)
        };
        let _ = Text::new(status, Point::new(status_x, 128), text_sub).draw(display);

        // Bottom: static one-time pre-USB SD self-test result (+ optional error count)
        let _ = Text::new(selftest_line, Point::new(10, 154), text_dim).draw(display);
        if !err_label.is_empty() {
            let _ = Text::new(&err_label, Point::new(236, 154), text_err).draw(display);
        }

        let _ = display.flush_strip().await;
        y += STRIP_HEIGHT;
    }
}

/// Dedicated, maximum-speed Boot-Time USB Storage Mode.
///
/// Runs ONLY Display (zero periodic redraws), Exit button watcher, direct multi-block
/// (`CMD17`/`CMD18`/`CMD24`/`CMD25`) SPI SD access, and pure single-interface USB-OTG MSC.
/// Pressing Back or Encoder click cleanly disconnects USB-OTG D+, restores hardware
/// USB-Serial/JTAG PHY routing, deselects SPI2 CS pins, sets `SKIP_MSC_ONCE` in RTC memory,
/// and triggers a clean system reset back into the Main Menu.
#[cfg(feature = "has-sd")]
pub async fn run_dedicated_usb_storage_mode(
    display_dev: DisplayDevice,
    strip_buf: &'static mut [u8],
    mut enc: EncoderInputs,
    sd_dev: SdCardDevice,
    usb_res: UsbOtgResources,
    reset_reason: Option<esp_hal::rtc_cntl::SocResetReason>,
    skip_reg: u32,
    skip_once: bool,
) -> ! {
    let mut display = DisplayDriver::new(display_dev, strip_buf);
    display.init().await;

    // Initialize SD card via pure-async continuous-CS driver (400 kHz -> 16 MHz).
    let fallback_khz = sd_dev.spi_profile.data_khz;
    let mut sd = EspSdCard::new(sd_dev, DEDICATED_MSC_SD_KHZ);
    let mut init_res = sd.init_and_query_blocks().await;
    if init_res.is_err() && fallback_khz != DEDICATED_MSC_SD_KHZ {
        sd.set_data_khz(fallback_khz);
        init_res = sd.init_and_query_blocks().await;
    }

    let batch_buf = MSC_BATCH_BUF.init([[0u8; 512]; MSC_BATCH_BLOCKS]);

    // One-time Pre-USB SD self-test (64 sequential sectors = 32 KiB + MBR 0x55AA verification)
    let mut selftest_line: String<48> = String::new();
    let mut err_detail: String<32> = String::new();
    let mut initial_blocks: u32 = 0;
    let mut sd_ok = false;
    let mut elapsed_ms: u64 = 0;
    let mut mbr_ok = false;

    match init_res {
        Ok(blocks) if blocks > 0 => {
            initial_blocks = blocks;
            let t0 = Instant::now();
            let test_sectors = blocks.min(64);
            let mut lba = 0u32;
            let mut read_err = None;
            while lba < test_sectors {
                let chunk = ((test_sectors - lba) as usize).min(MSC_BATCH_BLOCKS);
                if let Err(e) = sd.read_blocks(lba, &mut batch_buf[..chunk]).await {
                    read_err = Some(e);
                    break;
                }
                if lba == 0 {
                    mbr_ok = batch_buf[0][510] == 0x55 && batch_buf[0][511] == 0xAA;
                }
                lba += chunk as u32;
            }
            elapsed_ms = t0.elapsed().as_millis();
            match read_err {
                None => {
                    sd_ok = true;
                    let _ = write!(err_detail, "none");
                    let _ = write!(
                        selftest_line,
                        "SD {}MHz 32K={}ms MBR:{}",
                        sd.data_khz() / 1000,
                        elapsed_ms,
                        if mbr_ok { "OK" } else { "NO" }
                    );
                }
                Some(e) => {
                    let _ = write!(err_detail, "Read({:?})", e);
                    let _ = write!(selftest_line, "SD ERR: Read({:?})", e);
                }
            }
        }
        Ok(_) => {
            let _ = write!(err_detail, "ZeroBlocks");
            let _ = write!(selftest_line, "SD ERR: ZeroBlocks");
        }
        Err(e) => {
            let _ = write!(err_detail, "Init({:?})", e);
            let _ = write!(selftest_line, "SD ERR: Init({:?})", e);
        }
    }

    draw_usb_storage_screen(&mut display, false, &selftest_line, 0).await;
    display.set_brightness(DisplayBrightness::Pct80);

    // Restore SD clock after initial display draw so USB-MSC starts with zero clock switch overhead.
    {
        let _gate = SPI_TRANSACTION_GATE.lock().await;
        let _ = set_spi_freq_khz(sd.spi_bus(), sd.data_khz()).await;
    }

    USB_MSC_READ_SECTORS.store(0, Ordering::Relaxed);
    USB_MSC_WRITE_SECTORS.store(0, Ordering::Relaxed);
    USB_MSC_ACTIVE.store(true, Ordering::Release);
    reset_usb_msc_state();

    // Mandatory pre-OTG serial boot diagnostics (printed while hardware USB-Serial/JTAG is still active).
    esp_println::println!(
        "[msc-boot] rst={:?} skip_reg=0x{:08X} skip_once={}",
        reset_reason,
        skip_reg,
        skip_once
    );
    esp_println::println!(
        "[msc-boot] sd_ok={} blocks={} 32k_ms={} mbr={} err={}",
        sd_ok,
        initial_blocks,
        elapsed_ms,
        if mbr_ok { "ok" } else { "err" },
        err_detail.as_str()
    );
    Timer::after(Duration::from_millis(60)).await;

    // Ensure any held button on power-on is released before arming EXIT.
    if enc.key.is_low() {
        enc.key.wait_for_high().await;
    }
    if enc.back.is_low() {
        enc.back.wait_for_high().await;
    }

    let UsbMscOnlyDevice {
        mut device,
        mut msc,
    } = init_usb_msc_only(usb_res);
    msc.set_initial_blocks(initial_blocks);

    let exit_fut = async {
        loop {
            if !enc.back.is_low() && !enc.key.is_low() {
                let _ = select(enc.back.wait_for_low(), enc.key.wait_for_low()).await;
            }
            Timer::after(Duration::from_millis(25)).await;
            if enc.back.is_low() || enc.key.is_low() {
                break;
            }
        }
    };

    let spi_bus = sd.spi_bus();
    let active_data_khz = sd.data_khz();
    {
        // Zero-interference UI watcher: redraws ONLY on actual USB connect/disconnect transitions.
        let ui_watcher = async {
            let mut last_connected = false;
            loop {
                let connected = wait_usb_msc_configured().await;
                if connected != last_connected {
                    last_connected = connected;
                    draw_usb_storage_screen(
                        &mut display,
                        connected,
                        &selftest_line,
                        msc_io_error_count(),
                    )
                    .await;
                    let _gate = SPI_TRANSACTION_GATE.lock().await;
                    let _ = set_spi_freq_khz(spi_bus, active_data_khz).await;
                }
            }
        };

        let usb_work = join3(
            device.run(),
            msc.run_direct(&mut sd, batch_buf),
            ui_watcher,
        );
        let _ = select(usb_work, exit_fut).await;
    }

    // Bulletproof EXIT teardown (strict order prevents clock-gated USB0 AHB hang):
    // 1. Persist one-shot SKIP_MSC_ONCE in RTC LPWR::store7 FIRST so even any fault still boots Main Menu.
    crate::sys::usb_config::set_skip_msc_once();
    USB_MSC_ACTIVE.store(false, Ordering::Release);

    // 2. Soft-disconnect D+ pull-up WHILE USB0 peripheral clock is still enabled (BEFORE drop(device)!).
    crate::sys::usb_config::soft_disconnect_usb_otg();
    Timer::after(Duration::from_millis(40)).await;
    drop(msc);
    drop(device);

    // 3. Restore internal USB PHY routing back to hardware USB-Serial/JTAG (safe after USB0 is dropped).
    crate::sys::usb_config::restore_usb_serial_jtag_phy();

    // 4. Turn off backlight and force SD_CS HIGH (pure GPIO write, zero async DMA hang risk), then reset.
    display.set_backlight_off();
    sd.force_cs_high();
    Timer::after(Duration::from_millis(40)).await;
    esp_hal::system::software_reset();
}

enum HidWriteError {
    Endpoint(EndpointError),
    Timeout,
}

async fn write_hid_wire<'d>(
    writer: &mut HidWriter<'d, OtgDriver<'d>, 16>,
    wire: &[u8],
) -> Result<(), HidWriteError> {
    let io = async {
        writer.ready().await;
        writer.write(wire).await
    };
    match embassy_time::with_timeout(Duration::from_millis(250), io).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(err)) => Err(HidWriteError::Endpoint(err)),
        Err(_) => Err(HidWriteError::Timeout),
    }
}

fn log_hid_write_error(error: HidWriteError) {
    match error {
        HidWriteError::Endpoint(err) => {
            esp_println::println!("[usb] HID endpoint write failed: {:?}", err);
        }
        HidWriteError::Timeout => esp_println::println!("[usb] HID write timed out"),
    }
}

async fn release_hid_reports<'d>(writer: &mut HidWriter<'d, OtgDriver<'d>, 16>) {
    let rel_kb = keyboard_report_to_wire(&RELEASE_REPORT);
    for result in [
        write_hid_wire(writer, &rel_kb).await,
        write_hid_wire(writer, &HidMouseReport::RELEASE.to_wire()).await,
        write_hid_wire(writer, &HidConsumerReport::RELEASE.to_wire()).await,
    ] {
        if let Err(error) = result {
            log_hid_write_error(error);
        }
    }
}

async fn send_hid_report_or_abort<'d>(
    writer: &mut HidWriter<'d, OtgDriver<'d>, 16>,
    wire: &[u8],
    reports_sent: &mut u32,
) -> bool {
    match select(write_hid_wire(writer, wire), USB_COMMANDS.receive()).await {
        Either::First(Ok(())) => {
            *reports_sent = reports_sent.saturating_add(1);
            Timer::after(Duration::from_millis(5)).await;
            false
        }
        Either::First(Err(error)) => {
            log_hid_write_error(error);
            true
        }
        Either::Second(cmd) => {
            if !matches!(cmd, UsbCommand::Abort) {
                let _ = USB_COMMANDS.try_send(cmd);
            }
            true
        }
    }
}

async fn send_ducky_event<'d>(
    writer: &mut HidWriter<'d, OtgDriver<'d>, 16>,
    ev: DuckyEvent,
    reports_sent: &mut u32,
) -> bool {
    match ev {
        DuckyEvent::Report(rep) => {
            let wire = keyboard_report_to_wire(&rep);
            send_hid_report_or_abort(writer, &wire, reports_sent).await
        }
        DuckyEvent::Mouse(rep) => {
            let wire = rep.to_wire();
            send_hid_report_or_abort(writer, &wire, reports_sent).await
        }
        DuckyEvent::Consumer(rep) => {
            let wire = rep.to_wire();
            send_hid_report_or_abort(writer, &wire, reports_sent).await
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

#[embassy_executor::task]
pub async fn usb_hid_task(usb_res: UsbOtgResources) {
    UI_FIRST_FRAME_USB.wait().await;

    let first_cmd = loop {
        match USB_COMMANDS.receive().await {
            UsbCommand::Abort | UsbCommand::StopJiggler | UsbCommand::StopMsc => continue,
            UsbCommand::SetKeymap(km) => {
                set_active_keymap(km);
                continue;
            }
            cmd => break cmd,
        }
    };

    let UsbCompositeDevice {
        mut device,
        mut hid_writer,
        mut msc,
    } = init_usb_composite(usb_res);

    let hid_fut = async move {
        // Give host OS time to enumerate and bind the Composite HID + MSC drivers.
        let _ = embassy_time::with_timeout(Duration::from_millis(2500), hid_writer.ready()).await;
        Timer::after(Duration::from_millis(150)).await;

        let mut pending = Some(first_cmd);
        let mut jiggler_dir: i8 = 1;

        loop {
            let cmd = match pending.take() {
                Some(c) => c,
                None => {
                    if USB_JIGGLER_ACTIVE.load(Ordering::Acquire) {
                        match select(USB_COMMANDS.receive(), Timer::after(Duration::from_secs(4)))
                            .await
                        {
                            Either::First(c) => c,
                            Either::Second(()) => {
                                let rep = HidMouseReport {
                                    buttons: 0,
                                    x: jiggler_dir * 4,
                                    y: 0,
                                    wheel: 0,
                                };
                                jiggler_dir = -jiggler_dir;
                                if let Err(error) =
                                    write_hid_wire(&mut hid_writer, &rep.to_wire()).await
                                {
                                    log_hid_write_error(error);
                                    USB_JIGGLER_ACTIVE.store(false, Ordering::Release);
                                    release_hid_reports(&mut hid_writer).await;
                                    let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                                }
                                continue;
                            }
                        }
                    } else {
                        USB_COMMANDS.receive().await
                    }
                }
            };

            match cmd {
                UsbCommand::Abort => {
                    DUCKY_ABORT.signal(());
                    while DUCKY_STREAM.try_receive().is_ok() {}
                    USB_JIGGLER_ACTIVE.store(false, Ordering::Release);
                    if USB_MSC_ACTIVE.swap(false, Ordering::AcqRel) {
                        let _ = STORAGE_COMMANDS.try_send(StorageCommand::MountRefresh);
                        let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                    }
                    continue;
                }
                UsbCommand::SetKeymap(km) => {
                    set_active_keymap(km);
                    continue;
                }
                UsbCommand::SendMouse(rep) => {
                    if let Err(error) = write_hid_wire(&mut hid_writer, &rep.to_wire()).await {
                        log_hid_write_error(error);
                        release_hid_reports(&mut hid_writer).await;
                        continue;
                    }
                    if rep.buttons != 0 {
                        Timer::after(Duration::from_millis(25)).await;
                        if let Err(error) =
                            write_hid_wire(&mut hid_writer, &HidMouseReport::RELEASE.to_wire())
                                .await
                        {
                            log_hid_write_error(error);
                            release_hid_reports(&mut hid_writer).await;
                        }
                    }
                    continue;
                }
                UsbCommand::SendConsumer(rep) => {
                    if let Err(error) = write_hid_wire(&mut hid_writer, &rep.to_wire()).await {
                        log_hid_write_error(error);
                        release_hid_reports(&mut hid_writer).await;
                        continue;
                    }
                    if rep.usage != 0 {
                        Timer::after(Duration::from_millis(25)).await;
                        if let Err(error) =
                            write_hid_wire(&mut hid_writer, &HidConsumerReport::RELEASE.to_wire())
                                .await
                        {
                            log_hid_write_error(error);
                            release_hid_reports(&mut hid_writer).await;
                        }
                    }
                    continue;
                }
                UsbCommand::StartJiggler => {
                    USB_JIGGLER_ACTIVE.store(true, Ordering::Release);
                    let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                        r: 0,
                        g: 160,
                        b: 220,
                    }));
                    continue;
                }
                UsbCommand::StopJiggler => {
                    USB_JIGGLER_ACTIVE.store(false, Ordering::Release);
                    let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                    continue;
                }
                UsbCommand::StartMsc => {
                    USB_MSC_READ_SECTORS.store(0, Ordering::Relaxed);
                    USB_MSC_WRITE_SECTORS.store(0, Ordering::Relaxed);
                    USB_MSC_ACTIVE.store(true, Ordering::Release);
                    let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                        r: 220,
                        g: 140,
                        b: 0,
                    }));
                    continue;
                }
                UsbCommand::StopMsc => {
                    let was = USB_MSC_ACTIVE.swap(false, Ordering::AcqRel);
                    let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                    if was {
                        let _ = STORAGE_COMMANDS.try_send(StorageCommand::MountRefresh);
                    }
                    continue;
                }
                UsbCommand::RunQuickTest | UsbCommand::RunStream => {}
            }

            let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                r: 0,
                g: 220,
                b: 32,
            }));
            let mut lines: u16 = 0;
            let mut reports: u32 = 0;
            let mut aborted = false;

            let _ = APP_EVENTS.try_send(AppEvent::UsbProgress {
                lines,
                reports,
                running: true,
            });

            match cmd {
                UsbCommand::RunQuickTest => {
                    const QUICK_LINES: [&str; 3] =
                        ["DELAY 300", "STRING Ether-RS HID OK @123/:", "ENTER"];
                    let mut parser = DuckyParser::with_layout(active_keymap());
                    let mut line_evs: Vec<DuckyEvent, 64> = Vec::new();
                    'quick: for line in QUICK_LINES {
                        line_evs.clear();
                        if parser.parse_line(line, &mut line_evs).is_ok() {
                            lines = lines.saturating_add(1);
                            for &ev in &line_evs {
                                if send_ducky_event(&mut hid_writer, ev, &mut reports).await {
                                    aborted = true;
                                    break 'quick;
                                }
                            }
                        } else {
                            esp_println::println!("[ducky] quick test parse err");
                        }
                    }
                }
                UsbCommand::RunStream => {
                    let mut ev_idx: u32 = 0;
                    loop {
                        match select(DUCKY_STREAM.receive(), USB_COMMANDS.receive()).await {
                            Either::First(DuckyStreamMsg::Event(ev)) => {
                                if send_ducky_event(&mut hid_writer, ev, &mut reports).await {
                                    aborted = true;
                                    break;
                                }
                                ev_idx = ev_idx.wrapping_add(1);
                                if ev_idx & 7 == 7 {
                                    let _ = APP_EVENTS.try_send(AppEvent::UsbProgress {
                                        lines,
                                        reports,
                                        running: true,
                                    });
                                }
                            }
                            Either::First(DuckyStreamMsg::LineDone) => {
                                lines = lines.saturating_add(1);
                            }
                            Either::First(DuckyStreamMsg::EndOfScript) => {
                                break;
                            }
                            Either::Second(next_cmd) => {
                                if !matches!(next_cmd, UsbCommand::Abort) {
                                    pending = Some(next_cmd);
                                }
                                aborted = true;
                                break;
                            }
                        }
                    }
                    if aborted {
                        DUCKY_ABORT.signal(());
                        while DUCKY_STREAM.try_receive().is_ok() {}
                    }
                }
                _ => {}
            }

            if aborted {
                release_hid_reports(&mut hid_writer).await;
            }

            let _ = APP_EVENTS.try_send(AppEvent::UsbProgress {
                lines,
                reports,
                running: false,
            });
            let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
        }
    };

    let _ = join3(device.run(), hid_fut, msc.run()).await;
}
