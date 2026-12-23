use super::*;

use crate::storage::flipper_fs::build_preview_from_text;

#[test]
fn hierarchical_menu_enter_back_and_wrap() {
    let mut dash = DashboardState::new();
    assert_eq!(dash.nav.current, MenuId::Root);
    assert_eq!(dash.nav.selected, 0);

    dash.move_selection(-1);
    assert_eq!(dash.nav.selected, 12);
    assert_eq!(dash.nav.selected_item().unwrap().label, "Config / Info");

    assert_eq!(dash.select(), None);
    assert_eq!(dash.nav.current, MenuId::Config);
    assert_eq!(dash.nav.selected, 0);

    assert_eq!(dash.select(), Some(MenuAction::ConfigBatteryPmic));
    assert_eq!(dash.active_view, ActiveView::BatteryPmic);

    assert!(dash.back());
    assert_eq!(dash.active_view, ActiveView::Menu);
    assert_eq!(dash.nav.current, MenuId::Config);

    assert!(dash.back());
    assert_eq!(dash.nav.current, MenuId::Root);
    assert_eq!(dash.nav.selected, 12);
    assert!(!dash.back());
}

#[test]
fn led_color_and_brightness_cycle_independently() {
    let mut dash = DashboardState::new();
    assert_eq!(dash.led_color, LedColor::Teal);
    assert_eq!(dash.led_brightness, LedBrightness::Pct25);

    // Enter Config / Info (index 12) -> LED Color (index 9) / LED Brightness (index 10)
    dash.move_selection(-1);
    assert_eq!(dash.select(), None);
    assert_eq!(dash.nav.current, MenuId::Config);
    dash.move_selection(9);
    assert_eq!(dash.select(), Some(MenuAction::ConfigLedColor));
    assert_eq!(dash.led_color, LedColor::Purple);
    assert_eq!(dash.select(), Some(MenuAction::ConfigLedColor));
    assert_eq!(dash.led_color, LedColor::Amber);

    dash.move_selection(1);
    assert_eq!(dash.select(), Some(MenuAction::ConfigLedBrightness));
    assert_eq!(dash.led_brightness, LedBrightness::Pct50);
    assert_eq!(dash.select(), Some(MenuAction::ConfigLedBrightness));
    assert_eq!(dash.led_brightness, LedBrightness::Pct75);
    assert_eq!(dash.select(), Some(MenuAction::ConfigLedBrightness));
    assert_eq!(dash.led_brightness, LedBrightness::Pct100);
    assert_eq!(dash.select(), Some(MenuAction::ConfigLedBrightness));
    assert_eq!(dash.led_brightness, LedBrightness::Pct0);
}

#[test]
fn sd_explorer_arbitrary_path_capacity_and_preview() {
    let mut dash = DashboardState::new();
    dash.set_sd_capacity(32 * 1_073_741_824);
    assert_eq!(dash.sd_cap_label.as_str(), "32.0 GB");

    dash.move_selection(9);
    assert_eq!(dash.select(), None);
    assert_eq!(dash.nav.current, MenuId::Files);

    assert_eq!(dash.select(), Some(MenuAction::FilesRoot));
    assert_eq!(
        dash.active_view,
        ActiveView::FileBrowser(EtherFolder::SubGhz)
    );
    assert_eq!(dash.dir_path.as_str(), "/");

    let mut root_entries = Vec::new();
    let _ = root_entries.push(DirEntry::new("ether", true, 0).unwrap());
    let _ = root_entries.push(DirEntry::new("NOTES.TXT", false, 42).unwrap());
    dash.set_dir_page(DirPage {
        folder: EtherFolder::SubGhz,
        entries: root_entries,
        page: 0,
        page_size: 16,
        total_entries: 2,
        available_entries: 2,
        overflow: false,
    });
    assert!(dash.navigate_selected_dir());
    assert_eq!(dash.dir_path.as_str(), "/ether");

    let mut ether_entries = Vec::new();
    let _ = ether_entries.push(DirEntry::new("..", true, 0).unwrap());
    let _ = ether_entries.push(DirEntry::new("CAP001.SUB", false, 128).unwrap());
    dash.set_dir_page(DirPage {
        folder: EtherFolder::SubGhz,
        entries: ether_entries,
        page: 0,
        page_size: 16,
        total_entries: 2,
        available_entries: 2,
        overflow: false,
    });
    dash.move_selection(1);
    assert_eq!(
        dash.selected_dir_entry().unwrap().name.as_str(),
        "CAP001.SUB"
    );

    let preview = build_preview_from_text(
        EtherFolder::SubGhz,
        "CAP001.SUB",
        128,
        "Frequency: 433920000\nProtocol: Princeton\nBit: 24\nKey: 00A55A\nTE: 350\n",
    );
    dash.set_file_preview(preview);
    assert_eq!(dash.active_view, ActiveView::FilePreview);
    assert!(dash.back());
    assert_eq!(
        dash.active_view,
        ActiveView::FileBrowser(EtherFolder::SubGhz)
    );
    assert_eq!(dash.dir_path.as_str(), "/ether");

    assert!(dash.back());
    assert_eq!(dash.dir_path.as_str(), "/");
    assert_eq!(
        dash.active_view,
        ActiveView::FileBrowser(EtherFolder::SubGhz)
    );

    assert!(dash.back());
    assert_eq!(dash.active_view, ActiveView::Menu);
    assert_eq!(dash.nav.current, MenuId::Files);
}

#[test]
fn subghz_menu_and_freq_cycle() {
    let mut dash = DashboardState::new();
    dash.move_selection(2);
    assert_eq!(dash.select(), None);
    assert_eq!(dash.nav.current, MenuId::SubGhz);

    assert_eq!(dash.select(), Some(MenuAction::SubGhzRead));
    assert_eq!(dash.active_view, ActiveView::SubGhzLive);
    assert!(dash.back());

    dash.move_selection(1);
    assert_eq!(dash.select(), Some(MenuAction::SubGhzFreqAnalyzer));
    assert_eq!(dash.active_view, ActiveView::SubGhzAnalyzer);
    assert!(dash.back());

    dash.move_selection(3);
    assert_eq!(dash.select(), Some(MenuAction::SubGhzCycleFreq));
    assert!((dash.freq_mhz - 868.35).abs() < 0.01);
    assert_eq!(dash.select(), Some(MenuAction::SubGhzCycleFreq));
    assert!((dash.freq_mhz - 915.00).abs() < 0.01);
    assert_eq!(dash.select(), Some(MenuAction::SubGhzCycleFreq));
    assert!((dash.freq_mhz - 315.00).abs() < 0.01);
    assert_eq!(dash.select(), Some(MenuAction::SubGhzCycleFreq));
    assert!((dash.freq_mhz - 433.92).abs() < 0.01);
}

#[test]
fn rssi_ring_buffer_evicts_oldest() {
    let mut dash = DashboardState::new();
    for i in 0..70 {
        dash.push_rssi(-100 + i);
    }
    assert_eq!(dash.rssi_history.len(), 64);
    assert_eq!(dash.rssi_history.front().copied(), Some(-94));
    assert_eq!(dash.rssi_history.back().copied(), Some(-31));
}

#[test]
fn interactive_views_select_scroll_and_back() {
    let mut dash = DashboardState::new();
    dash.nav.enter_submenu(MenuId::Wifi);
    assert_eq!(dash.select(), Some(MenuAction::WifiScanAps));
    assert_eq!(dash.active_view, ActiveView::WifiScan);
    assert!(dash.back());
    assert_eq!(dash.active_view, ActiveView::Menu);
    dash.move_selection(1);
    assert!(!dash.wifi_hop_all);
    assert_eq!(dash.select(), Some(MenuAction::WifiToggleHopMode));
    assert!(dash.wifi_hop_all);
    assert!(dash.back());

    dash.nav.enter_submenu(MenuId::Ble);
    assert_eq!(dash.select(), Some(MenuAction::BleScan));
    assert_eq!(dash.active_view, ActiveView::BleLive { advert_mode: false });
    assert!(dash.back());
    dash.move_selection(1);
    assert_eq!(dash.select(), Some(MenuAction::BleAdvertIBeacon));
    assert_eq!(dash.active_view, ActiveView::BleLive { advert_mode: true });
    assert_eq!(dash.ble_advert_label, "iBeacon (Apple)");
    assert!(dash.back());
    dash.move_selection(1);
    assert_eq!(dash.select(), Some(MenuAction::BleAdvertSwiftPair));
    assert_eq!(dash.active_view, ActiveView::BleLive { advert_mode: true });
    assert_eq!(dash.ble_advert_label, "SwiftPair (Win11)");
    assert!(dash.back());
    assert!(dash.back());

    dash.nav.enter_submenu(MenuId::UsbHid);
    assert_eq!(dash.select(), Some(MenuAction::UsbRunScript));
    assert_eq!(
        dash.active_view,
        ActiveView::FileBrowser(EtherFolder::Scripts)
    );
    assert_eq!(dash.dir_path.as_str(), "/ether/scripts");
    assert!(dash.back());
    assert_eq!(dash.dir_path.as_str(), "/ether");
    assert!(dash.back());
    assert_eq!(dash.dir_path.as_str(), "/");
    assert!(dash.back());
    assert_eq!(dash.active_view, ActiveView::Menu);
    dash.move_selection(1);
    assert_eq!(dash.select(), Some(MenuAction::UsbQuickTest));
    assert_eq!(dash.active_view, ActiveView::UsbDucky);
    assert_eq!(dash.ducky_script_name.as_str(), "QUICK_TEST.TXT");
    assert!(dash.ducky_running);
    assert!(dash.back());
    assert!(dash.back());

    dash.nav.enter_submenu(MenuId::Files);
    dash.move_selection(6);
    assert_eq!(dash.select(), Some(MenuAction::FilesSdInfo));
    assert_eq!(dash.active_view, ActiveView::SdInfo);
    assert!(dash.back());
    assert!(dash.back());

    dash.nav.enter_submenu(MenuId::Audio);
    assert_eq!(dash.select(), Some(MenuAction::AudioRtttlPlayer));
    assert_eq!(dash.active_view, ActiveView::AudioPlayer);
    assert!(dash.back());
    dash.move_selection(1);
    assert_eq!(dash.select(), Some(MenuAction::AudioMicRecorder));
    assert_eq!(dash.active_view, ActiveView::AudioMic);
    assert!(dash.back());
    assert!(dash.back());
}

#[test]
fn ir_and_nfc_menus_open_live_and_saved_views() {
    let mut dash = DashboardState::new();
    dash.move_selection(4);
    assert_eq!(dash.select(), None);
    assert_eq!(dash.nav.current, MenuId::Infrared);

    assert_eq!(dash.select(), Some(MenuAction::IrRead));
    assert_eq!(dash.active_view, ActiveView::IrLive);
    assert!(dash.back());

    dash.move_selection(1);
    assert_eq!(dash.select(), Some(MenuAction::IrTvBGone));
    assert_eq!(dash.active_view, ActiveView::IrTvBGone);
    assert!(dash.back());

    dash.move_selection(1);
    assert_eq!(dash.select(), Some(MenuAction::IrUniversal));
    assert_eq!(dash.active_view, ActiveView::IrUniversal);
    assert!(dash.back());

    dash.move_selection(1);
    assert_eq!(dash.select(), Some(MenuAction::IrCyclePins));
    assert_eq!(dash.ir_pin_mode, IrPinMode::Grove4344);

    dash.move_selection(1);
    assert_eq!(dash.select(), Some(MenuAction::IrSaved));
    assert_eq!(
        dash.active_view,
        ActiveView::FileBrowser(EtherFolder::Infrared)
    );
    assert_eq!(dash.dir_path.as_str(), "/ether/infrared");
    assert!(dash.back());
    assert_eq!(dash.dir_path.as_str(), "/ether");
    assert!(dash.back());
    assert_eq!(dash.dir_path.as_str(), "/");
    assert!(dash.back());
    assert_eq!(dash.active_view, ActiveView::Menu);
    assert!(dash.back());

    dash.move_selection(1);
    assert_eq!(dash.select(), None);
    assert_eq!(dash.nav.current, MenuId::Nfc);
    assert_eq!(dash.select(), Some(MenuAction::NfcReadTag));
    assert_eq!(dash.active_view, ActiveView::NfcLive);
    assert_eq!(dash.nfc_hw_ok, None);
    assert_eq!(dash.nfc_fw_ver, (0, 0));
    assert!(!dash.nfc_irq_low);
    assert_eq!(dash.last_nfc_atqa, [0, 0]);
    assert_eq!(dash.last_nfc_sak, 0);
    assert!(dash.back());

    dash.move_selection(2);
    assert_eq!(dash.select(), Some(MenuAction::NfcEmvRead));
    assert_eq!(dash.active_view, ActiveView::NfcLive);
    assert!(dash.back());

    dash.move_selection(1);
    assert_eq!(dash.select(), Some(MenuAction::NfcSrixRead));
    assert_eq!(dash.active_view, ActiveView::NfcLive);
    assert!(dash.back());

    dash.move_selection(1);
    assert_eq!(dash.select(), Some(MenuAction::NfcWriteNdefUrl));
    assert_eq!(dash.active_view, ActiveView::QwertyKeyboard);
    dash.close_qwerty();

    dash.move_selection(1);
    assert_eq!(dash.select(), Some(MenuAction::NfcWriteNdefText));
    assert_eq!(dash.active_view, ActiveView::QwertyKeyboard);
    dash.close_qwerty();

    dash.move_selection(1);
    assert_eq!(dash.select(), Some(MenuAction::NfcSaved));
    assert_eq!(dash.active_view, ActiveView::FileBrowser(EtherFolder::Nfc));
    assert_eq!(dash.dir_path.as_str(), "/ether/nfc");
}

#[test]
fn wifi_ble_detail_and_sd_file_actions_picker() {
    let mut dash = DashboardState::new();
    // Wi-Fi detail view
    let ap = crate::modules::wifi::scan::WifiApRecord {
        bssid: [0x11, 0x22, 0x33, 0x44, 0x55, 0x66],
        ssid: String::try_from("TestAP").unwrap(),
        hidden_ssid: false,
        channel: 6,
        rssi: -52,
        auth: crate::modules::wifi::scan::WifiAuthMode::Wpa2,
        is_probe_resp: false,
    };
    dash.wifi_aps.upsert(ap);
    dash.active_view = ActiveView::WifiScan;
    assert!(dash.open_wifi_detail());
    assert_eq!(dash.active_view, ActiveView::WifiDetail);
    assert_eq!(dash.wifi_detail_bssid, [0x11, 0x22, 0x33, 0x44, 0x55, 0x66]);
    assert!(dash.back());
    assert_eq!(dash.active_view, ActiveView::WifiScan);

    // BLE detail view
    let dev = crate::modules::ble::advert::parse_ble_adv(
        [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF],
        1,
        -60,
        &[0x02, 0x01, 0x06],
    )
    .unwrap();
    dash.ble_devices.upsert(dev);
    dash.active_view = ActiveView::BleLive { advert_mode: false };
    assert!(dash.open_ble_detail());
    assert_eq!(dash.active_view, ActiveView::BleDetail);
    assert!(dash.back());
    assert_eq!(dash.active_view, ActiveView::BleLive { advert_mode: false });

    // File actions + Copy/Move/Paste + ConfirmDelete + TextInput
    dash.enter_file_browser(EtherFolder::SubGhz, "/ether/subghz", "Files");
    dash.open_file_actions("CAP001.SUB", false);
    assert_eq!(dash.active_view, ActiveView::FileActions);
    let acts = dash.available_file_actions();
    assert_eq!(
        acts.as_slice(),
        &[
            FileActionItem::ViewTextHex,
            FileActionItem::Copy,
            FileActionItem::Move,
            FileActionItem::Mkdir,
            FileActionItem::Rename,
            FileActionItem::Delete,
        ]
    );
    dash.open_file_actions("DEMO.BJS", false);
    assert_eq!(dash.available_file_actions()[0], FileActionItem::RunScript);

    // Directory actions allow Copy/Move/Mkdir (+ Paste when clipboard set) and hide Rename/Delete/ViewTextHex
    dash.clipboard = Some(ClipboardEntry {
        src_path: String::try_from("/ether/subghz").unwrap(),
        src_name: String::try_from("CAP001.SUB").unwrap(),
        is_dir: false,
        is_move: false,
    });
    dash.open_file_actions("subghz", true);
    assert_eq!(
        dash.available_file_actions().as_slice(),
        &[
            FileActionItem::Copy,
            FileActionItem::Move,
            FileActionItem::Paste,
            FileActionItem::Mkdir,
        ]
    );
    dash.clipboard = None;
    dash.open_file_actions("CAP001.SUB", false);

    // Text/Hex viewer mode toggle
    dash.open_file_viewer(128);
    assert_eq!(dash.active_view, ActiveView::FileViewer);
    assert!(!dash.viewer_hex_mode);
    dash.toggle_viewer_mode();
    assert!(dash.viewer_hex_mode);
    assert!(dash.back());
    assert_eq!(
        dash.active_view,
        ActiveView::FileBrowser(EtherFolder::SubGhz)
    );

    dash.open_confirm_delete();
    assert!(!dash.confirm_delete_yes);
    dash.move_selection(1);
    assert!(dash.confirm_delete_yes);
    assert!(dash.back());
    assert_eq!(
        dash.active_view,
        ActiveView::FileBrowser(EtherFolder::SubGhz)
    );

    dash.open_qwerty(
        KeyboardPurpose::Mkdir,
        "",
        ActiveView::FileBrowser(EtherFolder::SubGhz),
        "SD Explorer",
    );
    assert_eq!(dash.active_view, ActiveView::QwertyKeyboard);
    // Cursor starts at 10 ('Q'); pick 'Q', move +1 to 'W', pick 'W', submit
    assert_eq!(
        dash.qwerty.press_select(),
        super::super::keyboard::QwertyOutcome::Editing
    );
    dash.move_selection(1);
    assert_eq!(
        dash.qwerty.press_select(),
        super::super::keyboard::QwertyOutcome::Editing
    );
    assert_eq!(dash.qwerty.buf.as_str(), "QW");
    assert_eq!(
        dash.qwerty.try_submit(),
        super::super::keyboard::QwertyOutcome::Submitted(KeyboardPurpose::Mkdir)
    );
    dash.close_qwerty();
    assert_eq!(
        dash.active_view,
        ActiveView::FileBrowser(EtherFolder::SubGhz)
    );

    dash.open_qwerty(
        KeyboardPurpose::RenameFile,
        "CAP001.SUB",
        ActiveView::FileBrowser(EtherFolder::SubGhz),
        "SD Explorer",
    );
    assert_eq!(dash.qwerty.buf.as_str(), "CAP001.SUB");
    assert_eq!(
        dash.qwerty.try_submit(),
        super::super::keyboard::QwertyOutcome::Submitted(KeyboardPurpose::RenameFile)
    );
    dash.close_qwerty();
    assert_eq!(
        dash.active_view,
        ActiveView::FileBrowser(EtherFolder::SubGhz)
    );

    // Status-bar toast lifecycle
    dash.dirty_status = false;
    dash.show_toast("SAVED .SUB");
    assert_eq!(dash.toast_msg, Some("SAVED .SUB"));
    assert!(dash.dirty_status);
    dash.dirty_status = false;
    dash.clear_toast();
    assert_eq!(dash.toast_msg, None);
    assert!(dash.dirty_status);
}

#[test]
fn subghz_waterfall_and_custom_tx_builder_flow() {
    // CC1101 frequency stepping skips PLL gaps cleanly
    assert_eq!(step_valid_cc1101_freq(350.0, 1), 387.0);
    assert_eq!(step_valid_cc1101_freq(468.0, 1), 779.0);
    assert_eq!(step_valid_cc1101_freq(928.0, 1), 300.0);
    assert_eq!(step_valid_cc1101_freq(387.0, -1), 350.0);

    let mut dash = DashboardState::new();
    // Enter Sub-GHz (index 2 on Page 1) -> Spectrum Waterfall (index 2)
    dash.move_selection(2);
    assert_eq!(dash.select(), None);
    dash.move_selection(2);
    assert_eq!(dash.select(), Some(MenuAction::SubGhzWaterfall));
    assert_eq!(dash.active_view, ActiveView::SubGhzWaterfall);
    let f0 = dash.waterfall_cursor_freq_mhz();
    dash.move_selection(3);
    assert!(dash.waterfall_cursor_freq_mhz() > f0);
    let rx_freq = dash.waterfall_jump_to_rx();
    assert_eq!(dash.active_view, ActiveView::SubGhzLive);
    assert!((dash.freq_mhz - rx_freq).abs() < 0.001);

    // Return to Sub-GHz menu -> Custom TX Builder (index 3)
    assert!(dash.back());
    dash.move_selection(1);
    assert_eq!(dash.select(), Some(MenuAction::SubGhzCustomTx));
    assert_eq!(dash.active_view, ActiveView::SubGhzCustomTx);
    // Select Proto row (2) and cycle to SomfyRts
    dash.move_selection(2);
    assert!(!dash.custom_tx_press_select()); // NiceFlo12
    assert!(!dash.custom_tx_press_select()); // SomfyRts
    assert_eq!(dash.custom_tx_proto, CustomTxProtocol::SomfyRts);
    let (dec_opt, _) = dash.build_custom_tx_frame();
    let dec = dec_opt.expect("Somfy RTS frame");
    assert_eq!(dec.protocol, SubGhzProtocol::SomfyTelis);
    assert_eq!(dec.cnt, 1);
    // Rolling counter increments on next TX
    let (dec2, _) = dash.build_custom_tx_frame();
    assert_eq!(dec2.unwrap().cnt, 2);
}

#[test]
fn waterfall_cell_rect_preserves_physical_y_and_nonzero_size_on_compact_displays() {
    use crate::ui::layout::{FontMetrics, Layout};

    let font_6x10 = FontMetrics {
        char_width: 6,
        line_height: 10,
    };
    let font_4x6 = FontMetrics {
        char_width: 4,
        line_height: 6,
    };

    // Native 320x170 display: physical y is preserved verbatim, 5x1 cell.
    let native = Layout::new(320, 170, font_6x10);
    let r_native = waterfall_cell_rect(&native, 10, 62);
    assert_eq!(r_native.top_left.x, 50);
    assert_eq!(r_native.top_left.y, 62);
    assert_eq!(r_native.size.width, 5);
    assert_eq!(r_native.size.height, 1);

    // Compact 128x64 display (< 170px): py is NOT double-scaled and size is non-zero.
    let compact = Layout::new(128, 64, font_4x6);
    let py = compact.y(48) as u16;
    let r_compact = waterfall_cell_rect(&compact, 7, py);
    assert_eq!(r_compact.top_left.y, py as i32);
    assert!(r_compact.size.width >= 1);
    assert_eq!(r_compact.size.height, 1);
}

#[test]
fn visible_window_start_and_battery_status_formatting() {
    assert_eq!(visible_window_start(0, 5), 0);
    assert_eq!(visible_window_start(4, 5), 0);
    assert_eq!(visible_window_start(5, 5), 1);
    assert_eq!(visible_window_start(9, 5), 5);
    assert_eq!(visible_window_start(3, 0), 0);

    let mut bat: String<24> = String::new();
    format_battery_status(87, 4125, true, &mut bat);
    assert_eq!(bat.as_str(), "+87% 4.12V");
    format_battery_status(42, 3705, false, &mut bat);
    assert_eq!(bat.as_str(), "42% 3.70V");
}
