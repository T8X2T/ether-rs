//! Composite USB OTG FS task: HID (Keyboard + Mouse + Consumer Control) & USB Mass Storage (MSC).

use crate::{
    hal::{board::UsbOtgResources, led::Rgb},
    modules::cli::{LineBuffer, parse_cli_line},
    modules::usb::ducky::{
        DuckyEvent, DuckyParser, HidConsumerReport, HidMouseReport, RELEASE_REPORT,
        keyboard_report_to_wire,
    },
    modules::usb_hid::{
        UsbCompositeDevice, UsbMscDevice, init_usb_composite, init_usb_msc_mode,
    },
    sys::bus::{
        APP_EVENTS, AppEvent, DUCKY_ABORT, DUCKY_STREAM, DuckyStreamMsg, LED_COMMANDS, LedCommand,
        STORAGE_COMMANDS, StorageCommand, UI_FIRST_FRAME_USB, USB_COMMANDS, USB_JIGGLER_ACTIVE,
        USB_MSC_ACTIVE, USB_MSC_READ_SECTORS, USB_MSC_WRITE_SECTORS, UsbCommand, active_keymap,
        msc_sd_block_count, set_active_keymap,
    },
    sys::usb_config::UsbConfig,
    tasks::cli::dispatch_cli_command,
};
use core::sync::atomic::Ordering;
use embassy_futures::{
    join::{join, join3},
    select::{Either, select},
};
use embassy_time::{Duration, Timer};
use embassy_usb::class::{cdc_acm::CdcAcmClass, hid::HidWriter};
use embassy_usb::driver::EndpointError;
use embedded_io_async::{ErrorType, Write};
use esp_hal::otg_fs::asynch::Driver as OtgDriver;
use heapless::Vec;

struct CdcWriter<'a, 'd>(&'a mut CdcAcmClass<'d, OtgDriver<'d>>);

#[derive(Debug)]
struct CdcIoError;

impl embedded_io_async::Error for CdcIoError {
    fn kind(&self) -> embedded_io_async::ErrorKind {
        embedded_io_async::ErrorKind::Other
    }
}

impl ErrorType for CdcWriter<'_, '_> {
    type Error = CdcIoError;
}

impl Write for CdcWriter<'_, '_> {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
        if buf.is_empty() {
            return Ok(0);
        }
        let n = buf.len().min(64);
        self.0
            .write_packet(&buf[..n])
            .await
            .map_err(|_| CdcIoError)?;
        Ok(n)
    }

    async fn flush(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}

async fn run_cdc_cli<'d>(mut cdc: CdcAcmClass<'d, OtgDriver<'d>>) -> ! {
    let mut line_buf = LineBuffer::new();
    let mut rx_buf = [0u8; 64];

    loop {
        cdc.wait_connection().await;
        let _ = cdc.write_packet(b"\r\nether> ").await;

        loop {
            let n = match cdc.read_packet(&mut rx_buf).await {
                Ok(n) => n,
                Err(_) => break,
            };
            for &b in &rx_buf[..n] {
                let Some(line) = line_buf.push_byte(b) else {
                    continue;
                };
                let Some(cmd) = parse_cli_line(line) else {
                    continue;
                };
                let mut writer = CdcWriter(&mut cdc);
                dispatch_cli_command(cmd, &mut writer).await;
            }
        }
    }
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
pub async fn usb_hid_task(usb_res: UsbOtgResources, boot_cfg: UsbConfig) {
    UI_FIRST_FRAME_USB.wait().await;

    if boot_cfg.usb_msc_enabled {
        USB_MSC_READ_SECTORS.store(0, Ordering::Relaxed);
        USB_MSC_WRITE_SECTORS.store(0, Ordering::Relaxed);
        USB_MSC_ACTIVE.store(true, Ordering::Release);
        let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
            r: 220,
            g: 140,
            b: 0,
        }));

        // Ensure SD card is initialized and block capacity is ready before USB enumeration begins.
        let mut initial_blocks = 0u32;
        for _ in 0..5 {
            initial_blocks = msc_sd_block_count().await;
            if initial_blocks > 0 {
                break;
            }
            Timer::after(Duration::from_millis(150)).await;
        }

        let UsbMscDevice {
            mut device,
            mut msc,
            cdc,
        } = init_usb_msc_mode(usb_res, boot_cfg.serial_cli_enabled);
        msc.set_initial_blocks(initial_blocks);

        if let Some(cdc_class) = cdc {
            let _ = join3(device.run(), msc.run(), run_cdc_cli(cdc_class)).await;
        } else {
            let _ = join(device.run(), msc.run()).await;
        }
        return;
    }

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
