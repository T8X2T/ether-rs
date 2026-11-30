//! Passive Wi-Fi promiscuous scanner task with priority/all channel hopping.

use crate::{
    sys::bus::{APP_EVENTS, AppEvent, LED_COMMANDS, LedCommand, WIFI_COMMANDS, WifiCommand},
    hal::led::Rgb,
    modules::wifi::{
        scan::{WIFI_ALL_CHANNELS, WIFI_PRIORITY_CHANNELS},
        sniffer::{WIFI_SNIFFER_QUEUE, WifiScanner},
    },
};
use embassy_futures::select::{Either, select};
use esp_hal::peripherals::WIFI;
use esp_println::println;
use esp_wifi::EspWifiController;

#[embassy_executor::task]
pub async fn wifi_task(wifi_ctrl: &'static EspWifiController<'static>, mut wifi: WIFI<'static>) {
    loop {
        match WIFI_COMMANDS.receive().await {
            WifiCommand::StartScan { mut hop_all } => {
                while WIFI_SNIFFER_QUEUE.try_receive().is_ok() {}
                match WifiScanner::start(wifi_ctrl, wifi.reborrow()).await {
                    Ok(mut scanner) => {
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
                                    while let Ok(cmd) = WIFI_COMMANDS.try_receive() {
                                        match cmd {
                                            WifiCommand::StopScan => break 'scan,
                                            WifiCommand::SetHopMode(h) => {
                                                hop_all = h;
                                                ch_idx = 0;
                                            }
                                            WifiCommand::StartScan { hop_all: h } => {
                                                hop_all = h;
                                                ch_idx = 0;
                                            }
                                        }
                                    }
                                }
                                Either::Second(cmd) => match cmd {
                                    WifiCommand::StopScan => break 'scan,
                                    WifiCommand::SetHopMode(h) => {
                                        hop_all = h;
                                        ch_idx = 0;
                                    }
                                    WifiCommand::StartScan { hop_all: h } => {
                                        hop_all = h;
                                        ch_idx = 0;
                                    }
                                },
                            }
                        }
                        scanner.stop().await;
                        while WIFI_SNIFFER_QUEUE.try_receive().is_ok() {}
                        let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                    }
                    Err(e) => {
                        println!("[wifi] start error: {:?}", e);
                    }
                }
            }
            WifiCommand::SetHopMode(_) | WifiCommand::StopScan => {}
        }
    }
}
