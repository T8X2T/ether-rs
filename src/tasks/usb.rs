//! Composite USB OTG FS task: HID (Keyboard + Mouse + Consumer Control) & USB Mass Storage (MSC).

use crate::{
    hal::{board::UsbOtgResources, led::Rgb},
    modules::usb::{
        ducky::{
            DuckyEvent, DuckyParser, HidConsumerReport, HidMouseReport, RELEASE_REPORT,
            keyboard_report_to_wire,
        },
        hid::{UsbCompositeDevice, init_usb_composite},
    },
    sys::bus::{
        APP_EVENTS, AppEvent, DUCKY_ABORT, DUCKY_STREAM, DuckyStreamMsg, LED_COMMANDS, LedCommand,
        STORAGE_COMMANDS, StorageCommand, UI_FIRST_FRAME_USB, USB_COMMANDS, USB_JIGGLER_ACTIVE,
        USB_MSC_ACTIVE, USB_MSC_READ_SECTORS, USB_MSC_WRITE_SECTORS, UsbCommand, active_keymap,
        set_active_keymap,
    },
};
use core::sync::atomic::Ordering;
use embassy_futures::{
    join::join3,
    select::{Either, select},
};
use embassy_time::{Duration, Timer};
use embassy_usb::class::hid::HidWriter;
use embassy_usb::driver::EndpointError;
use esp_hal::otg_fs::asynch::Driver as OtgDriver;
use heapless::Vec;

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
                    const QUICK_LINES: [&str; 3] = [
                        "DELAY 300",
                        "STRING Ether-RS HID OK @123/:",
                        "ENTER",
                    ];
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
