//! USB OTG FS HID keyboard task for DuckyScript playback.

use crate::{
    sys::{
        bus::{
            APP_EVENTS, AppEvent, LED_COMMANDS, LedCommand, UI_FIRST_FRAME, USB_COMMANDS,
            UsbCommand,
        },
        staging::DUCKY_STAGING,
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
            let (lines, total_events): (u16, usize) = match cmd {
                UsbCommand::Abort => continue,
                UsbCommand::RunQuickTest => {
                    const QUICK_LINES: [&str; 3] = [
                        "DELAY 300",
                        "STRING Ether-RS T-Embed HID OK",
                        "ENTER",
                    ];
                    let mut parser = DuckyParser::new();
                    let mut slot = DUCKY_STAGING.lock().await;
                    slot.clear();
                    let mut count: u16 = 0;
                    for line in QUICK_LINES {
                        if parser
                            .parse_line_with(line, |ev| {
                                let _ = slot.push(ev);
                            })
                            .is_ok()
                        {
                            count = count.saturating_add(1);
                        }
                    }
                    (count, slot.len())
                }
                UsbCommand::RunStaged { lines } => {
                    let len = DUCKY_STAGING.lock().await.len();
                    (lines, len)
                }
            };

            let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                r: 0,
                g: 220,
                b: 32,
            }));
            let mut reports: u32 = 0;
            let _ = APP_EVENTS.try_send(AppEvent::UsbProgress {
                lines,
                reports,
                running: true,
            });

            let mut aborted = false;
            for idx in 0..total_events {
                let Some(ev) = DUCKY_STAGING.lock().await.get(idx).copied() else {
                    break;
                };
                if send_ducky_event(&mut writer, ev, &mut reports).await {
                    aborted = true;
                    break;
                }
                if idx & 7 == 7 {
                    let _ = APP_EVENTS.try_send(AppEvent::UsbProgress {
                        lines,
                        reports,
                        running: true,
                    });
                }
            }
            DUCKY_STAGING.lock().await.clear();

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
