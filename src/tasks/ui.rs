//! UI controller task: ST7789 renderer, input/event dispatch, and 30s/60s idle dimmer.

use crate::{
    sys::{
        bus::{
            APP_EVENTS, AppEvent, BATTERY_TELEMETRY, BLE_COMMANDS, BleCommand, INPUT_EVENTS,
            INPUT_STOP, INPUT_STOPPED, IR_COMMANDS, IR_TELEMETRY, IrCommand, LED_COMMANDS,
            LedCommand, NFC_COMMANDS, NFC_SLEEP_DONE, NfcCommand, POWER_COMMANDS, PowerCommand,
            RF_COMMANDS, RF_SLEEP_DONE, RF_TELEMETRY, RfCommand, RfTelemetry, SD_STATUS,
            SLEEP_READY, STORAGE_COMMANDS, StorageCommand, UI_CONFIG_READY, UI_FIRST_FRAME,
            USB_COMMANDS, UsbCommand, WIFI_COMMANDS, WIFI_PCAP_ACTIVE_CHANNEL,
            WIFI_PCAP_BEACON_COUNT, WIFI_PCAP_EAPOL_COUNT, WIFI_TX_BEACON_COUNT,
            WIFI_TX_DEAUTH_COUNT, WifiCommand,
        },
        staging::{DIR_PAGE_STAGING, FILE_PREVIEW_STAGING},
    },
    hal::{
        board::DisplayDevice,
        display::{STRIP_BUF_BYTES, St7789},
        input::InputEvent,
        led::LedBrightness,
        power::ChargeState,
    },
    modules::ir::protocols::TVBGONE_CODES,
    modules::wifi::attacks::BeaconSpamMode,
    storage::{flipper_fs::DeviceConfig, sd_browser::matches_ext},
    ui::{
        dashboard::{ActiveView, DashboardState, FileActionItem, TextInputMode, WifiOpMode},
        menu::MenuAction,
    },
};
use core::sync::atomic::Ordering;
use embassy_futures::select::{Either, Either6, select, select6};
use embassy_time::{Duration, Instant, Timer};
use heapless::String;

fn current_device_config(dash: &DashboardState) -> DeviceConfig {
    DeviceConfig {
        display_brightness: dash.display_brightness,
        led_color: dash.led_color,
        led_brightness: dash.led_brightness,
        rf_freq_mhz_x100: (dash.freq_mhz * 100.0 + 0.5) as u32,
        wifi_hop_all: dash.wifi_hop_all,
    }
}

async fn handle_input_event(
    event: InputEvent,
    dash: &mut DashboardState,
    display: &mut St7789,
) {
    match event {
        InputEvent::EncoderStep(step) => {
            if dash.active_view == ActiveView::FilePreview
                && matches_ext(dash.file_preview.name.as_str(), "NFC")
                && step != 0
            {
                dash.open_nfc_inspector(true);
            } else {
                dash.move_selection(step);
            }
        }
        InputEvent::SelectShort => {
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
                ActiveView::WifiAttack => {
                    let _ = WIFI_COMMANDS.try_send(WifiCommand::Stop);
                    dash.clear_wifi_op();
                    dash.back();
                }
                ActiveView::BleLive { advert_mode: false } => {
                    let _ = dash.open_ble_detail();
                }
                ActiveView::FileActions => {
                    let actions = dash.available_file_actions();
                    if let Some(&act) = actions.get(dash.file_action_selected) {
                        match act {
                            FileActionItem::Mkdir => {
                                dash.open_text_input(TextInputMode::Mkdir, "");
                            }
                            FileActionItem::Rename => {
                                let initial = dash.file_action_target.clone();
                                dash.open_text_input(TextInputMode::Rename, initial.as_str());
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
                                let _ = STORAGE_COMMANDS.try_send(StorageCommand::ListPath {
                                    path: dash.dir_path.clone(),
                                    page: next_page,
                                });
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
                        let _ = STORAGE_COMMANDS.try_send(StorageCommand::DeleteEntry {
                            path: dash.dir_path.clone(),
                            name: dash.file_action_target.clone(),
                            page: dash.dir_page.page,
                        });
                    } else {
                        dash.back();
                    }
                }
                ActiveView::TextInput => {
                    if let Some(mode) = dash.text_input_press() {
                        match mode {
                            TextInputMode::Mkdir => {
                                let _ = STORAGE_COMMANDS.try_send(StorageCommand::MakeDir {
                                    path: dash.dir_path.clone(),
                                    dirname: dash.text_input_buf.clone(),
                                    page: dash.dir_page.page,
                                });
                            }
                            TextInputMode::Rename => {
                                let _ = STORAGE_COMMANDS.try_send(StorageCommand::RenameFile {
                                    path: dash.dir_path.clone(),
                                    old_name: dash.file_action_target.clone(),
                                    new_name: dash.text_input_buf.clone(),
                                    page: dash.dir_page.page,
                                });
                            }
                        }
                    }
                }
                ActiveView::FileBrowser(_) => {
                    if let Some(entry) = dash.selected_dir_entry().cloned() {
                        if entry.is_dir {
                            if dash.navigate_selected_dir() {
                                let _ = STORAGE_COMMANDS.try_send(StorageCommand::ListPath {
                                    path: dash.dir_path.clone(),
                                    page: 0,
                                });
                            }
                        } else if let Ok(filename) = String::<64>::try_from(entry.name.as_str()) {
                            let _ = STORAGE_COMMANDS.try_send(StorageCommand::InspectPath {
                                path: dash.dir_path.clone(),
                                filename,
                            });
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
                    } else if let Ok(fname) =
                        String::<64>::try_from(dash.ducky_script_name.as_str())
                    {
                        let _ = STORAGE_COMMANDS.try_send(StorageCommand::LoadDuckyForHid {
                            path: dash.dir_path.clone(),
                            filename: fname,
                        });
                    }
                }
                ActiveView::FilePreview => {
                    if matches_ext(dash.file_preview.name.as_str(), "SUB") {
                        dash.last_input_label = "TX .SUB";
                        let _ = STORAGE_COMMANDS.try_send(StorageCommand::LoadSubForTx {
                            path: dash.dir_path.clone(),
                            filename: dash.file_preview.name.clone(),
                        });
                    } else if matches_ext(dash.file_preview.name.as_str(), "IR") {
                        dash.last_input_label = "TX .IR";
                        let _ = STORAGE_COMMANDS.try_send(StorageCommand::LoadIrForTx {
                            path: dash.dir_path.clone(),
                            filename: dash.file_preview.name.clone(),
                            signal_idx: dash.ir_signal_selected,
                        });
                    } else if matches_ext(dash.file_preview.name.as_str(), "NFC") {
                        dash.last_input_label = "NFC WRITE";
                        let _ = STORAGE_COMMANDS.try_send(StorageCommand::LoadNfcForAction {
                            path: dash.dir_path.clone(),
                            filename: dash.file_preview.name.clone(),
                            emulate: false,
                        });
                    } else if matches_ext(dash.file_preview.name.as_str(), "TXT") {
                        dash.last_input_label = "RUN HID";
                        let fname = dash.file_preview.name.clone();
                        let fpath = dash.dir_path.clone();
                        dash.enter_ducky_view(fname.as_str());
                        let _ = STORAGE_COMMANDS.try_send(StorageCommand::LoadDuckyForHid {
                            path: fpath,
                            filename: fname,
                        });
                    }
                }
                ActiveView::SdInfo => {
                    let _ = STORAGE_COMMANDS.try_send(StorageCommand::MountRefresh);
                }
                ActiveView::Menu => {
                    if let Some(action) = dash.select() {
                        match action {
                            MenuAction::SubGhzRead => {
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::Stop);
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = RF_COMMANDS.try_send(RfCommand::StartRx);
                            }
                            MenuAction::SubGhzFreqAnalyzer => {
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::Stop);
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = RF_COMMANDS.try_send(RfCommand::StartAnalyzer);
                            }
                            MenuAction::SubGhzWaterfall => {
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::Stop);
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
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::Stop);
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                            }
                            MenuAction::SubGhzCycleFreq => {
                                let _ = RF_COMMANDS.try_send(RfCommand::SetFreq(dash.freq_mhz));
                                let _ = STORAGE_COMMANDS.try_send(StorageCommand::SaveConfig(
                                    current_device_config(dash),
                                ));
                            }
                            MenuAction::IrRead => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::Stop);
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = IR_COMMANDS.try_send(IrCommand::StartRx);
                            }
                            MenuAction::IrTvBGone => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::Stop);
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                dash.tvbgone_total = TVBGONE_CODES.len() as u8;
                                let _ = IR_COMMANDS.try_send(IrCommand::StartTvBGone);
                            }
                            MenuAction::NfcReadTag => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::Stop);
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = NFC_COMMANDS
                                    .try_send(NfcCommand::StartPoll { dump: false });
                            }
                            MenuAction::NfcMifareDump => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::Stop);
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StartPoll { dump: true });
                            }
                            MenuAction::NfcEmvRead => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::Stop);
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StartEmv);
                            }
                            MenuAction::NfcSrixRead => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::Stop);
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
                                let _ = STORAGE_COMMANDS.try_send(StorageCommand::SaveConfig(
                                    current_device_config(dash),
                                ));
                            }
                            MenuAction::WifiWebUi => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::StartWebUi);
                            }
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
                            MenuAction::BleScan => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::Stop);
                                let _ = BLE_COMMANDS.try_send(BleCommand::StartScan);
                            }
                            MenuAction::BleAdvertIBeacon => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::Stop);
                                let _ = BLE_COMMANDS.try_send(BleCommand::StartAdvertIBeacon);
                            }
                            MenuAction::BleAdvertSwiftPair => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::Stop);
                                let _ = BLE_COMMANDS.try_send(BleCommand::StartAdvertSwiftPair);
                            }
                            MenuAction::BleAdvertApple => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::Stop);
                                let _ = BLE_COMMANDS.try_send(BleCommand::StartAdvertApple);
                            }
                            MenuAction::BleAdvertFastPair => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::Stop);
                                let _ = BLE_COMMANDS.try_send(BleCommand::StartAdvertFastPair);
                            }
                            MenuAction::BleAdvertSamsung => {
                                let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
                                let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
                                let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                                let _ = WIFI_COMMANDS.try_send(WifiCommand::Stop);
                                let _ = BLE_COMMANDS.try_send(BleCommand::StartAdvertSamsung);
                            }
                            MenuAction::UsbQuickTest => {
                                let _ = USB_COMMANDS.try_send(UsbCommand::RunQuickTest);
                            }
                            MenuAction::ConfigDisplayBrightness => {
                                display.set_brightness(dash.display_brightness);
                                let _ = STORAGE_COMMANDS.try_send(StorageCommand::SaveConfig(
                                    current_device_config(dash),
                                ));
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
                                let _ = STORAGE_COMMANDS.try_send(StorageCommand::SaveConfig(
                                    current_device_config(dash),
                                ));
                            }
                            MenuAction::FilesRoot
                            | MenuAction::FilesSubghz
                            | MenuAction::FilesInfrared
                            | MenuAction::FilesNfc
                            | MenuAction::FilesScripts
                            | MenuAction::SubGhzSaved
                            | MenuAction::IrSaved
                            | MenuAction::NfcSaved
                            | MenuAction::UsbRunScript => {
                                let _ = STORAGE_COMMANDS.try_send(StorageCommand::ListPath {
                                    path: dash.dir_path.clone(),
                                    page: 0,
                                });
                            }
                            MenuAction::FilesSdInfo => {
                                let _ = STORAGE_COMMANDS.try_send(StorageCommand::MountRefresh);
                            }
                            MenuAction::ConfigDeepSleep => {
                                let _ = INPUT_EVENTS.try_send(InputEvent::DeepSleepRequested);
                            }
                            _ => {}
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
                        let _ = STORAGE_COMMANDS.try_send(StorageCommand::LoadNfcForAction {
                            path: dash.dir_path.clone(),
                            filename: dash.file_preview.name.clone(),
                            emulate: true,
                        });
                    } else {
                        let name = dash.file_preview.name.clone();
                        dash.open_file_actions(name.as_str(), false);
                    }
                }
                ActiveView::FileBrowser(_) => {
                    if let Some(entry) = dash.selected_dir_entry().cloned() {
                        dash.open_file_actions(entry.name.as_str(), entry.is_dir);
                    } else {
                        dash.open_file_actions("", true);
                    }
                }
                ActiveView::TextInput => {
                    if let Some(mode) = dash.text_input_submit() {
                        match mode {
                            TextInputMode::Mkdir => {
                                let _ = STORAGE_COMMANDS.try_send(StorageCommand::MakeDir {
                                    path: dash.dir_path.clone(),
                                    dirname: dash.text_input_buf.clone(),
                                    page: dash.dir_page.page,
                                });
                            }
                            TextInputMode::Rename => {
                                let _ = STORAGE_COMMANDS.try_send(StorageCommand::RenameFile {
                                    path: dash.dir_path.clone(),
                                    old_name: dash.file_action_target.clone(),
                                    new_name: dash.text_input_buf.clone(),
                                    page: dash.dir_page.page,
                                });
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        InputEvent::BackShort => {
            dash.record_input(0, "BACK");
            dash.sleep_countdown = None;
            match dash.active_view {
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
                ActiveView::NfcLive | ActiveView::NfcInspector => {
                    let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                }
                ActiveView::WifiScan => {
                    let _ = WIFI_COMMANDS.try_send(WifiCommand::Stop);
                }
                ActiveView::WifiAttack => {
                    let _ = WIFI_COMMANDS.try_send(WifiCommand::Stop);
                    dash.clear_wifi_op();
                }
                ActiveView::WifiWebUi => {
                    let _ = WIFI_COMMANDS.try_send(WifiCommand::Stop);
                }
                ActiveView::FilePreview => {
                    if matches_ext(dash.file_preview.name.as_str(), "NFC") {
                        let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
                    }
                }
                ActiveView::BleLive { .. } => {
                    let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
                }
                ActiveView::UsbDucky => {
                    let _ = USB_COMMANDS.try_send(UsbCommand::Abort);
                }
                _ => {}
            }
            let was_browser = matches!(dash.active_view, ActiveView::FileBrowser(_));
            dash.back();
            if was_browser && matches!(dash.active_view, ActiveView::FileBrowser(_)) {
                let _ = STORAGE_COMMANDS.try_send(StorageCommand::ListPath {
                    path: dash.dir_path.clone(),
                    page: 0,
                });
            }
        }
        InputEvent::SleepCountdown(sec) => {
            dash.sleep_countdown = if sec == 0 { None } else { Some(sec) };
            dash.dirty_status = true;
        }
        InputEvent::DeepSleepRequested => {
            INPUT_STOP.signal(());
            let _ = RF_COMMANDS.try_send(RfCommand::Sleep);
            let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
            let _ = NFC_COMMANDS.try_send(NfcCommand::PowerDown);
            let _ = WIFI_COMMANDS.try_send(WifiCommand::Stop);
            let _ = BLE_COMMANDS.try_send(BleCommand::Stop);
            let _ = USB_COMMANDS.try_send(UsbCommand::Abort);
            let _ = embassy_time::with_timeout(Duration::from_millis(250), INPUT_STOPPED.wait())
                .await;
            let _ = embassy_time::with_timeout(Duration::from_millis(250), RF_SLEEP_DONE.wait())
                .await;
            let _ = embassy_time::with_timeout(Duration::from_millis(250), NFC_SLEEP_DONE.wait())
                .await;
            Timer::after(Duration::from_millis(80)).await;
            let _ = LED_COMMANDS.try_send(LedCommand::SetUser {
                color: dash.led_color,
                brightness: LedBrightness::Pct0,
            });
            Timer::after(Duration::from_millis(25)).await;
            display.sleep().await;
            SLEEP_READY.signal(());
        }
    }
}

async fn handle_app_event(
    app_ev: AppEvent,
    dash: &mut DashboardState,
    display: &mut St7789,
    idle_stage: u8,
    toast_deadline: &mut Option<Instant>,
) {
    match app_ev {
        AppEvent::DirReady => {
            let page_opt = { DIR_PAGE_STAGING.lock().await.take() };
            if let Some(page) = page_opt {
                dash.set_dir_page(page);
            }
        }
        AppEvent::PreviewReady => {
            let preview_opt = { FILE_PREVIEW_STAGING.lock().await.take() };
            if let Some(preview) = preview_opt {
                dash.set_file_preview(preview);
            }
        }
        AppEvent::SdCapacity(bytes) => {
            dash.set_sd_capacity(bytes);
        }
        AppEvent::ConfigLoaded(cfg) => {
            dash.display_brightness = cfg.display_brightness;
            dash.led_color = cfg.led_color;
            dash.led_brightness = cfg.led_brightness;
            dash.freq_mhz = cfg.rf_freq_mhz_x100 as f64 / 100.0;
            dash.wifi_hop_all = cfg.wifi_hop_all;
            dash.dirty_body = true;
            if idle_stage == 0 {
                display.set_brightness(dash.display_brightness);
            }
            let _ = LED_COMMANDS.try_send(LedCommand::SetUser {
                color: dash.led_color,
                brightness: dash.led_brightness,
            });
            let _ = RF_COMMANDS.try_send(RfCommand::SetFreq(dash.freq_mhz));
            let _ = WIFI_COMMANDS.try_send(WifiCommand::SetHopMode(dash.wifi_hop_all));
        }
        AppEvent::SavedFile(lbl) => {
            dash.last_input_label = lbl;
            dash.show_toast(lbl);
            *toast_deadline = Some(Instant::now() + Duration::from_millis(1500));
        }
        AppEvent::WifiOpError(lbl) => {
            dash.last_input_label = lbl;
            dash.show_toast(lbl);
            *toast_deadline = Some(Instant::now() + Duration::from_millis(1500));
            if matches!(dash.active_view, ActiveView::WifiAttack | ActiveView::WifiScan) {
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
            dash.wifi_aps.upsert(ap);
            dash.wifi_aps.sort_by_rssi();
            if matches!(dash.active_view, ActiveView::WifiScan | ActiveView::WifiDetail) {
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
            dash.ble_devices.upsert(dev);
            dash.ble_devices.sort_by_rssi();
            if matches!(
                dash.active_view,
                ActiveView::BleLive { advert_mode: false } | ActiveView::BleDetail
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
    }
}

#[embassy_executor::task]
pub async fn ui_task(
    display_dev: DisplayDevice,
    strip_buf: &'static mut [u8; STRIP_BUF_BYTES],
    dash: &'static mut DashboardState,
) {
    let mut display = St7789::new(display_dev, strip_buf);
    display.init().await;

    // Apply persisted config before illuminating the backlight (avoids default brightness flash).
    if let Ok(cfg) =
        embassy_time::with_timeout(Duration::from_millis(1200), UI_CONFIG_READY.wait()).await
    {
        dash.display_brightness = cfg.display_brightness;
        dash.led_color = cfg.led_color;
        dash.led_brightness = cfg.led_brightness;
        dash.freq_mhz = cfg.rf_freq_mhz_x100 as f64 / 100.0;
        dash.wifi_hop_all = cfg.wifi_hop_all;
        let _ = RF_COMMANDS.try_send(RfCommand::SetFreq(dash.freq_mhz));
        let _ = WIFI_COMMANDS.try_send(WifiCommand::SetHopMode(dash.wifi_hop_all));
    }

    dash.render_dirty(&mut display).await;
    display.set_brightness(dash.display_brightness);
    UI_FIRST_FRAME.signal(());

    let mut last_activity = Instant::now();
    // 0 = active, 1 = dimmed (>=30s), 2 = off (>=60s)
    let mut idle_stage: u8 = 0;
    let mut toast_deadline: Option<Instant> = None;

    loop {
        let tick_dur = if dash.active_view == ActiveView::WifiAttack || toast_deadline.is_some() {
            Duration::from_millis(250)
        } else {
            Duration::from_secs(2)
        };
        let events_fut = select6(
            INPUT_EVENTS.receive(),
            RF_TELEMETRY.receive(),
            BATTERY_TELEMETRY.receive(),
            SD_STATUS.wait(),
            IR_TELEMETRY.receive(),
            APP_EVENTS.receive(),
        );
        match select(events_fut, Timer::after(tick_dur)).await {
            Either::First(Either6::First(ev)) => {
                let is_user_input = matches!(
                    ev,
                    InputEvent::EncoderStep(_)
                        | InputEvent::SelectShort
                        | InputEvent::SelectLong
                        | InputEvent::BackShort
                );
                if is_user_input {
                    last_activity = Instant::now();
                    if idle_stage > 0 {
                        // Wake screen immediately and consume the waking event to prevent accidental clicks.
                        display.set_brightness(dash.display_brightness);
                        idle_stage = 0;
                        while INPUT_EVENTS.try_receive().is_ok() {}
                        continue;
                    }
                }
                handle_input_event(ev, dash, &mut display).await;
                while let Ok(queued) = INPUT_EVENTS.try_receive() {
                    if matches!(
                        queued,
                        InputEvent::EncoderStep(_)
                            | InputEvent::SelectShort
                            | InputEvent::SelectLong
                            | InputEvent::BackShort
                    ) {
                        last_activity = Instant::now();
                    }
                    handle_input_event(queued, dash, &mut display).await;
                }
            }
            Either::First(Either6::Second(telem)) => match telem {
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
            Either::First(Either6::Third(bat)) => {
                dash.battery_soc = bat.soc_pct;
                dash.battery_mv = bat.voltage_mv;
                dash.battery_ma = bat.current_ma;
                dash.battery_charging = matches!(
                    bat.charge_state,
                    ChargeState::PreCharge | ChargeState::FastCharging
                );
                dash.dirty_status = true;
                if dash.active_view == ActiveView::BatteryPmic {
                    dash.dirty_body = true;
                }
            }
            Either::First(Either6::Fourth(mounted)) => {
                dash.sd_mounted = mounted;
                dash.dirty_status = true;
                if matches!(
                    dash.active_view,
                    ActiveView::SdInfo | ActiveView::FileBrowser(_)
                ) {
                    dash.dirty_body = true;
                }
            }
            Either::First(Either6::Fifth(ir_ev)) => {
                dash.last_ir = ir_ev.frame;
                dash.ir_raw_pulses = ir_ev.raw_pulses;
                if dash.active_view == ActiveView::IrLive {
                    dash.dirty_body = true;
                }
            }
            Either::First(Either6::Sixth(app_ev)) => {
                handle_app_event(app_ev, dash, &mut display, idle_stage, &mut toast_deadline).await;
                while let Ok(queued) = APP_EVENTS.try_receive() {
                    handle_app_event(queued, dash, &mut display, idle_stage, &mut toast_deadline)
                        .await;
                }
            }
            Either::Second(()) => {}
        }

        if let Some(dl) = toast_deadline
            && Instant::now() >= dl
        {
            toast_deadline = None;
            dash.clear_toast();
        }

        // Idle screen dimmer (30 s) and screen-off (60 s), polled on every 2 s telemetry tick.
        let idle = last_activity.elapsed();
        if idle >= Duration::from_secs(60) {
            if idle_stage < 2 {
                display.set_backlight_off();
                idle_stage = 2;
            }
        } else if idle >= Duration::from_secs(30) && idle_stage < 1 {
            display.set_backlight_dim();
            idle_stage = 1;
        }

        if dash.active_view == ActiveView::WifiAttack {
            let (tx, eapol, beacons, ch) = match dash.wifi_op {
                WifiOpMode::Deauth => (
                    WIFI_TX_DEAUTH_COUNT.load(Ordering::Relaxed),
                    0,
                    0,
                    dash.wifi_attack_channel,
                ),
                WifiOpMode::BeaconSpam => (
                    WIFI_TX_BEACON_COUNT.load(Ordering::Relaxed),
                    0,
                    0,
                    0,
                ),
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

        if idle_stage < 2 {
            dash.render_dirty(&mut display).await;
        }
    }
}
