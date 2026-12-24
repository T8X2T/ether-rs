//! UI controller task: board display renderer, logical input dispatch, and idle dimming.

#[cfg(feature = "has-led")]
use crate::hal::led::LedBrightness;
use crate::{
    boards::api::AudioDisplayMuxContract,
    hal::{
        board::{DisplayDevice, DisplayDriver},
        display::{DisplayPort, ScreenRotation},
        input::{InputEvent, NavigationDirection},
        power::ChargeState,
    },
    modules::{
        audio::rtttl::BUILTIN_RTTTLS,
        ir::protocols::TVBGONE_CODES,
        nfc::ndef::{MAX_NDEF_WRITE_BYTES, encode_ndef_text, encode_ndef_uri},
        script::api::ScriptInput,
        usb::ducky::{
            CONSUMER_MUTE, CONSUMER_NEXT_TRACK, CONSUMER_PLAY_PAUSE, CONSUMER_PREV_TRACK,
            CONSUMER_VOL_DOWN, CONSUMER_VOL_UP, HidConsumerReport, HidMouseReport, MOUSE_BTN_LEFT,
            MOUSE_BTN_RIGHT,
        },
        wifi::{attacks::BeaconSpamMode, webui},
    },
    storage::{
        flipper_fs::{ApConfig, DeviceConfig, VIEWER_WINDOW_BYTES},
        sd_browser::{EtherFolder, matches_ext},
    },
    sys::{
        bus::{
            APP_EVENTS, AUDIO_BUSY, AUDIO_COMMANDS, AUDIO_REC_SECS, AUDIO_VU_PCT, AppEvent,
            AudioCommand, BATTERY_TELEMETRY, BLE_COMMANDS, BleCommand, CopyMoveReq, EXT_COMMANDS,
            EXT_SLEEP_DONE, ExtCommand, INPUT_EVENTS, INPUT_STOP, INPUT_STOPPED, IR_COMMANDS,
            IR_TELEMETRY, IrCommand, LED_COMMANDS, LedCommand, MSC_SD_RPC_GATE, NFC_COMMANDS,
            NFC_SLEEP_DONE, NRF24_COMMANDS, NfcCommand, Nrf24Command, POWER_COMMANDS, PowerCommand,
            RF_COMMANDS, RF_SLEEP_DONE, RF_TELEMETRY, RfCommand, RfTelemetry, SCRIPT_CANCEL_EPOCH,
            SCRIPT_COMMANDS, SCRIPT_INPUT, SCRIPT_RUNNING, SD_MOUNTED, SD_QUIESCING, SD_STATUS,
            SLEEP_QUIESCE_SEQ, SLEEP_READY, STORAGE_COMMANDS, STORAGE_SLEEP_DONE, ScriptCommand,
            ShutdownMode, StorageCommand, UI_CONFIG_READY,
            UI_FIRST_FRAME_EXT, UI_FIRST_FRAME_USB, USB_COMMANDS, USB_JIGGLER_ACTIVE,
            USB_MSC_ACTIVE, USB_MSC_READ_SECTORS, USB_MSC_WRITE_SECTORS, UsbCommand,
            WEBUI_SD_RPC_GATE, WIFI_COMMANDS, WIFI_PCAP_ACTIVE_CHANNEL, WIFI_PCAP_BEACON_COUNT,
            WIFI_PCAP_EAPOL_COUNT, WIFI_TX_BEACON_COUNT, WIFI_TX_DEAUTH_COUNT, WifiCommand,
            set_active_keymap, trunc_string,
        },
        staging::{
            COPY_MOVE_REQ_STAGING, DEVICE_CONFIG_STAGING, DIR_PAGE_STAGING, FILE_PREVIEW_STAGING,
            FILE_VIEWER_STAGING, NFC_NDEF_TX_STAGING, SCRIPT_CANVAS_STAGING,
        },
    },
    ui::{
        dashboard::{ActiveView, ClipboardEntry, DashboardState, FileActionItem, WifiOpMode},
        keyboard::{KeyboardPurpose, QwertyOutcome},
        menu::MenuAction,
    },
};
use core::sync::atomic::{AtomicU32, Ordering};
use embassy_futures::select::{Either4, Either6, select4, select6};
use embassy_time::{Duration, Instant, Timer};
use heapless::String;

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
fn send_list_path(path: &str, page: usize) {
    let _ = STORAGE_COMMANDS.try_send(StorageCommand::ListPath {
        path: trunc_string(path),
        page,
    });
}

#[inline(never)]
fn send_inspect_path(path: &str, filename: &str) {
    let _ = STORAGE_COMMANDS.try_send(StorageCommand::InspectPath {
        path: trunc_string(path),
        filename: trunc_string(filename),
    });
}

#[inline(never)]
fn send_load_viewer(path: &str, filename: &str, offset: u32) {
    let _ = STORAGE_COMMANDS.try_send(StorageCommand::LoadViewerWindow {
        path: trunc_string(path),
        filename: trunc_string(filename),
        offset,
    });
}

#[inline(never)]
fn send_load_sub(path: &str, filename: &str) {
    let _ = STORAGE_COMMANDS.try_send(StorageCommand::LoadSubForTx {
        path: trunc_string(path),
        filename: trunc_string(filename),
    });
}

#[inline(never)]
fn send_load_ir(path: &str, filename: &str, signal_idx: usize) {
    let _ = STORAGE_COMMANDS.try_send(StorageCommand::LoadIrForTx {
        path: trunc_string(path),
        filename: trunc_string(filename),
        signal_idx,
    });
}

#[inline(never)]
fn send_load_ducky(path: &str, filename: &str) {
    let _ = STORAGE_COMMANDS.try_send(StorageCommand::LoadDuckyForHid {
        path: trunc_string(path),
        filename: trunc_string(filename),
    });
}

#[inline(never)]
fn send_load_script(path: &str, filename: &str, cancel_epoch: u32) {
    let _ = STORAGE_COMMANDS.try_send(StorageCommand::LoadScriptForVm {
        path: trunc_string(path),
        filename: trunc_string(filename),
        cancel_epoch,
    });
}

#[inline(never)]
fn send_load_nfc(path: &str, filename: &str, emulate: bool) {
    let _ = STORAGE_COMMANDS.try_send(StorageCommand::LoadNfcForAction {
        path: trunc_string(path),
        filename: trunc_string(filename),
        emulate,
    });
}

#[inline(never)]
fn send_delete_entry(path: &str, name: &str, page: usize) {
    let _ = STORAGE_COMMANDS.try_send(StorageCommand::DeleteEntry {
        path: trunc_string(path),
        name: trunc_string(name),
        page,
    });
}

#[inline(never)]
fn send_rename_file(path: &str, old_name: &str, new_name: &str, page: usize) {
    let _ = STORAGE_COMMANDS.try_send(StorageCommand::RenameFile {
        path: trunc_string(path),
        old_name: trunc_string(old_name),
        new_name: trunc_string(new_name),
        page,
    });
}

#[inline(never)]
fn send_make_dir(path: &str, dirname: &str, page: usize) {
    let _ = STORAGE_COMMANDS.try_send(StorageCommand::MakeDir {
        path: trunc_string(path),
        dirname: trunc_string(dirname),
        page,
    });
}

#[inline(never)]
fn send_app_toast(msg: &'static str) {
    let _ = APP_EVENTS.try_send(AppEvent::SavedFile(msg));
}

#[inline(never)]
fn send_wifi_stop() {
    let _ = WIFI_COMMANDS.try_send(WifiCommand::Stop);
}

#[inline(never)]
fn send_audio_stop() {
    let _ = AUDIO_COMMANDS.try_send(AudioCommand::Stop);
}

#[inline(never)]
fn send_audio_set_vol(volume: u8) {
    let _ = AUDIO_COMMANDS.try_send(AudioCommand::SetVolume(volume));
}

#[inline(never)]
fn send_audio_play_builtin(volume: u8, idx: u8, sine: bool) {
    let _ = AUDIO_COMMANDS.try_send(AudioCommand::SetVolume(volume));
    let _ = AUDIO_COMMANDS.try_send(AudioCommand::PlayBuiltinRtttl { idx, sine });
}

#[inline(never)]
fn send_audio_start_mic() {
    let _ = AUDIO_COMMANDS.try_send(AudioCommand::StartMicRec);
}

#[inline(never)]
fn send_audio_start_spectrum() {
    let _ = AUDIO_COMMANDS.try_send(AudioCommand::StartSpectrum);
}

#[inline(never)]
fn send_audio_play_wav(volume: u8, path: &str, filename: &str) {
    let _ = AUDIO_COMMANDS.try_send(AudioCommand::SetVolume(volume));
    let _ = AUDIO_COMMANDS.try_send(AudioCommand::PlayWav {
        path: trunc_string(path),
        filename: trunc_string(filename),
    });
}

#[inline(never)]
fn send_audio_play_rtttl_file(volume: u8, path: &str, filename: &str, sine: bool) {
    let _ = AUDIO_COMMANDS.try_send(AudioCommand::SetVolume(volume));
    let _ = AUDIO_COMMANDS.try_send(AudioCommand::PlayRtttlFile {
        path: trunc_string(path),
        filename: trunc_string(filename),
        sine,
    });
}

#[inline(never)]
fn send_copy_move_from_clipboard(dash: &mut DashboardState) {
    let Some(clip) = dash.clipboard.clone() else {
        return;
    };
    let folder = dash.dir_page.folder;
    dash.active_view = ActiveView::FileBrowser(folder);
    dash.active_title = "SD Explorer";
    dash.dir_loading = true;
    dash.dirty_status = true;
    dash.dirty_body = true;
    let is_move = clip.is_move;
    if is_move {
        dash.clipboard = None;
    }
    COPY_MOVE_REQ_STAGING.lock(|cell| {
        *cell.borrow_mut() = Some(CopyMoveReq {
            src_path: clip.src_path,
            src_name: clip.src_name,
            dst_path: dash.dir_path.clone(),
            dst_name: String::new(),
            page: dash.dir_page.page,
            is_move,
        });
    });
    let _ = STORAGE_COMMANDS.try_send(StorageCommand::RunCopyMove);
}

#[inline(never)]
async fn sync_and_save_config(dash: &DashboardState) {
    let should_save = {
        let mut slot = DEVICE_CONFIG_STAGING.lock().await;
        if let Some(cfg) = slot.as_mut() {
            cfg.display_brightness = dash.display_brightness;
            cfg.led_color = dash.led_color;
            cfg.led_brightness = dash.led_brightness;
            cfg.rf_freq_mhz_x100 = (dash.freq_mhz * 100.0 + 0.5) as u32;
            cfg.wifi_hop_all = dash.wifi_hop_all;
            cfg.theme = dash.theme;
            cfg.rotation = dash.rotation;
            cfg.screen_timeout_s = dash.screen_timeout_s;
            cfg.boot_app = dash.boot_app;
            cfg.keymap = dash.keymap;
            cfg.volume = dash.volume;
            cfg.ir_pin_mode = dash.ir_pin_mode;
            cfg.favorites = dash.favorites;
            cfg.wifi_sta_ssid = dash.wifi_sta_ssid.clone();
            cfg.wifi_sta_pass = dash.wifi_sta_pass.clone();
            true
        } else {
            false
        }
    };
    if should_save {
        let _ = STORAGE_COMMANDS.try_send(StorageCommand::SaveConfig);
    }
}

#[inline(never)]
fn apply_config_to_dashboard(dash: &mut DashboardState, cfg: &DeviceConfig) {
    dash.display_brightness = cfg.display_brightness;
    dash.led_color = cfg.led_color;
    dash.led_brightness = cfg.led_brightness;
    dash.freq_mhz = cfg.rf_freq_mhz_x100 as f64 / 100.0;
    dash.wifi_hop_all = cfg.wifi_hop_all;
    dash.theme = cfg.theme;
    dash.rotation = cfg.rotation;
    dash.screen_timeout_s = cfg.screen_timeout_s;
    dash.boot_app = cfg.boot_app;
    dash.keymap = cfg.keymap;
    dash.volume = cfg.volume;
    dash.ir_pin_mode = cfg.ir_pin_mode;
    dash.favorites = cfg.favorites;
    dash.wifi_sta_ssid = cfg.wifi_sta_ssid.clone();
    dash.wifi_sta_pass = cfg.wifi_sta_pass.clone();
    set_active_keymap(dash.keymap);
}

#[inline(never)]
async fn handle_qwerty_submit(purpose: KeyboardPurpose, dash: &mut DashboardState) {
    match purpose {
        KeyboardPurpose::Mkdir => {
            let mut dirname: String<16> = String::new();
            for ch in dash.qwerty.buf.chars().take(16) {
                let _ = dirname.push(ch);
            }
            dash.close_qwerty();
            dash.dir_loading = true;
            send_make_dir(dash.dir_path.as_str(), dirname.as_str(), dash.dir_page.page);
        }
        KeyboardPurpose::RenameFile => {
            let mut new_name: String<16> = String::new();
            for ch in dash.qwerty.buf.chars().take(16) {
                let _ = new_name.push(ch);
            }
            dash.close_qwerty();
            dash.dir_loading = true;
            send_rename_file(
                dash.dir_path.as_str(),
                dash.file_action_target.as_str(),
                new_name.as_str(),
                dash.dir_page.page,
            );
        }
        KeyboardPurpose::SoftApSsid => {
            dash.pending_ssid.clear();
            for ch in dash.qwerty.buf.chars().take(32) {
                let _ = dash.pending_ssid.push(ch);
            }
            let cur_ap = webui::get_ap_config();
            let ret_v = dash.qwerty_return_view;
            let ret_t = dash.qwerty_return_title;
            dash.open_qwerty(
                KeyboardPurpose::SoftApPass,
                cur_ap.pass.as_str(),
                ret_v,
                ret_t,
            );
        }
        KeyboardPurpose::SoftApPass => {
            let mut pass: String<64> = String::new();
            for ch in dash.qwerty.buf.chars().take(63) {
                let _ = pass.push(ch);
            }
            let cfg = ApConfig {
                ssid: dash.pending_ssid.clone(),
                pass,
            };
            webui::set_ap_config(cfg.clone());
            let saved_sd = webui::save_ap_config_to_sd(&cfg).await;
            dash.close_qwerty();
            let _ = APP_EVENTS.try_send(AppEvent::SavedFile(if saved_sd {
                "AP CONFIG SAVED"
            } else {
                "AP SET (RAM ONLY)"
            }));
        }
        KeyboardPurpose::WifiStaSsid => {
            dash.pending_ssid.clear();
            for ch in dash.qwerty.buf.chars().take(32) {
                let _ = dash.pending_ssid.push(ch);
            }
            let init_pass = if dash.pending_ssid == dash.wifi_sta_ssid {
                dash.wifi_sta_pass.clone()
            } else {
                String::new()
            };
            let ret_v = dash.qwerty_return_view;
            let ret_t = dash.qwerty_return_title;
            dash.open_qwerty(
                KeyboardPurpose::WifiStaPass,
                init_pass.as_str(),
                ret_v,
                ret_t,
            );
        }
        KeyboardPurpose::WifiStaPass => {
            let mut pass: String<64> = String::new();
            for ch in dash.qwerty.buf.chars().take(63) {
                let _ = pass.push(ch);
            }
            dash.wifi_sta_ssid = dash.pending_ssid.clone();
            dash.wifi_sta_pass = pass.clone();
            sync_and_save_config(dash).await;
            dash.close_qwerty();
            let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
            let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
            let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
            let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
            let _ = WIFI_COMMANDS.try_send(WifiCommand::StartSta {
                ssid: dash.wifi_sta_ssid.clone(),
                password: pass,
            });
            let _ = APP_EVENTS.try_send(AppEvent::SavedFile("CONNECTING..."));
        }
        KeyboardPurpose::SubGhzHex => {
            if let Some(val) = dash.qwerty.parse_hex_u32() {
                dash.custom_tx_payload = val & 0x00FF_FFFF;
            }
            dash.close_qwerty();
        }
        KeyboardPurpose::SubGhzLabel => {
            dash.custom_tx_label.clear();
            for ch in dash.qwerty.buf.chars().take(12) {
                let _ = dash.custom_tx_label.push(ch);
            }
            dash.close_qwerty();
        }
        KeyboardPurpose::NfcNdefUrl | KeyboardPurpose::NfcNdefText => {
            let mut raw = [0u8; MAX_NDEF_WRITE_BYTES];
            let encoded = if purpose == KeyboardPurpose::NfcNdefUrl {
                encode_ndef_uri(dash.qwerty.buf.as_str(), &mut raw)
            } else {
                encode_ndef_text(dash.qwerty.buf.as_str(), &mut raw)
            };
            dash.close_qwerty();
            if let Ok(len) = encoded {
                {
                    let mut slot = NFC_NDEF_TX_STAGING.lock().await;
                    slot.clear();
                    let _ = slot.extend_from_slice(&raw[..len]);
                }
                dash.active_view = ActiveView::NfcLive;
                dash.active_title = if purpose == KeyboardPurpose::NfcNdefUrl {
                    "Tap NTAG: Write URL"
                } else {
                    "Tap NTAG: Write Text"
                };
                dash.dirty_status = true;
                dash.dirty_body = true;
                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                let _ = NFC_COMMANDS.try_send(NfcCommand::StartWriteNdef);
            }
        }
    }
}

#[inline(never)]
async fn handle_navigation(direction: NavigationDirection, count: u8, dash: &mut DashboardState) {
    let sign = match direction {
        NavigationDirection::Up | NavigationDirection::Left => -1i8,
        NavigationDirection::Down | NavigationDirection::Right => 1i8,
    };
    let magnitude = count.min(i8::MAX as u8) as i8;
    let mut step = sign.saturating_mul(magnitude);
    if dash.rotation == ScreenRotation::Deg180 {
        step = step.saturating_neg();
    }
    if step == 0 {
        return;
    }

    if dash.active_view == ActiveView::FilePreview
        && matches_ext(dash.file_preview.name.as_str(), "NFC")
    {
        dash.open_nfc_inspector(true);
    } else if dash.active_view == ActiveView::FileViewer {
        const VIEWER_VISIBLE_ROWS: usize = 6;
        let total_rows = {
            let vw = crate::sys::staging::FILE_VIEWER_STAGING.lock().await;
            if let Some(win) = vw.as_ref() {
                if dash.viewer_hex_mode {
                    win.slice().len().div_ceil(8).max(1)
                } else {
                    crate::storage::flipper_fs::format_viewer_text_page(
                        win.slice(),
                        0,
                        48,
                        VIEWER_VISIBLE_ROWS,
                    )
                    .1
                }
            } else {
                1
            }
        };
        let max_scroll = total_rows.saturating_sub(VIEWER_VISIBLE_ROWS);
        if step < 0 && dash.viewer_scroll == 0 && dash.viewer_window_offset > 0 {
            let new_off = dash.viewer_window_offset.saturating_sub(1024);
            dash.viewer_window_offset = new_off;
            dash.viewer_scroll = if dash.viewer_hex_mode { 128 } else { 16 };
            let fname = if dash.file_action_target.is_empty() {
                dash.file_preview.name.as_str()
            } else {
                dash.file_action_target.as_str()
            };
            send_load_viewer(dash.dir_path.as_str(), fname, new_off);
        } else {
            dash.move_selection(step);
            dash.viewer_scroll = dash.viewer_scroll.min(max_scroll);
            if step > 0
                && dash.viewer_scroll >= max_scroll
                && dash
                    .viewer_window_offset
                    .saturating_add(VIEWER_WINDOW_BYTES as u32)
                    < dash.viewer_total_size
            {
                let new_off = dash.viewer_window_offset.saturating_add(1024);
                dash.viewer_window_offset = new_off;
                dash.viewer_scroll = if dash.viewer_hex_mode {
                    dash.viewer_scroll.saturating_sub(128)
                } else {
                    dash.viewer_scroll.saturating_sub(16)
                };
                let fname = if dash.file_action_target.is_empty() {
                    dash.file_preview.name.as_str()
                } else {
                    dash.file_action_target.as_str()
                };
                send_load_viewer(dash.dir_path.as_str(), fname, new_off);
            }
        }
    } else if dash.active_view == ActiveView::ScriptRunner {
        let ev = if step > 0 {
            ScriptInput::Right
        } else {
            ScriptInput::Left
        };
        let _ = SCRIPT_INPUT.try_send(ev);
    } else {
        dash.move_selection(step);
        if dash.active_view == ActiveView::Nrf24Sniffer {
            let _ = NRF24_COMMANDS.try_send(Nrf24Command::SetChannel(dash.nrf24_channel));
        }
    }
}

#[inline(never)]
async fn handle_input_event(
    event: InputEvent,
    dash: &mut DashboardState,
    display: &mut impl DisplayPort,
) {
    match event {
        InputEvent::Up => handle_navigation(NavigationDirection::Up, 1, dash).await,
        InputEvent::Down => handle_navigation(NavigationDirection::Down, 1, dash).await,
        InputEvent::Left => handle_navigation(NavigationDirection::Left, 1, dash).await,
        InputEvent::Right => handle_navigation(NavigationDirection::Right, 1, dash).await,
        InputEvent::Repeat { direction, count } => {
            handle_navigation(direction, count, dash).await;
        }
        InputEvent::Select => {
            dash.record_input(0, "SEL");
            match dash.active_view {
                ActiveView::SubGhzLive => {
                    let _ = RF_COMMANDS.try_send(RfCommand::TransmitRaw);
                }
                ActiveView::SubGhzWaterfall => {
                    let freq = dash.waterfall_jump_to_rx();
                    crate::modules::rf::waterfall::close_waterfall().await;
                    let _ = RF_COMMANDS.try_send(RfCommand::SetFreq(freq));
                    let _ = RF_COMMANDS.try_send(RfCommand::StartRx);
                }
                ActiveView::SubGhzCustomTx => {
                    if dash.custom_tx_press_select() {
                        let (decoded, raw_pattern) = dash.build_custom_tx_frame();
                        let _ = RF_COMMANDS.try_send(RfCommand::TransmitCustom {
                            freq_mhz: dash.custom_tx_freq_mhz,
                            preset: dash.custom_tx_mod.profile(),
                            decoded,
                            raw_pattern,
                            repeats: dash.custom_tx_repeats,
                        });
                        dash.last_input_label = "RF TX";
                        let _ = APP_EVENTS.try_send(AppEvent::SavedFile("RF CUSTOM TX SENT"));
                    }
                }
                ActiveView::IrLive => {
                    if let Some(frame) = dash.last_ir {
                        let _ = IR_COMMANDS.try_send(IrCommand::SendFrame(frame));
                    } else if dash.ir_raw_pulses > 0 {
                        let _ = IR_COMMANDS.try_send(IrCommand::SendRaw { freq_hz: 38_000 });
                    }
                }
                ActiveView::IrUniversal => {
                    if dash.ir_univ_sweeping {
                        let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                        dash.ir_univ_sweeping = false;
                        dash.dirty_body = true;
                    } else if dash.ir_univ_selected == 0 {
                        dash.ir_univ_category = dash.ir_univ_category.next();
                        dash.ir_univ_total = dash.ir_univ_category.codes().len() as u8;
                        dash.dirty_body = true;
                    } else if dash.ir_univ_selected == 1 {
                        let cat = dash.ir_univ_category;
                        dash.ir_univ_sweeping = true;
                        dash.ir_univ_sent = 0;
                        dash.ir_univ_total = cat.codes().len() as u8;
                        dash.ir_univ_brand = "Starting";
                        dash.ir_univ_action = "";
                        dash.dirty_body = true;
                        let _ =
                            IR_COMMANDS.try_send(IrCommand::StartUniversalSweep { category: cat });
                    } else if let Some(entry) =
                        dash.ir_univ_category.codes().get(dash.ir_univ_selected - 2)
                    {
                        let _ = IR_COMMANDS.try_send(IrCommand::SendFrame(entry.frame));
                        let _ = APP_EVENTS.try_send(AppEvent::SavedFile(entry.brand));
                    }
                }
                ActiveView::NfcLive => {
                    dash.last_nfc_type = None;
                    dash.last_nfc_uid.clear();
                    dash.last_nfc_atqa = [0; 2];
                    dash.last_nfc_sak = 0;
                    dash.nfc_blocks = 0;
                    dash.nfc_pages = 0;
                    dash.dirty_body = true;
                    match dash.active_title {
                        "EMV Reader" => {
                            let _ = NFC_COMMANDS.try_send(NfcCommand::StartEmv);
                        }
                        "SRIX4K / ST25TB" => {
                            let _ = NFC_COMMANDS.try_send(NfcCommand::StartSrix);
                        }
                        title => {
                            let dump = title == "NFC Dump";
                            let _ = NFC_COMMANDS.try_send(NfcCommand::StartPoll { dump });
                        }
                    }
                }
                ActiveView::NfcInspector => {
                    dash.last_input_label = "NFC WRITE";
                    let _ = NFC_COMMANDS.try_send(NfcCommand::StartWrite);
                    let _ = APP_EVENTS.try_send(AppEvent::SavedFile("PRESENT TAG TO WRITE"));
                }
                ActiveView::WifiScan => {
                    let _ = dash.open_wifi_detail();
                }
                ActiveView::WifiDetail => {
                    let ap_opt = dash
                        .wifi_aps
                        .as_slice()
                        .iter()
                        .find(|a| a.bssid == dash.wifi_detail_bssid)
                        .or_else(|| dash.wifi_aps.as_slice().get(dash.wifi_selected))
                        .cloned();
                    if let Some(ap) = ap_opt {
                        if ap.hidden_ssid || ap.ssid.is_empty() {
                            dash.open_qwerty(
                                KeyboardPurpose::WifiStaSsid,
                                "",
                                ActiveView::WifiDetail,
                                "AP Detail",
                            );
                        } else {
                            dash.pending_ssid = ap.ssid.clone();
                            let init_pass = if dash.wifi_sta_ssid == ap.ssid {
                                dash.wifi_sta_pass.clone()
                            } else {
                                String::new()
                            };
                            dash.open_qwerty(
                                KeyboardPurpose::WifiStaPass,
                                init_pass.as_str(),
                                ActiveView::WifiDetail,
                                "AP Detail",
                            );
                        }
                    }
                }
                ActiveView::WifiWebUi => {
                    let ap = webui::get_ap_config();
                    dash.open_qwerty(
                        KeyboardPurpose::SoftApSsid,
                        ap.ssid.as_str(),
                        ActiveView::WifiWebUi,
                        "Wi-Fi WebUI",
                    );
                }
                ActiveView::WifiAttack => {
                    send_wifi_stop();
                    dash.clear_wifi_op();
                    dash.back();
                }
                ActiveView::WifiProbeSniffer => {
                    #[cfg(feature = "has-wifi")]
                    {
                        let mut tbl = crate::sys::staging::WIFI_PROBE_STAGING.lock().await;
                        tbl.clear();
                    }
                    dash.probe_selected = 0;
                    dash.dirty_body = true;
                }
                ActiveView::AudioPlayer => {
                    if dash.audio_selected < BUILTIN_RTTTLS.len() {
                        send_audio_play_builtin(
                            dash.volume,
                            dash.audio_selected as u8,
                            dash.audio_sine_wave,
                        );
                    } else if dash.audio_selected == BUILTIN_RTTTLS.len() {
                        dash.audio_sine_wave = !dash.audio_sine_wave;
                        dash.dirty_body = true;
                    } else {
                        send_audio_stop();
                        dash.enter_file_browser(
                            EtherFolder::Audio,
                            EtherFolder::Audio.full_path(),
                            "Files /audio",
                        );
                        send_list_path(dash.dir_path.as_str(), 0);
                    }
                }
                ActiveView::AudioMic => {
                    if AUDIO_BUSY.load(Ordering::Acquire) {
                        send_audio_stop();
                    } else {
                        dash.audio_vu_pct = 0;
                        dash.audio_rec_secs = 0;
                        dash.dirty_body = true;
                        send_audio_start_mic();
                    }
                }
                ActiveView::Nrf24Sniffer => {
                    dash.nrf24_rate = dash.nrf24_rate.next();
                    dash.dirty_body = true;
                    let _ = NRF24_COMMANDS.try_send(Nrf24Command::SetRate(dash.nrf24_rate));
                }
                ActiveView::ExtGps => {
                    let _ = EXT_COMMANDS.try_send(ExtCommand::ToggleGpsLog);
                }
                ActiveView::ExtCan => {
                    if dash.can_mode == crate::modules::ext::can::CanBusMode::Normal {
                        #[cfg(feature = "has-grove-sensors")]
                        let frame_opt = {
                            let tbl = crate::sys::staging::CAN_TABLE_STAGING.lock().await;
                            let frames = tbl.as_slice();
                            if frames.is_empty() {
                                None
                            } else {
                                Some(frames[dash.can_selected.min(frames.len() - 1)])
                            }
                        };
                        #[cfg(not(feature = "has-grove-sensors"))]
                        let frame_opt: Option<crate::modules::ext::can::CanFrameRecord> = None;
                        if let Some(rec) = frame_opt {
                            let _ = EXT_COMMANDS.try_send(ExtCommand::ReplayCanFrame(rec));
                        } else {
                            dash.can_bitrate = dash.can_bitrate.next();
                            dash.dirty_body = true;
                            let _ = EXT_COMMANDS.try_send(ExtCommand::StartCan {
                                bitrate: dash.can_bitrate,
                                mode: dash.can_mode,
                            });
                        }
                    } else {
                        dash.can_bitrate = dash.can_bitrate.next();
                        dash.dirty_body = true;
                        let _ = EXT_COMMANDS.try_send(ExtCommand::StartCan {
                            bitrate: dash.can_bitrate,
                            mode: dash.can_mode,
                        });
                    }
                }
                ActiveView::ExtI2cScan => {
                    dash.i2c_scan_selected = 0;
                    dash.dirty_body = true;
                    let _ = EXT_COMMANDS.try_send(ExtCommand::StartI2cScan);
                }
                ActiveView::ScriptRunner => {
                    let _ = SCRIPT_INPUT.try_send(ScriptInput::Select);
                }
                ActiveView::BleLive { advert_mode: false } => {
                    let _ = dash.open_ble_detail();
                }
                ActiveView::FileViewer => {
                    dash.toggle_viewer_mode();
                }
                ActiveView::FileActions => {
                    let actions = dash.available_file_actions();
                    if let Some(&act) = actions.get(dash.file_action_selected) {
                        match act {
                            FileActionItem::RunScript => {
                                dash.enter_script_runner();
                                let cancel_epoch = SCRIPT_CANCEL_EPOCH.load(Ordering::Acquire);
                                send_load_script(
                                    dash.dir_path.as_str(),
                                    dash.file_action_target.as_str(),
                                    cancel_epoch,
                                );
                            }
                            FileActionItem::ViewTextHex => {
                                dash.open_file_viewer(0);
                                send_load_viewer(
                                    dash.dir_path.as_str(),
                                    dash.file_action_target.as_str(),
                                    0,
                                );
                            }
                            FileActionItem::Copy | FileActionItem::Move => {
                                let is_move = act == FileActionItem::Move;
                                dash.clipboard = Some(ClipboardEntry {
                                    src_path: dash.dir_path.clone(),
                                    src_name: dash.file_action_target.clone(),
                                    is_dir: dash.file_action_is_dir,
                                    is_move,
                                });
                                dash.back();
                                let _ = APP_EVENTS.try_send(AppEvent::SavedFile(if is_move {
                                    "CUT TO CLIPBOARD"
                                } else {
                                    "COPIED TO CLIPBOARD"
                                }));
                            }
                            FileActionItem::Paste => {
                                send_copy_move_from_clipboard(dash);
                            }
                            FileActionItem::Mkdir => {
                                let folder = dash.dir_page.folder;
                                dash.open_qwerty(
                                    KeyboardPurpose::Mkdir,
                                    "",
                                    ActiveView::FileBrowser(folder),
                                    "SD Explorer",
                                );
                            }
                            FileActionItem::Rename => {
                                let initial = dash.file_action_target.clone();
                                let folder = dash.dir_page.folder;
                                dash.open_qwerty(
                                    KeyboardPurpose::RenameFile,
                                    initial.as_str(),
                                    ActiveView::FileBrowser(folder),
                                    "SD Explorer",
                                );
                            }
                            FileActionItem::Delete => {
                                dash.open_confirm_delete();
                            }
                            FileActionItem::NextPage => {
                                let next_page =
                                    (dash.dir_page.page + 1) % dash.dir_page.total_pages().max(1);
                                let folder = dash.dir_page.folder;
                                dash.active_view = ActiveView::FileBrowser(folder);
                                dash.active_title = "SD Explorer";
                                dash.dir_loading = true;
                                dash.dirty_status = true;
                                dash.dirty_body = true;
                                send_list_path(dash.dir_path.as_str(), next_page);
                            }
                        }
                    }
                }
                ActiveView::ConfirmDelete => {
                    if dash.confirm_delete_yes {
                        let folder = dash.dir_page.folder;
                        dash.active_view = ActiveView::FileBrowser(folder);
                        dash.active_title = "SD Explorer";
                        dash.dir_loading = true;
                        dash.dirty_status = true;
                        dash.dirty_body = true;
                        send_delete_entry(
                            dash.dir_path.as_str(),
                            dash.file_action_target.as_str(),
                            dash.dir_page.page,
                        );
                    } else {
                        dash.back();
                    }
                }
                ActiveView::QwertyKeyboard => match dash.qwerty.press_select() {
                    QwertyOutcome::Editing => {
                        dash.dirty_body = true;
                    }
                    QwertyOutcome::Cancelled(_) => {
                        dash.close_qwerty();
                    }
                    QwertyOutcome::Submitted(purpose) => {
                        handle_qwerty_submit(purpose, dash).await;
                    }
                },
                ActiveView::FileBrowser(_) => {
                    if let Some(entry) = dash.selected_dir_entry().cloned() {
                        if entry.is_dir {
                            if dash.navigate_selected_dir() {
                                send_list_path(dash.dir_path.as_str(), 0);
                            }
                        } else {
                            send_inspect_path(dash.dir_path.as_str(), entry.name.as_str());
                        }
                    }
                }
                ActiveView::UsbDucky => {
                    dash.ducky_reports_sent = 0;
                    dash.ducky_lines = 0;
                    dash.ducky_running = true;
                    dash.dirty_body = true;
                    if dash.ducky_script_name.as_str() == "QUICK_TEST.TXT" {
                        let _ = USB_COMMANDS.try_send(UsbCommand::RunQuickTest);
                    } else {
                        send_load_ducky(dash.dir_path.as_str(), dash.ducky_script_name.as_str());
                    }
                }
                ActiveView::UsbRemote => match dash.usb_remote_selected {
                    0 => {
                        dash.usb_jiggler_on = !dash.usb_jiggler_on;
                        dash.dirty_body = true;
                        let _ = USB_COMMANDS.try_send(if dash.usb_jiggler_on {
                            UsbCommand::StartJiggler
                        } else {
                            UsbCommand::StopJiggler
                        });
                    }
                    1 => {
                        let _ = USB_COMMANDS.try_send(UsbCommand::SendMouse(HidMouseReport {
                            buttons: MOUSE_BTN_LEFT,
                            x: 0,
                            y: 0,
                            wheel: 0,
                        }));
                    }
                    2 => {
                        let _ = USB_COMMANDS.try_send(UsbCommand::SendMouse(HidMouseReport {
                            buttons: MOUSE_BTN_RIGHT,
                            x: 0,
                            y: 0,
                            wheel: 0,
                        }));
                    }
                    3 => {
                        let _ =
                            USB_COMMANDS.try_send(UsbCommand::SendConsumer(HidConsumerReport {
                                usage: CONSUMER_VOL_UP,
                            }));
                    }
                    4 => {
                        let _ =
                            USB_COMMANDS.try_send(UsbCommand::SendConsumer(HidConsumerReport {
                                usage: CONSUMER_VOL_DOWN,
                            }));
                    }
                    5 => {
                        let _ =
                            USB_COMMANDS.try_send(UsbCommand::SendConsumer(HidConsumerReport {
                                usage: CONSUMER_MUTE,
                            }));
                    }
                    6 => {
                        let _ =
                            USB_COMMANDS.try_send(UsbCommand::SendConsumer(HidConsumerReport {
                                usage: CONSUMER_PLAY_PAUSE,
                            }));
                    }
                    7 => {
                        let _ =
                            USB_COMMANDS.try_send(UsbCommand::SendConsumer(HidConsumerReport {
                                usage: CONSUMER_NEXT_TRACK,
                            }));
                    }
                    _ => {
                        let _ =
                            USB_COMMANDS.try_send(UsbCommand::SendConsumer(HidConsumerReport {
                                usage: CONSUMER_PREV_TRACK,
                            }));
                    }
                },
                ActiveView::UsbMsc => {
                    dash.usb_msc_mounted = !dash.usb_msc_mounted;
                    dash.dirty_body = true;
                    let _ = USB_COMMANDS.try_send(if dash.usb_msc_mounted {
                        UsbCommand::StartMsc
                    } else {
                        UsbCommand::StopMsc
                    });
                }
                ActiveView::FilePreview => {
                    if matches_ext(dash.file_preview.name.as_str(), "SUB") {
                        dash.last_input_label = "TX .SUB";
                        send_load_sub(dash.dir_path.as_str(), dash.file_preview.name.as_str());
                    } else if matches_ext(dash.file_preview.name.as_str(), "IR") {
                        dash.last_input_label = "TX .IR";
                        send_load_ir(
                            dash.dir_path.as_str(),
                            dash.file_preview.name.as_str(),
                            dash.ir_signal_selected,
                        );
                    } else if matches_ext(dash.file_preview.name.as_str(), "NFC") {
                        dash.last_input_label = "NFC WRITE";
                        send_load_nfc(
                            dash.dir_path.as_str(),
                            dash.file_preview.name.as_str(),
                            false,
                        );
                    } else if matches_ext(dash.file_preview.name.as_str(), "WAV") {
                        if AUDIO_BUSY.load(Ordering::Acquire) {
                            send_audio_stop();
                        } else {
                            dash.last_input_label = "PLAY WAV";
                            send_audio_play_wav(
                                dash.volume,
                                dash.dir_path.as_str(),
                                dash.file_preview.name.as_str(),
                            );
                        }
                    } else if matches_ext(dash.file_preview.name.as_str(), "RTTTL")
                        || (matches_ext(dash.file_preview.name.as_str(), "TXT")
                            && dash.dir_path.as_str().contains("audio"))
                    {
                        if AUDIO_BUSY.load(Ordering::Acquire) {
                            send_audio_stop();
                        } else {
                            dash.last_input_label = "PLAY RTTTL";
                            send_audio_play_rtttl_file(
                                dash.volume,
                                dash.dir_path.as_str(),
                                dash.file_preview.name.as_str(),
                                dash.audio_sine_wave,
                            );
                        }
                    } else if matches_ext(dash.file_preview.name.as_str(), "JS")
                        || matches_ext(dash.file_preview.name.as_str(), "BJS")
                    {
                        dash.last_input_label = "RUN BJS";
                        dash.enter_script_runner();
                        let cancel_epoch = SCRIPT_CANCEL_EPOCH.load(Ordering::Acquire);
                        send_load_script(
                            dash.dir_path.as_str(),
                            dash.file_preview.name.as_str(),
                            cancel_epoch,
                        );
                    } else if matches_ext(dash.file_preview.name.as_str(), "TXT")
                        && dash.dir_path.as_str().contains("scripts")
                    {
                        dash.last_input_label = "RUN HID";
                        let fname = dash.file_preview.name.clone();
                        dash.enter_ducky_view(fname.as_str());
                        send_load_ducky(dash.dir_path.as_str(), fname.as_str());
                    } else {
                        dash.file_action_target = dash.file_preview.name.clone();
                        dash.open_file_viewer(dash.file_preview.size_bytes);
                    }
                }
                ActiveView::SubGhzAnalyzer => {
                    let target_freq = dash.analyzer_hold.target_freq_mhz(dash.analyzer_peak_idx);
                    dash.freq_mhz = target_freq;
                    dash.active_view = ActiveView::SubGhzLive;
                    dash.active_title = "Sub-GHz Capture";
                    dash.dirty_status = true;
                    dash.dirty_body = true;
                    let _ = RF_COMMANDS.try_send(RfCommand::SetFreq(target_freq));
                    let _ = RF_COMMANDS.try_send(RfCommand::StartRx);
                    send_app_toast("LOCKED -> RAW RX");
                }
                ActiveView::BatteryPmic => {
                    #[cfg(feature = "has-battery-gauge")]
                    {
                        dash.otg_boost = !dash.otg_boost;
                        let _ = POWER_COMMANDS.try_send(PowerCommand::SetOtg(dash.otg_boost));
                        dash.dirty_body = true;
                        send_app_toast(if dash.otg_boost {
                            "5V OTG BOOST: ON"
                        } else {
                            "5V OTG BOOST: OFF"
                        });
                    }
                }
                ActiveView::SdInfo => {
                    let _ = STORAGE_COMMANDS.try_send(StorageCommand::MountRefresh);
                }
                ActiveView::Menu => {
                    if let Some(action) = dash.select() {
                        let mut save_cfg = false;
                        match action {
                            MenuAction::SubGhzRead => {
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                send_wifi_stop();
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = RF_COMMANDS.try_send(RfCommand::StartRx);
                            }
                            MenuAction::SubGhzFreqAnalyzer => {
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                send_wifi_stop();
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = RF_COMMANDS.try_send(RfCommand::StartAnalyzer);
                            }
                            MenuAction::SubGhzWaterfall => {
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                send_wifi_stop();
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                dash.waterfall_psram_ok =
                                    crate::modules::rf::waterfall::open_waterfall(
                                        dash.waterfall_band_idx,
                                    )
                                    .await;
                                dash.dirty_body = true;
                                let _ = RF_COMMANDS.try_send(RfCommand::StartWaterfall {
                                    band_idx: dash.waterfall_band_idx,
                                });
                            }
                            MenuAction::SubGhzCustomTx => {
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                send_wifi_stop();
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                            }
                            MenuAction::SubGhzCycleFreq => {
                                let _ = RF_COMMANDS.try_send(RfCommand::SetFreq(dash.freq_mhz));
                                sync_and_save_config(dash).await;
                            }
                            MenuAction::IrRead => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                send_wifi_stop();
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = IR_COMMANDS.try_send(IrCommand::StartRx);
                            }
                            MenuAction::IrTvBGone => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                send_wifi_stop();
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                dash.tvbgone_total = TVBGONE_CODES.len() as u8;
                                let _ = IR_COMMANDS.try_send(IrCommand::StartTvBGone);
                            }
                            MenuAction::IrUniversal => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                send_wifi_stop();
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                            }
                            MenuAction::IrCyclePins => {
                                let _ =
                                    IR_COMMANDS.try_send(IrCommand::SetPinMode(dash.ir_pin_mode));
                                sync_and_save_config(dash).await;
                                let _ = APP_EVENTS
                                    .try_send(AppEvent::SavedFile(dash.ir_pin_mode.short_pins()));
                            }
                            MenuAction::NfcReadTag => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                send_wifi_stop();
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ =
                                    NFC_COMMANDS.try_send(NfcCommand::StartPoll { dump: false });
                            }
                            MenuAction::NfcMifareDump => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                send_wifi_stop();
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StartPoll { dump: true });
                            }
                            MenuAction::NfcEmvRead => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                send_wifi_stop();
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StartEmv);
                            }
                            MenuAction::NfcSrixRead => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                send_wifi_stop();
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StartSrix);
                            }
                            MenuAction::WifiScanAps => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::StartScan {
                                    hop_all: dash.wifi_hop_all,
                                });
                            }
                            MenuAction::WifiToggleHopMode => {
                                let _ = WIFI_COMMANDS
                                    .try_send(WifiCommand::SetHopMode(dash.wifi_hop_all));
                                sync_and_save_config(dash).await;
                            }
                            MenuAction::WifiWebUi => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::StartWebUi);
                            }
                            MenuAction::WifiEvilPortal => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::StartEvilPortal);
                            }
                            MenuAction::WifiEditApConfig => {
                                let ap = webui::load_ap_config_from_sd().await;
                                dash.open_qwerty(
                                    KeyboardPurpose::SoftApSsid,
                                    ap.ssid.as_str(),
                                    ActiveView::Menu,
                                    dash.nav.current.title(),
                                );
                            }
                            MenuAction::WifiStaConnect => {}
                            MenuAction::WifiBeaconSpam => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::StartBeaconSpam {
                                    mode: BeaconSpamMode::Funny,
                                });
                            }
                            MenuAction::WifiPcapCapture => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::StartPcapCapture {
                                    hop_all: dash.wifi_hop_all,
                                });
                            }
                            MenuAction::WifiMonitor => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::StartMonitor);
                            }
                            MenuAction::WifiProbeSniffer => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::StartProbeSniffer);
                            }
                            MenuAction::WifiWardriving => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = EXT_COMMANDS.try_send(ExtCommand::StartGps {
                                    baud: dash.gps_baud,
                                });
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::StartScan {
                                    hop_all: true,
                                });
                                #[cfg(feature = "has-ble")]
                                let _ = BLE_COMMANDS.try_send(BleCommand::StartScan);
                                let _ = STORAGE_COMMANDS.try_send(StorageCommand::WardriveStart);
                            }
                            MenuAction::WifiDeauthSelected => {
                                if let Some((bssid, channel)) = dash.selected_wifi_ap() {
                                    let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                    let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                    let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                    let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                    let _ = WIFI_COMMANDS.try_send(WifiCommand::StartDeauth {
                                        ap: bssid,
                                        client: None,
                                        channel,
                                    });
                                }
                            }
                            MenuAction::BleScan | MenuAction::BleTrackerDetector => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                send_wifi_stop();
                                let _ = BLE_COMMANDS.try_send(BleCommand::StartScan);
                            }
                            MenuAction::BleAdvertIBeacon => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                send_wifi_stop();
                                let _ = BLE_COMMANDS.try_send(BleCommand::StartAdvertIBeacon);
                            }
                            MenuAction::BleAdvertSwiftPair => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                send_wifi_stop();
                                let _ = BLE_COMMANDS.try_send(BleCommand::StartAdvertSwiftPair);
                            }
                            MenuAction::BleAdvertApple => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                send_wifi_stop();
                                let _ = BLE_COMMANDS.try_send(BleCommand::StartAdvertApple);
                            }
                            MenuAction::BleAdvertFastPair => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                send_wifi_stop();
                                let _ = BLE_COMMANDS.try_send(BleCommand::StartAdvertFastPair);
                            }
                            MenuAction::BleAdvertSamsung => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                send_wifi_stop();
                                let _ = BLE_COMMANDS.try_send(BleCommand::StartAdvertSamsung);
                            }
                            MenuAction::UsbQuickTest => {
                                let _ = USB_COMMANDS.try_send(UsbCommand::RunQuickTest);
                            }
                            MenuAction::UsbRemote => {
                                dash.usb_jiggler_on = USB_JIGGLER_ACTIVE.load(Ordering::Relaxed);
                            }
                            MenuAction::UsbMsc => {
                                let _ = USB_COMMANDS.try_send(UsbCommand::StartMsc);
                            }
                            MenuAction::ConfigDisplayBrightness => {
                                if !display.audio_mux().speaker_active() {
                                    display.set_brightness(dash.display_brightness);
                                }
                                save_cfg = true;
                                send_app_toast(dash.display_brightness.label());
                            }
                            MenuAction::ConfigTheme => {
                                save_cfg = true;
                                send_app_toast(dash.theme.label());
                            }
                            MenuAction::ConfigRotation => {
                                if !display.audio_mux().speaker_active() {
                                    display.set_rotation(dash.rotation).await;
                                }
                                dash.dirty_status = true;
                                dash.dirty_body = true;
                                save_cfg = true;
                                send_app_toast(dash.rotation.label());
                            }
                            MenuAction::ConfigScreenTimeout => {
                                save_cfg = true;
                                send_app_toast(dash.screen_timeout_s.label());
                            }
                            MenuAction::ConfigBootApp => {
                                save_cfg = true;
                                send_app_toast(dash.boot_app.label());
                            }
                            MenuAction::ConfigKeymap => {
                                set_active_keymap(dash.keymap);
                                let _ = USB_COMMANDS.try_send(UsbCommand::SetKeymap(dash.keymap));
                                save_cfg = true;
                                send_app_toast(dash.keymap.label());
                            }
                            MenuAction::ConfigVolume => {
                                send_audio_set_vol(dash.volume);
                                save_cfg = true;
                                let msg = match dash.volume {
                                    0 => "VOL: 0%",
                                    1..=25 => "VOL: 20%",
                                    26..=55 => "VOL: 50%",
                                    56..=85 => "VOL: 80%",
                                    _ => "VOL: 100%",
                                };
                                send_app_toast(msg);
                            }
                            MenuAction::ConfigOtgBoost => {
                                let _ =
                                    POWER_COMMANDS.try_send(PowerCommand::SetOtg(dash.otg_boost));
                            }
                            MenuAction::ConfigLedColor | MenuAction::ConfigLedBrightness => {
                                let _ = LED_COMMANDS.try_send(LedCommand::SetUser {
                                    color: dash.led_color,
                                    brightness: dash.led_brightness,
                                });
                                save_cfg = true;
                            }
                            MenuAction::ConfigUsbStorage | MenuAction::ConfigSerialCli => {
                                let cfg = crate::sys::usb_config::UsbConfig::new(
                                    dash.usb_msc_enabled,
                                    dash.serial_cli_enabled,
                                );
                                let msg = if crate::sys::usb_config::save_to_flash(cfg) {
                                    "Saved. Reboot to apply"
                                } else {
                                    "Flash save failed"
                                };
                                let _ = APP_EVENTS.try_send(AppEvent::SavedFile(msg));
                            }
                            MenuAction::FilesRoot
                            | MenuAction::FilesSubghz
                            | MenuAction::FilesInfrared
                            | MenuAction::FilesNfc
                            | MenuAction::FilesScripts
                            | MenuAction::FilesAudio
                            | MenuAction::SubGhzSaved
                            | MenuAction::IrSaved
                            | MenuAction::NfcSaved
                            | MenuAction::UsbRunScript
                            | MenuAction::ScriptsBrowse => {
                                send_list_path(dash.dir_path.as_str(), 0);
                            }
                            MenuAction::ScriptRunBuiltin(idx) => {
                                let cancel_epoch = SCRIPT_CANCEL_EPOCH.load(Ordering::Acquire);
                                let _ = SCRIPT_COMMANDS
                                    .try_send(ScriptCommand::RunBuiltin { idx, cancel_epoch });
                            }
                            MenuAction::AudioRtttlPlayer => {
                                send_audio_set_vol(dash.volume);
                            }
                            MenuAction::AudioMicRecorder => {
                                send_audio_start_mic();
                            }
                            MenuAction::AudioSpectrum => {
                                send_audio_start_spectrum();
                            }
                            MenuAction::Nrf24Scanner => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                send_wifi_stop();
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = NRF24_COMMANDS.try_send(Nrf24Command::StartScanner);
                            }
                            MenuAction::Nrf24Sniffer => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                send_wifi_stop();
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = NRF24_COMMANDS.try_send(Nrf24Command::StartSniffer {
                                    channel: dash.nrf24_channel,
                                    rate: dash.nrf24_rate,
                                });
                            }
                            MenuAction::ExtGps => {
                                let _ = EXT_COMMANDS.try_send(ExtCommand::StartGps {
                                    baud: dash.gps_baud,
                                });
                            }
                            MenuAction::ExtSensors => {
                                let _ = EXT_COMMANDS.try_send(ExtCommand::StartSensors);
                            }
                            MenuAction::ExtI2cScan => {
                                let _ = EXT_COMMANDS.try_send(ExtCommand::StartI2cScan);
                            }
                            MenuAction::ExtCan => {
                                let _ = EXT_COMMANDS.try_send(ExtCommand::StartCan {
                                    bitrate: dash.can_bitrate,
                                    mode: dash.can_mode,
                                });
                            }
                            MenuAction::FilesSdInfo => {
                                let _ = STORAGE_COMMANDS.try_send(StorageCommand::MountRefresh);
                            }
                            MenuAction::ConfigDeepSleep => {
                                let _ = INPUT_EVENTS.try_send(InputEvent::DeepSleepRequested);
                            }
                            MenuAction::ConfigPowerOff => {
                                let _ = INPUT_EVENTS.try_send(InputEvent::PowerOffRequested);
                            }
                            _ => {}
                        }
                        if save_cfg {
                            sync_and_save_config(dash).await;
                        }
                    }
                }
                _ => {}
            }
        }
        InputEvent::SelectLong => {
            dash.record_input(0, "SEL LONG");
            match dash.active_view {
                ActiveView::SubGhzLive => {
                    let freq_hz = (dash.freq_mhz * 1_000_000.0) as u32;
                    let _ = STORAGE_COMMANDS.try_send(StorageCommand::SaveSubCapture {
                        freq_hz,
                        decoded: dash.last_decoded,
                    });
                }
                ActiveView::SubGhzWaterfall => {
                    let band = dash.waterfall_cycle_band();
                    let _ = RF_COMMANDS.try_send(RfCommand::SetWaterfallBand(band));
                }
                ActiveView::SubGhzCustomTx => {
                    dash.custom_tx_hold_select();
                }
                ActiveView::IrLive => {
                    let _ = STORAGE_COMMANDS.try_send(StorageCommand::SaveIrCapture {
                        frame: dash.last_ir,
                    });
                }
                ActiveView::IrUniversal => {
                    if !dash.ir_univ_sweeping {
                        let cat = dash.ir_univ_category;
                        dash.ir_univ_sweeping = true;
                        dash.ir_univ_sent = 0;
                        dash.ir_univ_total = cat.codes().len() as u8;
                        dash.ir_univ_brand = "Starting";
                        dash.ir_univ_action = "";
                        dash.dirty_body = true;
                        let _ =
                            IR_COMMANDS.try_send(IrCommand::StartUniversalSweep { category: cat });
                    }
                }
                ActiveView::ExtGps => {
                    dash.gps_baud = dash.gps_baud.next();
                    dash.dirty_body = true;
                    let _ = EXT_COMMANDS.try_send(ExtCommand::StartGps {
                        baud: dash.gps_baud,
                    });
                    let _ = APP_EVENTS.try_send(AppEvent::SavedFile(dash.gps_baud.label()));
                }
                ActiveView::ExtCan => {
                    dash.can_mode = dash.can_mode.toggle();
                    dash.dirty_body = true;
                    let _ = EXT_COMMANDS.try_send(ExtCommand::StartCan {
                        bitrate: dash.can_bitrate,
                        mode: dash.can_mode,
                    });
                }
                ActiveView::NfcLive => {
                    let _ = STORAGE_COMMANDS.try_send(StorageCommand::SaveNfcCapture);
                }
                ActiveView::NfcInspector => {
                    dash.last_input_label = "NFC EMU";
                    let _ = NFC_COMMANDS.try_send(NfcCommand::StartEmulate);
                }
                ActiveView::WifiDetail | ActiveView::WifiScan => {
                    if let Some((bssid, channel)) = dash.selected_wifi_ap() {
                        let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                        let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                        let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                        let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                        let _ = WIFI_COMMANDS.try_send(WifiCommand::StartDeauth {
                            ap: bssid,
                            client: None,
                            channel,
                        });
                        dash.open_wifi_attack(WifiOpMode::Deauth, bssid, channel);
                    }
                }
                ActiveView::FilePreview => {
                    if matches_ext(dash.file_preview.name.as_str(), "NFC") {
                        dash.last_input_label = "NFC EMU";
                        send_load_nfc(
                            dash.dir_path.as_str(),
                            dash.file_preview.name.as_str(),
                            true,
                        );
                    } else {
                        let name = dash.file_preview.name.clone();
                        dash.open_file_actions(name.as_str(), false);
                    }
                }
                ActiveView::FileBrowser(_) => {
                    if let Some(entry) = dash.selected_dir_entry().cloned() {
                        dash.open_file_actions_with_display(
                            entry.name.as_str(),
                            entry.display_name(),
                            entry.is_dir,
                        );
                    } else {
                        dash.open_file_actions("", true);
                    }
                }
                ActiveView::QwertyKeyboard => match dash.qwerty.try_submit() {
                    QwertyOutcome::Submitted(purpose) => {
                        handle_qwerty_submit(purpose, dash).await;
                    }
                    _ => {
                        dash.dirty_body = true;
                    }
                },
                _ => {}
            }
        }
        InputEvent::Back => {
            dash.record_input(0, "BACK");
            dash.sleep_countdown = None;
            if dash.active_view == ActiveView::QwertyKeyboard {
                match dash.qwerty.press_back() {
                    QwertyOutcome::Editing => {
                        dash.dirty_body = true;
                    }
                    QwertyOutcome::Cancelled(_) | QwertyOutcome::Submitted(_) => {
                        dash.close_qwerty();
                    }
                }
                return;
            }
            if AUDIO_BUSY.load(Ordering::Acquire) {
                send_audio_stop();
                if matches!(
                    dash.active_view,
                    ActiveView::AudioPlayer | ActiveView::FilePreview
                ) {
                    return;
                }
            }
            match dash.active_view {
                ActiveView::AudioPlayer | ActiveView::AudioMic | ActiveView::AudioSpectrum => {
                    send_audio_stop();
                }
                ActiveView::SubGhzLive | ActiveView::SubGhzAnalyzer => {
                    let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                }
                ActiveView::SubGhzWaterfall => {
                    let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                    crate::modules::rf::waterfall::close_waterfall().await;
                }
                ActiveView::SubGhzCustomTx if !dash.custom_tx_editing => {
                    let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                }
                ActiveView::IrLive | ActiveView::IrTvBGone => {
                    let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                }
                ActiveView::IrUniversal => {
                    let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                    if dash.ir_univ_sweeping {
                        dash.ir_univ_sweeping = false;
                        dash.dirty_body = true;
                        return;
                    }
                }
                ActiveView::NfcLive | ActiveView::NfcInspector => {
                    let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                }
                ActiveView::WifiScan => {
                    send_wifi_stop();
                }
                ActiveView::WifiAttack => {
                    send_wifi_stop();
                    dash.clear_wifi_op();
                }
                ActiveView::WifiWebUi | ActiveView::WifiMonitor | ActiveView::WifiProbeSniffer => {
                    send_wifi_stop();
                }
                ActiveView::Wardriving => {
                    send_wifi_stop();
                    #[cfg(feature = "has-ble")]
                    let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                    let _ = EXT_COMMANDS.try_send(ExtCommand::Stop);
                    let _ = STORAGE_COMMANDS.try_send(StorageCommand::WardriveStop);
                    dash.wardrive_active = false;
                }
                ActiveView::FilePreview => {
                    if matches_ext(dash.file_preview.name.as_str(), "NFC") {
                        let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                    }
                }
                ActiveView::BleLive { .. } | ActiveView::BleTrackerRadar => {
                    let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                }
                ActiveView::UsbDucky => {
                    let _ = USB_COMMANDS.try_send(UsbCommand::Abort);
                }
                ActiveView::UsbRemote => {
                    dash.usb_jiggler_on = false;
                    let _ = USB_COMMANDS.try_send(UsbCommand::StopJiggler);
                }
                ActiveView::UsbMsc => {
                    dash.usb_msc_mounted = false;
                    let _ = USB_COMMANDS.try_send(UsbCommand::StopMsc);
                }
                ActiveView::Nrf24Scanner | ActiveView::Nrf24Sniffer => {
                    let _ = NRF24_COMMANDS.try_send(Nrf24Command::Stop);
                }
                ActiveView::ExtGps | ActiveView::ExtSensors | ActiveView::ExtI2cScan => {
                    dash.gps_logging = false;
                    let _ = EXT_COMMANDS.try_send(ExtCommand::Stop);
                }
                ActiveView::ExtCan => {
                    let _ = EXT_COMMANDS.try_send(ExtCommand::StopCan);
                }
                ActiveView::ScriptRunner => {
                    let still_running = {
                        let slot = SCRIPT_CANVAS_STAGING.lock().await;
                        slot.as_ref().is_some_and(|c| c.running)
                    };
                    SCRIPT_CANCEL_EPOCH.fetch_add(1, Ordering::AcqRel);
                    let _ = SCRIPT_INPUT.try_send(ScriptInput::Back);
                    if still_running {
                        dash.dirty_body = true;
                        return;
                    }
                }
                _ => {}
            }
            let was_browser = matches!(dash.active_view, ActiveView::FileBrowser(_));
            dash.back();
            if was_browser && matches!(dash.active_view, ActiveView::FileBrowser(_)) {
                send_list_path(dash.dir_path.as_str(), 0);
            }
        }
        InputEvent::SleepCountdown(sec) => {
            dash.sleep_countdown = if sec == 0 { None } else { Some(sec) };
            dash.dirty_status = true;
        }
        InputEvent::DeepSleepRequested | InputEvent::PowerOffRequested => {}
    }
}

async fn dispatch_input_event(
    event: InputEvent,
    dash: &mut DashboardState,
    display: &mut impl DisplayPort,
    toast_deadline: &mut Option<Instant>,
) {
    match event {
        InputEvent::DeepSleepRequested => {
            handle_shutdown_request(ShutdownMode::DeepSleep, dash, display, toast_deadline).await;
        }
        InputEvent::PowerOffRequested => {
            handle_shutdown_request(ShutdownMode::PowerOff, dash, display, toast_deadline).await;
        }
        other => handle_input_event(other, dash, display).await,
    }
}

#[inline(never)]
async fn handle_shutdown_request(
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
fn apply_battery_telemetry(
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
async fn handle_app_event(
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
