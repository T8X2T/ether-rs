//! Wi-Fi task: clean mode switcher across Passive Sniffer, SoftAP (`embassy-net`),
//! and STA (`embassy-net` DHCPv4) without leaking `esp-wifi` resources.

use crate::{
    hal::led::Rgb,
    modules::wifi::{
        net::{WIFI_NET_RESOURCES, WifiMode, WifiNetSession},
        scan::{WIFI_ALL_CHANNELS, WIFI_PRIORITY_CHANNELS},
        sniffer::{WIFI_SNIFFER_QUEUE, WifiScanner},
    },
    sys::bus::{APP_EVENTS, AppEvent, LED_COMMANDS, LedCommand, WIFI_COMMANDS, WifiCommand},
};
use embassy_futures::select::{Either, select};
use embassy_net::StackResources;
use esp_hal::peripherals::WIFI;
use esp_println::println;
use esp_wifi::EspWifiController;

#[embassy_executor::task]
pub async fn wifi_task(
    wifi_ctrl: &'static EspWifiController<'static>,
    mut wifi: WIFI<'static>,
    net_seed: u64,
) {
    let net_res = WIFI_NET_RESOURCES.init(StackResources::new());
    let mut pending_cmd: Option<WifiCommand> = None;
    let mut _active_mode = WifiMode::Idle;

    loop {
        let cmd = match pending_cmd.take() {
            Some(c) => c,
            None => WIFI_COMMANDS.receive().await,
        };

        match cmd {
            WifiCommand::StartScan { mut hop_all } => {
                while WIFI_SNIFFER_QUEUE.try_receive().is_ok() {}
                match WifiScanner::start(wifi_ctrl, wifi.reborrow()).await {
                    Ok(mut scanner) => {
                        _active_mode = WifiMode::Sniffer;
                        let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                            r: 0,
                            g: 32,
                            b: 220,
                        }));
                        let mut ch_idx: usize = 0;
                        'scan: loop {
                            let channels: &[u8] = if hop_all {
                                &WIFI_ALL_CHANNELS
                            } else {
                                &WIFI_PRIORITY_CHANNELS
                            };
                            let ch = channels[ch_idx % channels.len()];
                            ch_idx = ch_idx.wrapping_add(1);

                            match select(scanner.dwell_channel(ch), WIFI_COMMANDS.receive()).await {
                                Either::First(()) => {
                                    while let Ok(ap) = WIFI_SNIFFER_QUEUE.try_receive() {
                                        let _ = APP_EVENTS.try_send(AppEvent::WifiAp(ap));
                                    }
                                    while let Ok(next) = WIFI_COMMANDS.try_receive() {
                                        match next {
                                            WifiCommand::StopScan | WifiCommand::Stop => {
                                                break 'scan;
                                            }
                                            WifiCommand::SetHopMode(h)
                                            | WifiCommand::StartScan { hop_all: h } => {
                                                hop_all = h;
                                                ch_idx = 0;
                                            }
                                            other => {
                                                pending_cmd = Some(other);
                                                break 'scan;
                                            }
                                        }
                                    }
                                }
                                Either::Second(next) => match next {
                                    WifiCommand::StopScan | WifiCommand::Stop => break 'scan,
                                    WifiCommand::SetHopMode(h)
                                    | WifiCommand::StartScan { hop_all: h } => {
                                        hop_all = h;
                                        ch_idx = 0;
                                    }
                                    other => {
                                        pending_cmd = Some(other);
                                        break 'scan;
                                    }
                                },
                            }
                        }
                        scanner.stop().await;
                        while WIFI_SNIFFER_QUEUE.try_receive().is_ok() {}
                        _active_mode = WifiMode::Idle;
                        let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                    }
                    Err(e) => {
                        println!("[wifi] sniffer start error: {:?}", e);
                    }
                }
            }
            WifiCommand::StartAp {
                ssid,
                password,
                channel,
            } => {
                match WifiNetSession::start_ap(
                    wifi_ctrl,
                    wifi.reborrow(),
                    net_res,
                    net_seed,
                    ssid.as_str(),
                    password.as_str(),
                    channel,
                )
                .await
                {
                    Ok(mut session) => {
                        _active_mode = WifiMode::Ap;
                        println!("[wifi] SoftAP '{}' ch={} up (192.168.4.1)", ssid.as_str(), channel);
                        let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                            r: 0,
                            g: 180,
                            b: 220,
                        }));

                        match select(session.runner.run(), WIFI_COMMANDS.receive()).await {
                            Either::First(_) => {}
                            Either::Second(next) => match next {
                                WifiCommand::Stop | WifiCommand::StopScan => {}
                                other => pending_cmd = Some(other),
                            },
                        }

                        session.stop().await;
                        _active_mode = WifiMode::Idle;
                        let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                    }
                    Err(e) => {
                        println!("[wifi] SoftAP start error: {:?}", e);
                    }
                }
            }
            WifiCommand::StartSta { ssid, password } => {
                match WifiNetSession::start_sta(
                    wifi_ctrl,
                    wifi.reborrow(),
                    net_res,
                    net_seed,
                    ssid.as_str(),
                    password.as_str(),
                )
                .await
                {
                    Ok(mut session) => {
                        _active_mode = WifiMode::Sta;
                        println!("[wifi] STA connecting to '{}'...", ssid.as_str());
                        let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                            r: 0,
                            g: 160,
                            b: 120,
                        }));

                        let connect_and_run = async {
                            let _ = session.controller.connect_async().await;
                            session.runner.run().await
                        };
                        match select(connect_and_run, WIFI_COMMANDS.receive()).await {
                            Either::First(_) => {}
                            Either::Second(next) => match next {
                                WifiCommand::Stop | WifiCommand::StopScan => {}
                                other => pending_cmd = Some(other),
                            },
                        }

                        session.stop().await;
                        _active_mode = WifiMode::Idle;
                        let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                    }
                    Err(e) => {
                        println!("[wifi] STA start error: {:?}", e);
                    }
                }
            }
            WifiCommand::SetHopMode(_) | WifiCommand::StopScan | WifiCommand::Stop => {}
        }
    }
}
