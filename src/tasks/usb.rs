//! USB OTG FS HID keyboard task with unbounded streaming DuckyScript playback.

use crate::{
    sys::bus::{
        APP_EVENTS, AppEvent, DUCKY_ABORT, DUCKY_STREAM, DuckyStreamMsg, LED_COMMANDS, LedCommand,
        UI_FIRST_FRAME, USB_COMMANDS, UsbCommand,
    },
    hal::{board::UsbOtgResources, led::Rgb},
    modules::usb::{
        ducky::{DuckyEvent, DuckyParser, RELEASE_REPORT},
        hid::{UsbHidKeyboard, init_usb_hid},
    },
};
use embassy_futures::{
    join::join,
    select::{Either, select},
};
use embassy_time::{Duration, Timer};
use embassy_usb::class::hid::HidWriter;
use esp_hal::otg_fs::asynch::Driver as OtgDriver;
use heapless::Vec;

async fn send_ducky_event<'d>(
    writer: &mut HidWriter<'d, OtgDriver<'d>, 8>,
    ev: DuckyEvent,
    reports_sent: &mut u32,
) -> bool {
    match ev {
        DuckyEvent::Report(rep) => {
            let io = async {
                writer.ready().await;
                let _ = writer.write(&rep).await;
            };
            match select(
                embassy_time::with_timeout(Duration::from_millis(250), io),
                USB_COMMANDS.receive(),
            )
            .await
            {
                Either::First(_) => {
                    *reports_sent = reports_sent.saturating_add(1);
                    Timer::after(Duration::from_millis(5)).await;
                    false
                }
                Either::Second(cmd) => {
                    if !matches!(cmd, UsbCommand::Abort) {
                        let _ = USB_COMMANDS.try_send(cmd);
                    }
                    true
                }
            }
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
    UI_FIRST_FRAME.wait().await;

    let first_cmd = loop {
        match USB_COMMANDS.receive().await {
            UsbCommand::Abort => continue,
            cmd => break cmd,
        }
    };

    let UsbHidKeyboard {
        mut device,
        mut writer,
    } = init_usb_hid(usb_res);

    let hid_fut = async move {
        // Give host OS time to enumerate and bind the HID boot keyboard driver.
        let _ = embassy_time::with_timeout(Duration::from_millis(2500), writer.ready()).await;
        Timer::after(Duration::from_millis(150)).await;

        let mut pending = Some(first_cmd);
        loop {
            let cmd = match pending.take() {
                Some(c) => c,
                None => USB_COMMANDS.receive().await,
            };
            if matches!(cmd, UsbCommand::Abort) {
                DUCKY_ABORT.signal(());
                while DUCKY_STREAM.try_receive().is_ok() {}
                continue;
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
                        "STRING Ether-RS T-Embed HID OK",
                        "ENTER",
                    ];
                    let mut parser = DuckyParser::new();
                    let mut line_evs: Vec<DuckyEvent, 64> = Vec::new();
                    'quick: for line in QUICK_LINES {
                        line_evs.clear();
                        if parser.parse_line(line, &mut line_evs).is_ok() {
                            lines = lines.saturating_add(1);
                            for &ev in &line_evs {
                                if send_ducky_event(&mut writer, ev, &mut reports).await {
                                    aborted = true;
                                    break 'quick;
                                }
                            }
                        }
                    }
                }
                UsbCommand::RunStream => {
                    let mut ev_idx: u32 = 0;
                    loop {
                        match select(DUCKY_STREAM.receive(), USB_COMMANDS.receive()).await {
                            Either::First(DuckyStreamMsg::Event(ev)) => {
                                if send_ducky_event(&mut writer, ev, &mut reports).await {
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
                UsbCommand::Abort => {}
            }

            if aborted {
                let release = async {
                    writer.ready().await;
                    let _ = writer.write(&RELEASE_REPORT).await;
                };
                let _ = embassy_time::with_timeout(Duration::from_millis(100), release).await;
            }

            let _ = APP_EVENTS.try_send(AppEvent::UsbProgress {
                lines,
                reports,
                running: false,
            });
            let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
        }
    };

    let _ = join(device.run(), hid_fut).await;
}
