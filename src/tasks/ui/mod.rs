//! UI controller task: board display renderer, logical input dispatch, and idle dimming.

mod commands;
mod events;
mod input_handler;

use self::{
    commands::apply_config_to_dashboard,
    events::{apply_battery_telemetry, handle_app_event},
    input_handler::dispatch_input_event,
};
use crate::{
    boards::api::AudioDisplayMuxContract,
    hal::{
        board::{DisplayDevice, DisplayDriver},
        display::DisplayPort,
        input::InputEvent,
        power::ChargeState,
    },
    sys::{
        bus::{
            APP_EVENTS, AUDIO_BUSY, AUDIO_COMMANDS, AUDIO_REC_SECS, AUDIO_VU_PCT, AudioCommand,
            BATTERY_TELEMETRY, INPUT_EVENTS, IR_COMMANDS, IR_TELEMETRY, IrCommand, RF_COMMANDS,
            RF_TELEMETRY, RfCommand, RfTelemetry, SD_MOUNTED, SD_STATUS, UI_CONFIG_READY,
            UI_FIRST_FRAME_EXT, UI_FIRST_FRAME_USB, USB_COMMANDS, USB_MSC_ACTIVE,
            USB_MSC_READ_SECTORS, USB_MSC_WRITE_SECTORS, UsbCommand, WIFI_COMMANDS,
            WIFI_PCAP_ACTIVE_CHANNEL, WIFI_PCAP_BEACON_COUNT, WIFI_PCAP_EAPOL_COUNT,
            WIFI_TX_BEACON_COUNT, WIFI_TX_DEAUTH_COUNT, WifiCommand,
        },
        staging::DEVICE_CONFIG_STAGING,
    },
    ui::dashboard::{ActiveView, DashboardState, WifiOpMode},
};
use core::sync::atomic::Ordering;
use embassy_futures::select::{Either4, Either6, select4, select6};
use embassy_time::{Duration, Instant, Timer};

#[embassy_executor::task]
pub async fn ui_task(
    display_dev: DisplayDevice,
    strip_buf: &'static mut [u8],
    dash: &'static mut DashboardState,
) {
    let mut display = DisplayDriver::new(display_dev, strip_buf);
    display.init().await;

    // Apply persisted config before illuminating the backlight (avoids default brightness/theme flash).
    if embassy_time::with_timeout(Duration::from_millis(1200), UI_CONFIG_READY.wait())
        .await
        .is_ok()
    {
        let cfg_opt = { DEVICE_CONFIG_STAGING.lock().await.clone() };
        if let Some(cfg) = cfg_opt {
            apply_config_to_dashboard(dash, &cfg);
            display.set_rotation(dash.rotation).await;
            let _ = RF_COMMANDS.try_send(RfCommand::SetFreq(dash.freq_mhz));
            let _ = WIFI_COMMANDS.try_send(WifiCommand::SetHopMode(dash.wifi_hop_all));
            let _ = AUDIO_COMMANDS.try_send(AudioCommand::SetVolume(dash.volume));
            let _ = IR_COMMANDS.try_send(IrCommand::SetPinMode(dash.ir_pin_mode));
        }
    }

    // Always boot cleanly to the main Home/Dashboard menu.
    dash.active_view = ActiveView::Menu;
    dash.active_title = crate::ui::menu::MenuId::Root.title();
    dash.dirty_status = true;
    dash.dirty_body = true;

    let usb_cfg = crate::sys::usb_config::load_from_flash();
    dash.usb_msc_enabled = usb_cfg.usb_msc_enabled;
    dash.serial_cli_enabled = usb_cfg.serial_cli_enabled;

    // Seamless in-place USB Storage on boot when enabled (no separate reboot branch):
    #[cfg(all(feature = "has-usb", feature = "has-sd"))]
    if usb_cfg.usb_msc_enabled {
        dash.active_view = ActiveView::UsbMsc;
        dash.active_title = "USB Storage";
        dash.usb_msc_mounted = true;
        dash.usb_msc_reads = 0;
        dash.usb_msc_writes = 0;
        let _ = USB_COMMANDS.try_send(UsbCommand::StartMsc);
    }

    // Sync authoritative SD mount state and any already-available battery reading before
    // illuminating the backlight so the very first frame never flashes "NO SD" or "100% 4.20V".
    dash.sd_mounted = SD_MOUNTED.load(Ordering::Acquire);
    let mut battery_initialized = false;
    while let Ok(bat) = BATTERY_TELEMETRY.try_receive() {
        apply_battery_telemetry(dash, &bat);
        battery_initialized = true;
    }

    dash.render_dirty(&mut display).await;
    display.set_brightness(dash.display_brightness);
    UI_FIRST_FRAME_USB.signal(());
    UI_FIRST_FRAME_EXT.signal(());

    // Discard any stale button/encoder edges captured while hardware was initializing.
    while INPUT_EVENTS.try_receive().is_ok() {}

    let mut last_activity = Instant::now();
    // 0 = active, 1 = dimmed (>=30s), 2 = off (>=60s)
    let mut idle_stage: u8 = 0;
    let mut toast_deadline: Option<Instant> = None;
    let mut next_marquee_at = Instant::now() + Duration::from_millis(450);

    loop {
        let has_long_lfn = idle_stage < 2
            && matches!(dash.active_view, ActiveView::FileBrowser(_))
            && dash
                .selected_dir_entry()
                .is_some_and(|e| e.display_name().len() > 32);
        let audio_live = matches!(
            dash.active_view,
            ActiveView::AudioMic | ActiveView::AudioPlayer
        );
        let mut tick_dur = if audio_live {
            Duration::from_millis(200)
        } else if dash.active_view == ActiveView::UsbMsc {
            Duration::from_millis(500)
        } else if dash.active_view == ActiveView::WifiAttack || toast_deadline.is_some() {
            Duration::from_millis(250)
        } else {
            Duration::from_secs(2)
        };
        if has_long_lfn {
            let marquee_rem = next_marquee_at.saturating_duration_since(Instant::now());
            tick_dur = tick_dur.min(marquee_rem);
        }
        let events_fut = select6(
            INPUT_EVENTS.receive(),
            RF_TELEMETRY.receive(),
            BATTERY_TELEMETRY.receive(),
            SD_STATUS.wait(),
            IR_TELEMETRY.receive(),
            APP_EVENTS.receive(),
        );
        let mut need_display_reinit = false;
        match select4(
            events_fut,
            display.audio_mux().wait_display_reinit(),
            Timer::after(tick_dur),
            UI_CONFIG_READY.wait(),
        )
        .await
        {
            Either4::Fourth(()) => {
                // Late SD config load (> 1200 ms after boot): apply persisted brightness/theme/settings immediately.
                let cfg_opt = { DEVICE_CONFIG_STAGING.lock().await.clone() };
                if let Some(cfg) = cfg_opt {
                    apply_config_to_dashboard(dash, &cfg);
                    if !display.audio_mux().speaker_active() {
                        display.set_rotation(dash.rotation).await;
                        if idle_stage == 0 {
                            display.set_brightness(dash.display_brightness);
                        }
                    }
                    dash.dirty_status = true;
                    dash.dirty_body = true;
                    let _ = RF_COMMANDS.try_send(RfCommand::SetFreq(dash.freq_mhz));
                    let _ = WIFI_COMMANDS.try_send(WifiCommand::SetHopMode(dash.wifi_hop_all));
                    let _ = AUDIO_COMMANDS.try_send(AudioCommand::SetVolume(dash.volume));
                    let _ = IR_COMMANDS.try_send(IrCommand::SetPinMode(dash.ir_pin_mode));
                    let _ = USB_COMMANDS.try_send(UsbCommand::SetKeymap(dash.keymap));
                }
            }
            Either4::First(Either6::First(ev)) => {
                let is_user_input_event = |e: &InputEvent| {
                    matches!(
                        e,
                        InputEvent::Up
                            | InputEvent::Down
                            | InputEvent::Left
                            | InputEvent::Right
                            | InputEvent::Repeat { .. }
                            | InputEvent::Select
                            | InputEvent::SelectLong
                            | InputEvent::Back
                    )
                };
                if is_user_input_event(&ev) {
                    last_activity = Instant::now();
                    if idle_stage > 0 {
                        // Wake screen immediately and consume the waking user event to prevent
                        // accidental clicks, while preserving queued sleep events and falling
                        // through to `render_dirty`.
                        if !display.audio_mux().speaker_active() {
                            display.set_brightness(dash.display_brightness);
                        }
                        idle_stage = 0;
                        while let Ok(queued) = INPUT_EVENTS.try_receive() {
                            if !is_user_input_event(&queued) {
                                dispatch_input_event(
                                    queued,
                                    dash,
                                    &mut display,
                                    &mut toast_deadline,
                                )
                                .await;
                            }
                        }
                    } else {
                        dispatch_input_event(ev, dash, &mut display, &mut toast_deadline).await;
                        while let Ok(queued) = INPUT_EVENTS.try_receive() {
                            if is_user_input_event(&queued) {
                                last_activity = Instant::now();
                            }
                            dispatch_input_event(queued, dash, &mut display, &mut toast_deadline)
                                .await;
                        }
                    }
                } else {
                    dispatch_input_event(ev, dash, &mut display, &mut toast_deadline).await;
                    while let Ok(queued) = INPUT_EVENTS.try_receive() {
                        if is_user_input_event(&queued) {
                            last_activity = Instant::now();
                        }
                        dispatch_input_event(queued, dash, &mut display, &mut toast_deadline).await;
                    }
                }
            }
            Either4::First(Either6::Second(telem)) => match telem {
                RfTelemetry::Sniffed {
                    rssi_dbm,
                    pulse_count,
                    decoded,
                } => {
                    dash.push_rssi(rssi_dbm);
                    dash.pulse_count = pulse_count;
                    if decoded.is_some() {
                        dash.last_decoded = decoded;
                    }
                }
                RfTelemetry::AnalyzerSweep {
                    rssi,
                    peak_idx,
                    peak_dbm,
                } => {
                    dash.analyzer_rssi = rssi;
                    dash.analyzer_peak_idx = peak_idx;
                    dash.analyzer_peak_dbm = peak_dbm;
                    dash.analyzer_hold.update(peak_idx, peak_dbm);
                    if dash.active_view == ActiveView::SubGhzAnalyzer {
                        dash.dirty_body = true;
                    }
                }
                RfTelemetry::WaterfallRow { peak_bin, peak_dbm } => {
                    dash.waterfall_peak_bin = peak_bin;
                    dash.waterfall_peak_dbm = peak_dbm;
                    if dash.active_view == ActiveView::SubGhzWaterfall {
                        dash.dirty_body = true;
                    }
                }
            },
            Either4::First(Either6::Third(bat)) => {
                let charging = matches!(
                    bat.charge_state,
                    ChargeState::PreCharge | ChargeState::FastCharging
                );
                let status_changed = !battery_initialized
                    || crate::sys::bus_logic::should_update_status_battery(
                        dash.battery_soc,
                        dash.battery_mv,
                        dash.battery_charging,
                        bat.soc_pct,
                        bat.voltage_mv,
                        charging,
                    );
                dash.battery_ma = bat.current_ma;
                if status_changed {
                    apply_battery_telemetry(dash, &bat);
                    dash.dirty_status = true;
                    battery_initialized = true;
                }
                if dash.active_view == ActiveView::BatteryPmic {
                    apply_battery_telemetry(dash, &bat);
                    dash.dirty_body = true;
                }
            }
            Either4::First(Either6::Fourth(_mounted)) => {
                let mounted = SD_MOUNTED.load(Ordering::Acquire);
                if dash.sd_mounted != mounted {
                    dash.sd_mounted = mounted;
                    dash.dirty_status = true;
                    if matches!(
                        dash.active_view,
                        ActiveView::SdInfo | ActiveView::FileBrowser(_)
                    ) {
                        dash.dirty_body = true;
                    }
                }
            }
            Either4::First(Either6::Fifth(ir_ev)) => {
                dash.last_ir = ir_ev.frame;
                dash.ir_raw_pulses = ir_ev.raw_pulses;
                if dash.active_view == ActiveView::IrLive {
                    dash.dirty_body = true;
                }
            }
            Either4::First(Either6::Sixth(app_ev)) => {
                handle_app_event(app_ev, dash, &mut display, idle_stage, &mut toast_deadline).await;
                while let Ok(queued) = APP_EVENTS.try_receive() {
                    handle_app_event(queued, dash, &mut display, idle_stage, &mut toast_deadline)
                        .await;
                }
            }
            Either4::Second(()) => {
                need_display_reinit = true;
            }
            Either4::Third(()) => {}
        }

        if has_long_lfn && Instant::now() >= next_marquee_at {
            dash.lfn_marquee_tick = dash.lfn_marquee_tick.wrapping_add(1);
            dash.dirty_body = true;
            next_marquee_at = Instant::now() + Duration::from_millis(450);
        }

        if let Some(dl) = toast_deadline
            && Instant::now() >= dl
        {
            toast_deadline = None;
            dash.clear_toast();
        }

        if audio_live {
            let busy = AUDIO_BUSY.load(Ordering::Relaxed);
            let vu = AUDIO_VU_PCT.load(Ordering::Relaxed);
            let secs = AUDIO_REC_SECS.load(Ordering::Relaxed);
            if busy != dash.audio_busy || vu != dash.audio_vu_pct || secs != dash.audio_rec_secs {
                dash.audio_busy = busy;
                dash.audio_vu_pct = vu;
                dash.audio_rec_secs = secs;
                dash.dirty_body = true;
            }
        }

        if dash.active_view == ActiveView::UsbMsc {
            let mounted = USB_MSC_ACTIVE.load(Ordering::Relaxed)
                && crate::modules::usb::msc::is_usb_msc_configured();
            let rd = USB_MSC_READ_SECTORS.load(Ordering::Relaxed);
            let wr = USB_MSC_WRITE_SECTORS.load(Ordering::Relaxed);
            if mounted != dash.usb_msc_mounted
                || rd != dash.usb_msc_reads
                || wr != dash.usb_msc_writes
            {
                dash.usb_msc_mounted = mounted;
                dash.usb_msc_reads = rd;
                dash.usb_msc_writes = wr;
                dash.dirty_body = true;
            }
        }

        let audio_mux = *display.audio_mux();
        if audio_mux.speaker_active() {
            if need_display_reinit {
                audio_mux.notify_display_reinit();
            }
            continue;
        }

        if need_display_reinit || audio_mux.display_reinit_pending() {
            audio_mux.clear_display_reinit();
            let _audio_display_guard = audio_mux.lock().await;
            if !audio_mux.speaker_active() {
                DisplayPort::reinit_after_audio(
                    &mut display,
                    dash.rotation,
                    dash.display_brightness,
                )
                .await;
                dash.dirty_status = true;
                dash.dirty_body = true;
                if idle_stage == 2 {
                    DisplayPort::set_backlight_off(&mut display);
                } else if idle_stage == 1 {
                    DisplayPort::set_backlight_dim(&mut display);
                }
            }
        }

        // Dynamic idle screen dimmer (`timeout / 2`) and screen-off (`timeout`), disabled when `0` (`Never`).
        let timeout_secs = dash.screen_timeout_s.secs() as u64;
        let target_stage = crate::sys::bus_logic::next_idle_stage(
            idle_stage,
            last_activity.elapsed().as_secs(),
            timeout_secs,
        );
        if target_stage != idle_stage {
            match target_stage {
                0 => display.set_brightness(dash.display_brightness),
                1 => DisplayPort::set_backlight_dim(&mut display),
                _ => DisplayPort::set_backlight_off(&mut display),
            }
            idle_stage = target_stage;
        }

        if dash.active_view == ActiveView::WifiAttack {
            let (tx, eapol, beacons, ch) = match dash.wifi_op {
                WifiOpMode::Deauth => (
                    WIFI_TX_DEAUTH_COUNT.load(Ordering::Relaxed),
                    0,
                    0,
                    dash.wifi_attack_channel,
                ),
                WifiOpMode::BeaconSpam => (WIFI_TX_BEACON_COUNT.load(Ordering::Relaxed), 0, 0, 0),
                WifiOpMode::PcapCapture => (
                    0,
                    WIFI_PCAP_EAPOL_COUNT.load(Ordering::Relaxed),
                    WIFI_PCAP_BEACON_COUNT.load(Ordering::Relaxed),
                    WIFI_PCAP_ACTIVE_CHANNEL.load(Ordering::Relaxed),
                ),
                WifiOpMode::None => (0, 0, 0, 0),
            };
            if tx != dash.wifi_tx_count
                || eapol != dash.wifi_pcap_eapol
                || beacons != dash.wifi_pcap_beacons
                || ch != dash.wifi_pcap_channel
            {
                dash.wifi_tx_count = tx;
                dash.wifi_pcap_eapol = eapol;
                dash.wifi_pcap_beacons = beacons;
                dash.wifi_pcap_channel = ch;
                dash.dirty_body = true;
            }
        }

        let soc_temp = crate::sys::bus::load_soc_temp_c_x10();
        if soc_temp != dash.soc_temp_c_x10 {
            dash.soc_temp_c_x10 = soc_temp;
            if matches!(
                dash.active_view,
                ActiveView::DeviceInfo | ActiveView::BatteryPmic
            ) {
                dash.dirty_body = true;
            }
        }

        let sd_now = SD_MOUNTED.load(Ordering::Acquire);
        if sd_now != dash.sd_mounted {
            dash.sd_mounted = sd_now;
            dash.dirty_status = true;
            if matches!(
                dash.active_view,
                ActiveView::SdInfo | ActiveView::FileBrowser(_)
            ) {
                dash.dirty_body = true;
            }
        }

        if idle_stage < 2 {
            dash.render_dirty(&mut display).await;
        }
    }
}
