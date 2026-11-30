//! BLE HCI task: passive ADV scanner and dynamic-MAC cycling advert modes.

use crate::{
    hal::led::Rgb,
    modules::ble::{
        advert::{
            BleAdvBuilder, BleScanRecord, build_android_fastpair_adv, build_apple_continuity_adv,
            build_ibeacon_adv, build_samsung_easysetup_adv, build_swiftpair_adv,
            format_ble_static_random_mac,
        },
        hci::BleRadio,
    },
    sys::bus::{APP_EVENTS, AppEvent, BLE_COMMANDS, BleCommand, LED_COMMANDS, LedCommand},
};
use embassy_futures::select::{Either, select};
use embassy_time::{Duration, Timer};
use esp_hal::{peripherals::BT, rng::Rng};
use esp_println::println;
use esp_wifi::EspWifiController;
use heapless::Vec;

fn next_random_mac_le(rng: &mut Rng) -> [u8; 6] {
    let mut raw = [0u8; 6];
    rng.read(&mut raw);
    format_ble_static_random_mac(raw)
}

fn build_advert_payload(cmd: BleCommand, step: usize, rng: &mut Rng) -> BleAdvBuilder {
    match cmd {
        BleCommand::StartAdvertIBeacon => build_ibeacon_adv(1, (step as u16).wrapping_add(1)),
        BleCommand::StartAdvertSwiftPair => build_swiftpair_adv("Ether-RS HID"),
        BleCommand::StartAdvertApple => {
            let mut seed = [0u8; 19];
            rng.read(&mut seed);
            build_apple_continuity_adv(step, seed)
        }
        BleCommand::StartAdvertFastPair => {
            let tx_pwr = ((rng.random() % 120) as i32 - 100) as i8;
            build_android_fastpair_adv(step, tx_pwr)
        }
        BleCommand::StartAdvertSamsung => build_samsung_easysetup_adv(step),
        _ => build_ibeacon_adv(1, 1),
    }
}

#[embassy_executor::task]
pub async fn ble_task(
    wifi_ctrl: &'static EspWifiController<'static>,
    mut bt: BT<'static>,
    mut rng: Rng,
) {
    loop {
        match BLE_COMMANDS.receive().await {
            BleCommand::StartScan => {
                let mut radio = BleRadio::new(wifi_ctrl, bt.reborrow());
                let init_mac = next_random_mac_le(&mut rng);
                if radio.init_controller(init_mac).await.is_ok() && radio.start_scan().await.is_ok()
                {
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
            cmd @ (BleCommand::StartAdvertIBeacon
            | BleCommand::StartAdvertSwiftPair
            | BleCommand::StartAdvertApple
            | BleCommand::StartAdvertFastPair
            | BleCommand::StartAdvertSamsung) => {
                let mut step: usize = 0;
                let init_mac = next_random_mac_le(&mut rng);
                let adv = build_advert_payload(cmd, step, &mut rng);
                let mut radio = BleRadio::new(wifi_ctrl, bt.reborrow());
                if radio.init_controller(init_mac).await.is_ok()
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
                                step = step.wrapping_add(1);
                                // Rotate random MAC and cycling payload between bursts (timeout-protected HCI)
                                let next_mac = next_random_mac_le(&mut rng);
                                let next_adv = build_advert_payload(cmd, step, &mut rng);
                                let _ = radio.stop_advertising().await;
                                if radio.set_random_address(next_mac).await.is_ok()
                                    && radio.start_advertising(&next_adv).await.is_ok()
                                {
                                    let _ = APP_EVENTS.try_send(AppEvent::BleAdvertTick);
                                }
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
