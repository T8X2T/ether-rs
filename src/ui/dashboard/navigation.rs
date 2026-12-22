use super::*;

impl DashboardState {
    pub fn record_input(&mut self, delta: i8, label: &'static str) {
        self.encoder_ticks = self.encoder_ticks.saturating_add(delta as i32);
        self.last_input_label = label;
        if self.active_view == ActiveView::DeviceInfo {
            self.dirty_body = true;
        }
    }

    pub fn move_selection(&mut self, delta: i8) {
        self.record_input(delta, if delta > 0 { "ENC CW" } else { "ENC CCW" });
        match self.active_view {
            ActiveView::Menu => {
                self.nav.move_by(delta);
                self.dirty_body = true;
            }
            ActiveView::FileBrowser(_) => {
                wrap_index(&mut self.dir_selected, self.dir_page.entries.len(), delta);
                self.lfn_marquee_tick = 0;
                self.dirty_body = true;
            }
            ActiveView::FileViewer => {
                let next = (self.viewer_scroll as isize + delta as isize).max(0) as usize;
                self.viewer_scroll = next;
                self.dirty_body = true;
            }
            ActiveView::FileActions => {
                let len = self.available_file_actions().len();
                wrap_index(&mut self.file_action_selected, len, delta);
                self.dirty_body = true;
            }
            ActiveView::ConfirmDelete => {
                if delta != 0 {
                    self.confirm_delete_yes = !self.confirm_delete_yes;
                    self.dirty_body = true;
                }
            }
            ActiveView::QwertyKeyboard => {
                self.qwerty.rotate(delta as i16);
                self.dirty_body = true;
            }
            ActiveView::AudioPlayer => {
                wrap_index(&mut self.audio_selected, BUILTIN_RTTTLS.len() + 2, delta);
                self.dirty_body = true;
            }
            ActiveView::IrUniversal => {
                // Row 0 = Category cycle, Row 1 = Auto-Sweep All, Rows 2.. = individual brand/action codes
                let total = self.ir_univ_category.codes().len() + 2;
                wrap_index(&mut self.ir_univ_selected, total, delta);
                self.dirty_body = true;
            }
            ActiveView::UsbRemote => {
                wrap_index(&mut self.usb_remote_selected, 9, delta);
                self.dirty_body = true;
            }
            ActiveView::Nrf24Sniffer => {
                let next = (self.nrf24_channel as isize + delta as isize).rem_euclid(126) as u8;
                self.nrf24_channel = next;
                self.dirty_body = true;
            }
            ActiveView::ExtCan => {
                let cap = crate::modules::ext::can::CAN_TABLE_CAPACITY as isize;
                let next = (self.can_selected as isize + delta as isize).clamp(0, cap - 1) as usize;
                self.can_selected = next;
                self.dirty_body = true;
            }
            ActiveView::ExtI2cScan => {
                let cap = crate::modules::ext::i2c_scan::I2C_SCAN_MAX_DEVICES as isize;
                let next =
                    (self.i2c_scan_selected as isize + delta as isize).clamp(0, cap - 1) as usize;
                self.i2c_scan_selected = next;
                self.dirty_body = true;
            }
            ActiveView::WifiProbeSniffer => {
                let cap = crate::modules::wifi::probe::PROBE_TABLE_CAPACITY as isize;
                let next =
                    (self.probe_selected as isize + delta as isize).clamp(0, cap - 1) as usize;
                self.probe_selected = next;
                self.dirty_body = true;
            }
            ActiveView::FilePreview if self.file_preview.ir_signals.len() > 1 => {
                wrap_index(
                    &mut self.ir_signal_selected,
                    self.file_preview.ir_signals.len(),
                    delta,
                );
                self.dirty_body = true;
            }
            ActiveView::NfcLive => {
                if self.last_nfc_type == Some(NfcDeviceType::EmvIsoDep) {
                    if delta != 0 {
                        self.nfc_emv_mask_pan = !self.nfc_emv_mask_pan;
                        self.dirty_body = true;
                    }
                } else if (self.nfc_blocks > 0 || self.nfc_pages > 0) && delta != 0 {
                    self.open_nfc_inspector(false);
                }
            }
            ActiveView::NfcInspector => {
                let next = (self.nfc_inspect_offset as isize + delta as isize).max(0) as usize;
                self.nfc_inspect_offset = next.min(512);
                self.dirty_body = true;
            }
            ActiveView::WifiScan => {
                wrap_index(
                    &mut self.wifi_selected,
                    self.wifi_aps.as_slice().len(),
                    delta,
                );
                self.dirty_body = true;
            }
            ActiveView::SubGhzWaterfall => {
                let mut cur = self.waterfall_cursor_bin as usize;
                wrap_index(&mut cur, WATERFALL_BINS, delta);
                self.waterfall_cursor_bin = cur as u8;
                self.dirty_body = true;
            }
            ActiveView::SubGhzCustomTx => {
                if !self.custom_tx_editing {
                    wrap_index(&mut self.custom_tx_row, 7, delta);
                } else {
                    match self.custom_tx_row {
                        0 => {
                            self.custom_tx_freq_mhz =
                                step_valid_cc1101_freq(self.custom_tx_freq_mhz, delta);
                        }
                        1 => {
                            if delta != 0 {
                                self.custom_tx_mod = self.custom_tx_mod.next();
                            }
                        }
                        2 => {
                            if delta != 0 {
                                self.custom_tx_proto = self.custom_tx_proto.next();
                            }
                        }
                        3 => {
                            // Adjust the selected hex nibble (0 = LSB .. 5 = MSB of 24-bit payload)
                            let shift = (self.custom_tx_digit % 6) * 4;
                            let nib = ((self.custom_tx_payload >> shift) & 0x0F) as i32;
                            let next_nib = (nib + delta as i32).rem_euclid(16) as u32;
                            self.custom_tx_payload = (self.custom_tx_payload & !(0x0Fu32 << shift))
                                | (next_nib << shift);
                        }
                        4 => {
                            let next = (self.custom_tx_btn as i32 + delta as i32).rem_euclid(16);
                            self.custom_tx_btn = next as u8;
                        }
                        5 => {
                            let next = (self.custom_tx_repeats as i32 + delta as i32).clamp(1, 10);
                            self.custom_tx_repeats = next as u8;
                        }
                        _ => {}
                    }
                }
                self.dirty_body = true;
            }
            ActiveView::BleLive { advert_mode: false } => {
                wrap_index(
                    &mut self.ble_selected,
                    self.ble_devices.as_slice().len(),
                    delta,
                );
                self.dirty_body = true;
            }
            _ => {}
        }
    }

    pub fn select(&mut self) -> Option<MenuAction> {
        let entry = self.nav.selected_item()?;
        match entry.action {
            MenuAction::OpenSubmenu(sub) => {
                self.nav.enter_submenu(sub);
                if sub == MenuId::QuickLaunch {
                    self.nav.list = crate::ui::menu::build_quick_launch_menu(&self.favorites);
                    self.nav.selected = 0;
                }
                self.active_view = ActiveView::Menu;
                self.active_title = self.nav.list.title;
                self.dirty_status = true;
                self.dirty_body = true;
                None
            }
            MenuAction::SubGhzRead => {
                self.active_view = ActiveView::SubGhzLive;
                self.active_title = "Sub-GHz RX";
                self.pulse_count = 0;
                self.last_decoded = None;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::SubGhzFreqAnalyzer => {
                self.active_view = ActiveView::SubGhzAnalyzer;
                self.active_title = "Freq Analyzer";
                self.analyzer_hold.reset();
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::SubGhzWaterfall => {
                self.active_view = ActiveView::SubGhzWaterfall;
                self.active_title = "RF Waterfall";
                self.waterfall_cursor_bin = (WATERFALL_BINS / 2) as u8;
                self.waterfall_peak_bin = (WATERFALL_BINS / 2) as u8;
                self.waterfall_peak_dbm = -120;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::SubGhzCustomTx => {
                self.active_view = ActiveView::SubGhzCustomTx;
                self.active_title = "Custom RF TX";
                self.custom_tx_row = 0;
                self.custom_tx_editing = false;
                if band_for_freq(self.freq_mhz).is_some() {
                    self.custom_tx_freq_mhz = self.freq_mhz;
                }
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::SubGhzCycleFreq => {
                self.cycle_freq();
                Some(entry.action)
            }
            MenuAction::SubGhzSaved => {
                self.enter_file_browser(
                    EtherFolder::SubGhz,
                    EtherFolder::SubGhz.full_path(),
                    "Saved .sub",
                );
                Some(entry.action)
            }
            MenuAction::IrRead => {
                self.active_view = ActiveView::IrLive;
                self.active_title = "IR Receiver";
                self.last_ir = None;
                self.ir_raw_pulses = 0;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::IrTvBGone => {
                self.active_view = ActiveView::IrTvBGone;
                self.active_title = "IR TV-B-Gone";
                self.tvbgone_sent = 0;
                self.tvbgone_proto = "Starting";
                self.tvbgone_running = true;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::IrUniversal => {
                self.active_view = ActiveView::IrUniversal;
                self.active_title = "IR Universal";
                self.ir_univ_selected = 0;
                self.ir_univ_sweeping = false;
                self.ir_univ_sent = 0;
                self.ir_univ_total = self.ir_univ_category.codes().len() as u8;
                self.ir_univ_brand = "Ready";
                self.ir_univ_action = "";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::IrCyclePins => {
                self.ir_pin_mode = self.ir_pin_mode.next();
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::IrSaved => {
                self.enter_file_browser(
                    EtherFolder::Infrared,
                    EtherFolder::Infrared.full_path(),
                    "Saved .ir Files",
                );
                Some(entry.action)
            }
            MenuAction::NfcReadTag
            | MenuAction::NfcMifareDump
            | MenuAction::NfcEmvRead
            | MenuAction::NfcSrixRead => {
                self.active_view = ActiveView::NfcLive;
                self.active_title = match entry.action {
                    MenuAction::NfcMifareDump => "NFC Dump",
                    MenuAction::NfcEmvRead => "EMV Reader",
                    MenuAction::NfcSrixRead => "SRIX4K / ST25TB",
                    _ => "NFC Reader",
                };
                self.last_nfc_type = None;
                self.last_nfc_uid.clear();
                self.last_nfc_atqa = [0; 2];
                self.last_nfc_sak = 0;
                self.nfc_blocks = 0;
                self.nfc_pages = 0;
                self.nfc_emv_mask_pan = true;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::NfcWriteNdefUrl => {
                self.open_qwerty(
                    KeyboardPurpose::NfcNdefUrl,
                    "https://",
                    ActiveView::Menu,
                    self.nav.current.title(),
                );
                Some(entry.action)
            }
            MenuAction::NfcWriteNdefText => {
                self.open_qwerty(
                    KeyboardPurpose::NfcNdefText,
                    "",
                    ActiveView::Menu,
                    self.nav.current.title(),
                );
                Some(entry.action)
            }
            MenuAction::NfcSaved => {
                self.enter_file_browser(
                    EtherFolder::Nfc,
                    EtherFolder::Nfc.full_path(),
                    "Saved .nfc Files",
                );
                Some(entry.action)
            }
            MenuAction::WifiScanAps => {
                self.active_view = ActiveView::WifiScan;
                self.active_title = "Wi-Fi Scan";
                self.wifi_aps.clear();
                self.wifi_selected = 0;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::WifiToggleHopMode => {
                self.wifi_hop_all = !self.wifi_hop_all;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::WifiWebUi => {
                self.active_view = ActiveView::WifiWebUi;
                self.active_title = "Wi-Fi WebUI";
                self.webui_running = false;
                self.webui_clients = 0;
                self.webui_requests = 0;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::WifiEvilPortal => {
                self.active_view = ActiveView::WifiWebUi;
                self.active_title = "Evil Portal";
                self.webui_running = false;
                self.webui_clients = 0;
                self.webui_requests = 0;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::WifiEditApConfig => Some(entry.action),
            MenuAction::WifiStaConnect => {
                let init = self.wifi_sta_ssid.clone();
                self.open_qwerty(
                    KeyboardPurpose::WifiStaSsid,
                    init.as_str(),
                    ActiveView::Menu,
                    self.nav.current.title(),
                );
                Some(entry.action)
            }
            MenuAction::WifiBeaconSpam => {
                self.open_wifi_attack(WifiOpMode::BeaconSpam, [0; 6], 0);
                Some(entry.action)
            }
            MenuAction::WifiPcapCapture => {
                self.open_wifi_attack(WifiOpMode::PcapCapture, [0; 6], 0);
                Some(entry.action)
            }
            MenuAction::WifiMonitor => {
                self.active_view = ActiveView::WifiMonitor;
                self.active_title = "Wi-Fi Ch / Jam Mon";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::WifiProbeSniffer => {
                self.active_view = ActiveView::WifiProbeSniffer;
                self.active_title = "Probe Sniffer";
                self.probe_selected = 0;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::WifiWardriving => {
                self.wardrive_active = false;
                self.wardrive_wifi_logged = 0;
                self.wardrive_ble_logged = 0;
                self.wardrive_rows_written = 0;
                self.wardrive_filename.clear();
                self.active_view = ActiveView::Wardriving;
                self.active_title = "Wardriving (WiGLE)";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::WifiDeauthSelected => {
                if let Some((bssid, channel)) = self.selected_wifi_ap() {
                    self.open_wifi_attack(WifiOpMode::Deauth, bssid, channel);
                    Some(entry.action)
                } else {
                    None
                }
            }
            MenuAction::BleScan => {
                self.active_view = ActiveView::BleLive { advert_mode: false };
                self.active_title = "BLE Scan";
                self.ble_devices.clear();
                self.ble_selected = 0;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::BleTrackerDetector => {
                self.active_view = ActiveView::BleTrackerRadar;
                self.active_title = "Tracker Radar";
                self.ble_devices.clear();
                self.ble_selected = 0;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::BleAdvertIBeacon => {
                self.active_view = ActiveView::BleLive { advert_mode: true };
                self.active_title = "BLE Advert";
                self.ble_advert_count = 0;
                self.ble_advert_label = "iBeacon (Apple)";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::BleAdvertSwiftPair => {
                self.active_view = ActiveView::BleLive { advert_mode: true };
                self.active_title = "BLE Advert";
                self.ble_advert_count = 0;
                self.ble_advert_label = "SwiftPair (Win11)";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::BleAdvertApple => {
                self.active_view = ActiveView::BleLive { advert_mode: true };
                self.active_title = "BLE Advert";
                self.ble_advert_count = 0;
                self.ble_advert_label = "Apple Continuity";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::BleAdvertFastPair => {
                self.active_view = ActiveView::BleLive { advert_mode: true };
                self.active_title = "BLE Advert";
                self.ble_advert_count = 0;
                self.ble_advert_label = "Android FastPair";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::BleAdvertSamsung => {
                self.active_view = ActiveView::BleLive { advert_mode: true };
                self.active_title = "BLE Advert";
                self.ble_advert_count = 0;
                self.ble_advert_label = "Samsung EasySetup";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::UsbRunScript => {
                self.enter_file_browser(
                    EtherFolder::Scripts,
                    EtherFolder::Scripts.full_path(),
                    "USB /scripts",
                );
                Some(entry.action)
            }
            MenuAction::UsbQuickTest => {
                self.enter_ducky_view("QUICK_TEST.TXT");
                Some(entry.action)
            }
            MenuAction::UsbRemote => {
                self.active_view = ActiveView::UsbRemote;
                self.active_title = "USB Remote";
                self.usb_remote_selected = 0;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::UsbMsc => {
                self.active_view = ActiveView::UsbMsc;
                self.active_title = "USB SD (MSC)";
                self.usb_msc_mounted = true;
                self.usb_msc_reads = 0;
                self.usb_msc_writes = 0;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::FilesRoot => {
                self.enter_file_browser(EtherFolder::SubGhz, "/", "SD Explorer /");
                Some(entry.action)
            }
            MenuAction::FilesSubghz => {
                self.enter_file_browser(
                    EtherFolder::SubGhz,
                    EtherFolder::SubGhz.full_path(),
                    "Files /subghz",
                );
                Some(entry.action)
            }
            MenuAction::FilesInfrared => {
                self.enter_file_browser(
                    EtherFolder::Infrared,
                    EtherFolder::Infrared.full_path(),
                    "Files /infrared",
                );
                Some(entry.action)
            }
            MenuAction::FilesNfc => {
                self.enter_file_browser(
                    EtherFolder::Nfc,
                    EtherFolder::Nfc.full_path(),
                    "Files /nfc",
                );
                Some(entry.action)
            }
            MenuAction::FilesScripts => {
                self.enter_file_browser(
                    EtherFolder::Scripts,
                    EtherFolder::Scripts.full_path(),
                    "Files /scripts",
                );
                Some(entry.action)
            }
            MenuAction::FilesAudio => {
                self.enter_file_browser(
                    EtherFolder::Audio,
                    EtherFolder::Audio.full_path(),
                    "Files /audio",
                );
                Some(entry.action)
            }
            MenuAction::AudioRtttlPlayer => {
                self.active_view = ActiveView::AudioPlayer;
                self.active_title = "I2S RTTTL Synth";
                self.audio_selected = 0;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::AudioMicRecorder => {
                self.active_view = ActiveView::AudioMic;
                self.active_title = "PDM Mic .WAV";
                self.audio_vu_pct = 0;
                self.audio_rec_secs = 0;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::AudioSpectrum => {
                self.active_view = ActiveView::AudioSpectrum;
                self.active_title = "Mic Spectrum FFT";
                self.audio_vu_pct = 0;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::Nrf24Scanner => {
                self.active_view = ActiveView::Nrf24Scanner;
                self.active_title = "nRF24 2.4G Scan";
                self.nrf24_detected = None;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::Nrf24Sniffer => {
                self.active_view = ActiveView::Nrf24Sniffer;
                self.active_title = "nRF24 ESB Monitor";
                self.nrf24_detected = None;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ExtGps => {
                self.active_view = ActiveView::ExtGps;
                self.active_title = "GPS NMEA";
                self.gps_logging = false;
                self.gps_points = 0;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ExtSensors => {
                self.active_view = ActiveView::ExtSensors;
                self.active_title = "Grove Sensors";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ExtI2cScan => {
                self.active_view = ActiveView::ExtI2cScan;
                self.active_title = "I2C0 Bus Scanner";
                self.i2c_scan_selected = 0;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ExtCan => {
                self.active_view = ActiveView::ExtCan;
                self.active_title = "CAN Bus (TWAI)";
                self.can_selected = 0;
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ScriptsBrowse => {
                self.enter_file_browser(
                    EtherFolder::Scripts,
                    EtherFolder::Scripts.full_path(),
                    "Scripts /scripts",
                );
                Some(entry.action)
            }
            MenuAction::ScriptRunBuiltin(_) => {
                self.enter_script_runner();
                Some(entry.action)
            }
            MenuAction::FilesSdInfo => {
                self.active_view = ActiveView::SdInfo;
                self.active_title = "SD Card Info";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigBatteryPmic => {
                self.active_view = ActiveView::BatteryPmic;
                self.active_title = "Power Diagnostics";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigDeviceInfo => {
                self.active_view = ActiveView::DeviceInfo;
                self.active_title = "Device Info";
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigDisplayBrightness => {
                self.display_brightness = self.display_brightness.next();
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigTheme => {
                self.theme = self.theme.next();
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigRotation => {
                self.rotation = self.rotation.next();
                self.dirty_status = true;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigScreenTimeout => {
                self.screen_timeout_s = self.screen_timeout_s.next();
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigBootApp => {
                self.boot_app = self.boot_app.next();
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigKeymap => {
                self.keymap = self.keymap.next();
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigVolume => {
                self.volume = if self.volume >= 100 {
                    0
                } else {
                    (self.volume + 10).min(100)
                };
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigOtgBoost => {
                self.otg_boost = !self.otg_boost;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigLedColor => {
                self.led_color = self.led_color.next();
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigLedBrightness => {
                self.led_brightness = self.led_brightness.next();
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigUsbStorage => {
                self.usb_msc_enabled = !self.usb_msc_enabled;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigSerialCli => {
                self.serial_cli_enabled = !self.serial_cli_enabled;
                self.dirty_body = true;
                Some(entry.action)
            }
            MenuAction::ConfigDeepSleep | MenuAction::ConfigPowerOff => Some(entry.action),
        }
    }


    pub fn back(&mut self) -> bool {
        if self.active_view == ActiveView::NfcInspector {
            if self.nfc_inspect_from_file {
                self.active_view = ActiveView::FilePreview;
                self.active_title = "File Inspector";
            } else {
                self.active_view = ActiveView::NfcLive;
                self.active_title = "NFC Dump";
            }
            self.dirty_status = true;
            self.dirty_body = true;
            return true;
        }
        if self.active_view == ActiveView::SubGhzCustomTx && self.custom_tx_editing {
            self.custom_tx_editing = false;
            self.dirty_body = true;
            return true;
        }
        if self.active_view == ActiveView::WifiAttack {
            self.clear_wifi_op();
        }
        if self.active_view == ActiveView::WifiDetail {
            self.active_view = ActiveView::WifiScan;
            self.active_title = "Wi-Fi Scan";
            self.dirty_status = true;
            self.dirty_body = true;
            return true;
        }
        if self.active_view == ActiveView::BleDetail {
            self.active_view = ActiveView::BleLive { advert_mode: false };
            self.active_title = "BLE Scan";
            self.dirty_status = true;
            self.dirty_body = true;
            return true;
        }
        if self.active_view == ActiveView::FileViewer {
            let folder = self.dir_page.folder;
            self.active_view = ActiveView::FileBrowser(folder);
            self.active_title = "SD Explorer";
            self.dirty_status = true;
            self.dirty_body = true;
            return true;
        }
        if self.active_view == ActiveView::QwertyKeyboard {
            self.close_qwerty();
            return true;
        }
        if matches!(
            self.active_view,
            ActiveView::FilePreview | ActiveView::FileActions | ActiveView::ConfirmDelete
        ) {
            let folder = self.dir_page.folder;
            self.active_view = ActiveView::FileBrowser(folder);
            self.active_title = "SD Explorer";
            self.dirty_status = true;
            self.dirty_body = true;
            return true;
        }
        if matches!(self.active_view, ActiveView::FileBrowser(_))
            && pop_path_segment(&mut self.dir_path)
        {
            self.dir_selected = 0;
            self.dir_loading = true;
            self.dirty_body = true;
            return true;
        }
        if self.active_view != ActiveView::Menu {
            self.active_view = ActiveView::Menu;
            self.active_title = self.nav.current.title();
            self.dirty_status = true;
            self.dirty_body = true;
            return true;
        }
        if self.nav.pop() {
            self.active_title = self.nav.current.title();
            self.dirty_status = true;
            self.dirty_body = true;
            return true;
        }
        false
    }
}
