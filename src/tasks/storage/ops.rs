use crate::{
    boards::api::SdSpiProfile,
    hal::bus::{SPI_TRANSACTION_GATE, SharedSpiBus, set_spi_freq_khz},
    modules::{
        ir::protocols::{IrFrame, IrProtocol},
        nfc::protocols::NfcDeviceType,
        rf::{
            cc1101::ModulationProfile,
            protocols::{DecodedSubGhz, encode_ook},
        },
    },
    storage::{
        fat32_clean::has_boot_signature,
        flipper_fs::{
            DeviceConfig, FilePreview, FileViewerWindow, IrSignalFile, MAX_CUSTOM_MIFARE_KEYS,
            StorageError, StorageManager, SubGhzRawFile, VIEWER_WINDOW_BYTES,
            begin_sd_step_budget, build_preview_into, folder_for_path_and_name,
            format_ir_raw_header, format_nfc_block, format_nfc_header, format_nfc_page,
            format_nfc_srix_block, format_sub_raw_chunk, format_sub_raw_header, parse_ir_line,
            parse_mifare_keys_dic, parse_nfc_line, parse_sub_line,
        },
        sd_browser::{
            DirPage, EtherFolder, derive_short_83_name, is_same_or_descendant_dir,
            is_valid_dir_name, is_valid_fat_name, push_path_segment, resolve_copy_dst_name,
        },
    },
    sys::{
        bus::{
            APP_EVENTS, AppEvent, IR_COMMANDS, IrCommand, MAIN_MENU_SD_KHZ, RF_COMMANDS, RfCommand,
            SD_MOUNTED, SD_STATUS, TELEMETRY_SNAPSHOT, request_wdt_feed,
        },
        bus_logic::{MAIN_MENU_SD_FREQ_LADDER_KHZ, should_step_down_main_menu_sd_freq},
        staging::{
            FILE_PREVIEW_STAGING, FILE_VIEWER_STAGING, IR_RAW_STAGING, NFC_CUSTOM_KEYS,
            NFC_SAVE_STAGING, RF_TX_STAGING, SUB_SAVE_STAGING, WEBUI_STREAM_BUF,
        },
    },
};
use core::fmt::Write as _;
use core::sync::atomic::Ordering;
use embassy_futures::yield_now;
use embassy_time::Duration;
use esp_println::println;
use heapless::{String, Vec};

pub(super) const SD_CHUNK_BYTES: usize = 512;

/// On-demand heap-allocated scratch storage for `copy_or_move_entry_chunked` (~14.6 KiB) so it
/// consumes zero permanent `.bss` and is never embedded inside `storage_task`'s task-arena future.
struct CopyMoveScratch {
    work: Vec<(String<128>, String<128>), 32>,
    dirs_to_delete: Vec<(String<128>, String<16>), 32>,
    children: Vec<(String<16>, bool), 32>,
    buf: [u8; SD_CHUNK_BYTES],
}

impl CopyMoveScratch {
    fn alloc_boxed() -> Option<alloc::boxed::Box<Self>> {
        let layout = core::alloc::Layout::new::<Self>();
        // SAFETY: `layout` has non-zero size (`CopyMoveScratch` > 14 KiB). We check for null
        // before initializing every field in-place via `addr_of_mut!` + `write` / `write_bytes`
        // and transferring ownership to `Box::from_raw` matching the global allocator layout.
        unsafe {
            let raw = alloc::alloc::alloc(layout) as *mut Self;
            if raw.is_null() {
                return None;
            }
            core::ptr::addr_of_mut!((*raw).work).write(Vec::new());
            core::ptr::addr_of_mut!((*raw).dirs_to_delete).write(Vec::new());
            core::ptr::addr_of_mut!((*raw).children).write(Vec::new());
            core::ptr::write_bytes(core::ptr::addr_of_mut!((*raw).buf), 0, 1);
            Some(alloc::boxed::Box::from_raw(raw))
        }
    }
}


#[derive(Clone, Copy)]
pub(super) struct SdSpiBus {
    pub(super) bus: &'static SharedSpiBus,
    pub(super) profile: SdSpiProfile,
}

const SD_STEP_GATE_TIMEOUT_MS: u64 = 300;
const SD_STEP_BUDGET_MS: u32 = 400;

pub(super) async fn sd_step<T>(
    spi_bus: SdSpiBus,
    freq_khz: u32,
    f: impl FnOnce() -> Result<T, crate::storage::flipper_fs::StorageError>,
) -> Result<T, crate::storage::flipper_fs::StorageError> {
    let res = {
        let Ok(_gate) = embassy_time::with_timeout(
            Duration::from_millis(SD_STEP_GATE_TIMEOUT_MS),
            SPI_TRANSACTION_GATE.lock(),
        )
        .await
        else {
            request_wdt_feed();
            yield_now().await;
            return Err(embedded_sdmmc::Error::DeviceError(
                embedded_sdmmc::SdCardError::Transport,
            ));
        };
        if set_spi_freq_khz(spi_bus.bus, freq_khz).await.is_err() {
            Err(embedded_sdmmc::Error::DeviceError(
                embedded_sdmmc::SdCardError::Transport,
            ))
        } else {
            let _budget = begin_sd_step_budget(SD_STEP_BUDGET_MS);
            f()
        }
    };
    request_wdt_feed();
    yield_now().await;
    res
}

/// Streams Flipper-compatible MIFARE Classic key dictionaries (`mf_classic_dict.nfc`,
/// `mf_classic_dict.dic`, `KEYS.DIC`) from `/ether/nfc` in bounded chunks.
async fn load_custom_mifare_keys_chunked(storage: &mut StorageManager, spi_bus: SdSpiBus) {
    let mut keys: Vec<[u8; 6], MAX_CUSTOM_MIFARE_KEYS> = Vec::new();
    let mut buf = [0u8; SD_CHUNK_BYTES];
    let mut line: String<64> = String::new();

    for &filename in &crate::storage::flipper_fs::MIFARE_DICT_FILENAMES {
        if keys.len() >= MAX_CUSTOM_MIFARE_KEYS {
            break;
        }
        let mut offset: u32 = 0;
        line.clear();
        loop {
            if keys.len() >= MAX_CUSTOM_MIFARE_KEYS {
                break;
            }
            let Ok((n, eof)) = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.read_file_chunk_at_offset("/ether/nfc", filename, offset, &mut buf)
            })
            .await
            else {
                break;
            };
            offset = offset.saturating_add(n as u32);
            for &b in &buf[..n] {
                if keys.len() >= MAX_CUSTOM_MIFARE_KEYS {
                    break;
                }
                if b == b'\n' {
                    parse_mifare_keys_dic(line.as_str(), &mut keys);
                    line.clear();
                } else if b != b'\r' {
                    let _ = line.push(b as char);
                }
            }
            if eof {
                if !line.is_empty() && keys.len() < MAX_CUSTOM_MIFARE_KEYS {
                    parse_mifare_keys_dic(line.as_str(), &mut keys);
                }
                break;
            }
        }
    }

    let mut slot = NFC_CUSTOM_KEYS.lock().await;
    *slot = keys;
}

const CAPTURE_SEQ_SCAN_LIMIT: usize = 512;

enum CaptureSeqScanError {
    SdReadFailed,
    DirectoryTooLarge,
}

async fn next_capture_seq_bounded(
    storage: &mut StorageManager,
    spi_bus: SdSpiBus,
    folder: EtherFolder,
    prefix: &str,
    ext: &str,
) -> Result<u16, CaptureSeqScanError> {
    // embedded-sdmmc 0.10 iterate_dir always starts at the beginning and exposes no cursor.
    // Scan once with a hard entry cap instead of rescanning every prefix across SPI yields.
    let mut max_seq = 0u16;
    let more = sd_step(spi_bus, spi_bus.profile.data_khz, || {
        storage.next_capture_seq_chunk(folder, prefix, ext, 0, CAPTURE_SEQ_SCAN_LIMIT, &mut max_seq)
    })
    .await
    .map_err(|_| CaptureSeqScanError::SdReadFailed)?;
    if more {
        return Err(CaptureSeqScanError::DirectoryTooLarge);
    }
    Ok(max_seq.saturating_add(1).max(1))
}

pub(super) async fn ensure_capture_seq(
    storage: &mut StorageManager,
    spi_bus: SdSpiBus,
    seq: &mut Option<u16>,
    folder: EtherFolder,
    prefix: &str,
    ext: &str,
    error_toast: &'static str,
) -> Option<u16> {
    if let Some(current) = *seq {
        return Some(current);
    }

    match next_capture_seq_bounded(storage, spi_bus, folder, prefix, ext).await {
        Ok(next) => {
            *seq = Some(next);
            Some(next)
        }
        Err(CaptureSeqScanError::DirectoryTooLarge) => {
            println!(
                "[sd] {} capture sequence scan exceeds {} entries",
                prefix, CAPTURE_SEQ_SCAN_LIMIT
            );
            let _ = APP_EVENTS.try_send(AppEvent::SavedFile(error_toast));
            None
        }
        Err(CaptureSeqScanError::SdReadFailed) => {
            println!("[sd] {} capture sequence discovery failed", prefix);
            let _ = APP_EVENTS.try_send(AppEvent::SavedFile(error_toast));
            None
        }
    }
}

/// Performs mount/init sequence across separate SPI-gated steps with cooperative yields,
/// negotiating an adaptive high-speed SD data clock (`20 -> 16 MHz`) with GP-SPI2 timing
/// compensation verified via a lightweight LBA 0 read + MBR boot-signature check.
#[inline(never)]
pub(super) async fn mount_and_init_chunked(
    storage: &mut StorageManager,
    spi_bus: &mut SdSpiBus,
    sub_seq: &mut Option<u16>,
    ir_seq: &mut Option<u16>,
    nfc_seq: &mut Option<u16>,
) -> Option<(u64, DeviceConfig)> {
    *sub_seq = None;
    *ir_seq = None;
    *nfc_seq = None;
    sd_step(*spi_bus, spi_bus.profile.init_khz, || {
        storage.ensure_ether_root()
    })
    .await
    .ok()?;

    // Negotiate adaptive Main Menu SD clock (20 MHz -> 16 MHz) with GP-SPI2 DIN timing comp.
    let mut candidate_khz = MAIN_MENU_SD_FREQ_LADDER_KHZ[0];
    let mut mbr = [0u8; 512];
    loop {
        let read_ok = sd_step(*spi_bus, candidate_khz, || {
            storage.read_raw_sector(0, &mut mbr)
        })
        .await
        .is_ok();
        let mbr_ok = read_ok && has_boot_signature(&mbr);
        if let Some(next_khz) =
            should_step_down_main_menu_sd_freq(read_ok, mbr_ok, candidate_khz)
        {
            println!(
                "[sd] {} kHz probe failed (read_ok={} mbr_ok={}); stepping down to {} kHz",
                candidate_khz, read_ok, mbr_ok, next_khz
            );
            if !read_ok {
                storage.mark_uninit();
                sd_step(*spi_bus, spi_bus.profile.init_khz, || {
                    storage.read_raw_sector(0, &mut mbr)
                })
                .await
                .ok()?;
            }
            candidate_khz = next_khz;
            continue;
        }
        if !read_ok {
            MAIN_MENU_SD_KHZ.store(0, Ordering::Release);
            return None;
        }
        spi_bus.profile.data_khz = candidate_khz;
        MAIN_MENU_SD_KHZ.store(candidate_khz, Ordering::Release);
        break;
    }

    for dir in ["subghz", "infrared", "nfc", "scripts", "audio"] {
        sd_step(*spi_bus, spi_bus.profile.data_khz, || {
            storage.ensure_ether_subdir(dir)
        })
        .await
        .ok()?;
    }

    let cap = sd_step(*spi_bus, spi_bus.profile.data_khz, || {
        storage.query_capacity_bytes()
    })
    .await
    .unwrap_or(0);

    let _ = ensure_capture_seq(
        storage,
        *spi_bus,
        sub_seq,
        EtherFolder::SubGhz,
        "CAP",
        ".SUB",
        "SUB SEQ ERR",
    )
    .await;
    let _ = ensure_capture_seq(
        storage,
        *spi_bus,
        ir_seq,
        EtherFolder::Infrared,
        "IR",
        ".IR",
        "IR SEQ ERR",
    )
    .await;
    let _ = ensure_capture_seq(
        storage,
        *spi_bus,
        nfc_seq,
        EtherFolder::Nfc,
        "NFC",
        ".NFC",
        "NFC SEQ ERR",
    )
    .await;

    let cfg = sd_step(*spi_bus, spi_bus.profile.data_khz, || storage.load_config())
        .await
        .unwrap_or_default();

    load_custom_mifare_keys_chunked(storage, *spi_bus).await;

    Some((cap, cfg))
}

#[inline(never)]
pub(super) async fn list_path_into_slot(
    storage: &mut StorageManager,
    spi_bus: SdSpiBus,
    staging: &'static crate::sys::staging::StagingSlot<DirPage>,
    path: &str,
    page: usize,
    page_size: usize,
    clear_on_err: bool,
) -> bool {
    let mut slot = staging.lock().await;
    let out = slot.get_or_insert_with(|| DirPage {
        folder: EtherFolder::SubGhz,
        entries: Vec::new(),
        page: 0,
        page_size: page_size.min(32),
        total_entries: 0,
        available_entries: 0,
        overflow: false,
    });
    let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
        storage.list_path_into(path, page, page_size, out)
    })
    .await;
    match res {
        Ok(()) => true,
        Err(ref e) => {
            if clear_on_err {
                out.folder = EtherFolder::SubGhz;
                out.entries.clear();
                out.page = 0;
                out.page_size = page_size.min(32);
                out.total_entries = 0;
                out.available_entries = 0;
                out.overflow = false;
            }
            drop(slot);
            if is_sd_device_error(e) {
                mark_sd_unmounted(storage).await;
            }
            false
        }
    }
}

#[inline(never)]
pub(super) async fn inspect_path_into_staging(
    storage: &mut StorageManager,
    spi_bus: SdSpiBus,
    path: &str,
    filename: &str,
) -> Result<(), StorageError> {
    let size_bytes = sd_step(spi_bus, spi_bus.profile.data_khz, || {
        storage.file_length_at_path(path, filename)
    })
    .await?;

    let mut text_bytes = {
        let layout = core::alloc::Layout::new::<[u8; 2048]>();
        // SAFETY: `[u8; 2048]` is non-zero sized and all-zero bytes are valid; we check for null
        // before handing ownership to `Box::from_raw`.
        unsafe {
            let raw = alloc::alloc::alloc_zeroed(layout) as *mut [u8; 2048];
            if raw.is_null() {
                return Err(StorageError::NotEnoughSpace);
            }
            alloc::boxed::Box::from_raw(raw)
        }
    };
    let mut text_len: usize = 0;
    let mut offset: u32 = 0;
    let mut buf = [0u8; SD_CHUNK_BYTES];

    while text_len < 2048 {
        let (n, eof) = sd_step(spi_bus, spi_bus.profile.data_khz, || {
            storage.read_file_chunk_at_offset(path, filename, offset, &mut buf)
        })
        .await?;
        offset = offset.saturating_add(n as u32);
        for &b in &buf[..n] {
            if text_len >= 2048 {
                break;
            }
            text_bytes[text_len] = if b.is_ascii() { b } else { b'?' };
            text_len += 1;
        }
        if eof {
            break;
        }
    }

    let content = core::str::from_utf8(&text_bytes[..text_len]).unwrap_or("");
    let folder = folder_for_path_and_name(path, filename);
    let mut slot = FILE_PREVIEW_STAGING.lock().await;
    let preview = slot.get_or_insert_with(|| FilePreview::empty_const(folder));
    build_preview_into(folder, filename, size_bytes, content, preview);
    Ok(())
}

/// Loads up to `VIEWER_WINDOW_BYTES` (2 KiB) at `window_offset` into `FILE_VIEWER_STAGING` in 512 B chunks.
#[inline(never)]
pub(super) async fn load_viewer_window_chunked(
    storage: &mut StorageManager,
    spi_bus: SdSpiBus,
    path: &str,
    filename: &str,
    window_offset: u32,
) -> Result<(), StorageError> {
    let total_size = sd_step(spi_bus, spi_bus.profile.data_khz, || {
        storage.file_length_at_path(path, filename)
    })
    .await?;

    let clamped_off = if total_size == 0 {
        0
    } else {
        window_offset.min(total_size.saturating_sub(1))
    };

    {
        let mut slot = FILE_VIEWER_STAGING.lock().await;
        let win = slot.get_or_insert_with(FileViewerWindow::empty);
        win.path.clear();
        let _ = win.path.push_str(path);
        win.name.clear();
        let _ = win.name.push_str(filename);
        win.window_offset = clamped_off;
        win.total_size = total_size;
        win.len = 0;
    }

    let mut read_total = 0usize;
    let mut chunk = [0u8; SD_CHUNK_BYTES];
    while read_total < VIEWER_WINDOW_BYTES {
        let want = (VIEWER_WINDOW_BYTES - read_total).min(SD_CHUNK_BYTES);
        let off = clamped_off.saturating_add(read_total as u32);
        let (n, eof) = sd_step(spi_bus, spi_bus.profile.data_khz, || {
            storage.read_file_chunk_at_offset(path, filename, off, &mut chunk[..want])
        })
        .await?;
        if n > 0 {
            let mut slot = FILE_VIEWER_STAGING.lock().await;
            if let Some(win) = slot.as_mut() {
                win.buf[read_total..read_total + n].copy_from_slice(&chunk[..n]);
                read_total += n;
                win.len = read_total;
            }
        }
        if eof || n == 0 {
            break;
        }
    }
    Ok(())
}

#[inline(never)]
pub(super) async fn load_sub_and_dispatch(
    storage: &mut StorageManager,
    spi_bus: SdSpiBus,
    path: &str,
    filename: &str,
) -> Result<(), StorageError> {
    let mut out = {
        let layout = core::alloc::Layout::new::<SubGhzRawFile>();
        // SAFETY: `SubGhzRawFile` has non-zero size; we check for null and initialize every
        // field in-place before transferring ownership to `Box::from_raw`.
        unsafe {
            let raw = alloc::alloc::alloc(layout) as *mut SubGhzRawFile;
            if raw.is_null() {
                return Err(StorageError::NotEnoughSpace);
            }
            core::ptr::addr_of_mut!((*raw).frequency_hz).write(433_920_000);
            core::ptr::addr_of_mut!((*raw).preset).write(String::new());
            core::ptr::addr_of_mut!((*raw).protocol).write(None);
            core::ptr::addr_of_mut!((*raw).bits).write(0);
            core::ptr::addr_of_mut!((*raw).key).write(0);
            core::ptr::addr_of_mut!((*raw).te_us).write(0);
            core::ptr::addr_of_mut!((*raw).serial).write(0);
            core::ptr::addr_of_mut!((*raw).btn).write(0);
            core::ptr::addr_of_mut!((*raw).cnt).write(0);
            core::ptr::addr_of_mut!((*raw).extra).write(0);
            core::ptr::addr_of_mut!((*raw).raw_data).write(Vec::new());
            alloc::boxed::Box::from_raw(raw)
        }
    };
    let mut offset: u32 = 0;
    let mut buf = [0u8; SD_CHUNK_BYTES];
    let mut line: String<256> = String::new();

    loop {
        let (n, eof) = sd_step(spi_bus, spi_bus.profile.data_khz, || {
            storage.read_file_chunk_at_offset(path, filename, offset, &mut buf)
        })
        .await?;
        offset = offset.saturating_add(n as u32);
        for &b in &buf[..n] {
            if b == b'\n' {
                parse_sub_line(line.trim(), &mut out);
                line.clear();
            } else if b != b'\r' && line.push(b as char).is_err() {
                out.extra |= 0x04;
            }
        }
        if eof {
            if !line.is_empty() {
                parse_sub_line(line.trim(), &mut out);
            }
            break;
        }
    }
    if out.is_truncated() {
        println!("[sd] .sub truncated: {}", filename);
        let _ = APP_EVENTS.try_send(AppEvent::SavedFile("SUB TRUNCATED"));
    }
    let mut tx_buf = RF_TX_STAGING.lock().await;
    tx_buf.clear();
    if !out.raw_data.is_empty() {
        let _ = tx_buf.extend_from_slice(&out.raw_data);
    } else if let Some(proto) = out.protocol {
        let dec = DecodedSubGhz {
            protocol: proto,
            key: out.key,
            bits: out.bits.max(12),
            te_us: out.te_us.max(150),
            serial: out.serial,
            btn: out.btn,
            cnt: out.cnt,
            extra: out.extra,
        };
        let encoded = encode_ook(&dec);
        let _ = tx_buf.extend_from_slice(&encoded);
    }
    if !tx_buf.is_empty() {
        let freq_mhz = out.frequency_hz as f64 / 1_000_000.0;
        let preset = ModulationProfile::from_flipper_preset(out.preset.as_str());
        let _ = RF_COMMANDS.try_send(RfCommand::TransmitTempFreq { freq_mhz, preset });
    }
    Ok(())
}

#[inline(never)]
pub(super) async fn load_ir_and_dispatch(
    storage: &mut StorageManager,
    spi_bus: SdSpiBus,
    path: &str,
    filename: &str,
    target_idx: usize,
) -> Result<(), StorageError> {
    let mut sig = {
        let layout = core::alloc::Layout::new::<IrSignalFile>();
        // SAFETY: `IrSignalFile` has non-zero size; we check for null and initialize every
        // field in-place before transferring ownership to `Box::from_raw`.
        unsafe {
            let raw = alloc::alloc::alloc(layout) as *mut IrSignalFile;
            if raw.is_null() {
                return Err(StorageError::NotEnoughSpace);
            }
            core::ptr::addr_of_mut!((*raw).is_raw).write(false);
            core::ptr::addr_of_mut!((*raw).protocol).write(IrProtocol::Nec);
            core::ptr::addr_of_mut!((*raw).frequency_hz).write(38_000);
            core::ptr::addr_of_mut!((*raw).address).write(0);
            core::ptr::addr_of_mut!((*raw).command).write(0);
            core::ptr::addr_of_mut!((*raw).raw_data).write(Vec::new());
            alloc::boxed::Box::from_raw(raw)
        }
    };
    let mut cur_idx: Option<usize> = None;
    let mut matched = false;
    let mut done = false;
    let mut offset: u32 = 0;
    let mut buf = [0u8; SD_CHUNK_BYTES];
    let mut line: String<256> = String::new();

    while !done {
        let (n, eof) = sd_step(spi_bus, spi_bus.profile.data_khz, || {
            storage.read_file_chunk_at_offset(path, filename, offset, &mut buf)
        })
        .await?;
        offset = offset.saturating_add(n as u32);
        for &b in &buf[..n] {
            if b == b'\n' {
                let trimmed = line.trim();
                if trimmed.starts_with("name:") {
                    cur_idx = Some(cur_idx.map_or(0, |i| i + 1));
                    if cur_idx == Some(target_idx) {
                        matched = true;
                    } else if matched {
                        done = true;
                        break;
                    }
                } else if cur_idx == Some(target_idx) || (cur_idx.is_none() && target_idx == 0) {
                    parse_ir_line(trimmed, &mut sig);
                }
                line.clear();
            } else if b != b'\r' {
                let _ = line.push(b as char);
            }
        }
        if eof {
            if !done && !line.is_empty() {
                let trimmed = line.trim();
                if !trimmed.starts_with("name:")
                    && (cur_idx == Some(target_idx) || (cur_idx.is_none() && target_idx == 0))
                {
                    parse_ir_line(trimmed, &mut sig);
                }
            }
            break;
        }
    }
    if sig.is_raw && !sig.raw_data.is_empty() {
        let mut raw = IR_RAW_STAGING.lock().await;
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
    Ok(())
}

#[inline(never)]
pub(super) async fn load_nfc_chunked(
    storage: &mut StorageManager,
    spi_bus: SdSpiBus,
    path: &str,
    filename: &str,
) -> Result<(), StorageError> {
    {
        let mut slot = NFC_SAVE_STAGING.lock().await;
        slot.reset_in_place(NfcDeviceType::Iso14443a, Vec::new(), [0, 0], 0);
    }

    let mut offset: u32 = 0;
    let mut buf = [0u8; SD_CHUNK_BYTES];
    let mut line: String<256> = String::new();

    loop {
        let (n, eof) = sd_step(spi_bus, spi_bus.profile.data_khz, || {
            storage.read_file_chunk_at_offset(path, filename, offset, &mut buf)
        })
        .await?;
        offset = offset.saturating_add(n as u32);
        {
            let mut slot = NFC_SAVE_STAGING.lock().await;
            if let Some(out) = slot.as_mut() {
                for &b in &buf[..n] {
                    if b == b'\n' {
                        parse_nfc_line(line.trim(), out);
                        line.clear();
                    } else if b != b'\r' {
                        let _ = line.push(b as char);
                    }
                }
                if eof && !line.is_empty() {
                    parse_nfc_line(line.trim(), out);
                    line.clear();
                }
            }
        }
        if eof {
            break;
        }
    }
    Ok(())
}

#[inline(never)]
pub(super) async fn save_sub_raw_chunked(
    storage: &mut StorageManager,
    spi_bus: SdSpiBus,
    filename: &str,
    freq_hz: u32,
) -> Result<(), StorageError> {
    let mut batch: String<512> = String::new();
    let mut hdr: String<128> = String::new();
    format_sub_raw_header(freq_hz, &mut hdr);
    let _ = batch.push_str(hdr.as_str());

    let mut idx: usize = 0;
    let mut first = true;
    let mut line: String<128> = String::new();

    loop {
        let reached_end = {
            let guard = SUB_SAVE_STAGING.lock().await;
            let total = guard.len();
            while idx < total {
                let end = (idx + 16).min(total);
                format_sub_raw_chunk(&guard[idx..end], &mut line);
                if batch.len() + line.len() > batch.capacity() {
                    break;
                }
                let _ = batch.push_str(line.as_str());
                idx = end;
            }
            idx >= total
        };

        sd_step(spi_bus, spi_bus.profile.data_khz, || {
            storage.write_file_chunk_at_path("/ether/subghz", filename, batch.as_bytes(), first)
        })
        .await?;
        first = false;
        batch.clear();

        if reached_end {
            break;
        }
    }
    Ok(())
}

#[inline(never)]
pub(super) async fn save_ir_raw_chunked(
    storage: &mut StorageManager,
    spi_bus: SdSpiBus,
    filename: &str,
    name: &str,
    freq_hz: u32,
) -> Result<(), StorageError> {
    let mut batch: String<512> = String::new();
    let mut hdr: String<160> = String::new();
    format_ir_raw_header(name, freq_hz, &mut hdr);
    let _ = batch.push_str(hdr.as_str());

    let mut idx: usize = 0;
    let mut first = true;
    let mut token: String<16> = String::new();

    loop {
        let reached_end = {
            let guard = IR_RAW_STAGING.lock().await;
            let total = guard.len();
            while idx < total {
                token.clear();
                let _ = write!(token, " {}", guard[idx].unsigned_abs());
                if batch.len() + token.len() + 1 > batch.capacity() {
                    break;
                }
                let _ = batch.push_str(token.as_str());
                idx += 1;
            }
            if idx >= total {
                let _ = batch.push('\n');
                true
            } else {
                false
            }
        };

        sd_step(spi_bus, spi_bus.profile.data_khz, || {
            storage.write_file_chunk_at_path("/ether/infrared", filename, batch.as_bytes(), first)
        })
        .await?;
        first = false;
        batch.clear();

        if reached_end {
            break;
        }
    }
    Ok(())
}

#[inline(never)]
pub(super) async fn save_nfc_dump_chunked(
    storage: &mut StorageManager,
    spi_bus: SdSpiBus,
    filename: &str,
) -> Result<(), StorageError> {
    let mut batch: String<512> = String::new();
    let (total_blocks, total_pages, is_srix) = {
        let guard = NFC_SAVE_STAGING.lock().await;
        let Some(dump) = guard.as_ref() else {
            return Err(StorageError::EndOfFile);
        };
        let mut hdr: String<320> = String::new();
        format_nfc_header(dump, &mut hdr);
        let _ = batch.push_str(hdr.as_str());
        (
            dump.blocks.len(),
            dump.pages.len(),
            dump.device_type == NfcDeviceType::Srix4k,
        )
    };

    let mut blk_idx: usize = 0;
    let mut pg_idx: usize = 0;
    let mut first = true;
    let mut blk_line: String<96> = String::new();
    let mut pg_line: String<64> = String::new();

    loop {
        let reached_end = {
            let guard = NFC_SAVE_STAGING.lock().await;
            let Some(dump) = guard.as_ref() else {
                return Err(StorageError::EndOfFile);
            };
            while blk_idx < total_blocks {
                let Some(block) = dump.blocks.get(blk_idx) else {
                    return Err(StorageError::EndOfFile);
                };
                format_nfc_block(blk_idx, block, &mut blk_line);
                if batch.len() + blk_line.len() > batch.capacity() {
                    break;
                }
                let _ = batch.push_str(blk_line.as_str());
                blk_idx += 1;
            }
            if blk_idx >= total_blocks {
                while pg_idx < total_pages {
                    let Some(page) = dump.pages.get(pg_idx) else {
                        return Err(StorageError::EndOfFile);
                    };
                    if is_srix {
                        format_nfc_srix_block(pg_idx, page, &mut pg_line);
                    } else {
                        format_nfc_page(pg_idx, page, &mut pg_line);
                    }
                    if batch.len() + pg_line.len() > batch.capacity() {
                        break;
                    }
                    let _ = batch.push_str(pg_line.as_str());
                    pg_idx += 1;
                }
            }
            blk_idx >= total_blocks && pg_idx >= total_pages
        };

        sd_step(spi_bus, spi_bus.profile.data_khz, || {
            storage.write_file_chunk_at_path("/ether/nfc", filename, batch.as_bytes(), first)
        })
        .await?;
        first = false;
        batch.clear();

        if reached_end {
            break;
        }
    }
    Ok(())
}

pub(super) async fn rename_file_chunked(
    storage: &mut StorageManager,
    spi_bus: SdSpiBus,
    path: &str,
    old_name: &str,
    new_name: &str,
) -> Result<(), StorageError> {
    if !is_valid_fat_name(new_name)
        || old_name.is_empty()
        || old_name.eq_ignore_ascii_case(new_name)
    {
        return Err(StorageError::EndOfFile);
    }

    let exists = sd_step(spi_bus, spi_bus.profile.data_khz, || {
        storage.entry_exists_at_path(path, new_name)
    })
    .await?;
    if exists {
        return Err(StorageError::FileAlreadyExists);
    }

    let mut offset: u32 = 0;
    let mut first = true;
    let mut buf = [0u8; SD_CHUNK_BYTES];

    loop {
        let (n, eof) = sd_step(spi_bus, spi_bus.profile.data_khz, || {
            storage.read_file_chunk_at_offset(path, old_name, offset, &mut buf)
        })
        .await?;
        offset = offset.saturating_add(n as u32);

        if n > 0 || first {
            sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.write_file_chunk_at_path(path, new_name, &buf[..n], first)
            })
            .await?;
            first = false;
        }

        if eof {
            break;
        }
    }

    sd_step(spi_bus, spi_bus.profile.data_khz, || {
        storage.delete_entry(path, old_name)
    })
    .await?;
    Ok(())
}

async fn copy_single_file_chunked(
    storage: &mut StorageManager,
    spi_bus: SdSpiBus,
    src_path: &str,
    src_name: &str,
    dst_path: &str,
    dst_name: &str,
    buf: &mut [u8; SD_CHUNK_BYTES],
) -> Result<(), StorageError> {
    if !is_valid_fat_name(dst_name) {
        return Err(StorageError::EndOfFile);
    }
    if src_path.trim_end_matches('/') == dst_path.trim_end_matches('/')
        && src_name.eq_ignore_ascii_case(dst_name)
    {
        return Err(StorageError::FileAlreadyExists);
    }
    let exists = sd_step(spi_bus, spi_bus.profile.data_khz, || {
        storage.entry_exists_at_path(dst_path, dst_name)
    })
    .await?;
    if exists {
        return Err(StorageError::FileAlreadyExists);
    }

    let mut offset: u32 = 0;
    let mut first = true;
    loop {
        let (n, eof) = sd_step(spi_bus, spi_bus.profile.data_khz, || {
            storage.read_file_chunk_at_offset(src_path, src_name, offset, buf)
        })
        .await?;
        offset = offset.saturating_add(n as u32);
        if n > 0 || first {
            sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.write_file_chunk_at_path(dst_path, dst_name, &buf[..n], first)
            })
            .await?;
            first = false;
        }
        if eof {
            break;
        }
    }
    Ok(())
}

/// Copies or moves a file or directory tree (iterative bounded stack of depth <= 8, 512 B chunks, zero heap).
#[inline(never)]
pub(super) async fn copy_or_move_entry_chunked(
    storage: &mut StorageManager,
    spi_bus: SdSpiBus,
    src_path: &str,
    src_name: &str,
    dst_path: &str,
    dst_name_hint: &str,
    is_move: bool,
) -> Result<(), StorageError> {
    let Some(is_dir) = sd_step(spi_bus, spi_bus.profile.data_khz, || {
        storage.entry_kind_at_path(src_path, src_name)
    })
    .await?
    else {
        return Err(StorageError::NotFound);
    };

    let mut dst_short: String<16> = String::new();
    let raw_target = if dst_name_hint.is_empty() {
        src_name
    } else {
        dst_name_hint
    };
    if derive_short_83_name(raw_target, is_dir, &mut dst_short).is_none() {
        return Err(StorageError::EndOfFile);
    }

    let mut scratch = CopyMoveScratch::alloc_boxed().ok_or(StorageError::NotEnoughSpace)?;

    if !is_dir {
        dst_short =
            resolve_copy_dst_name(src_path, src_name, dst_path, dst_short.as_str(), is_move);
        copy_single_file_chunked(
            storage,
            spi_bus,
            src_path,
            src_name,
            dst_path,
            dst_short.as_str(),
            &mut scratch.buf,
        )
        .await?;
        if is_move {
            sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.delete_entry(src_path, src_name)
            })
            .await?;
        }
        return Ok(());
    }

    // Directory copy / move: reject copying/moving a directory into itself or any descendant.
    if !is_valid_dir_name(dst_short.as_str()) {
        return Err(StorageError::EndOfFile);
    }
    let mut src_root_dir: String<128> = String::new();
    let _ = src_root_dir.push_str(src_path);
    push_path_segment(&mut src_root_dir, src_name);

    let mut dst_root_dir: String<128> = String::new();
    let _ = dst_root_dir.push_str(dst_path);
    push_path_segment(&mut dst_root_dir, dst_short.as_str());

    if is_same_or_descendant_dir(src_root_dir.as_str(), dst_root_dir.as_str()) {
        return Err(StorageError::EndOfFile);
    }

    if is_move && (src_path.len() > 128 || src_name.len() > 16) {
        return Err(StorageError::EndOfFile);
    }

    sd_step(spi_bus, spi_bus.profile.data_khz, || {
        storage.make_dir(dst_path, dst_short.as_str())
    })
    .await?;

    scratch
        .work
        .push((src_root_dir, dst_root_dir))
        .map_err(|_| StorageError::EndOfFile)?;
    if is_move {
        let mut p: String<128> = String::new();
        p.push_str(src_path).map_err(|_| StorageError::EndOfFile)?;
        let mut n: String<16> = String::new();
        n.push_str(src_name).map_err(|_| StorageError::EndOfFile)?;
        scratch
            .dirs_to_delete
            .push((p, n))
            .map_err(|_| StorageError::EndOfFile)?;
    }

    while let Some((cur_src, cur_dst)) = scratch.work.pop() {
        request_wdt_feed();
        yield_now().await;
        let mut skip = 0usize;
        loop {
            scratch.children.clear();
            let more = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.list_raw_children_page(cur_src.as_str(), skip, &mut scratch.children)
            })
            .await?;
            let page_len = scratch.children.len();

            // Queue subdirectories first so any DFS stack/path overflow aborts before deleting files.
            for (child_name, child_is_dir) in &scratch.children {
                if *child_is_dir {
                    sd_step(spi_bus, spi_bus.profile.data_khz, || {
                        storage.make_dir(cur_dst.as_str(), child_name.as_str())
                    })
                    .await?;
                    if cur_src.len() + 1 + child_name.len() > 128
                        || cur_dst.len() + 1 + child_name.len() > 128
                    {
                        return Err(StorageError::EndOfFile);
                    }
                    let mut next_s = cur_src.clone();
                    push_path_segment(&mut next_s, child_name.as_str());
                    let mut next_d = cur_dst.clone();
                    push_path_segment(&mut next_d, child_name.as_str());
                    if is_move {
                        scratch
                            .dirs_to_delete
                            .push((cur_src.clone(), child_name.clone()))
                            .map_err(|_| StorageError::EndOfFile)?;
                    }
                    scratch
                        .work
                        .push((next_s, next_d))
                        .map_err(|_| StorageError::EndOfFile)?;
                }
            }

            for i in 0..scratch.children.len() {
                if !scratch.children[i].1 {
                    let child_name = scratch.children[i].0.clone();
                    copy_single_file_chunked(
                        storage,
                        spi_bus,
                        cur_src.as_str(),
                        child_name.as_str(),
                        cur_dst.as_str(),
                        child_name.as_str(),
                        &mut scratch.buf,
                    )
                    .await?;
                    if is_move {
                        sd_step(spi_bus, spi_bus.profile.data_khz, || {
                            storage.delete_entry(cur_src.as_str(), child_name.as_str())
                        })
                        .await?;
                    }
                }
            }

            if !more || page_len == 0 {
                break;
            }
            skip = skip.saturating_add(page_len);
        }
    }

    if is_move {
        // Delete source directories bottom-up
        while let Some((parent_path, dir_name)) = scratch.dirs_to_delete.pop() {
            request_wdt_feed();
            sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.delete_entry(parent_path.as_str(), dir_name.as_str())
            })
            .await?;
        }
    }
    Ok(())
}

pub(super) fn is_sd_device_error(err: &StorageError) -> bool {
    matches!(err, StorageError::DeviceError(_))
}

pub(super) async fn mark_sd_unmounted(storage: &mut StorageManager) {
    let _ = storage.close_stream();
    *WEBUI_STREAM_BUF.lock().await = None;
    storage.mark_uninit();
    MAIN_MENU_SD_KHZ.store(0, Ordering::Release);
    SD_MOUNTED.store(false, Ordering::Release);
    {
        let mut snap = TELEMETRY_SNAPSHOT.lock().await;
        snap.sd_mounted = false;
        snap.sd_capacity_bytes = 0;
    }
    SD_STATUS.signal(false);
}

