//! SD card FAT32 storage task: mount, config persistence, browser, and Flipper capture I/O.
//!
//! `embedded-sdmmc 0.10` is strictly synchronous, so every multi-step or multi-block SD
//! operation is broken into bounded chunks that acquire `SPI_TRANSACTION_GATE` per chunk,
//! release it, and call `embassy_futures::yield_now().await` so Thread-Mode tasks
//! (`ui_task`, `wifi_task`, `ble_task`, `usb_hid_task`) and SPI2 display updates stay responsive.

use crate::{
    boards::api::SdSpiProfile,
    boards::board::SdCardDevice,
    hal::bus::{SPI_TRANSACTION_GATE, SharedSpiBus, set_spi_freq_khz},
    modules::{
        ir::protocols::{IrFrame, IrProtocol},
        nfc::protocols::NfcDeviceType,
        rf::{
            cc1101::ModulationProfile,
            protocols::{DecodedSubGhz, encode_ook},
        },
        script::api::{MAX_SCRIPT_SOURCE_BYTES, ScriptSourceBuf},
        usb::ducky::{DuckyEvent, DuckyParser},
    },
    storage::{
        fat32_clean::has_boot_signature,
        flipper_fs::{
            DeviceConfig, FilePreview, FileViewerWindow, IrSignalFile, MAX_CUSTOM_MIFARE_KEYS,
            StorageError, StorageManager, SubGhzRawFile, VIEWER_WINDOW_BYTES,
            begin_sd_step_budget, build_preview_into, folder_for_path_and_name,
            format_capture_filename, format_ir_raw_header,
            format_nfc_block, format_nfc_header, format_nfc_page, format_nfc_srix_block,
            format_sub_raw_chunk, format_sub_raw_header, parse_ir_line, parse_mifare_keys_dic,
            parse_nfc_line, parse_sub_line,
        },
        sd_browser::{
            DirPage, EtherFolder, derive_short_83_name, is_same_or_descendant_dir,
            is_valid_dir_name, is_valid_fat_name, push_path_segment, resolve_copy_dst_name,
        },
    },
    sys::{
        bus::{
            APP_EVENTS, AppEvent, DUCKY_ABORT, DUCKY_STREAM, DuckyStreamMsg, IR_COMMANDS,
            IrCommand, LED_CONFIG_READY, MAIN_MENU_SD_KHZ, MSC_SD_REQ, MSC_SD_RESP, MscSdRequest,
            MscSdResponse, NFC_COMMANDS, NfcCommand, RF_COMMANDS, RfCommand, SCRIPT_COMMANDS,
            SD_MOUNTED, SD_STATUS, STORAGE_COMMANDS, STORAGE_SLEEP_DONE, ScriptCommand,
            StorageCommand,
            TELEMETRY_SNAPSHOT, TaggedMscSdRequest, TaggedMscSdResponse, TaggedWebUiSdRequest,
            TaggedWebUiSdResponse, UI_CONFIG_READY, USB_COMMANDS, USB_MSC_ACTIVE, UsbCommand,
            WEBUI_SD_REQ, WEBUI_SD_RESP, WebUiSdRequest, WebUiSdResponse, active_keymap,
            request_wdt_feed,
        },
        bus_logic::{MAIN_MENU_SD_FREQ_LADDER_KHZ, should_step_down_main_menu_sd_freq},
        staging::{
            COPY_MOVE_REQ_STAGING, DEVICE_CONFIG_STAGING, DIR_PAGE_STAGING, FILE_PREVIEW_STAGING,
            FILE_VIEWER_STAGING, IR_RAW_STAGING, MSC_SECTOR_BUF, NFC_CUSTOM_KEYS, NFC_SAVE_STAGING,
            RF_TX_STAGING, SCRIPT_SOURCE_STAGING, SUB_SAVE_STAGING, WEBUI_DIR_STAGING,
            WEBUI_SD_BUF, WEBUI_STREAM_BUF,
        },
    },
};
#[cfg(feature = "has-gps")]
use crate::{
    modules::ext::{
        gps::format_gps_tag_comment,
        wigle::{
            WIGLE_HEADER, WIGLE_SEEN_CAPACITY, WigleSeenSet, format_wigle_ble_row,
            format_wigle_filename, format_wigle_wifi_row,
        },
    },
    sys::staging::GPS_FIX_STAGING,
};
use core::fmt::Write as _;
use core::sync::atomic::Ordering;
use embassy_futures::{
    select::{Either, Either3, select, select3},
    yield_now,
};
use embassy_time::{Duration, Timer};
use esp_println::println;
use heapless::{String, Vec};
#[cfg(feature = "has-gps")]
use static_cell::StaticCell;

const SD_CHUNK_BYTES: usize = 512;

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

#[cfg(feature = "has-gps")]
struct WardriveSession {
    seen: WigleSeenSet<WIGLE_SEEN_CAPACITY>,
    buf: [u8; SD_CHUNK_BYTES],
    buf_len: usize,
    filename: String<16>,
    active: bool,
    wifi_logged: u32,
    ble_logged: u32,
    rows_written: u32,
    pending_rows: u32,
}

#[cfg(feature = "has-gps")]
impl WardriveSession {
    #[allow(clippy::mut_from_ref)]
    fn init_in_place(cell: &'static StaticCell<Self>) -> &'static mut Self {
        let slot = cell.uninit();
        let ptr = slot.as_mut_ptr();
        // SAFETY: `StaticCell::uninit()` guarantees one-time exclusive initialization, and every
        // field of `WardriveSession` is initialized before `assume_init_mut()`.
        unsafe {
            core::ptr::addr_of_mut!((*ptr).seen).write(WigleSeenSet::new());
            core::ptr::write_bytes(core::ptr::addr_of_mut!((*ptr).buf), 0, 1);
            core::ptr::addr_of_mut!((*ptr).buf_len).write(0);
            core::ptr::addr_of_mut!((*ptr).filename).write(String::new());
            core::ptr::addr_of_mut!((*ptr).active).write(false);
            core::ptr::addr_of_mut!((*ptr).wifi_logged).write(0);
            core::ptr::addr_of_mut!((*ptr).ble_logged).write(0);
            core::ptr::addr_of_mut!((*ptr).rows_written).write(0);
            core::ptr::addr_of_mut!((*ptr).pending_rows).write(0);
            slot.assume_init_mut()
        }
    }

    fn reset(&mut self, filename: String<16>) {
        self.seen.clear();
        self.buf_len = 0;
        self.filename = filename;
        self.active = true;
        self.wifi_logged = 0;
        self.ble_logged = 0;
        self.rows_written = 0;
        self.pending_rows = 0;
    }

    fn emit_status(&self) {
        let _ = APP_EVENTS.try_send(AppEvent::WardriveStatus {
            active: self.active,
            wifi_logged: self.wifi_logged,
            ble_logged: self.ble_logged,
            rows_written: self.rows_written,
            filename: self.filename.clone(),
        });
    }
}

#[cfg(feature = "has-gps")]
static WARDRIVE_SESSION_CELL: StaticCell<WardriveSession> = StaticCell::new();

#[cfg(feature = "has-gps")]
async fn wardrive_flush_buf(
    storage: &mut StorageManager,
    spi_bus: SdSpiBus,
    session: &mut WardriveSession,
) -> bool {
    if session.buf_len == 0 || session.filename.is_empty() {
        return true;
    }
    let data = &session.buf[..session.buf_len];
    let fname = session.filename.as_str();
    let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
        storage.write_file_chunk_at_path("/ether/gps", fname, data, false)
    })
    .await;
    match res {
        Ok(()) => {
            session.rows_written = session.rows_written.saturating_add(session.pending_rows);
            session.pending_rows = 0;
            session.buf_len = 0;
            true
        }
        Err(ref e) => {
            if is_sd_device_error(e) {
                mark_sd_unmounted(storage).await;
            }
            false
        }
    }
}

#[cfg(feature = "has-gps")]
async fn wardrive_append_row(
    storage: &mut StorageManager,
    spi_bus: SdSpiBus,
    session: &mut WardriveSession,
    row: &str,
) -> bool {
    let bytes = row.as_bytes();
    if bytes.is_empty() || bytes.len() > SD_CHUNK_BYTES {
        return false;
    }
    if session.buf_len + bytes.len() > SD_CHUNK_BYTES
        && !wardrive_flush_buf(storage, spi_bus, session).await
    {
        return false;
    }
    session.buf[session.buf_len..session.buf_len + bytes.len()].copy_from_slice(bytes);
    session.buf_len += bytes.len();
    session.pending_rows = session.pending_rows.saturating_add(1);
    true
}

/// Executes a single bounded SD operation under `SPI_TRANSACTION_GATE`, then releases
/// the bus and yields cooperatively to other Thread-Mode tasks.
#[derive(Clone, Copy)]
struct SdSpiBus {
    bus: &'static SharedSpiBus,
    profile: SdSpiProfile,
}

const SD_STEP_GATE_TIMEOUT_MS: u64 = 300;
const SD_STEP_BUDGET_MS: u32 = 400;

async fn sd_step<T>(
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

async fn ensure_capture_seq(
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
async fn mount_and_init_chunked(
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
async fn list_path_into_slot(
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
async fn inspect_path_into_staging(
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
async fn load_viewer_window_chunked(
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
async fn load_sub_and_dispatch(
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
async fn load_ir_and_dispatch(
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
async fn load_nfc_chunked(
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
async fn save_sub_raw_chunked(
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
async fn save_ir_raw_chunked(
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
async fn save_nfc_dump_chunked(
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

async fn rename_file_chunked(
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
async fn copy_or_move_entry_chunked(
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

fn is_sd_device_error(err: &StorageError) -> bool {
    matches!(err, StorageError::DeviceError(_))
}

async fn mark_sd_unmounted(storage: &mut StorageManager) {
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

#[inline(never)]
async fn handle_msc_sd_req(
    storage: &mut StorageManager,
    spi_bus: SdSpiBus,
    tagged: TaggedMscSdRequest,
) {
    let req_id = tagged.req_id;
    if storage.has_active_stream() {
        let _ = sd_step(spi_bus, spi_bus.profile.data_khz, || {
            storage.close_stream()
        })
        .await;
    }
    let resp = match tagged.req {
        MscSdRequest::QueryBlocks => {
            let mut blocks = sd_step(spi_bus, spi_bus.profile.data_khz, || storage.block_count())
                .await
                .unwrap_or(0);
            if blocks == 0 {
                storage.mark_uninit();
                blocks = sd_step(spi_bus, spi_bus.profile.init_khz, || storage.block_count())
                    .await
                    .unwrap_or(0);
            }
            MscSdResponse::Blocks(blocks)
        }
        MscSdRequest::ReadSector { lba } => {
            let mut local = [0u8; 512];
            let mut ok = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.read_raw_sector(lba, &mut local)
            })
            .await
            .is_ok();
            if !ok {
                storage.mark_uninit();
                let _ = sd_step(spi_bus, spi_bus.profile.init_khz, || storage.block_count()).await;
                ok = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                    storage.read_raw_sector(lba, &mut local)
                })
                .await
                .is_ok();
            }
            if ok {
                let mut guard = MSC_SECTOR_BUF.lock().await;
                guard.copy_from_slice(&local);
            }
            MscSdResponse::Ok(ok)
        }
        MscSdRequest::WriteSector { lba } => {
            let mut local = [0u8; 512];
            {
                let guard = MSC_SECTOR_BUF.lock().await;
                local.copy_from_slice(&*guard);
            }
            let mut ok = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.write_raw_sector(lba, &local)
            })
            .await
            .is_ok();
            if !ok {
                storage.mark_uninit();
                let _ = sd_step(spi_bus, spi_bus.profile.init_khz, || storage.block_count()).await;
                ok = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                    storage.write_raw_sector(lba, &local)
                })
                .await
                .is_ok();
            }
            MscSdResponse::Ok(ok)
        }
    };
    MSC_SD_RESP.signal(TaggedMscSdResponse { req_id, resp });
}

#[inline(never)]
async fn handle_webui_sd_req(
    storage: &mut StorageManager,
    spi_bus: SdSpiBus,
    tagged: TaggedWebUiSdRequest,
) {
    let req_id = tagged.req_id;
    if USB_MSC_ACTIVE.load(Ordering::Acquire) {
        let resp = match tagged.req {
            WebUiSdRequest::ListDir { .. } => WebUiSdResponse::DirListed { ok: false },
            WebUiSdRequest::FileLength { .. } => WebUiSdResponse::FileLength(None),
            WebUiSdRequest::OpenStreamRead { .. } => WebUiSdResponse::StreamOpened {
                size: 0,
                ok: false,
            },
            WebUiSdRequest::ReadChunk { .. } | WebUiSdRequest::ReadStreamChunk { .. } => {
                WebUiSdResponse::ChunkRead {
                    len: 0,
                    eof: true,
                    ok: false,
                }
            }
            WebUiSdRequest::NextAudioSeq | WebUiSdRequest::NextGpsSeq => WebUiSdResponse::Seq(0),
            WebUiSdRequest::WriteChunk { .. }
            | WebUiSdRequest::DeleteEntry { .. }
            | WebUiSdRequest::PatchWavHeader { .. }
            | WebUiSdRequest::OpenStreamWrite { .. }
            | WebUiSdRequest::WriteStreamChunk { .. }
            | WebUiSdRequest::CloseStream => WebUiSdResponse::Ok(false),
        };
        WEBUI_SD_RESP.signal(TaggedWebUiSdResponse { req_id, resp });
        return;
    }
    if !matches!(
        tagged.req,
        WebUiSdRequest::OpenStreamRead { .. }
            | WebUiSdRequest::ReadStreamChunk { .. }
            | WebUiSdRequest::OpenStreamWrite { .. }
            | WebUiSdRequest::WriteStreamChunk { .. }
            | WebUiSdRequest::CloseStream
    ) && storage.has_active_stream()
    {
        let _ = sd_step(spi_bus, spi_bus.profile.data_khz, || {
            storage.close_stream()
        })
        .await;
    }
    let resp = match tagged.req {
        WebUiSdRequest::ListDir { path } => {
            let ok = list_path_into_slot(
                storage,
                spi_bus,
                &WEBUI_DIR_STAGING,
                path.as_str(),
                0,
                32,
                false,
            )
            .await;
            WebUiSdResponse::DirListed { ok }
        }
        WebUiSdRequest::FileLength { path, filename } => {
            let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.file_length_at_path(path.as_str(), filename.as_str())
            })
            .await;
            if let Err(ref e) = res
                && is_sd_device_error(e)
            {
                mark_sd_unmounted(storage).await;
            }
            WebUiSdResponse::FileLength(res.ok())
        }
        WebUiSdRequest::ReadChunk {
            path,
            filename,
            offset,
            max_len,
        } => {
            let mut local = [0u8; SD_CHUNK_BYTES];
            let want = (max_len as usize).min(SD_CHUNK_BYTES);
            let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.read_file_chunk_at_offset(
                    path.as_str(),
                    filename.as_str(),
                    offset,
                    &mut local[..want],
                )
            })
            .await;
            match res {
                Ok((n, eof)) => {
                    {
                        let mut guard = WEBUI_SD_BUF.lock().await;
                        guard[..n].copy_from_slice(&local[..n]);
                    }
                    WebUiSdResponse::ChunkRead {
                        len: n as u16,
                        eof,
                        ok: true,
                    }
                }
                Err(ref e) => {
                    if is_sd_device_error(e) {
                        mark_sd_unmounted(storage).await;
                    }
                    WebUiSdResponse::ChunkRead {
                        len: 0,
                        eof: true,
                        ok: false,
                    }
                }
            }
        }
        WebUiSdRequest::WriteChunk {
            path,
            filename,
            len,
            truncate,
        } => {
            let mut local = [0u8; SD_CHUNK_BYTES];
            let n = (len as usize).min(SD_CHUNK_BYTES);
            {
                let guard = WEBUI_SD_BUF.lock().await;
                local[..n].copy_from_slice(&guard[..n]);
            }
            let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.write_file_chunk_at_path(
                    path.as_str(),
                    filename.as_str(),
                    &local[..n],
                    truncate,
                )
            })
            .await;
            if let Err(ref e) = res
                && is_sd_device_error(e)
            {
                mark_sd_unmounted(storage).await;
            }
            WebUiSdResponse::Ok(res.is_ok())
        }
        WebUiSdRequest::OpenStreamRead { path, filename } => {
            let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.open_stream_read(path.as_str(), filename.as_str())
            })
            .await;
            match res {
                Ok(size) => WebUiSdResponse::StreamOpened { size, ok: true },
                Err(ref e) => {
                    if is_sd_device_error(e) {
                        mark_sd_unmounted(storage).await;
                    }
                    WebUiSdResponse::StreamOpened { size: 0, ok: false }
                }
            }
        }
        WebUiSdRequest::ReadStreamChunk { max_len } => {
            let mut guard = WEBUI_STREAM_BUF.lock().await;
            let Some(buf) = guard.as_deref_mut() else {
                drop(guard);
                WEBUI_SD_RESP.signal(TaggedWebUiSdResponse {
                    req_id,
                    resp: WebUiSdResponse::ChunkRead {
                        len: 0,
                        eof: true,
                        ok: false,
                    },
                });
                return;
            };
            let want = (max_len as usize).min(buf.len());
            let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.read_stream_chunk(&mut buf[..want])
            })
            .await;
            drop(guard);
            match res {
                Ok((n, eof)) => WebUiSdResponse::ChunkRead {
                    len: n as u16,
                    eof,
                    ok: true,
                },
                Err(ref e) => {
                    if is_sd_device_error(e) {
                        mark_sd_unmounted(storage).await;
                    }
                    WebUiSdResponse::ChunkRead {
                        len: 0,
                        eof: true,
                        ok: false,
                    }
                }
            }
        }
        WebUiSdRequest::OpenStreamWrite {
            path,
            filename,
            truncate,
        } => {
            let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.open_stream_write(path.as_str(), filename.as_str(), truncate)
            })
            .await;
            if let Err(ref e) = res
                && is_sd_device_error(e)
            {
                mark_sd_unmounted(storage).await;
            }
            WebUiSdResponse::Ok(res.is_ok())
        }
        WebUiSdRequest::WriteStreamChunk { len } => {
            let guard = WEBUI_STREAM_BUF.lock().await;
            let Some(buf) = guard.as_deref() else {
                drop(guard);
                WEBUI_SD_RESP.signal(TaggedWebUiSdResponse {
                    req_id,
                    resp: WebUiSdResponse::Ok(false),
                });
                return;
            };
            let n = (len as usize).min(buf.len());
            let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.write_stream_chunk(&buf[..n])
            })
            .await;
            drop(guard);
            if let Err(ref e) = res
                && is_sd_device_error(e)
            {
                mark_sd_unmounted(storage).await;
            }
            WebUiSdResponse::Ok(res.is_ok())
        }
        WebUiSdRequest::CloseStream => {
            let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.close_stream()
            })
            .await;
            if let Err(ref e) = res
                && is_sd_device_error(e)
            {
                mark_sd_unmounted(storage).await;
            }
            WebUiSdResponse::Ok(res.is_ok())
        }
        WebUiSdRequest::DeleteEntry { path, filename } => {
            let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.delete_entry(path.as_str(), filename.as_str())
            })
            .await;
            if let Err(ref e) = res
                && is_sd_device_error(e)
            {
                mark_sd_unmounted(storage).await;
            }
            WebUiSdResponse::Ok(res.is_ok())
        }
        WebUiSdRequest::NextAudioSeq => {
            let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.ensure_audio_dir_and_next_seq()
            })
            .await;
            match res {
                Ok(seq) => WebUiSdResponse::Seq(seq),
                Err(ref e) => {
                    if is_sd_device_error(e) {
                        mark_sd_unmounted(storage).await;
                    }
                    WebUiSdResponse::Seq(0)
                }
            }
        }
        WebUiSdRequest::NextGpsSeq => {
            let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.ensure_gps_dir_and_next_seq()
            })
            .await;
            match res {
                Ok(seq) => WebUiSdResponse::Seq(seq),
                Err(ref e) => {
                    if is_sd_device_error(e) {
                        mark_sd_unmounted(storage).await;
                    }
                    WebUiSdResponse::Seq(0)
                }
            }
        }
        WebUiSdRequest::PatchWavHeader { filename, header } => {
            let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.patch_file_header_at_path("/ether/audio", filename.as_str(), &header)
            })
            .await;
            if let Err(ref e) = res
                && is_sd_device_error(e)
            {
                mark_sd_unmounted(storage).await;
            }
            WebUiSdResponse::Ok(res.is_ok())
        }
    };
    WEBUI_SD_RESP.signal(TaggedWebUiSdResponse { req_id, resp });
}
