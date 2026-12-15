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
use embassy_futures::{
    select::{Either, select},
    yield_now,
};
use embassy_time::{Duration, Timer, with_timeout};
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
    let mut pending_cmd: Option<BleCommand> = None;
    loop {
        let cmd = match pending_cmd.take() {
            Some(c) => c,
            None => BLE_COMMANDS.receive().await,
        };
        match cmd {
            BleCommand::StartScan => {
                // Allow ui_task to render BLE view and wifi_task to finish stop_async() before BT init.
                Timer::after(Duration::from_millis(80)).await;
                match BLE_COMMANDS.try_receive() {
                    Ok(BleCommand::Stop) => continue,
                    Ok(other) => {
                        pending_cmd = Some(other);
                        continue;
                    }
                    Err(_) => {}
                }
                let mut radio = BleRadio::new(wifi_ctrl, bt.reborrow());
                yield_now().await;
                let init_mac = next_random_mac_le(&mut rng);
                let init_ok = matches!(
                    with_timeout(Duration::from_millis(1200), async {
                        radio.init_controller(init_mac).await?;
                        radio.start_scan().await
                    })
                    .await,
                    Ok(Ok(()))
                );
                if init_ok {
                    let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                        r: 0,
                        g: 32,
                        b: 220,
                    }));
                    'scan: loop {
                        // Drain Stop/mode commands before polling ADV reports so busy BLE traffic
                        // can never starve Back/Stop or Thread-Mode ui_task.
                        if let Ok(cmd) = BLE_COMMANDS.try_receive() {
                            match cmd {
                                BleCommand::Stop => break 'scan,
                                BleCommand::StartScan => {}
                                other => {
                                    let _ = BLE_COMMANDS.try_send(other);
                                    break 'scan;
                                }
                            }
                        }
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
                                // Cooperative pace so ui_task renders and handles input under heavy ADV load.
                                Timer::after(Duration::from_millis(10)).await;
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
                    if with_timeout(Duration::from_millis(400), radio.stop_scan())
                        .await
                        .is_err()
                    {
                        println!("[ble] stop_scan failed");
                    }
                    let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                } else {
                    println!("[ble] scan init failed");
                    let _ = APP_EVENTS.try_send(AppEvent::BleOpError("BLE INIT ERR"));
                    let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                }
            }
            cmd @ (BleCommand::StartAdvertIBeacon
            | BleCommand::StartAdvertSwiftPair
            | BleCommand::StartAdvertApple
            | BleCommand::StartAdvertFastPair
            | BleCommand::StartAdvertSamsung) => {
                Timer::after(Duration::from_millis(80)).await;
                match BLE_COMMANDS.try_receive() {
                    Ok(BleCommand::Stop) => continue,
                    Ok(other) => {
                        pending_cmd = Some(other);
                        continue;
                    }
                    Err(_) => {}
                }
                let mut step: usize = 0;
                let init_mac = next_random_mac_le(&mut rng);
                let adv = build_advert_payload(cmd, step, &mut rng);
                let mut radio = BleRadio::new(wifi_ctrl, bt.reborrow());
                yield_now().await;
                let init_ok = matches!(
                    with_timeout(Duration::from_millis(1200), async {
                        radio.init_controller(init_mac).await?;
                        radio.start_advertising(&adv).await
                    })
                    .await,
                    Ok(Ok(()))
                );
                if init_ok {
                    let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                        r: 0,
                        g: 32,
                        b: 220,
                    }));
                    let _ = APP_EVENTS.try_send(AppEvent::BleAdvertTick);
                    let mut adv_err_streak: u8 = 0;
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
                                let stop_ok = matches!(
                                    with_timeout(
                                        Duration::from_millis(400),
                                        radio.stop_advertising(),
                                    )
                                    .await,
                                    Ok(Ok(()))
                                );
                                let start_ok = stop_ok
                                    && matches!(
                                        with_timeout(Duration::from_millis(600), async {
                                            radio.set_random_address(next_mac).await?;
                                            radio.start_advertising(&next_adv).await
                                        })
                                        .await,
                                        Ok(Ok(()))
                                    );
                                if start_ok {
                                    adv_err_streak = 0;
                                    let _ = APP_EVENTS.try_send(AppEvent::BleAdvertTick);
                                } else {
                                    adv_err_streak = adv_err_streak.saturating_add(1);
                                    if adv_err_streak >= 3 {
                                        println!("[ble] advert rotation failed; aborting");
                                        let _ = APP_EVENTS
                                            .try_send(AppEvent::BleOpError("BLE ADV ERR"));
                                        break 'adv;
                                    }
                                }
                            }
                            Either::Second(next_cmd) => match next_cmd {
                                BleCommand::Stop => break 'adv,
                                other => {
                                    pending_cmd = Some(other);
                                    break 'adv;
                                }
                            },
                        }
                    }
                    if with_timeout(Duration::from_millis(400), radio.stop_advertising())
                        .await
                        .is_err()
                    {
                        println!("[ble] stop_advertising failed");
                        let _ = APP_EVENTS.try_send(AppEvent::BleOpError("BLE STOP ERR"));
                    }
                    let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                } else {
                    println!("[ble] advert init failed");
                    let _ = APP_EVENTS.try_send(AppEvent::BleOpError("BLE INIT ERR"));
                    let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                }
            }
            BleCommand::Stop => {}
        }
    }
}
