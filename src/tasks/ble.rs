//! BLE HCI task: passive ADV scanner and iBeacon / SwiftPair advertiser.

use crate::{
    sys::bus::{APP_EVENTS, AppEvent, BLE_COMMANDS, BleCommand, LED_COMMANDS, LedCommand},
    hal::led::Rgb,
    modules::ble::{
        advert::{BleScanRecord, build_ibeacon_adv, build_swiftpair_adv},
        hci::BleRadio,
    },
};
use embassy_futures::select::{Either, select};
use embassy_time::{Duration, Timer};
use esp_hal::peripherals::BT;
use esp_println::println;
use esp_wifi::EspWifiController;
use heapless::Vec;

#[embassy_executor::task]
pub async fn ble_task(wifi_ctrl: &'static EspWifiController<'static>, mut bt: BT<'static>) {
    loop {
        match BLE_COMMANDS.receive().await {
            BleCommand::StartScan => {
                let mut radio = BleRadio::new(wifi_ctrl, bt.reborrow());
                if radio.init_controller().await.is_ok() && radio.start_scan().await.is_ok() {
                    let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                        r: 0,
                        g: 32,
                        b: 220,
                    }));
                    'scan: loop {
                        let mut batch: Vec<BleScanRecord, 8> = Vec::new();
                        match select(
                            radio.poll_adv_reports(&mut batch),
                            BLE_COMMANDS.receive(),
                        )
                        .await
                        {
                            Either::First(()) => {
                                for dev in batch {
                                    let _ = APP_EVENTS.try_send(AppEvent::BleDevice(dev));
                                }
                            }
                            Either::Second(cmd) => match cmd {
                                BleCommand::Stop => break 'scan,
                                BleCommand::StartScan => {}
                                other => {
                                    let _ = BLE_COMMANDS.try_send(other);
                                    break 'scan;
                                }
                            },
                        }
                    }
                    if radio.stop_scan().await.is_err() {
                        println!("[ble] stop_scan failed");
                    }
                    let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                } else {
                    println!("[ble] scan init failed");
                }
            }
            cmd @ (BleCommand::StartAdvertIBeacon | BleCommand::StartAdvertSwiftPair) => {
                let adv = match cmd {
                    BleCommand::StartAdvertIBeacon => build_ibeacon_adv(1, 1),
                    BleCommand::StartAdvertSwiftPair => build_swiftpair_adv("Ether-RS HID"),
                    _ => unreachable!(),
                };
                let mut radio = BleRadio::new(wifi_ctrl, bt.reborrow());
                if radio.init_controller().await.is_ok()
                    && radio.start_advertising(&adv).await.is_ok()
                {
                    let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                        r: 0,
                        g: 32,
                        b: 220,
                    }));
                    let _ = APP_EVENTS.try_send(AppEvent::BleAdvertTick);
                    'adv: loop {
                        match select(
                            Timer::after(Duration::from_millis(250)),
                            BLE_COMMANDS.receive(),
                        )
                        .await
                        {
                            Either::First(()) => {
                                let _ = APP_EVENTS.try_send(AppEvent::BleAdvertTick);
                            }
                            Either::Second(next_cmd) => match next_cmd {
                                BleCommand::Stop => break 'adv,
                                other => {
                                    let _ = BLE_COMMANDS.try_send(other);
                                    break 'adv;
                                }
                            },
                        }
                    }
                    if radio.stop_advertising().await.is_err() {
                        println!("[ble] stop_advertising failed");
                    }
                    let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                } else {
                    println!("[ble] advert init failed");
                }
            }
            BleCommand::Stop => {}
        }
    }
}
