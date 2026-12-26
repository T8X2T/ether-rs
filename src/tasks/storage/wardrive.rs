use super::ops::{SD_CHUNK_BYTES, SdSpiBus, is_sd_device_error, mark_sd_unmounted, sd_step};
use crate::{
    modules::ext::wigle::{WIGLE_SEEN_CAPACITY, WigleSeenSet},
    storage::flipper_fs::StorageManager,
    sys::bus::{APP_EVENTS, AppEvent},
};
use heapless::String;
use static_cell::StaticCell;

pub(super) struct WardriveSession {
    pub(super) seen: WigleSeenSet<WIGLE_SEEN_CAPACITY>,
    pub(super) buf: [u8; SD_CHUNK_BYTES],
    pub(super) buf_len: usize,
    pub(super) filename: String<16>,
    pub(super) active: bool,
    pub(super) wifi_logged: u32,
    pub(super) ble_logged: u32,
    pub(super) rows_written: u32,
    pub(super) pending_rows: u32,
}

impl WardriveSession {
    #[allow(clippy::mut_from_ref)]
    pub(super) fn init_in_place(cell: &'static StaticCell<Self>) -> &'static mut Self {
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

    pub(super) fn reset(&mut self, filename: String<16>) {
        self.seen.clear();
        self.buf_len = 0;
        self.filename = filename;
        self.active = true;
        self.wifi_logged = 0;
        self.ble_logged = 0;
        self.rows_written = 0;
        self.pending_rows = 0;
    }

    pub(super) fn emit_status(&self) {
        let _ = APP_EVENTS.try_send(AppEvent::WardriveStatus {
            active: self.active,
            wifi_logged: self.wifi_logged,
            ble_logged: self.ble_logged,
            rows_written: self.rows_written,
            filename: self.filename.clone(),
        });
    }
}

pub(super) static WARDRIVE_SESSION_CELL: StaticCell<WardriveSession> = StaticCell::new();

pub(super) async fn wardrive_flush_buf(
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

pub(super) async fn wardrive_append_row(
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

