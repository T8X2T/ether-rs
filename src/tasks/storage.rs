//! SD card FAT32 storage task: mount, config persistence, browser, and Flipper capture I/O.

use crate::{
    sys::{
        bus::{
            APP_EVENTS, AppEvent, IR_COMMANDS, IrCommand, LED_CONFIG_READY, RF_COMMANDS, RfCommand,
            SD_STATUS, STORAGE_COMMANDS, StorageCommand, UI_CONFIG_READY, USB_COMMANDS, UsbCommand,
        },
        staging::{
            DIR_PAGE_STAGING, DUCKY_STAGING, FILE_PREVIEW_STAGING, IR_RAW_STAGING,
            NFC_SAVE_STAGING, RF_TX_STAGING, SUB_SAVE_STAGING,
        },
    },
    hal::board::{
        SPI_FREQ_SD_DATA_KHZ, SPI_FREQ_SD_INIT_KHZ, SPI_TRANSACTION_GATE, SdCardDevice,
        set_spi_freq_khz,
    },
    modules::{
        ir::protocols::IrFrame,
        rf::{
            cc1101::ModulationProfile,
            protocols::{DecodedSubGhz, encode_ook},
        },
    },
    storage::{
        flipper_fs::{DeviceConfig, FilePreview, StorageManager, folder_for_path_and_name},
        sd_browser::{DirPage, EtherFolder},
    },
};
use core::fmt::Write as _;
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
                let res = {
                    let mut slot = DUCKY_STAGING.lock().await;
                    slot.clear();
                    let _gate = SPI_TRANSACTION_GATE.lock().await;
                    set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                    storage.stream_ducky_at_path(path.as_str(), filename.as_str(), |ev| {
                        let _ = slot.push(ev);
                    })
                };
                match res {
                    Ok(lines) => {
                        println!("[sd] ducky {} lines={}", filename.as_str(), lines);
                        let _ = USB_COMMANDS.try_send(UsbCommand::RunStaged { lines });
                    }
                    Err(_) => {
                        println!("[sd] ducky load failed {}", filename.as_str());
                        let _ = APP_EVENTS.try_send(AppEvent::UsbProgress {
                            lines: 0,
                            reports: 0,
                            running: false,
                        });
                    }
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
            StorageCommand::SaveConfig(cfg) => {
                let _gate = SPI_TRANSACTION_GATE.lock().await;
                set_spi_freq_khz(spi_bus, SPI_FREQ_SD_DATA_KHZ).await;
                let _ = storage.save_config(&cfg);
            }
        }
    }
}
