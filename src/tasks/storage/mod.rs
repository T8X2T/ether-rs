//! SD card FAT32 storage task: mount, config persistence, browser, and Flipper capture I/O.
//!
//! `embedded-sdmmc 0.10` is strictly synchronous, so every multi-step or multi-block SD
//! operation is broken into bounded chunks that acquire `SPI_TRANSACTION_GATE` per chunk,
//! release it, and call `embassy_futures::yield_now().await` so Thread-Mode tasks
//! (`ui_task`, `wifi_task`, `ble_task`, `usb_hid_task`) and SPI2 display updates stay responsive.

mod ops;
mod rpc;
#[cfg(feature = "has-gps")]
mod wardrive;

use self::{
    ops::{
        SD_CHUNK_BYTES, SdSpiBus, copy_or_move_entry_chunked, ensure_capture_seq,
        inspect_path_into_staging, is_sd_device_error, list_path_into_slot, load_ir_and_dispatch,
        load_nfc_chunked, load_sub_and_dispatch, load_viewer_window_chunked, mark_sd_unmounted,
        mount_and_init_chunked, rename_file_chunked, save_ir_raw_chunked, save_nfc_dump_chunked,
        save_sub_raw_chunked, sd_step,
    },
    rpc::{handle_msc_sd_req, handle_webui_sd_req},
};
#[cfg(feature = "has-gps")]
use self::wardrive::{
    WARDRIVE_SESSION_CELL, WardriveSession, wardrive_append_row, wardrive_flush_buf,
};
use crate::{
    boards::board::SdCardDevice,
    modules::{
        script::api::{MAX_SCRIPT_SOURCE_BYTES, ScriptSourceBuf},
        usb::ducky::{DuckyEvent, DuckyParser},
    },
    storage::{
        flipper_fs::{
            DeviceConfig, FilePreview, StorageManager, build_preview_into,
            folder_for_path_and_name, format_capture_filename,
        },
        sd_browser::EtherFolder,
    },
    sys::{
        bus::{
            APP_EVENTS, AppEvent, DUCKY_ABORT, DUCKY_STREAM, DuckyStreamMsg, LED_CONFIG_READY,
            MAIN_MENU_SD_KHZ, MSC_SD_REQ, NFC_COMMANDS, NfcCommand, SCRIPT_COMMANDS, SD_MOUNTED,
            SD_STATUS, STORAGE_COMMANDS, STORAGE_SLEEP_DONE, ScriptCommand, StorageCommand,
            TELEMETRY_SNAPSHOT, UI_CONFIG_READY, USB_COMMANDS, USB_MSC_ACTIVE, UsbCommand,
            WEBUI_SD_REQ, active_keymap,
        },
        staging::{
            COPY_MOVE_REQ_STAGING, DEVICE_CONFIG_STAGING, DIR_PAGE_STAGING, FILE_PREVIEW_STAGING,
            IR_RAW_STAGING, NFC_SAVE_STAGING, SCRIPT_SOURCE_STAGING, SUB_SAVE_STAGING,
            WEBUI_STREAM_BUF,
        },
    },
};
#[cfg(feature = "has-gps")]
use crate::{
    modules::ext::{
        gps::format_gps_tag_comment,
        wigle::{WIGLE_HEADER, format_wigle_ble_row, format_wigle_filename, format_wigle_wifi_row},
    },
    sys::staging::GPS_FIX_STAGING,
};
use core::sync::atomic::Ordering;
use embassy_futures::select::{Either, Either3, select, select3};
use embassy_time::{Duration, Timer};
use esp_println::println;
use heapless::{String, Vec};

#[embassy_executor::task]
pub async fn storage_task(dev: SdCardDevice) {
    Timer::after(Duration::from_millis(200)).await;
    let mut spi_bus = SdSpiBus {
        bus: dev.spi_bus,
        profile: dev.spi_profile,
    };
    let mut storage = alloc::boxed::Box::new(StorageManager::new(dev));
    #[cfg(feature = "has-gps")]
    let wardrive = WardriveSession::init_in_place(&WARDRIVE_SESSION_CELL);
    let mut sub_seq: Option<u16> = None;
    let mut ir_seq: Option<u16> = None;
    let mut nfc_seq: Option<u16> = None;

    if let Some((cap, cfg)) = mount_and_init_chunked(
        &mut storage,
        &mut spi_bus,
        &mut sub_seq,
        &mut ir_seq,
        &mut nfc_seq,
    )
    .await
    {
        println!(
            "[sd] mounted ok cap={}B sd_khz={}",
            cap, spi_bus.profile.data_khz
        );
        {
            let mut snap = TELEMETRY_SNAPSHOT.lock().await;
            snap.sd_mounted = true;
            snap.sd_capacity_bytes = cap;
        }
        SD_MOUNTED.store(true, Ordering::Release);
        SD_STATUS.signal(true);
        let _ = APP_EVENTS.try_send(AppEvent::SdCapacity(cap));
        let led_pair = (cfg.led_color, cfg.led_brightness);
        {
            let mut slot = DEVICE_CONFIG_STAGING.lock().await;
            *slot = Some(cfg);
        }
        LED_CONFIG_READY.signal(led_pair);
        UI_CONFIG_READY.signal(());
    } else {
        println!("[sd] not mounted");
        MAIN_MENU_SD_KHZ.store(0, Ordering::Release);
        SD_MOUNTED.store(false, Ordering::Release);
        {
            let mut snap = TELEMETRY_SNAPSHOT.lock().await;
            snap.sd_mounted = false;
            snap.sd_capacity_bytes = 0;
        }
        SD_STATUS.signal(false);
        let cfg = DeviceConfig::default();
        let led_pair = (cfg.led_color, cfg.led_brightness);
        {
            let mut slot = DEVICE_CONFIG_STAGING.lock().await;
            *slot = Some(cfg);
        }
        LED_CONFIG_READY.signal(led_pair);
        UI_CONFIG_READY.signal(());
    }

    loop {
        let cmd = match select3(
            MSC_SD_REQ.receive(),
            STORAGE_COMMANDS.receive(),
            WEBUI_SD_REQ.receive(),
        )
        .await
        {
            Either3::First(msc_req) => {
                if storage.has_active_stream() {
                    let _ = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                        storage.close_stream()
                    })
                    .await;
                }
                handle_msc_sd_req(&mut storage, spi_bus, msc_req).await;
                continue;
            }
            Either3::Second(c) => {
                if storage.has_active_stream() {
                    let _ = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                        storage.close_stream()
                    })
                    .await;
                }
                c
            }
            Either3::Third(req) => {
                handle_webui_sd_req(&mut storage, spi_bus, req).await;
                continue;
            }
        };
        if USB_MSC_ACTIVE.load(Ordering::Acquire)
            && !matches!(cmd, StorageCommand::Quiesce { .. })
        {
            let _ = APP_EVENTS.try_send(AppEvent::SavedFile("SD LOCKED BY USB MSC"));
            continue;
        }
        match cmd {
            StorageCommand::Quiesce { generation } => {
                #[cfg(feature = "has-gps")]
                if wardrive.active {
                    let _ = wardrive_flush_buf(&mut storage, spi_bus, wardrive).await;
                    wardrive.active = false;
                }
                while let Ok(req) = MSC_SD_REQ.try_receive() {
                    handle_msc_sd_req(&mut storage, spi_bus, req).await;
                }
                while let Ok(req) = WEBUI_SD_REQ.try_receive() {
                    handle_webui_sd_req(&mut storage, spi_bus, req).await;
                }
                if storage.has_active_stream() {
                    let _ = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                        storage.close_stream()
                    })
                    .await;
                }
                *WEBUI_STREAM_BUF.lock().await = None;
                STORAGE_SLEEP_DONE.store(generation, Ordering::Release);
            }
            StorageCommand::MountRefresh => {
                storage.mark_uninit();
                if let Some((cap, cfg)) = mount_and_init_chunked(
                    &mut storage,
                    &mut spi_bus,
                    &mut sub_seq,
                    &mut ir_seq,
                    &mut nfc_seq,
                )
                .await
                {
                    println!(
                        "[sd] refresh ok cap={}B sd_khz={}",
                        cap, spi_bus.profile.data_khz
                    );
                    {
                        let mut snap = TELEMETRY_SNAPSHOT.lock().await;
                        snap.sd_mounted = true;
                        snap.sd_capacity_bytes = cap;
                    }
                    SD_MOUNTED.store(true, Ordering::Release);
                    SD_STATUS.signal(true);
                    let _ = APP_EVENTS.try_send(AppEvent::SdCapacity(cap));
                    {
                        let mut slot = DEVICE_CONFIG_STAGING.lock().await;
                        *slot = Some(cfg);
                    }
                    let _ = APP_EVENTS.try_send(AppEvent::ConfigLoaded);
                } else {
                    println!("[sd] refresh fail");
                    mark_sd_unmounted(&mut storage).await;
                    let _ = APP_EVENTS.try_send(AppEvent::SdCapacity(0));
                }
            }
            StorageCommand::ListPath { path, page } => {
                if list_path_into_slot(
                    &mut storage,
                    spi_bus,
                    &DIR_PAGE_STAGING,
                    path.as_str(),
                    page,
                    16,
                    true,
                )
                .await
                {
                    SD_MOUNTED.store(true, Ordering::Release);
                    SD_STATUS.signal(true);
                }
                let _ = APP_EVENTS.try_send(AppEvent::DirReady);
            }
            StorageCommand::InspectPath { path, filename } => {
                if inspect_path_into_staging(
                    &mut storage,
                    spi_bus,
                    path.as_str(),
                    filename.as_str(),
                )
                .await
                .is_err()
                {
                    let folder = folder_for_path_and_name(path.as_str(), filename.as_str());
                    let mut slot = FILE_PREVIEW_STAGING.lock().await;
                    let preview = slot.get_or_insert_with(|| FilePreview::empty_const(folder));
                    build_preview_into(folder, filename.as_str(), 0, "", preview);
                }
                if crate::storage::sd_browser::matches_ext(filename.as_str(), "NFC") {
                    let _ =
                        load_nfc_chunked(&mut storage, spi_bus, path.as_str(), filename.as_str())
                            .await;
                }
                let _ = load_viewer_window_chunked(
                    &mut storage,
                    spi_bus,
                    path.as_str(),
                    filename.as_str(),
                    0,
                )
                .await;
                let _ = APP_EVENTS.try_send(AppEvent::PreviewReady);
            }
            StorageCommand::LoadViewerWindow {
                path,
                filename,
                offset,
            } => {
                if load_viewer_window_chunked(
                    &mut storage,
                    spi_bus,
                    path.as_str(),
                    filename.as_str(),
                    offset,
                )
                .await
                .is_ok()
                {
                    let _ = APP_EVENTS.try_send(AppEvent::ViewerReady);
                }
            }
            StorageCommand::LoadSubForTx { path, filename } => {
                let _ =
                    load_sub_and_dispatch(&mut storage, spi_bus, path.as_str(), filename.as_str())
                        .await;
            }
            StorageCommand::LoadIrForTx {
                path,
                filename,
                signal_idx,
            } => {
                let _ = load_ir_and_dispatch(
                    &mut storage,
                    spi_bus,
                    path.as_str(),
                    filename.as_str(),
                    signal_idx,
                )
                .await;
            }
            StorageCommand::LoadDuckyForHid { path, filename } => {
                DUCKY_ABORT.reset();
                while DUCKY_STREAM.try_receive().is_ok() {}
                let _ = USB_COMMANDS.try_send(UsbCommand::RunStream);

                let mut parser = DuckyParser::with_layout(active_keymap());
                let mut offset: u32 = 0;
                let mut line_raw: Vec<u8, 160> = Vec::new();
                let mut chunk = [0u8; 256];
                let mut line_events: Vec<DuckyEvent, 64> = Vec::new();
                let mut line_overflow = false;
                let mut aborted = false;

                'stream: loop {
                    if DUCKY_ABORT.signaled() {
                        break 'stream;
                    }
                    let read_res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                        storage.read_file_chunk_at_offset(
                            path.as_str(),
                            filename.as_str(),
                            offset,
                            &mut chunk,
                        )
                    })
                    .await;
                    let Ok((n, eof)) = read_res else {
                        println!("[sd] ducky load failed {}", filename.as_str());
                        break 'stream;
                    };
                    offset = offset.saturating_add(n as u32);

                    for &b in &chunk[..n] {
                        if b == b'\n' {
                            line_events.clear();
                            let mut ev_overflow = false;
                            let parsed_ok = !line_overflow
                                && core::str::from_utf8(line_raw.as_slice()).ok().is_some_and(
                                    |line_str| {
                                        parser
                                            .parse_line_with(line_str, |ev| {
                                                if line_events.push(ev).is_err() {
                                                    ev_overflow = true;
                                                }
                                            })
                                            .is_ok()
                                    },
                                );
                            if parsed_ok && !ev_overflow {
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
                                match select(
                                    DUCKY_STREAM.send(DuckyStreamMsg::LineDone),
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
                            } else {
                                println!("[ducky] line overflow/parse err");
                                let _ = APP_EVENTS.try_send(AppEvent::SavedFile("DUCKY LINE ERR"));
                            }
                            line_raw.clear();
                            line_overflow = false;
                        } else if b != b'\r' && line_raw.push(b).is_err() {
                            line_overflow = true;
                        }
                    }

                    if eof {
                        if !line_raw.is_empty() {
                            line_events.clear();
                            let mut ev_overflow = false;
                            let parsed_ok = !line_overflow
                                && core::str::from_utf8(line_raw.as_slice()).ok().is_some_and(
                                    |line_str| {
                                        parser
                                            .parse_line_with(line_str, |ev| {
                                                if line_events.push(ev).is_err() {
                                                    ev_overflow = true;
                                                }
                                            })
                                            .is_ok()
                                    },
                                );
                            if parsed_ok && !ev_overflow {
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
                                match select(
                                    DUCKY_STREAM.send(DuckyStreamMsg::LineDone),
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
            StorageCommand::LoadScriptForVm {
                path,
                filename,
                cancel_epoch,
            } => {
                {
                    let mut slot = SCRIPT_SOURCE_STAGING.lock().await;
                    let buf = slot.get_or_insert_with(ScriptSourceBuf::empty);
                    buf.name.clear();
                    for ch in filename.as_str().chars().take(32) {
                        let _ = buf.name.push(ch);
                    }
                    buf.len = 0;
                }
                let mut offset: u32 = 0;
                let mut chunk = [0u8; SD_CHUNK_BYTES];
                let mut ok = true;
                while (offset as usize) < MAX_SCRIPT_SOURCE_BYTES {
                    match sd_step(spi_bus, spi_bus.profile.data_khz, || {
                        storage.read_file_chunk_at_offset(
                            path.as_str(),
                            filename.as_str(),
                            offset,
                            &mut chunk,
                        )
                    })
                    .await
                    {
                        Ok((n, eof)) => {
                            if n > 0 {
                                let mut slot = SCRIPT_SOURCE_STAGING.lock().await;
                                if let Some(buf) = slot.as_mut() {
                                    let avail = MAX_SCRIPT_SOURCE_BYTES.saturating_sub(buf.len);
                                    let take = n.min(avail);
                                    buf.data[buf.len..buf.len + take]
                                        .copy_from_slice(&chunk[..take]);
                                    buf.len += take;
                                }
                            }
                            offset = offset.saturating_add(n as u32);
                            if eof || n == 0 {
                                break;
                            }
                        }
                        Err(_) => {
                            ok = false;
                            break;
                        }
                    }
                }
                if ok {
                    let _ = SCRIPT_COMMANDS.try_send(ScriptCommand::RunStaged { cancel_epoch });
                } else {
                    let _ = APP_EVENTS.try_send(AppEvent::SavedFile("SCRIPT LOAD ERR"));
                }
            }
            StorageCommand::SaveSubCapture { freq_hz, decoded } => {
                let has_raw = !SUB_SAVE_STAGING.lock().await.is_empty();
                if !has_raw && decoded.is_none() {
                    continue;
                }
                let Some(current_seq) = ensure_capture_seq(
                    &mut storage,
                    spi_bus,
                    &mut sub_seq,
                    EtherFolder::SubGhz,
                    "CAP",
                    ".SUB",
                    "SUB SEQ ERR",
                )
                .await
                else {
                    continue;
                };
                let Some(next_seq) = current_seq.checked_add(1) else {
                    let _ = APP_EVENTS.try_send(AppEvent::SavedFile("SUB SEQ FULL"));
                    continue;
                };
                let mut fname: String<16> = String::new();
                format_capture_filename("CAP", current_seq, ".SUB", &mut fname);
                let saved = if let Some(dec) = decoded {
                    sd_step(spi_bus, spi_bus.profile.data_khz, || {
                        storage.save_sub_decoded(fname.as_str(), freq_hz, &dec)
                    })
                    .await
                } else {
                    save_sub_raw_chunked(&mut storage, spi_bus, fname.as_str(), freq_hz).await
                };
                match saved {
                    Ok(()) => {
                        sub_seq = Some(next_seq);
                        #[cfg(feature = "has-gps")]
                        let gps_tag = {
                            let fix = GPS_FIX_STAGING.lock().await;
                            let mut tag: String<64> = String::new();
                            format_gps_tag_comment(&fix, &mut tag);
                            tag
                        };
                        #[cfg(not(feature = "has-gps"))]
                        let gps_tag: String<64> = String::new();
                        if !gps_tag.is_empty() {
                            let _ = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                                storage.write_file_chunk_at_path(
                                    "/ether/subghz",
                                    fname.as_str(),
                                    gps_tag.as_bytes(),
                                    false,
                                )
                            })
                            .await;
                        }
                        println!("[sd] saved {}", fname.as_str());
                        let _ = APP_EVENTS.try_send(AppEvent::SavedFile("SAVED .SUB"));
                    }
                    Err(ref e) => {
                        if is_sd_device_error(e) {
                            mark_sd_unmounted(&mut storage).await;
                        }
                        let _ = APP_EVENTS.try_send(AppEvent::SavedFile("SUB SAVE ERR"));
                    }
                }
            }
            StorageCommand::SaveIrCapture { frame } => {
                let has_raw = !IR_RAW_STAGING.lock().await.is_empty();
                if frame.is_none() && !has_raw {
                    continue;
                }
                let Some(current_seq) = ensure_capture_seq(
                    &mut storage,
                    spi_bus,
                    &mut ir_seq,
                    EtherFolder::Infrared,
                    "IR",
                    ".IR",
                    "IR SEQ ERR",
                )
                .await
                else {
                    continue;
                };
                let Some(next_seq) = current_seq.checked_add(1) else {
                    let _ = APP_EVENTS.try_send(AppEvent::SavedFile("IR SEQ FULL"));
                    continue;
                };
                let mut fname: String<16> = String::new();
                format_capture_filename("IR", current_seq, ".IR", &mut fname);
                let saved = if let Some(f) = frame {
                    sd_step(spi_bus, spi_bus.profile.data_khz, || {
                        storage.save_ir_parsed(fname.as_str(), "Captured", &f)
                    })
                    .await
                } else {
                    save_ir_raw_chunked(&mut storage, spi_bus, fname.as_str(), "RawCapture", 38_000)
                        .await
                };
                match saved {
                    Ok(()) => {
                        ir_seq = Some(next_seq);
                        println!("[sd] saved {}", fname.as_str());
                        let _ = APP_EVENTS.try_send(AppEvent::SavedFile("SAVED .IR"));
                    }
                    Err(ref e) => {
                        if is_sd_device_error(e) {
                            mark_sd_unmounted(&mut storage).await;
                        }
                        let _ = APP_EVENTS.try_send(AppEvent::SavedFile("IR SAVE ERR"));
                    }
                }
            }
            StorageCommand::SaveNfcCapture => {
                if NFC_SAVE_STAGING.lock().await.is_none() {
                    continue;
                }
                let Some(current_seq) = ensure_capture_seq(
                    &mut storage,
                    spi_bus,
                    &mut nfc_seq,
                    EtherFolder::Nfc,
                    "NFC",
                    ".NFC",
                    "NFC SEQ ERR",
                )
                .await
                else {
                    continue;
                };
                let Some(next_seq) = current_seq.checked_add(1) else {
                    let _ = APP_EVENTS.try_send(AppEvent::SavedFile("NFC SEQ FULL"));
                    continue;
                };
                let mut fname: String<16> = String::new();
                format_capture_filename("NFC", current_seq, ".NFC", &mut fname);
                let saved = save_nfc_dump_chunked(&mut storage, spi_bus, fname.as_str()).await;
                match saved {
                    Ok(()) => {
                        nfc_seq = Some(next_seq);
                        println!("[sd] saved {}", fname.as_str());
                        let _ = APP_EVENTS.try_send(AppEvent::SavedFile("SAVED .NFC"));
                    }
                    Err(ref e) => {
                        if is_sd_device_error(e) {
                            mark_sd_unmounted(&mut storage).await;
                        }
                        let _ = APP_EVENTS.try_send(AppEvent::SavedFile("NFC SAVE ERR"));
                    }
                }
            }
            StorageCommand::LoadNfcForAction {
                path,
                filename,
                emulate,
            } => {
                let ok = load_nfc_chunked(&mut storage, spi_bus, path.as_str(), filename.as_str())
                    .await
                    .is_ok();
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
                let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                    storage.delete_entry(path.as_str(), name.as_str())
                })
                .await;
                let mut sd_lost = false;
                let ok = match res {
                    Ok(()) => true,
                    Err(ref e) => {
                        if is_sd_device_error(e) {
                            mark_sd_unmounted(&mut storage).await;
                            sd_lost = true;
                        }
                        false
                    }
                };
                if !sd_lost {
                    let _ = list_path_into_slot(
                        &mut storage,
                        spi_bus,
                        &DIR_PAGE_STAGING,
                        path.as_str(),
                        page,
                        16,
                        false,
                    )
                    .await;
                }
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
                let res = rename_file_chunked(
                    &mut storage,
                    spi_bus,
                    path.as_str(),
                    old_name.as_str(),
                    new_name.as_str(),
                )
                .await;
                let mut sd_lost = false;
                let ok = match res {
                    Ok(()) => true,
                    Err(ref e) => {
                        if is_sd_device_error(e) {
                            mark_sd_unmounted(&mut storage).await;
                            sd_lost = true;
                        }
                        false
                    }
                };
                if !sd_lost {
                    let _ = list_path_into_slot(
                        &mut storage,
                        spi_bus,
                        &DIR_PAGE_STAGING,
                        path.as_str(),
                        page,
                        16,
                        false,
                    )
                    .await;
                }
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
                let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                    storage.make_dir(path.as_str(), dirname.as_str())
                })
                .await;
                let mut sd_lost = false;
                let ok = match res {
                    Ok(()) => true,
                    Err(ref e) => {
                        if is_sd_device_error(e) {
                            mark_sd_unmounted(&mut storage).await;
                            sd_lost = true;
                        }
                        false
                    }
                };
                if !sd_lost {
                    let _ = list_path_into_slot(
                        &mut storage,
                        spi_bus,
                        &DIR_PAGE_STAGING,
                        path.as_str(),
                        page,
                        16,
                        false,
                    )
                    .await;
                }
                let _ = APP_EVENTS.try_send(AppEvent::DirReady);
                let _ = APP_EVENTS.try_send(AppEvent::SavedFile(if ok {
                    "MKDIR OK"
                } else {
                    "MKDIR ERR"
                }));
            }
            StorageCommand::RunCopyMove => {
                let req_opt = COPY_MOVE_REQ_STAGING.lock(|cell| cell.borrow_mut().take());
                if let Some(req) = req_opt {
                    let res = copy_or_move_entry_chunked(
                        &mut storage,
                        spi_bus,
                        req.src_path.as_str(),
                        req.src_name.as_str(),
                        req.dst_path.as_str(),
                        req.dst_name.as_str(),
                        req.is_move,
                    )
                    .await;
                    let mut sd_lost = false;
                    let ok = match res {
                        Ok(()) => true,
                        Err(ref e) => {
                            if is_sd_device_error(e) {
                                mark_sd_unmounted(&mut storage).await;
                                sd_lost = true;
                            }
                            false
                        }
                    };
                    if !sd_lost {
                        let _ = list_path_into_slot(
                            &mut storage,
                            spi_bus,
                            &DIR_PAGE_STAGING,
                            req.dst_path.as_str(),
                            req.page,
                            16,
                            false,
                        )
                        .await;
                    }
                    let _ = APP_EVENTS.try_send(AppEvent::DirReady);
                    let _ = APP_EVENTS.try_send(AppEvent::SavedFile(match (req.is_move, ok) {
                        (true, true) => "MOVED OK",
                        (true, false) => "MOVE ERR",
                        (false, true) => "COPIED OK",
                        (false, false) => "COPY ERR",
                    }));
                }
            }
            StorageCommand::SaveConfig => {
                let cfg_opt = { DEVICE_CONFIG_STAGING.lock().await.clone() };
                if let Some(cfg) = cfg_opt {
                    let _ = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                        storage.save_config(&cfg)
                    })
                    .await;
                }
            }
            StorageCommand::WardriveStart => {
                #[cfg(feature = "has-gps")]
                {
                    let seq_res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                        storage.ensure_gps_dir_and_next_seq()
                    })
                    .await;
                    match seq_res {
                        Ok(seq) => {
                            let fname = format_wigle_filename(seq);
                            let hdr_res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                                storage.write_file_chunk_at_path(
                                    "/ether/gps",
                                    fname.as_str(),
                                    WIGLE_HEADER.as_bytes(),
                                    true,
                                )
                            })
                            .await;
                            if hdr_res.is_ok() {
                                wardrive.reset(fname);
                                wardrive.emit_status();
                                let _ = APP_EVENTS.try_send(AppEvent::SavedFile("WIGLE LOG START"));
                            } else {
                                wardrive.active = false;
                                wardrive.emit_status();
                                let _ = APP_EVENTS.try_send(AppEvent::SavedFile("WIGLE SD ERR"));
                            }
                        }
                        Err(ref e) => {
                            if is_sd_device_error(e) {
                                mark_sd_unmounted(&mut storage).await;
                            }
                            wardrive.active = false;
                            wardrive.emit_status();
                            let _ = APP_EVENTS.try_send(AppEvent::SavedFile("NO SD FOR WIGLE"));
                        }
                    }
                }
            }
            StorageCommand::WardriveLogWifi(ap) => {
                #[cfg(feature = "has-gps")]
                if wardrive.active {
                    let fix = *GPS_FIX_STAGING.lock().await;
                    if fix.valid && wardrive.seen.insert(ap.bssid) {
                        let mut row: String<256> = String::new();
                        format_wigle_wifi_row(&ap, &fix, &mut row);
                        if wardrive_append_row(&mut storage, spi_bus, wardrive, row.as_str()).await
                        {
                            wardrive.wifi_logged = wardrive.wifi_logged.saturating_add(1);
                            wardrive.emit_status();
                        }
                    }
                }
                #[cfg(not(feature = "has-gps"))]
                let _ = ap;
            }
            StorageCommand::WardriveLogBle(dev) => {
                #[cfg(feature = "has-gps")]
                if wardrive.active {
                    let fix = *GPS_FIX_STAGING.lock().await;
                    if fix.valid && wardrive.seen.insert(dev.mac) {
                        let mut row: String<256> = String::new();
                        format_wigle_ble_row(&dev, &fix, &mut row);
                        if wardrive_append_row(&mut storage, spi_bus, wardrive, row.as_str()).await
                        {
                            wardrive.ble_logged = wardrive.ble_logged.saturating_add(1);
                            wardrive.emit_status();
                        }
                    }
                }
                #[cfg(not(feature = "has-gps"))]
                let _ = dev;
            }
            StorageCommand::WardriveStop => {
                #[cfg(feature = "has-gps")]
                if wardrive.active {
                    let ok = wardrive_flush_buf(&mut storage, spi_bus, wardrive).await;
                    wardrive.active = false;
                    wardrive.emit_status();
                    let _ = APP_EVENTS.try_send(AppEvent::SavedFile(if ok {
                        "WIGLE CSV SAVED"
                    } else {
                        "WIGLE SAVE ERR"
                    }));
                }
            }
        }
    }
}
