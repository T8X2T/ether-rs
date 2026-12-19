//! Wi-Fi task: clean mode switcher across Passive Sniffer, SoftAP + DHCPv4 + WebUI
//! (`embassy-net`), SoftAP, and STA (`embassy-net` DHCPv4) without leaking `esp-wifi` resources.

use crate::{
    hal::led::Rgb,
    modules::wifi::{
        attacks::{run_beacon_spam, send_deauth_broadcast, send_deauth_targeted},
        dhcp::run_dhcp_server,
        dns::run_dns_server,
        net::{WIFI_NET_RESOURCES, WifiMode, WifiNetSession},
        monitor, pcap, probe,
        scan::{WIFI_ALL_CHANNELS, WIFI_PRIORITY_CHANNELS},
        portal,
        webui::{WEBUI_CHANNEL, load_ap_config_from_sd, run_webui_server},
    },
    modules::wifi_sniffer::{WIFI_PROBE_QUEUE, WIFI_SNIFFER_QUEUE, WifiScanner},
    sys::bus::{
        APP_EVENTS, AppEvent, LED_COMMANDS, LedCommand, WIFI_COMMANDS, WIFI_PCAP_ACTIVE_CHANNEL,
        WIFI_PCAP_BEACON_COUNT, WIFI_PCAP_EAPOL_COUNT, WIFI_TX_BEACON_COUNT, WIFI_TX_DEAUTH_COUNT,
        WifiCommand, reset_wifi_attack_counters,
    },
};
use core::sync::atomic::Ordering;
use embassy_futures::{
    join::{join, join3, join4},
    select::{Either, select},
};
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
                        let _ = APP_EVENTS.try_send(AppEvent::WifiOpError("WIFI SCAN ERR"));
                    }
                }
            }
            WifiCommand::StartWebUi => {
                let ap_cfg = load_ap_config_from_sd().await;
                match WifiNetSession::start_ap(
                    wifi_ctrl,
                    wifi.reborrow(),
                    net_res,
                    net_seed,
                    ap_cfg.ssid.as_str(),
                    ap_cfg.pass.as_str(),
                    WEBUI_CHANNEL,
                )
                .await
                {
                    Ok(mut session) => {
                        _active_mode = WifiMode::Ap;
                        println!(
                            "[wifi] WebUI SoftAP '{}' ch={} up (http://192.168.4.1)",
                            ap_cfg.ssid.as_str(),
                            WEBUI_CHANNEL
                        );
                        let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                            r: 0,
                            g: 220,
                            b: 180,
                        }));

                        let stack = session.stack;
                        let services = join3(
                            session.runner.run(),
                            run_dhcp_server(stack),
                            run_webui_server(stack),
                        );
                        match select(services, WIFI_COMMANDS.receive()).await {
                            Either::First(_) => {}
                            Either::Second(next) => match next {
                                WifiCommand::Stop | WifiCommand::StopScan => {}
                                other => pending_cmd = Some(other),
                            },
                        }

                        session.stop().await;
                        let _ = APP_EVENTS.try_send(AppEvent::WebUiStatus {
                            running: false,
                            clients: 0,
                            requests: 0,
                        });
                        _active_mode = WifiMode::Idle;
                        let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                    }
                    Err(e) => {
                        println!("[wifi] WebUI start error: {:?}", e);
                        let _ = APP_EVENTS.try_send(AppEvent::WebUiStatus {
                            running: false,
                            clients: 0,
                            requests: 0,
                        });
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
                        println!(
                            "[wifi] SoftAP '{}' ch={} up (192.168.4.1)",
                            ssid.as_str(),
                            channel
                        );
                        let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                            r: 0,
                            g: 180,
                            b: 220,
                        }));

                        let stack = session.stack;
                        let services = join(session.runner.run(), run_dhcp_server(stack));
                        match select(services, WIFI_COMMANDS.receive()).await {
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
            WifiCommand::StartEvilPortal => {
                let ap_cfg = load_ap_config_from_sd().await;
                crate::modules::wifi::portal::PORTAL_CAPTURED_COUNT.store(0, Ordering::Relaxed);
                match WifiNetSession::start_ap(
                    wifi_ctrl,
                    wifi.reborrow(),
                    net_res,
                    net_seed,
                    ap_cfg.ssid.as_str(),
                    ap_cfg.pass.as_str(),
                    WEBUI_CHANNEL,
                )
                .await
                {
                    Ok(mut session) => {
                        _active_mode = WifiMode::Ap;
                        println!(
                            "[wifi] Evil Portal SoftAP '{}' ch={} up (http://192.168.4.1)",
                            ap_cfg.ssid.as_str(),
                            WEBUI_CHANNEL
                        );
                        let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                            r: 0,
                            g: 220,
                            b: 180,
                        }));

                        let stack = session.stack;
                        let dhcp_fut = run_dhcp_server(stack);
                        let dns_fut = run_dns_server(stack, [192, 168, 4, 1]);
                        let portal_fut = portal::run_portal_server(stack, ap_cfg.ssid.as_str());
                        let services = join4(session.runner.run(), dhcp_fut, dns_fut, portal_fut);
                        match select(services, WIFI_COMMANDS.receive()).await {
                            Either::First(_) => {}
                            Either::Second(next) => match next {
                                WifiCommand::Stop => {}
                                other => pending_cmd = Some(other),
                            },
                        }

                        session.stop().await;
                        let _ = APP_EVENTS.try_send(AppEvent::WebUiStatus {
                            running: false,
                            clients: 0,
                            requests: 0,
                        });
                        _active_mode = WifiMode::Idle;
                        let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                    }
                    Err(e) => {
                        println!("[wifi] Evil Portal start error: {:?}", e);
                        let _ = APP_EVENTS.try_send(AppEvent::WebUiStatus {
                            running: false,
                            clients: 0,
                            requests: 0,
                        });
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
                            match embassy_time::with_timeout(
                                embassy_time::Duration::from_secs(15),
                                session.controller.connect_async(),
                            )
                            .await
                            {
                                Ok(Ok(())) => {
                                    let _ = APP_EVENTS
                                        .try_send(AppEvent::SavedFile("WIFI STA CONNECTED"));
                                    session.runner.run().await;
                                }
                                Ok(Err(e)) => {
                                    println!("[wifi] STA connect error: {:?}", e);
                                    let _ = APP_EVENTS
                                        .try_send(AppEvent::WifiOpError("STA CONNECT FAIL"));
                                }
                                Err(_) => {
                                    println!("[wifi] STA connect timeout");
                                    let _ =
                                        APP_EVENTS.try_send(AppEvent::WifiOpError("STA TIMEOUT"));
                                }
                            }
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
                        let _ = APP_EVENTS.try_send(AppEvent::WifiOpError("STA START FAIL"));
                    }
                }
            }
            WifiCommand::StartDeauth {
                ap,
                client,
                channel,
            } => {
                reset_wifi_attack_counters();
                while WIFI_SNIFFER_QUEUE.try_receive().is_ok() {}
                match WifiScanner::start_tx_only(wifi_ctrl, wifi.reborrow()).await {
                    Ok(scanner) => {
                        _active_mode = WifiMode::Sniffer;
                        let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                            r: 220,
                            g: 0,
                            b: 0,
                        }));
                        let mut seq: u16 = 0;
                        'deauth: loop {
                            let burst = async {
                                match client {
                                    Some(target) => {
                                        send_deauth_targeted(&target, &ap, channel, &mut seq).await
                                    }
                                    None => send_deauth_broadcast(&ap, channel, &mut seq).await,
                                }
                            };
                            match select(burst, WIFI_COMMANDS.receive()).await {
                                Either::First(Ok(sent)) => {
                                    WIFI_TX_DEAUTH_COUNT.fetch_add(sent, Ordering::Relaxed);
                                    embassy_time::Timer::after_millis(15).await;
                                }
                                Either::First(Err(e)) => {
                                    println!("[wifi] deauth tx error: {:?}", e);
                                    let _ =
                                        APP_EVENTS.try_send(AppEvent::WifiOpError("DEAUTH TX ERR"));
                                    break 'deauth;
                                }
                                Either::Second(next) => {
                                    match next {
                                        WifiCommand::Stop | WifiCommand::StopScan => {}
                                        other => pending_cmd = Some(other),
                                    }
                                    break 'deauth;
                                }
                            }
                        }
                        scanner.stop().await;
                        reset_wifi_attack_counters();
                        _active_mode = WifiMode::Idle;
                        let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                    }
                    Err(e) => {
                        println!("[wifi] deauth start error: {:?}", e);
                        let _ = APP_EVENTS.try_send(AppEvent::WifiOpError("DEAUTH INIT ERR"));
                    }
                }
            }
            WifiCommand::StartBeaconSpam { mode } => {
                reset_wifi_attack_counters();
                while WIFI_SNIFFER_QUEUE.try_receive().is_ok() {}
                match WifiScanner::start_tx_only(wifi_ctrl, wifi.reborrow()).await {
                    Ok(scanner) => {
                        _active_mode = WifiMode::Sniffer;
                        let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                            r: 220,
                            g: 120,
                            b: 0,
                        }));
                        let mut seq: u16 = 0;
                        let mut seed: u64 = net_seed | 1;
                        'spam: loop {
                            let burst = run_beacon_spam(mode, 1, &mut seed, &mut seq);
                            match select(burst, WIFI_COMMANDS.receive()).await {
                                Either::First(Ok(sent)) => {
                                    WIFI_TX_BEACON_COUNT.fetch_add(sent, Ordering::Relaxed);
                                }
                                Either::First(Err(e)) => {
                                    println!("[wifi] beacon spam tx error: {:?}", e);
                                    let _ =
                                        APP_EVENTS.try_send(AppEvent::WifiOpError("BEACON TX ERR"));
                                    break 'spam;
                                }
                                Either::Second(next) => {
                                    match next {
                                        WifiCommand::Stop | WifiCommand::StopScan => {}
                                        other => pending_cmd = Some(other),
                                    }
                                    break 'spam;
                                }
                            }
                        }
                        scanner.stop().await;
                        reset_wifi_attack_counters();
                        _active_mode = WifiMode::Idle;
                        let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                    }
                    Err(e) => {
                        println!("[wifi] beacon spam start error: {:?}", e);
                        let _ = APP_EVENTS.try_send(AppEvent::WifiOpError("BEACON INIT ERR"));
                    }
                }
            }
            WifiCommand::StartPcapCapture { mut hop_all } => {
                reset_wifi_attack_counters();
                while WIFI_SNIFFER_QUEUE.try_receive().is_ok() {}
                let base = pcap::stats();
                if !pcap::open_pcap_ring() {
                    println!("[wifi] pcap ring allocation failed");
                    let _ = APP_EVENTS.try_send(AppEvent::WifiOpError("PCAP MEM ERR"));
                    continue;
                }
                pcap::set_active(true);
                match WifiScanner::start(wifi_ctrl, wifi.reborrow()).await {
                    Ok(mut scanner) => {
                        _active_mode = WifiMode::Sniffer;
                        let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                            r: 120,
                            g: 0,
                            b: 220,
                        }));
                        let mut ch_idx: usize = 0;
                        'pcap: loop {
                            let channels: &[u8] = if hop_all {
                                &WIFI_ALL_CHANNELS
                            } else {
                                &WIFI_PRIORITY_CHANNELS
                            };
                            let ch = channels[ch_idx % channels.len()];
                            ch_idx = ch_idx.wrapping_add(1);
                            WIFI_PCAP_ACTIVE_CHANNEL.store(ch, Ordering::Relaxed);
                            // Flush threshold-full PCAP ring outside `select` so SD RPCs are never cancelled mid-flight.
                            let _ = pcap::flush_pending(false).await;

                            match select(scanner.dwell_channel(ch), WIFI_COMMANDS.receive()).await {
                                Either::First(()) => {
                                    while let Ok(ap) = WIFI_SNIFFER_QUEUE.try_receive() {
                                        let _ = APP_EVENTS.try_send(AppEvent::WifiAp(ap));
                                    }
                                    let s = pcap::stats();
                                    WIFI_PCAP_EAPOL_COUNT.store(
                                        s.eapol.saturating_sub(base.eapol),
                                        Ordering::Relaxed,
                                    );
                                    WIFI_PCAP_BEACON_COUNT.store(
                                        s.beacons.saturating_sub(base.beacons).saturating_add(
                                            s.probe_responses.saturating_sub(base.probe_responses),
                                        ),
                                        Ordering::Relaxed,
                                    );
                                    while let Ok(next) = WIFI_COMMANDS.try_receive() {
                                        match next {
                                            WifiCommand::Stop | WifiCommand::StopScan => {
                                                break 'pcap;
                                            }
                                            WifiCommand::SetHopMode(h)
                                            | WifiCommand::StartPcapCapture { hop_all: h } => {
                                                hop_all = h;
                                                ch_idx = 0;
                                            }
                                            other => {
                                                pending_cmd = Some(other);
                                                break 'pcap;
                                            }
                                        }
                                    }
                                }
                                Either::Second(next) => match next {
                                    WifiCommand::Stop | WifiCommand::StopScan => break 'pcap,
                                    WifiCommand::SetHopMode(h)
                                    | WifiCommand::StartPcapCapture { hop_all: h } => {
                                        hop_all = h;
                                        ch_idx = 0;
                                    }
                                    other => {
                                        pending_cmd = Some(other);
                                        break 'pcap;
                                    }
                                },
                            }
                        }
                        scanner.stop().await;
                        pcap::set_active(false);
                        pcap::close_pcap_ring();
                        reset_wifi_attack_counters();
                        _active_mode = WifiMode::Idle;
                        let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                    }
                    Err(e) => {
                        pcap::set_active(false);
                        pcap::close_pcap_ring();
                        println!("[wifi] pcap capture start error: {:?}", e);
                        let _ = APP_EVENTS.try_send(AppEvent::WifiOpError("PCAP INIT ERR"));
                    }
                }
            }
            WifiCommand::StartMonitor => {
                while WIFI_SNIFFER_QUEUE.try_receive().is_ok() {}
                {
                    let mut mon = crate::sys::staging::WIFI_MONITOR_STAGING.lock().await;
                    mon.reset();
                }
                monitor::set_active(true);
                match WifiScanner::start(wifi_ctrl, wifi.reborrow()).await {
                    Ok(mut scanner) => {
                        _active_mode = WifiMode::Sniffer;
                        let mut prev_alert = false;
                        #[cfg(feature = "has-led")]
                        let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                            r: 0,
                            g: 180,
                            b: 220,
                        }));
                        let mut ch_idx: usize = 0;
                        let mut window_deauth: u16 = 0;
                        let mut window_start = embassy_time::Instant::now();
                        'mon: loop {
                            let ch = WIFI_ALL_CHANNELS[ch_idx % WIFI_ALL_CHANNELS.len()];
                            ch_idx = ch_idx.wrapping_add(1);
                            let _ = monitor::take_dwell_counts();
                            match select(scanner.dwell_channel(ch), WIFI_COMMANDS.receive()).await {
                                Either::First(()) => {
                                    while WIFI_SNIFFER_QUEUE.try_receive().is_ok() {}
                                    let (pkts, deauth) = monitor::take_dwell_counts();
                                    window_deauth = window_deauth.saturating_add(deauth);
                                    let elapsed_ms = window_start.elapsed().as_millis() as u32;
                                    let alert_now = {
                                        let mut mon =
                                            crate::sys::staging::WIFI_MONITOR_STAGING.lock().await;
                                        mon.record_dwell(ch, pkts, deauth);
                                        if elapsed_ms >= 960 {
                                            mon.update_deauth_rate(window_deauth, elapsed_ms);
                                            window_deauth = 0;
                                            window_start = embassy_time::Instant::now();
                                        }
                                        mon.alert_active
                                    };
                                    if alert_now != prev_alert {
                                        prev_alert = alert_now;
                                        #[cfg(feature = "has-led")]
                                        let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(
                                            if alert_now {
                                                Rgb { r: 255, g: 0, b: 0 }
                                            } else {
                                                Rgb {
                                                    r: 0,
                                                    g: 180,
                                                    b: 220,
                                                }
                                            },
                                        ));
                                    }
                                    let _ = APP_EVENTS.try_send(AppEvent::WifiMonitorUpdated);
                                }
                                Either::Second(next) => match next {
                                    WifiCommand::Stop | WifiCommand::StopScan => break 'mon,
                                    WifiCommand::StartMonitor => {}
                                    other => {
                                        pending_cmd = Some(other);
                                        break 'mon;
                                    }
                                },
                            }
                        }
                        monitor::set_active(false);
                        scanner.stop().await;
                        _active_mode = WifiMode::Idle;
                        #[cfg(feature = "has-led")]
                        let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                    }
                    Err(e) => {
                        monitor::set_active(false);
                        println!("[wifi] monitor start error: {:?}", e);
                        let _ = APP_EVENTS.try_send(AppEvent::WifiOpError("MON INIT ERR"));
                    }
                }
            }
            WifiCommand::StartProbeSniffer => {
                while WIFI_SNIFFER_QUEUE.try_receive().is_ok() {}
                while WIFI_PROBE_QUEUE.try_receive().is_ok() {}
                {
                    let mut tbl = crate::sys::staging::WIFI_PROBE_STAGING.lock().await;
                    tbl.clear();
                    tbl.active_channel = 1;
                }
                probe::set_active(true);
                match WifiScanner::start(wifi_ctrl, wifi.reborrow()).await {
                    Ok(mut scanner) => {
                        _active_mode = WifiMode::Sniffer;
                        #[cfg(feature = "has-led")]
                        let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                            r: 0,
                            g: 160,
                            b: 255,
                        }));
                        let mut ch_idx: usize = 0;
                        'probe: loop {
                            let ch = WIFI_ALL_CHANNELS[ch_idx % WIFI_ALL_CHANNELS.len()];
                            ch_idx = ch_idx.wrapping_add(1);
                            match select(scanner.dwell_channel_ms(ch, 150), WIFI_COMMANDS.receive())
                                .await
                            {
                                Either::First(()) => {
                                    while WIFI_SNIFFER_QUEUE.try_receive().is_ok() {}
                                    let mut changed = false;
                                    {
                                        let mut tbl =
                                            crate::sys::staging::WIFI_PROBE_STAGING.lock().await;
                                        if tbl.active_channel != ch {
                                            tbl.active_channel = ch;
                                            changed = true;
                                        }
                                        while let Ok(hit) = WIFI_PROBE_QUEUE.try_receive() {
                                            let _ = tbl.upsert(&hit);
                                            changed = true;
                                        }
                                    }
                                    if changed {
                                        let _ = APP_EVENTS.try_send(AppEvent::WifiProbesUpdated);
                                    }
                                }
                                Either::Second(next) => match next {
                                    WifiCommand::Stop | WifiCommand::StopScan => break 'probe,
                                    WifiCommand::StartProbeSniffer => {}
                                    other => {
                                        pending_cmd = Some(other);
                                        break 'probe;
                                    }
                                },
                            }
                        }
                        probe::set_active(false);
                        scanner.stop().await;
                        _active_mode = WifiMode::Idle;
                        #[cfg(feature = "has-led")]
                        let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                    }
                    Err(e) => {
                        probe::set_active(false);
                        println!("[wifi] probe sniffer start error: {:?}", e);
                        let _ = APP_EVENTS.try_send(AppEvent::WifiOpError("PROBE INIT ERR"));
                    }
                }
            }
            WifiCommand::SetHopMode(_) | WifiCommand::StopScan | WifiCommand::Stop => {}
        }
    }
}
