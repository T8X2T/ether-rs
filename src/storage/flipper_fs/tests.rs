use super::*;
use crate::hal::{
    display::{DisplayBrightness, ScreenRotation},
    led::{LedBrightness, LedColor},
};
use crate::modules::{
    ir::{
        protocols::{IrFrame, IrProtocol},
        types::IrPinMode,
    },
    nfc::protocols::{NfcDeviceType, NfcDump},
    rf::protocols::{DecodedSubGhz, SubGhzProtocol},
};
use crate::storage::sd_browser::EtherFolder;
use core::fmt::Write;
use heapless::{String, Vec};

#[test]
fn flipper_sub_raw_roundtrip() {
    let mut hdr: String<128> = String::new();
    let mut chunk: String<128> = String::new();
    format_sub_raw_header(315_000_000, &mut hdr);
    format_sub_raw_chunk(&[500, -1000, 1000, -500], &mut chunk);

    let mut parsed = SubGhzRawFile {
        frequency_hz: 0,
        preset: String::new(),
        protocol: None,
        bits: 0,
        key: 0,
        te_us: 0,
        serial: 0,
        btn: 0,
        cnt: 0,
        extra: 0,
        raw_data: Vec::new(),
    };
    for l in hdr.lines().chain(chunk.lines()) {
        parse_sub_line(l.trim(), &mut parsed);
    }
    assert_eq!(parsed.frequency_hz, 315_000_000);
    assert_eq!(parsed.preset.as_str(), "FuriHalSubGhzPresetOok650Async");
    assert_eq!(parsed.raw_data.as_slice(), &[500, -1000, 1000, -500]);
}

#[test]
fn flipper_sub_decoded_roundtrip() {
    let cases = [
        DecodedSubGhz::fixed(SubGhzProtocol::Princeton, 0x00A5_5A3C, 24, 350),
        DecodedSubGhz::fixed(SubGhzProtocol::Ev1527, 0x00F1_2345, 24, 250),
        DecodedSubGhz::fixed(SubGhzProtocol::Came, 0x0ABC, 12, 320),
        DecodedSubGhz::fixed(SubGhzProtocol::NiceFlo, 0x00D4_E5F6, 24, 700),
        DecodedSubGhz::keeloq(0xCAFE_BABE, 0x0123_4567, 0x05, true, false, 400),
        DecodedSubGhz::somfy_telis(0xA7, 0x2, 0x0142, 0x123456, 640),
    ];

    for dec in cases {
        let mut text: String<256> = String::new();
        format_sub_decoded(433_920_000, &dec, &mut text);
        let mut parsed = SubGhzRawFile {
            frequency_hz: 0,
            preset: String::new(),
            protocol: None,
            bits: 0,
            key: 0,
            te_us: 0,
            serial: 0,
            btn: 0,
            cnt: 0,
            extra: 0,
            raw_data: Vec::new(),
        };
        for l in text.lines() {
            parse_sub_line(l.trim(), &mut parsed);
        }
        assert_eq!(parsed.frequency_hz, 433_920_000);
        assert_eq!(parsed.protocol, Some(dec.protocol));
        assert_eq!(parsed.bits, dec.bits);
        assert_eq!(parsed.key, dec.key);
        assert_eq!(parsed.te_us, dec.te_us);
        assert_eq!(parsed.serial, dec.serial);
        assert_eq!(parsed.btn, dec.btn);
        assert_eq!(parsed.cnt, dec.cnt);
        assert_eq!(parsed.extra, dec.extra);
    }
}

#[test]
fn flipper_ir_parsed_and_raw_roundtrip() {
    for proto in [
        IrProtocol::Nec,
        IrProtocol::NecExt,
        IrProtocol::Samsung32,
        IrProtocol::Sirc12,
        IrProtocol::Rc5,
        IrProtocol::Rc6,
    ] {
        let frame = IrFrame {
            protocol: proto,
            address: 0x1234,
            command: 0xAB,
            repeat: false,
        };
        let mut txt: String<192> = String::new();
        format_ir_parsed("TestBtn", &frame, &mut txt);
        let mut parsed = IrSignalFile {
            is_raw: true,
            protocol: IrProtocol::Nec,
            frequency_hz: 0,
            address: 0,
            command: 0,
            raw_data: Vec::new(),
        };
        for l in txt.lines() {
            parse_ir_line(l.trim(), &mut parsed);
        }
        assert!(!parsed.is_raw);
        assert_eq!(parsed.protocol, proto);
        assert_eq!(parsed.address, 0x1234);
        assert_eq!(parsed.command, 0xAB);
    }

    let mut raw_txt: String<160> = String::new();
    format_ir_raw_header("Mute", 38_000, &mut raw_txt);
    let _ = write!(raw_txt, " 9000 4500 562 562\n");
    let mut parsed_raw = IrSignalFile {
        is_raw: false,
        protocol: IrProtocol::Nec,
        frequency_hz: 0,
        address: 0,
        command: 0,
        raw_data: Vec::new(),
    };
    for l in raw_txt.lines() {
        parse_ir_line(l.trim(), &mut parsed_raw);
    }
    assert!(parsed_raw.is_raw);
    assert_eq!(parsed_raw.frequency_hz, 38_000);
    assert_eq!(parsed_raw.raw_data.as_slice(), &[9000, -4500, 562, -562]);
}

#[test]
fn flipper_nfc_dump_roundtrip() {
    let mut uid = Vec::new();
    let _ = uid.extend_from_slice(&[0x04, 0xA1, 0xB2, 0xC3]);
    let mut dump = NfcDump::new(NfcDeviceType::MifareClassic1K, uid, [0x00, 0x04], 0x08);
    let _ = dump.blocks.push([0xAA; 16]);
    let _ = dump.pages.push([0x11, 0x22, 0x33, 0x44]);

    let mut hdr: String<320> = String::new();
    let mut blk: String<96> = String::new();
    let mut pg: String<64> = String::new();
    format_nfc_header(&dump, &mut hdr);
    format_nfc_block(0, &dump.blocks[0], &mut blk);
    format_nfc_page(0, &dump.pages[0], &mut pg);

    let mut parsed = NfcDump::new(NfcDeviceType::Iso14443a, Vec::new(), [0, 0], 0);
    for l in hdr.lines().chain(blk.lines()).chain(pg.lines()) {
        parse_nfc_line(l.trim(), &mut parsed);
    }
    assert_eq!(parsed, dump);
}

#[test]
fn file_preview_summarizes_sub_ir_nfc_and_script_lines() {
    let sub = "Filetype: Flipper SubGhz Key File\nVersion: 1\nFrequency: 433920000\nProtocol: Princeton\nBit: 24\nKey: 0000000000A55A3C\nTE: 350\n";
    let sub_p = build_preview_from_text(EtherFolder::SubGhz, "GATE.SUB", sub.len() as u32, sub);
    assert_eq!(sub_p.line_count, 7);
    assert_eq!(sub_p.lines[0].as_str(), "Proto: Princeton");
    assert_eq!(sub_p.lines[1].as_str(), "Freq : 433.92 MHz");
    assert_eq!(sub_p.lines[2].as_str(), "Bits : 24   TE: 350 us");

    let ir = "Filetype: IR signals file\nVersion: 1\ntype: parsed\nprotocol: NEC\naddress: 04 00 00 00\ncommand: 08 00 00 00\n";
    let ir_p = build_preview_from_text(EtherFolder::Infrared, "TV.IR", ir.len() as u32, ir);
    assert_eq!(ir_p.lines[0].as_str(), "Type : PARSED");
    assert_eq!(ir_p.lines[1].as_str(), "Proto: NEC");
    assert_eq!(ir_p.lines[2].as_str(), "Addr : 0x0004");
    assert_eq!(ir_p.lines[3].as_str(), "Cmd  : 0x08");

    let nfc = "Filetype: Flipper NFC device\nDevice type: Mifare Classic\nUID: 04 A1 B2 C3\nATQA: 00 04\nSAK: 08\nBlock 0: AA AA AA AA AA AA AA AA AA AA AA AA AA AA AA AA\n";
    let nfc_p = build_preview_from_text(EtherFolder::Nfc, "BADGE.NFC", 120, nfc);
    assert_eq!(nfc_p.lines[0].as_str(), "Type : Mifare Classic 1K");
    assert_eq!(nfc_p.lines[1].as_str(), "UID  : 04 A1 B2 C3");

    let ducky = "REM demo\nGUI r\nDELAY 250\nSTRING calc\nENTER\n";
    let d_p =
        build_preview_from_text(EtherFolder::Scripts, "RUN.TXT", ducky.len() as u32, ducky);
    assert_eq!(d_p.line_count, 5);
    assert_eq!(d_p.lines.len(), 4);
    assert_eq!(d_p.lines[0].as_str(), "REM demo");
    assert_eq!(d_p.lines[3].as_str(), "STRING calc");
}

#[test]
fn parse_seq_filename_extracts_capture_numbers() {
    assert_eq!(parse_seq_filename("CAP001.SUB", "CAP", ".SUB"), Some(1));
    assert_eq!(parse_seq_filename("cap042.sub", "CAP", ".SUB"), Some(42));
    assert_eq!(parse_seq_filename("IR007.IR", "IR", ".IR"), Some(7));
    assert_eq!(parse_seq_filename("NFC123.NFC", "NFC", ".NFC"), Some(123));
    assert_eq!(parse_seq_filename("GATE.SUB", "CAP", ".SUB"), None);
    assert_eq!(parse_seq_filename("CAP.SUB", "CAP", ".SUB"), None);
    assert_eq!(parse_seq_filename("CAP12A.SUB", "CAP", ".SUB"), None);
}

#[test]
fn device_config_roundtrip_and_corrupt_fallback() {
    let mut cfg = DeviceConfig {
        display_brightness: DisplayBrightness::Pct40,
        led_color: LedColor::Amber,
        led_brightness: LedBrightness::Pct75,
        rf_freq_mhz_x100: 86835,
        wifi_hop_all: true,
        wifi_sta_ssid: String::try_from("HomeLab_5G").unwrap(),
        wifi_sta_pass: String::try_from("Hunter2Pass!").unwrap(),
        wifi_sta_profiles: [
            WifiStaProfile {
                ssid: String::try_from("OfficeNet").unwrap(),
                pass: String::try_from("OfficePass123").unwrap(),
            },
            WifiStaProfile {
                ssid: String::try_from("HotspotPhone").unwrap(),
                pass: String::try_from("MobileKey99").unwrap(),
            },
        ],
        keymap: KeymapLayout::Tr,
        volume: 85,
        boot_app: BootApp::WifiScan,
        theme: UiTheme::DarkAmber,
        rotation: ScreenRotation::Deg180,
        screen_timeout_s: ScreenTimeout::Sec30,
        ir_pin_mode: IrPinMode::Grove4344,
        favorites: DEFAULT_FAVORITES,
    };
    let text = format_config_text(&cfg);
    assert_eq!(parse_config_text(text.as_str()), cfg);

    // Verify Never (0s) timeout, DE keymap & Grove44/43 roundtrip
    cfg.screen_timeout_s = ScreenTimeout::Never;
    cfg.keymap = KeymapLayout::De;
    cfg.theme = UiTheme::MatrixGreen;
    cfg.ir_pin_mode = IrPinMode::Grove4443;
    assert_eq!(parse_config_text(format_config_text(&cfg).as_str()), cfg);

    // New finer low-light brightness steps round-trip cleanly alongside legacy percentages
    for b in [
        DisplayBrightness::Pct5,
        DisplayBrightness::Pct10,
        DisplayBrightness::Pct20,
        DisplayBrightness::Pct40,
        DisplayBrightness::Pct60,
        DisplayBrightness::Pct80,
        DisplayBrightness::Pct100,
    ] {
        let mut c = DeviceConfig::default();
        c.display_brightness = b;
        let txt = format_config_text(&c);
        assert_eq!(parse_config_text(txt.as_str()).display_brightness, b);
    }

    // Partial/corrupt file falls back cleanly to defaults for invalid fields
    let corrupt = "# comment\ndisplay_brightness=99\nled_color=Purple\nrf_freq_x100=12345\nwifi_hop_all=true\nrotation=90\nvolume=250\nscreen_timeout_s=999\n";
    let parsed = parse_config_text(corrupt);
    assert_eq!(parsed.display_brightness, DisplayBrightness::Pct80);
    assert_eq!(parsed.led_color, LedColor::Purple);
    assert_eq!(parsed.led_brightness, LedBrightness::Pct25);
    assert_eq!(parsed.rf_freq_mhz_x100, 43392);
    assert!(parsed.wifi_hop_all);
    assert_eq!(parsed.rotation, ScreenRotation::Deg0);
    assert_eq!(parsed.volume, 70);
    assert_eq!(parsed.screen_timeout_s, ScreenTimeout::Sec60);
    assert_eq!(parsed.keymap, KeymapLayout::Us);
    assert_eq!(parsed.boot_app, BootApp::Menu);
    assert_eq!(parsed.theme, UiTheme::CyberCyan);
}

#[test]
fn viewer_text_wrap_and_hex_ascii_paging() {
    let sample = b"Hello World!\nSecond line that wraps across columns.\n\x00\xFFBin";
    // Wrap at 16 columns, 3 visible rows per page
    let (p0, total_lines) = format_viewer_text_page(sample, 0, 16, 3);
    assert_eq!(total_lines, 5);
    assert_eq!(p0.len(), 3);
    assert_eq!(p0[0].as_str(), "Hello World!");
    assert_eq!(p0[1].as_str(), "Second line that");
    assert_eq!(p0[2].as_str(), " wraps across co");

    let (p1, _) = format_viewer_text_page(sample, 3, 16, 3);
    assert_eq!(p1.len(), 2);
    assert_eq!(p1[0].as_str(), "lumns.");
    assert_eq!(p1[1].as_str(), "..Bin");

    // Hex + ASCII paging (8 bytes per row)
    let (h0, total_hex) = format_viewer_hex_page(b"ABCDEFGH\x01\x02Z", 0x0100, 0, 2);
    assert_eq!(total_hex, 2);
    assert_eq!(h0.len(), 2);
    assert_eq!(h0[0].as_str(), "0100: 41 42 43 44 45 46 47 48 |ABCDEFGH");
    assert_eq!(h0[1].as_str(), "0108: 01 02 5A                |..Z");
}

#[test]
fn multi_button_ir_file_parses_index_and_individual_signals() {
    let ir = "\
Filetype: IR signals file
Version: 1
#
name: Power
type: parsed
protocol: NEC
address: 04 00 00 00
command: 08 00 00 00
#
name: Vol_Up
type: raw
frequency: 36000
duty_cycle: 0.33
data: 9000 4500 560 560
#
name: Mute
type: parsed
protocol: Samsung32
address: 07 00 00 00
command: 0F 00 00 00
";
    let idx = parse_ir_index(ir);
    assert_eq!(idx.len(), 3);
    assert_eq!(idx[0].name.as_str(), "Power");
    assert!(!idx[0].is_raw);
    assert_eq!(idx[1].name.as_str(), "Vol_Up");
    assert!(idx[1].is_raw);
    assert_eq!(idx[1].frequency_hz, 36_000);
    assert_eq!(idx[2].name.as_str(), "Mute");

    let s0 = parse_ir_signal_by_index(ir, 0).unwrap();
    assert_eq!(s0.protocol, IrProtocol::Nec);
    assert_eq!(s0.address, 0x0004);
    assert_eq!(s0.command, 0x08);

    let s1 = parse_ir_signal_by_index(ir, 1).unwrap();
    assert!(s1.is_raw);
    assert_eq!(s1.frequency_hz, 36_000);
    assert_eq!(s1.raw_data.as_slice(), &[9000, -4500, 560, -560]);

    let s2 = parse_ir_signal_by_index(ir, 2).unwrap();
    assert_eq!(s2.protocol, IrProtocol::Samsung32);
    assert_eq!(s2.address, 0x0007);
    assert_eq!(s2.command, 0x0F);

    assert!(parse_ir_signal_by_index(ir, 3).is_none());
}

#[test]
fn mifare_keys_dic_and_full_4k_ntag216_dump_roundtrip() {
    let dic = "\
# Custom MIFARE keys
A0A1A2A3A4A5
ffffffffffff
deadbeef0102 # inline comment
invalid_key
A0A1A2A3A4A5
";
    let mut keys: Vec<[u8; 6], MAX_CUSTOM_MIFARE_KEYS> = Vec::new();
    parse_mifare_keys_dic(dic, &mut keys);
    assert_eq!(keys.len(), 3);
    assert_eq!(keys[0], [0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5]);
    assert_eq!(keys[1], [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
    assert_eq!(keys[2], [0xDE, 0xAD, 0xBE, 0xEF, 0x01, 0x02]);

    // Flipper mf_classic_dict.nfc / .dic format with comments, whitespace, invalid lines & dedup
    assert_eq!(MIFARE_DICT_FILENAMES[0], "mf_classic_dict.nfc");
    assert_eq!(MIFARE_DICT_FILENAMES[1], "mf_classic_dict.dic");
    let flipper_dict = "\
# Flipper Zero MIFARE Classic User Dictionary
   \t
a0a1a2a3a4a5   # lowercase MAD key
A0A1A2A3A4A5   # duplicate uppercase
D3F7D3F7D3F7
ZZZZZZZZZZZZ
123456
00112233445566
  010203040506  
";
    let mut fkeys: Vec<[u8; 6], MAX_CUSTOM_MIFARE_KEYS> = Vec::new();
    parse_mifare_keys_dic(flipper_dict, &mut fkeys);
    assert_eq!(fkeys.len(), 3);
    assert_eq!(fkeys[0], [0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5]);
    assert_eq!(fkeys[1], [0xD3, 0xF7, 0xD3, 0xF7, 0xD3, 0xF7]);
    assert_eq!(fkeys[2], [0x01, 0x02, 0x03, 0x04, 0x05, 0x06]);
    assert_eq!(parse_mifare_key_line("not-a-key"), None);

    // Favorites config roundtrip & backward-compatible defaults
    let mut fcfg = DeviceConfig::default();
    assert_eq!(fcfg.favorites, DEFAULT_FAVORITES);
    fcfg.favorites = [
        FavoriteTool::BleRadar,
        FavoriteTool::PowerOff,
        FavoriteTool::TvBGone,
        FavoriteTool::WifiScan,
        FavoriteTool::NfcRead,
    ];
    let text = format_config_text(&fcfg);
    assert!(text.contains("favorites=ble_radar,power_off,tvbgone,wifi_scan,nfc_read"));
    let parsed_fcfg = parse_config_text(text.as_str());
    assert_eq!(parsed_fcfg.favorites, fcfg.favorites);

    // Old config without favorites= falls back cleanly to DEFAULT_FAVORITES
    let legacy = parse_config_text("display_brightness=80\n");
    assert_eq!(legacy.favorites, DEFAULT_FAVORITES);

    // Partial/invalid entries preserve default for invalid slots
    let partial = parse_config_text("favorites=power_off,bogus_tool,ble_radar\n");
    assert_eq!(partial.favorites[0], FavoriteTool::PowerOff);
    assert_eq!(partial.favorites[1], DEFAULT_FAVORITES[1]);
    assert_eq!(partial.favorites[2], FavoriteTool::BleRadar);
    assert_eq!(partial.favorites[3], DEFAULT_FAVORITES[3]);
    assert_eq!(partial.favorites[4], DEFAULT_FAVORITES[4]);

    // Full 4K (256 blocks) serialize/parse roundtrip
    let mut uid: Vec<u8, 10> = Vec::new();
    let _ = uid.extend_from_slice(&[0x04, 0x11, 0x22, 0x33]);
    let mut dump4k = NfcDump::new(
        NfcDeviceType::MifareClassic4K,
        uid.clone(),
        [0x00, 0x02],
        0x18,
    );
    for i in 0..256usize {
        let _ = dump4k.blocks.push([i as u8; 16]);
    }
    let mut parsed4k = NfcDump::new(NfcDeviceType::Iso14443a, Vec::new(), [0, 0], 0);
    let mut hdr: String<320> = String::new();
    format_nfc_header(&dump4k, &mut hdr);
    for l in hdr.lines() {
        parse_nfc_line(l, &mut parsed4k);
    }
    let mut blk_line: String<96> = String::new();
    for (idx, blk) in dump4k.blocks.iter().enumerate() {
        format_nfc_block(idx, blk, &mut blk_line);
        parse_nfc_line(blk_line.trim(), &mut parsed4k);
    }
    assert_eq!(parsed4k.blocks.len(), 256);
    assert_eq!(parsed4k.blocks[255], [255u8; 16]);

    // Full NTAG216 (231 pages) roundtrip
    let mut dump216 = NfcDump::new(NfcDeviceType::Ntag216, uid, [0x00, 0x44], 0x00);
    for i in 0..231usize {
        let _ = dump216.pages.push([i as u8, 0xAA, 0x55, (230 - i) as u8]);
    }
    let mut parsed216 = NfcDump::new(NfcDeviceType::Iso14443a, Vec::new(), [0, 0], 0);
    format_nfc_header(&dump216, &mut hdr);
    for l in hdr.lines() {
        parse_nfc_line(l, &mut parsed216);
    }
    let mut pg_line: String<64> = String::new();
    for (idx, pg) in dump216.pages.iter().enumerate() {
        format_nfc_page(idx, pg, &mut pg_line);
        parse_nfc_line(pg_line.trim(), &mut parsed216);
    }
    assert_eq!(parsed216.pages.len(), 231);
    assert_eq!(parsed216.pages[230], [230, 0xAA, 0x55, 0]);
}

#[test]
fn sd_path_sanitization_rejects_traversal_and_control_chars() {
    assert!(is_safe_sd_path("/"));
    assert!(is_safe_sd_path("/ether"));
    assert!(is_safe_sd_path("/ether/subghz"));
    assert!(is_safe_sd_path("/ether/pcaps/"));

    assert!(!is_safe_sd_path(""));
    assert!(!is_safe_sd_path("ether/subghz"));
    assert!(!is_safe_sd_path("/ether/../subghz"));
    assert!(!is_safe_sd_path("/ether/."));
    assert!(!is_safe_sd_path("/.."));
    assert!(!is_safe_sd_path("/ether/bad\"quote"));
    assert!(!is_safe_sd_path("/ether/bad\\slash"));
    assert!(!is_safe_sd_path("/ether/bad\r\nhdr"));
}

#[test]
fn ap_config_roundtrip_and_validation() {
    let def = ApConfig {
        ssid: String::try_from(DEFAULT_AP_SSID).unwrap(),
        pass: String::try_from("test-pass-1234").unwrap(),
    };
    assert_eq!(def.ssid.as_str(), "ETHER-AP");
    assert!(is_valid_ap_ssid(def.ssid.as_str()));
    assert!(is_valid_ap_pass(def.pass.as_str()));

    let mut custom = def.clone();
    custom.ssid.clear();
    let _ = custom.ssid.push_str("Lab-AP_01");
    custom.pass.clear();
    let _ = custom.pass.push_str("MyPass2026!");
    let mut buf: String<128> = String::new();
    format_ap_config(&custom, &mut buf);
    assert_eq!(parse_ap_config(buf.as_str(), &def), custom);

    // Short password (<8) falls back to the per-boot password.
    let bad = parse_ap_config("ssid=GoodAP\npass=short\n", &def);
    assert_eq!(bad.ssid.as_str(), "GoodAP");
    assert_eq!(bad.pass.as_str(), def.pass.as_str());
}

#[test]
fn flipper_srix4k_nfc_roundtrip() {
    let mut uid: Vec<u8, 10> = Vec::new();
    let _ = uid.extend_from_slice(&[0xD0, 0x02, 0x1A, 0x2B, 0x3C, 0x4D, 0x5E, 0x6F]);
    let mut srix = NfcDump::new(NfcDeviceType::Srix4k, uid.clone(), [0x00, 0x00], 0x00);
    for blk in 0..128u8 {
        let _ = srix.pages.push([blk, blk ^ 0x5A, 0xA5, 127 - blk]);
    }

    let mut hdr: String<320> = String::new();
    format_nfc_header(&srix, &mut hdr);
    assert!(hdr.as_str().contains("Device type: ST25TB"));

    let mut parsed = NfcDump::new(NfcDeviceType::Iso14443a, Vec::new(), [0, 0], 0);
    for l in hdr.lines() {
        parse_nfc_line(l.trim(), &mut parsed);
    }
    let mut line: String<64> = String::new();
    for (idx, blk) in srix.pages.iter().enumerate() {
        format_nfc_srix_block(idx, blk, &mut line);
        parse_nfc_line(line.trim(), &mut parsed);
    }
    assert_eq!(parsed.device_type, NfcDeviceType::Srix4k);
    assert_eq!(parsed.uid.as_slice(), uid.as_slice());
    assert_eq!(parsed.pages.len(), 128);
    assert_eq!(parsed.pages[0], [0, 0x5A, 0xA5, 127]);
    assert_eq!(parsed.pages[127], [127, 127 ^ 0x5A, 0xA5, 0]);
}

#[test]
fn sd_step_budget_expiry_handles_zero_and_wraparound() {
    assert!(!sd_step_budget_expired(100, 0));
    assert!(!sd_step_budget_expired(100, 500));
    assert!(sd_step_budget_expired(500, 500));
    assert!(sd_step_budget_expired(650, 500));
    // Wraparound across u32::MAX -> 0
    assert!(!sd_step_budget_expired(u32::MAX - 50, 200));
    assert!(sd_step_budget_expired(200, 200));
    assert!(sd_step_budget_expired(250, 200));
}

#[test]
fn format_capture_filename_formats_hex_sequence_83() {
    let mut name: String<16> = String::new();
    format_capture_filename("CAP", 0x001A, ".SUB", &mut name);
    assert_eq!(name.as_str(), "CAP001A.SUB");
    format_capture_filename("IR", 0xFFFF, ".IR", &mut name);
    assert_eq!(name.as_str(), "IRFFFF.IR");
    format_capture_filename("NFC", 0x0001, ".NFC", &mut name);
    assert_eq!(name.as_str(), "NFC0001.NFC");
}
