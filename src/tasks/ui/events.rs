use super::commands::{apply_config_to_dashboard, send_audio_stop, send_wifi_stop};
#[cfg(feature = "has-led")]
use crate::hal::led::LedBrightness;
use crate::{
    boards::api::AudioDisplayMuxContract,
    hal::{display::DisplayPort, power::ChargeState},
    sys::{
        bus::{
            AUDIO_COMMANDS, AppEvent, AudioCommand, BLE_COMMANDS, BleCommand, EXT_COMMANDS,
            EXT_SLEEP_DONE, ExtCommand, INPUT_STOP, INPUT_STOPPED, IR_COMMANDS, IrCommand,
            LED_COMMANDS, LedCommand, MSC_SD_RPC_GATE, NFC_COMMANDS, NFC_SLEEP_DONE,
            NRF24_COMMANDS, NfcCommand, Nrf24Command, POWER_COMMANDS, PowerCommand, RF_COMMANDS,
            RF_SLEEP_DONE, RfCommand, SCRIPT_CANCEL_EPOCH, SCRIPT_RUNNING, SD_MOUNTED, SD_QUIESCING,
            SLEEP_QUIESCE_SEQ, SLEEP_READY, STORAGE_COMMANDS, STORAGE_SLEEP_DONE, ShutdownMode,
            StorageCommand, USB_COMMANDS, UsbCommand, WEBUI_SD_RPC_GATE, WIFI_COMMANDS,
            WifiCommand,
        },
        staging::{DEVICE_CONFIG_STAGING, DIR_PAGE_STAGING, FILE_PREVIEW_STAGING, FILE_VIEWER_STAGING},
    },
    ui::dashboard::{ActiveView, DashboardState},
};
use core::sync::atomic::{AtomicU32, Ordering};
use embassy_time::{Duration, Instant, Timer};

async fn wait_for_quiesce_ack(ack: &AtomicU32, generation: u32, timeout: Duration) -> bool {
    embassy_time::with_timeout(timeout, async {
        while !crate::sys::bus_logic::sleep_quiesce_acked(generation, ack.load(Ordering::Acquire)) {
            Timer::after(Duration::from_millis(10)).await;
        }
    })
    .await
    .is_ok()
}

#[inline(never)]
pub(super) async fn handle_shutdown_request(
    mode: ShutdownMode,
    dash: &mut DashboardState,
    display: &mut impl DisplayPort,
    toast_deadline: &mut Option<Instant>,
) {
    let generation = SLEEP_QUIESCE_SEQ.fetch_add(1, Ordering::AcqRel);
    // Cancel any running Core 1 script before quiescing storage or halting Core 1.
    SCRIPT_CANCEL_EPOCH.fetch_add(1, Ordering::AcqRel);
    INPUT_STOPPED.reset();
    #[cfg(feature = "has-cc1101")]
    RF_SLEEP_DONE.reset();
    #[cfg(feature = "has-pn532")]
    NFC_SLEEP_DONE.reset();
    #[cfg(feature = "has-cc1101")]
    let _ = RF_COMMANDS.try_send(RfCommand::Sleep);
    #[cfg(feature = "has-ir")]
    let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
    #[cfg(feature = "has-pn532")]
    let _ = NFC_COMMANDS.try_send(NfcCommand::PowerDown);
    #[cfg(feature = "has-wifi")]
    send_wifi_stop();
    #[cfg(feature = "has-ble")]
    let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
    #[cfg(feature = "has-usb")]
    let _ = USB_COMMANDS.try_send(UsbCommand::Abort);
    #[cfg(feature = "has-audio")]
    send_audio_stop();
    #[cfg(feature = "has-nrf24")]
    let _ = NRF24_COMMANDS.try_send(Nrf24Command::Stop);
    #[cfg(any(
        feature = "has-nrf24",
        feature = "has-gps",
        feature = "has-grove-sensors"
    ))]
    let ext_stop_queued = EXT_COMMANDS
        .try_send(ExtCommand::Quiesce { generation })
        .is_ok();
    #[cfg(feature = "has-cc1101")]
    let rf_stopped = embassy_time::with_timeout(Duration::from_secs(1), RF_SLEEP_DONE.wait())
        .await
        .is_ok();
    #[cfg(not(feature = "has-cc1101"))]
    let rf_stopped = true;
    #[cfg(feature = "has-pn532")]
    let nfc_stopped = embassy_time::with_timeout(Duration::from_secs(1), NFC_SLEEP_DONE.wait())
        .await
        .is_ok();
    #[cfg(not(feature = "has-pn532"))]
    let nfc_stopped = true;
    #[cfg(any(
        feature = "has-nrf24",
        feature = "has-gps",
        feature = "has-grove-sensors"
    ))]
    let ext_stopped = ext_stop_queued
        && wait_for_quiesce_ack(&EXT_SLEEP_DONE, generation, Duration::from_secs(6)).await;
    #[cfg(not(any(
        feature = "has-nrf24",
        feature = "has-gps",
        feature = "has-grove-sensors"
    )))]
    let ext_stopped = true;
    let script_stopped = embassy_time::with_timeout(Duration::from_secs(2), async {
        while SCRIPT_RUNNING.load(Ordering::Acquire) {
            Timer::after(Duration::from_millis(10)).await;
        }
    })
    .await
    .is_ok();
    if !rf_stopped || !nfc_stopped || !ext_stopped || !script_stopped {
        show_shutdown_error(dash, toast_deadline, "SLEEP STOP ERR");
        return;
    }

    #[cfg(feature = "has-sd")]
    SD_QUIESCING.store(true, Ordering::Release);
    #[cfg(feature = "has-sd")]
    let rpc_gates_quiesced = embassy_time::with_timeout(Duration::from_secs(5), async {
        let _webui_gate = WEBUI_SD_RPC_GATE.lock().await;
        let _msc_gate = MSC_SD_RPC_GATE.lock().await;
    })
    .await
    .is_ok();
    #[cfg(feature = "has-sd")]
    if !rpc_gates_quiesced {
        SD_QUIESCING.store(false, Ordering::Release);
        show_shutdown_error(dash, toast_deadline, "SLEEP SD ERR");
        return;
    }

    #[cfg(feature = "has-sd")]
    let storage_quiesced = embassy_time::with_timeout(
        Duration::from_secs(5),
        STORAGE_COMMANDS.send(StorageCommand::Quiesce { generation }),
    )
    .await
    .is_ok()
        && wait_for_quiesce_ack(&STORAGE_SLEEP_DONE, generation, Duration::from_secs(5)).await;
    #[cfg(not(feature = "has-sd"))]
    let storage_quiesced = true;
    if !storage_quiesced {
        #[cfg(feature = "has-sd")]
        SD_QUIESCING.store(false, Ordering::Release);
        show_shutdown_error(dash, toast_deadline, "SLEEP SD ERR");
        return;
    }

    INPUT_STOP.signal(());
    if embassy_time::with_timeout(Duration::from_secs(1), INPUT_STOPPED.wait())
        .await
        .is_err()
    {
        #[cfg(feature = "has-sd")]
        SD_QUIESCING.store(false, Ordering::Release);
        show_shutdown_error(dash, toast_deadline, "SLEEP STOP ERR");
        return;
    }
    Timer::after(Duration::from_millis(80)).await;
    #[cfg(feature = "has-battery-gauge")]
    {
        dash.otg_boost = false;
        let _ = POWER_COMMANDS.try_send(PowerCommand::SetOtg(false));
    }
    #[cfg(feature = "has-led")]
    let _ = LED_COMMANDS.try_send(LedCommand::SetUser {
        color: dash.led_color,
        brightness: LedBrightness::Pct0,
    });
    Timer::after(Duration::from_millis(25)).await;
    display.sleep().await;
    SLEEP_READY.signal(mode);
    // Park until deep sleep / power off shuts down the core so ui_task never drains
    // further input events or renders to the sleeping LCD.
    core::future::pending::<()>().await;
}

#[inline(never)]
pub(super) fn apply_battery_telemetry(
    dash: &mut DashboardState,
    bat: &crate::hal::power::BatteryTelemetry,
) {
    dash.battery_soc = bat.soc_pct;
    dash.battery_mv = bat.voltage_mv;
    dash.battery_ma = bat.current_ma;
    dash.battery_power_mw = bat.power_mw;
    dash.battery_charging = matches!(
        bat.charge_state,
        ChargeState::PreCharge | ChargeState::FastCharging
    );
    dash.battery_charge_label = match bat.charge_state {
        ChargeState::NotCharging => "DISCHG",
        ChargeState::PreCharge => "PRECHG",
        ChargeState::FastCharging => "FAST",
        ChargeState::ChargeDone => "FULL",
    };
    dash.battery_temp_c_x10 = bat.temp_c_x10;
    dash.battery_tte_min = bat.time_to_empty_min;
    dash.battery_ttf_min = bat.time_to_full_min;
    dash.pmic_vbus_mv = bat.vbus_mv;
    dash.pmic_vbus_attached = bat.vbus_attached;
    dash.pmic_ichg_ma = bat.ichg_limit_ma;
    dash.otg_boost = bat.otg_enabled;
}

fn show_shutdown_error(
    dash: &mut DashboardState,
    toast_deadline: &mut Option<Instant>,
    message: &'static str,
) {
    dash.show_toast(message);
    *toast_deadline = Some(Instant::now() + Duration::from_secs(3));
}

#[inline(never)]
pub(super) async fn handle_app_event(
    app_ev: AppEvent,
    dash: &mut DashboardState,
    display: &mut impl DisplayPort,
    idle_stage: u8,
    toast_deadline: &mut Option<Instant>,
) {
    match app_ev {
        AppEvent::DirReady => {
            let overflow = {
                let mut guard = DIR_PAGE_STAGING.lock().await;
                if let Some(page) = guard.as_ref() {
                    let ov = page.overflow;
                    dash.set_dir_page_ref(page);
                    *guard = None;
                    Some(ov)
                } else {
                    None
                }
            };
            if overflow == Some(true) {
                dash.show_toast("DIR LIMIT 32 - MORE HIDDEN");
                *toast_deadline = Some(Instant::now() + Duration::from_secs(3));
            }
        }
        AppEvent::PreviewReady => {
            let mut guard = FILE_PREVIEW_STAGING.lock().await;
            if let Some(preview) = guard.as_ref() {
                dash.set_file_preview_ref(preview);
                *guard = None;
            }
        }
        AppEvent::ViewerReady => {
            let meta = {
                let guard = FILE_VIEWER_STAGING.lock().await;
                guard.as_ref().map(|w| (w.window_offset, w.total_size))
            };
            if let Some((off, total)) = meta {
                dash.viewer_window_offset = off;
                dash.viewer_total_size = total;
                if dash.active_view == ActiveView::FileViewer {
                    dash.dirty_body = true;
                }
            }
        }
        AppEvent::SdCapacity(bytes) => {
            let mounted = SD_MOUNTED.load(Ordering::Acquire);
            if dash.sd_mounted != mounted {
                dash.sd_mounted = mounted;
                dash.dirty_status = true;
            }
            dash.set_sd_capacity(bytes);
        }
        AppEvent::ConfigLoaded => {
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
                let _ = LED_COMMANDS.try_send(LedCommand::SetUser {
                    color: dash.led_color,
                    brightness: dash.led_brightness,
                });
                let _ = RF_COMMANDS.try_send(RfCommand::SetFreq(dash.freq_mhz));
                let _ = WIFI_COMMANDS.try_send(WifiCommand::SetHopMode(dash.wifi_hop_all));
                let _ = AUDIO_COMMANDS.try_send(AudioCommand::SetVolume(dash.volume));
                let _ = IR_COMMANDS.try_send(IrCommand::SetPinMode(dash.ir_pin_mode));
                let _ = USB_COMMANDS.try_send(UsbCommand::SetKeymap(dash.keymap));
            }
        }
        AppEvent::SavedFile(lbl) | AppEvent::AudioStatus(lbl) => {
            dash.last_input_label = lbl;
            dash.show_toast(lbl);
            *toast_deadline = Some(Instant::now() + Duration::from_millis(1500));
        }
        AppEvent::AudioSpectrumUpdated => {
            if dash.active_view == ActiveView::AudioSpectrum {
                dash.dirty_body = true;
            }
        }
        AppEvent::WifiOpError(lbl) => {
            dash.last_input_label = lbl;
            dash.show_toast(lbl);
            *toast_deadline = Some(Instant::now() + Duration::from_millis(1500));
            if matches!(
                dash.active_view,
                ActiveView::WifiAttack | ActiveView::WifiScan
            ) {
                dash.clear_wifi_op();
                dash.back();
            }
        }
        AppEvent::TvBGoneProgress {
            sent,
            total,
            proto,
            done,
        } => {
            dash.tvbgone_sent = sent;
            dash.tvbgone_total = total;
            dash.tvbgone_proto = proto;
            dash.tvbgone_running = !done;
            if dash.active_view == ActiveView::IrTvBGone {
                dash.dirty_body = true;
            }
        }
        AppEvent::IrUniversalProgress {
            sent,
            total,
            brand,
            action,
            done,
        } => {
            dash.ir_univ_sent = sent;
            dash.ir_univ_total = total;
            dash.ir_univ_brand = brand;
            dash.ir_univ_action = action;
            dash.ir_univ_sweeping = !done;
            if dash.active_view == ActiveView::IrUniversal {
                dash.dirty_body = true;
            }
        }
        AppEvent::NfcStatus {
            ok,
            ver,
            rev,
            irq_low,
        } => {
            dash.nfc_hw_ok = Some(ok);
            dash.nfc_fw_ver = (ver, rev);
            dash.nfc_irq_low = irq_low;
            if dash.active_view == ActiveView::NfcLive {
                dash.dirty_body = true;
                dash.dirty_status = true;
            }
        }
        AppEvent::NfcTag {
            device_type,
            uid,
            atqa,
            sak,
            blocks,
            pages,
        } => {
            dash.last_nfc_type = Some(device_type);
            dash.last_nfc_uid = uid;
            dash.last_nfc_atqa = atqa;
            dash.last_nfc_sak = sak;
            dash.nfc_blocks = blocks;
            dash.nfc_pages = pages;
            if dash.active_view == ActiveView::NfcLive {
                dash.dirty_body = true;
                dash.dirty_status = true;
            }
        }
        AppEvent::WifiAp(ap) => {
            if dash.active_view == ActiveView::Wardriving {
                let _ = STORAGE_COMMANDS.try_send(StorageCommand::WardriveLogWifi(ap.clone()));
            }
            dash.wifi_aps.upsert(ap);
            dash.wifi_aps.sort_by_rssi();
            if matches!(
                dash.active_view,
                ActiveView::WifiScan | ActiveView::WifiDetail
            ) {
                dash.dirty_body = true;
            }
        }
        AppEvent::WifiMonitorUpdated => {
            if dash.active_view == ActiveView::WifiMonitor {
                dash.dirty_body = true;
            }
        }
        AppEvent::WifiProbesUpdated => {
            if dash.active_view == ActiveView::WifiProbeSniffer {
                dash.dirty_body = true;
            }
        }
        AppEvent::WebUiStatus {
            running,
            clients,
            requests,
        } => {
            dash.webui_running = running;
            dash.webui_clients = clients;
            dash.webui_requests = requests;
            if dash.active_view == ActiveView::WifiWebUi {
                dash.dirty_body = true;
            }
        }
        AppEvent::BleDevice(dev) => {
            if dash.active_view == ActiveView::Wardriving {
                let _ = STORAGE_COMMANDS.try_send(StorageCommand::WardriveLogBle(dev.clone()));
            }
            dash.ble_devices.upsert(dev);
            dash.ble_devices.sort_by_rssi();
            if matches!(
                dash.active_view,
                ActiveView::BleLive { advert_mode: false }
                    | ActiveView::BleDetail
                    | ActiveView::BleTrackerRadar
            ) {
                dash.dirty_body = true;
            }
        }
        AppEvent::BleAdvertTick => {
            dash.ble_advert_count = dash.ble_advert_count.saturating_add(1);
            if dash.active_view == (ActiveView::BleLive { advert_mode: true }) {
                dash.dirty_body = true;
            }
        }
        AppEvent::BleOpError(lbl) => {
            dash.last_input_label = lbl;
            dash.show_toast(lbl);
            *toast_deadline = Some(Instant::now() + Duration::from_millis(1500));
            if matches!(
                dash.active_view,
                ActiveView::BleLive { .. } | ActiveView::BleDetail
            ) {
                dash.back();
            }
        }
        AppEvent::UsbProgress {
            lines,
            reports,
            running,
        } => {
            dash.ducky_lines = lines;
            dash.ducky_reports_sent = reports;
            dash.ducky_running = running;
            if dash.active_view == ActiveView::UsbDucky {
                dash.dirty_body = true;
            }
        }
        AppEvent::Nrf24Status { detected } => {
            dash.nrf24_detected = Some(detected);
            if matches!(
                dash.active_view,
                ActiveView::Nrf24Scanner | ActiveView::Nrf24Sniffer
            ) {
                dash.dirty_body = true;
            }
        }
        AppEvent::Nrf24SpectrumReady => {
            if dash.active_view == ActiveView::Nrf24Scanner {
                dash.dirty_body = true;
            }
        }
        AppEvent::Nrf24SniffReady => {
            if dash.active_view == ActiveView::Nrf24Sniffer {
                dash.dirty_body = true;
            }
        }
        AppEvent::GpsUpdate { logging, points } => {
            dash.gps_logging = logging;
            dash.gps_points = points;
            if matches!(dash.active_view, ActiveView::ExtGps | ActiveView::Wardriving) {
                dash.dirty_body = true;
            }
        }
        AppEvent::WardriveStatus {
            active,
            wifi_logged,
            ble_logged,
            rows_written,
            filename,
        } => {
            dash.wardrive_active = active;
            dash.wardrive_wifi_logged = wifi_logged;
            dash.wardrive_ble_logged = ble_logged;
            dash.wardrive_rows_written = rows_written;
            dash.wardrive_filename = filename;
            if dash.active_view == ActiveView::Wardriving {
                dash.dirty_body = true;
            }
        }
        AppEvent::ExtSensorsReady => {
            if dash.active_view == ActiveView::ExtSensors {
                dash.dirty_body = true;
            }
        }
        AppEvent::I2cScanUpdated => {
            if dash.active_view == ActiveView::ExtI2cScan {
                dash.dirty_body = true;
            }
        }
        AppEvent::CanUpdated => {
            if dash.active_view == ActiveView::ExtCan {
                dash.dirty_body = true;
            }
        }
        AppEvent::ScriptUpdated => {
            if dash.active_view == ActiveView::ScriptRunner {
                dash.dirty_body = true;
            }
        }
    }
}
