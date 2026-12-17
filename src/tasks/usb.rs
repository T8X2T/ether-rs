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
        MSC_BATCH_BLOCKS, MscPerfSnapshot, msc_perf_snapshot, reset_msc_perf,
        reset_usb_msc_configured, wait_usb_msc_configured,
    },
    modules::usb_hid::{UsbMscOnlyDevice, init_usb_msc_only},
    storage::flipper_fs::StorageManager,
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
#[cfg(feature = "has-sd")]
use embedded_sdmmc::Block;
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
static MSC_BATCH_BUF: StaticCell<[Block; MSC_BATCH_BLOCKS]> = StaticCell::new();

#[cfg(feature = "has-sd")]
async fn draw_usb_storage_screen(
    display: &mut DisplayDriver,
    connected: bool,
    sd_khz: u32,
    perf: Option<MscPerfSnapshot>,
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
    let text_exit = MonoTextStyle::new(&FONT_6X10, Rgb565::BLACK);

    let mut clk_label: String<16> = String::new();
    let _ = write!(clk_label, "SD {}MHz", sd_khz / 1000);

    let mut perf_line: String<64> = String::new();
    if let Some(p) = perf {
        let _ = write!(
            perf_line,
            "gap={} cmd={} sd={} usb={} e={} r={} ri={}",
            p.avg_gap_us, p.avg_cmd_us, p.avg_sd_us, p.avg_usb_us, p.errs, p.retries, p.reinits
        );
    }

    let mut y = 0u16;
    while y < SCREEN_HEIGHT {
        display.begin_strip(y, bg);

        // Top bar: EXIT button + title + SD clock
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(Point::new(8, 6), Size::new(54, 20)),
            Size::new(4, 4),
        )
        .into_styled(PrimitiveStyle::with_fill(Rgb565::new(28, 36, 4)))
        .draw(display);
        let _ = Text::new("EXIT", Point::new(22, 19), text_exit).draw(display);
        let _ = Text::new("USB STORAGE", Point::new(98, 20), text_pri).draw(display);
        let _ = Text::new(&clk_label, Point::new(252, 19), text_dim).draw(display);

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

        // Status line
        let (status, status_x) = if connected {
            ("CONNECTED  (BACK/OK TO EXIT)", 74)
        } else {
            ("DISCONNECTED  (BACK/OK TO EXIT)", 65)
        };
        let _ = Text::new(status, Point::new(status_x, 128), text_sub).draw(display);

        // Idle-only timing diagnostic line (populated only after >500ms idle with >=1 read)
        if !perf_line.is_empty() {
            let _ = Text::new(&perf_line, Point::new(4, 154), text_dim).draw(display);
        }

        let _ = display.flush_strip().await;
        y += STRIP_HEIGHT;
    }
}

/// Dedicated, maximum-speed Boot-Time USB Storage Mode.
///
/// Runs ONLY Display, Exit button watcher, direct multi-block (`CMD18`/`CMD25`) SPI SD access,
/// and pure USB-OTG MSC. Pressing Back or Encoder click tears down USB-OTG, sets `SKIP_MSC_ONCE`
/// in RTC memory, and soft-reboots into the normal Main Menu with hardware USB-Serial/JTAG active.
#[cfg(feature = "has-sd")]
pub async fn run_dedicated_usb_storage_mode(
    display_dev: DisplayDevice,
    strip_buf: &'static mut [u8],
    mut enc: EncoderInputs,
    sd_dev: SdCardDevice,
    usb_res: UsbOtgResources,
) -> ! {
    let mut display = DisplayDriver::new(display_dev, strip_buf);
    display.init().await;

    // Initialize SD card directly at 400 kHz, then switch to 16 MHz (fallback to board data_khz).
    let spi_bus = sd_dev.spi_bus;
    let init_khz = sd_dev.spi_profile.init_khz;
    let fallback_khz = sd_dev.spi_profile.data_khz;
    let mut storage = StorageManager::new(sd_dev);
    let mut active_data_khz = DEDICATED_MSC_SD_KHZ;
    let mut initial_blocks = 0u32;

    {
        let _gate = SPI_TRANSACTION_GATE.lock().await;
        if set_spi_freq_khz(spi_bus, init_khz).await.is_ok() {
            let _ = storage.block_count();
        }
        if set_spi_freq_khz(spi_bus, DEDICATED_MSC_SD_KHZ).await.is_ok() {
            initial_blocks = storage.block_count().unwrap_or(0);
        }
        if initial_blocks == 0 {
            active_data_khz = fallback_khz;
            storage.mark_uninit();
            if set_spi_freq_khz(spi_bus, init_khz).await.is_ok() {
                let _ = storage.block_count();
            }
            if set_spi_freq_khz(spi_bus, fallback_khz).await.is_ok() {
                initial_blocks = storage.block_count().unwrap_or(0);
            }
        }
    }

    draw_usb_storage_screen(&mut display, false, active_data_khz, None).await;
    display.set_brightness(DisplayBrightness::Pct80);

    USB_MSC_READ_SECTORS.store(0, Ordering::Relaxed);
    USB_MSC_WRITE_SECTORS.store(0, Ordering::Relaxed);
    USB_MSC_ACTIVE.store(true, Ordering::Release);
    reset_usb_msc_configured();
    reset_msc_perf();

    // Ensure any held button on power-on is released before arming EXIT.
    Timer::after(Duration::from_millis(50)).await;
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
    let batch_buf = MSC_BATCH_BUF.init_with(|| core::array::from_fn(|_| Block::new()));

    let exit_fut = async {
        loop {
            let _ = select(enc.back.wait_for_low(), enc.key.wait_for_low()).await;
            Timer::after(Duration::from_millis(30)).await;
            if enc.back.is_low() || enc.key.is_low() {
                break;
            }
        }
    };

    {
        let ui_watcher = async {
            let mut last_connected = false;
            let mut last_drawn_cmds = 0u32;
            loop {
                match select(
                    wait_usb_msc_configured(),
                    Timer::after(Duration::from_millis(550)),
                )
                .await
                {
                    Either::First(connected) => {
                        if connected != last_connected {
                            last_connected = connected;
                            let snap = msc_perf_snapshot();
                            let perf = (snap.cmds > 0).then_some(snap);
                            draw_usb_storage_screen(&mut display, connected, active_data_khz, perf)
                                .await;
                            {
                                let _gate = SPI_TRANSACTION_GATE.lock().await;
                                let _ = set_spi_freq_khz(spi_bus, active_data_khz).await;
                            }
                            last_drawn_cmds = snap.cmds;
                        }
                    }
                    Either::Second(()) => {
                        let snap = msc_perf_snapshot();
                        let now_ms = Instant::now().as_millis() as u32;
                        if snap.cmds > 0
                            && snap.cmds != last_drawn_cmds
                            && now_ms.wrapping_sub(snap.last_activity_ms) >= 600
                        {
                            draw_usb_storage_screen(
                                &mut display,
                                last_connected,
                                active_data_khz,
                                Some(snap),
                            )
                            .await;
                            {
                                let _gate = SPI_TRANSACTION_GATE.lock().await;
                                let _ = set_spi_freq_khz(spi_bus, active_data_khz).await;
                            }
                            last_drawn_cmds = snap.cmds;
                        }
                    }
                }
            }
        };

        let usb_work = join3(
            device.run(),
            msc.run_direct(&mut storage, spi_bus, init_khz, active_data_khz, batch_buf),
            ui_watcher,
        );
        let _ = select(usb_work, exit_fut).await;
    }

    // Cleanly tear down USB-OTG so the host PC detects disconnect, then reboot to Main Menu.
    USB_MSC_ACTIVE.store(false, Ordering::Release);
    drop(msc);
    drop(device);
    Timer::after(Duration::from_millis(60)).await;
    crate::sys::usb_config::set_skip_msc_once();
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
