//! SD card FAT32 storage task: mount, config persistence, browser, and Flipper capture I/O.

use crate::{
    sys::{
        bus::{
            APP_EVENTS, AppEvent, DUCKY_ABORT, DUCKY_STREAM, DuckyStreamMsg, IR_COMMANDS,
            IrCommand, LED_CONFIG_READY, NFC_COMMANDS, NfcCommand, RF_COMMANDS, RfCommand,
            SD_STATUS, STORAGE_COMMANDS, StorageCommand, UI_CONFIG_READY, USB_COMMANDS, UsbCommand,
        },
        staging::{
            DIR_PAGE_STAGING, FILE_PREVIEW_STAGING, IR_RAW_STAGING, NFC_CUSTOM_KEYS,
            NFC_SAVE_STAGING, RF_TX_STAGING, SUB_SAVE_STAGING,
        },
    },
    hal::board::{
        SPI_FREQ_SD_DATA_KHZ, SPI_FREQ_SD_INIT_KHZ, SPI_TRANSACTION_GATE, SdCardDevice,
        set_spi_freq_khz,
    },
    modules::{
        ir::protocols::IrFrame,
        nfc::protocols::{NfcDeviceType, NfcDump},
        rf::{
            cc1101::ModulationProfile,
            protocols::{DecodedSubGhz, encode_ook},
        },
        usb::ducky::{DuckyEvent, DuckyParser},
    },
    storage::{
        flipper_fs::{DeviceConfig, FilePreview, StorageManager, folder_for_path_and_name},
        sd_browser::{DirPage, EtherFolder},
    },
};
use core::fmt::Write as _;
use embassy_futures::select::{Either, select};
use embassy_time::{Duration, Timer};
use esp_println::println;
use heapless::{String, Vec};

#[embassy_executor::task]
pub async fn storage_task(dev: SdCardDevice) {
    Timer::after(Duration::from_millis(200)).await;
    let spi_bus = dev.spi_bus;
    let mut storage = StorageManager::new(dev);
    let mut sub_seq: u16 = 1;
    let mut ir_seq: u16 = 1;
    let mut nfc_seq: u16 = 1;

    {
        let _gate = SPI_TRANSACTION_GATE.lock().await;
        set_spi_freq_khz(spi_bus, SPI_FREQ_SD_INIT_KHZ).await;
        match storage.init_dirs() {
            Ok(()) => {
                set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                let cap = storage.query_capacity_bytes().unwrap_or(0);
                sub_seq = storage
                    .next_capture_seq(EtherFolder::SubGhz, "CAP", ".SUB")
                    .unwrap_or(sub_seq);
                ir_seq = storage
                    .next_capture_seq(EtherFolder::Infrared, "IR", ".IR")
                    .unwrap_or(ir_seq);
                nfc_seq = storage
                    .next_capture_seq(EtherFolder::Nfc, "NFC", ".NFC")
                    .unwrap_or(nfc_seq);
                println!("[sd] mounted ok cap={}B", cap);
                SD_STATUS.signal(true);
                let _ = APP_EVENTS.try_send(AppEvent::SdCapacity(cap));
                let cfg = storage.load_config().unwrap_or_default();
                {
                    let mut keys = NFC_CUSTOM_KEYS.lock().await;
                    let _ = storage.load_custom_mifare_keys(&mut keys);
                }
                LED_CONFIG_READY.signal(cfg);
                UI_CONFIG_READY.signal(cfg);
            }
            Err(_) => {
                println!("[sd] not mounted");
                SD_STATUS.signal(false);
                let cfg = DeviceConfig::default();
                LED_CONFIG_READY.signal(cfg);
                UI_CONFIG_READY.signal(cfg);
            }
        }
    }

    loop {
        match STORAGE_COMMANDS.receive().await {
            StorageCommand::MountRefresh => {
                let _gate = SPI_TRANSACTION_GATE.lock().await;
                set_spi_freq_khz(spi_bus, SPI_FREQ_SD_INIT_KHZ).await;
                if storage.init_dirs().is_ok() {
                    set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                    let cap = storage.query_capacity_bytes().unwrap_or(0);
                    sub_seq = storage
                        .next_capture_seq(EtherFolder::SubGhz, "CAP", ".SUB")
                        .unwrap_or(sub_seq);
                    ir_seq = storage
                        .next_capture_seq(EtherFolder::Infrared, "IR", ".IR")
                        .unwrap_or(ir_seq);
                    nfc_seq = storage
                        .next_capture_seq(EtherFolder::Nfc, "NFC", ".NFC")
                        .unwrap_or(nfc_seq);
                    println!("[sd] refresh ok cap={}B", cap);
                    SD_STATUS.signal(true);
                    let _ = APP_EVENTS.try_send(AppEvent::SdCapacity(cap));
                    if let Ok(cfg) = storage.load_config() {
                        let _ = APP_EVENTS.try_send(AppEvent::ConfigLoaded(cfg));
                    }
                    {
                        let mut keys = NFC_CUSTOM_KEYS.lock().await;
                        let _ = storage.load_custom_mifare_keys(&mut keys);
                    }
                } else {
                    println!("[sd] refresh fail");
                    SD_STATUS.signal(false);
                    let _ = APP_EVENTS.try_send(AppEvent::SdCapacity(0));
                }
            }
            StorageCommand::ListPath { path, page } => {
                {
                    let mut slot = DIR_PAGE_STAGING.lock().await;
                    let _gate = SPI_TRANSACTION_GATE.lock().await;
                    set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                    *slot = Some(match storage.list_path(path.as_str(), page, 16) {
                        Ok(p) => {
                            SD_STATUS.signal(true);
                            p
                        }
                        Err(_) => {
                            SD_STATUS.signal(false);
                            DirPage {
                                folder: EtherFolder::SubGhz,
                                entries: Vec::new(),
                                page: 0,
                                page_size: 16,
                                total_entries: 0,
                            }
                        }
                    });
                }
                let _ = APP_EVENTS.try_send(AppEvent::DirReady);
            }
            StorageCommand::InspectPath { path, filename } => {
                {
                    let mut slot = FILE_PREVIEW_STAGING.lock().await;
                    let _gate = SPI_TRANSACTION_GATE.lock().await;
                    set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                    *slot = Some(
                        storage
                            .inspect_path(path.as_str(), filename.as_str())
                            .unwrap_or_else(|_| {
                                FilePreview::empty(
                                    folder_for_path_and_name(path.as_str(), filename.as_str()),
                                    filename.as_str(),
                                )
                            }),
                    );
                }
                let _ = APP_EVENTS.try_send(AppEvent::PreviewReady);
            }
            StorageCommand::LoadSubForTx { path, filename } => {
                let mut tx_buf = RF_TX_STAGING.lock().await;
                let _gate = SPI_TRANSACTION_GATE.lock().await;
                set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                if let Ok(sub) = storage.load_sub_at_path(path.as_str(), filename.as_str()) {
                    tx_buf.clear();
                    if !sub.raw_data.is_empty() {
                        let _ = tx_buf.extend_from_slice(&sub.raw_data);
                    } else if let Some(proto) = sub.protocol {
                        let dec = DecodedSubGhz {
                            protocol: proto,
                            key: sub.key,
                            bits: sub.bits.max(12),
                            te_us: sub.te_us.max(150),
                        };
                        let encoded = encode_ook(&dec);
                        let _ = tx_buf.extend_from_slice(&encoded);
                    }
                    if !tx_buf.is_empty() {
                        let freq_mhz = sub.frequency_hz as f64 / 1_000_000.0;
                        let preset = ModulationProfile::from_flipper_preset(sub.preset.as_str());
                        let _ = RF_COMMANDS
                            .try_send(RfCommand::TransmitTempFreq { freq_mhz, preset });
                    }
                }
            }
            StorageCommand::LoadIrForTx {
                path,
                filename,
                signal_idx,
            } => {
                let mut raw = IR_RAW_STAGING.lock().await;
                let _gate = SPI_TRANSACTION_GATE.lock().await;
                set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                if let Ok(sig) =
                    storage.load_ir_signal_at_index(path.as_str(), filename.as_str(), signal_idx)
                {
                    if sig.is_raw && !sig.raw_data.is_empty() {
                        raw.clear();
                        let _ = raw.extend_from_slice(&sig.raw_data);
                        let _ = IR_COMMANDS.try_send(IrCommand::SendRaw {
                            freq_hz: sig.frequency_hz,
                        });
                    } else {
                        let frame = IrFrame {
                            protocol: sig.protocol,
                            address: sig.address,
                            command: sig.command,
                            repeat: false,
                        };
                        let _ = IR_COMMANDS.try_send(IrCommand::SendFrame(frame));
                    }
                }
            }
            StorageCommand::LoadDuckyForHid { path, filename } => {
                DUCKY_ABORT.reset();
                while DUCKY_STREAM.try_receive().is_ok() {}
                let _ = USB_COMMANDS.try_send(UsbCommand::RunStream);

                let mut parser = DuckyParser::new();
                let mut offset: u32 = 0;
                let mut line_buf: String<160> = String::new();
                let mut chunk = [0u8; 256];
                let mut line_events: Vec<DuckyEvent, 64> = Vec::new();
                let mut aborted = false;

                'stream: loop {
                    if DUCKY_ABORT.signaled() {
                        break 'stream;
                    }
                    let read_res = {
                        let _gate = SPI_TRANSACTION_GATE.lock().await;
                        set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                        storage.read_file_chunk_at_offset(
                            path.as_str(),
                            filename.as_str(),
                            offset,
                            &mut chunk,
                        )
                    };
                    let Ok((n, eof)) = read_res else {
                        println!("[sd] ducky load failed {}", filename.as_str());
                        break 'stream;
                    };
                    offset = offset.saturating_add(n as u32);

                    for &b in &chunk[..n] {
                        if b == b'\n' {
                            line_events.clear();
                            if parser.parse_line_with(line_buf.as_str(), |ev| {
                                let _ = line_events.push(ev);
                            }).is_ok()
                            {
                                for &ev in &line_events {
                                    match select(
                                        DUCKY_STREAM.send(DuckyStreamMsg::Event(ev)),
                                        DUCKY_ABORT.wait(),
                                    )
                                    .await
                                    {
                                        Either::First(()) => {}
                                        Either::Second(()) => {
                                            aborted = true;
                                            break 'stream;
                                        }
                                    }
                                }
                                let _ = DUCKY_STREAM.try_send(DuckyStreamMsg::LineDone);
                            }
                            line_buf.clear();
                        } else if b != b'\r' {
                            let _ = line_buf.push(b as char);
                        }
                    }

                    if eof {
                        if !line_buf.is_empty() {
                            line_events.clear();
                            if parser.parse_line_with(line_buf.as_str(), |ev| {
                                let _ = line_events.push(ev);
                            }).is_ok()
                            {
                                for &ev in &line_events {
                                    match select(
                                        DUCKY_STREAM.send(DuckyStreamMsg::Event(ev)),
                                        DUCKY_ABORT.wait(),
                                    )
                                    .await
                                    {
                                        Either::First(()) => {}
                                        Either::Second(()) => {
                                            aborted = true;
                                            break 'stream;
                                        }
                                    }
                                }
                                let _ = DUCKY_STREAM.try_send(DuckyStreamMsg::LineDone);
                            }
                        }
                        break 'stream;
                    }
                }
                if !aborted {
                    let _ = select(
                        DUCKY_STREAM.send(DuckyStreamMsg::EndOfScript),
                        DUCKY_ABORT.wait(),
                    )
                    .await;
                }
            }
            StorageCommand::SaveSubCapture { freq_hz, decoded } => {
                let guard = SUB_SAVE_STAGING.lock().await;
                if guard.is_empty() && decoded.is_none() {
                    continue;
                }
                let mut fname: String<16> = String::new();
                let _ = write!(fname, "CAP{:03}.SUB", sub_seq);
                sub_seq = sub_seq.saturating_add(1);
                let saved = {
                    let _gate = SPI_TRANSACTION_GATE.lock().await;
                    set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                    if let Some(dec) = decoded {
                        storage.save_sub_decoded(fname.as_str(), freq_hz, &dec)
                    } else {
                        storage.save_sub_raw(fname.as_str(), freq_hz, &guard)
                    }
                };
                if saved.is_ok() {
                    println!("[sd] saved {}", fname.as_str());
                    let _ = APP_EVENTS.try_send(AppEvent::SavedFile("SAVED .SUB"));
                }
            }
            StorageCommand::SaveIrCapture { frame } => {
                let guard = IR_RAW_STAGING.lock().await;
                if frame.is_none() && guard.is_empty() {
                    continue;
                }
                let mut fname: String<16> = String::new();
                let _ = write!(fname, "IR{:03}.IR", ir_seq);
                ir_seq = ir_seq.saturating_add(1);
                let saved = {
                    let _gate = SPI_TRANSACTION_GATE.lock().await;
                    set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                    if let Some(f) = frame {
                        storage.save_ir_parsed(fname.as_str(), "Captured", &f)
                    } else {
                        storage.save_ir_raw(fname.as_str(), "RawCapture", 38_000, &guard)
                    }
                };
                if saved.is_ok() {
                    println!("[sd] saved {}", fname.as_str());
                    let _ = APP_EVENTS.try_send(AppEvent::SavedFile("SAVED .IR"));
                }
            }
            StorageCommand::SaveNfcCapture => {
                let guard = NFC_SAVE_STAGING.lock().await;
                let Some(dump) = guard.as_ref() else {
                    continue;
                };
                let mut fname: String<16> = String::new();
                let _ = write!(fname, "NFC{:03}.NFC", nfc_seq);
                nfc_seq = nfc_seq.saturating_add(1);
                let saved = {
                    let _gate = SPI_TRANSACTION_GATE.lock().await;
                    set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                    storage.save_nfc_dump(fname.as_str(), dump)
                };
                if saved.is_ok() {
                    println!("[sd] saved {}", fname.as_str());
                    let _ = APP_EVENTS.try_send(AppEvent::SavedFile("SAVED .NFC"));
                }
            }
            StorageCommand::LoadNfcForAction {
                path,
                filename,
                emulate,
            } => {
                let mut slot = NFC_SAVE_STAGING.lock().await;
                let out = slot.get_or_insert_with(|| {
                    NfcDump::new(NfcDeviceType::Iso14443a, Vec::new(), [0, 0], 0)
                });
                let ok = {
                    let _gate = SPI_TRANSACTION_GATE.lock().await;
                    set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                    storage
                        .load_nfc_at_path_into(path.as_str(), filename.as_str(), out)
                        .is_ok()
                };
                drop(slot);
                if ok {
                    let _ = NFC_COMMANDS.try_send(if emulate {
                        NfcCommand::StartEmulate
                    } else {
                        NfcCommand::StartWrite
                    });
                } else {
                    let _ = APP_EVENTS.try_send(AppEvent::SavedFile("LOAD NFC ERR"));
                }
            }
            StorageCommand::DeleteEntry { path, name, page } => {
                let ok = {
                    let mut slot = DIR_PAGE_STAGING.lock().await;
                    let _gate = SPI_TRANSACTION_GATE.lock().await;
                    set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                    let res = storage.delete_entry(path.as_str(), name.as_str());
                    if let Ok(p) = storage.list_path(path.as_str(), page, 16) {
                        *slot = Some(p);
                    }
                    res.is_ok()
                };
                let _ = APP_EVENTS.try_send(AppEvent::DirReady);
                let _ = APP_EVENTS.try_send(AppEvent::SavedFile(if ok {
                    "DELETED"
                } else {
                    "DEL ERR"
                }));
            }
            StorageCommand::RenameFile {
                path,
                old_name,
                new_name,
                page,
            } => {
                let ok = {
                    let mut slot = DIR_PAGE_STAGING.lock().await;
                    let _gate = SPI_TRANSACTION_GATE.lock().await;
                    set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                    let res =
                        storage.rename_file(path.as_str(), old_name.as_str(), new_name.as_str());
                    if let Ok(p) = storage.list_path(path.as_str(), page, 16) {
                        *slot = Some(p);
                    }
                    res.is_ok()
                };
                let _ = APP_EVENTS.try_send(AppEvent::DirReady);
                let _ = APP_EVENTS.try_send(AppEvent::SavedFile(if ok {
                    "RENAMED"
                } else {
                    "REN ERR"
                }));
            }
            StorageCommand::MakeDir {
                path,
                dirname,
                page,
            } => {
                let ok = {
                    let mut slot = DIR_PAGE_STAGING.lock().await;
                    let _gate = SPI_TRANSACTION_GATE.lock().await;
                    set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                    let res = storage.make_dir(path.as_str(), dirname.as_str());
                    if let Ok(p) = storage.list_path(path.as_str(), page, 16) {
                        *slot = Some(p);
                    }
                    res.is_ok()
                };
                let _ = APP_EVENTS.try_send(AppEvent::DirReady);
                let _ = APP_EVENTS.try_send(AppEvent::SavedFile(if ok {
                    "MKDIR OK"
                } else {
                    "MKDIR ERR"
                }));
            }
            StorageCommand::SaveConfig(cfg) => {
                let _gate = SPI_TRANSACTION_GATE.lock().await;
                set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                let _ = storage.save_config(&cfg);
            }
        }
    }
}
