//! PSRAM-backed Wi-Fi PCAP capture: bounded ring buffer dynamically allocated in
//! external Octal PSRAM (with small DRAM fallback when PSRAM is absent) on capture
//! start and freed on stop, keeping internal DRAM `.bss` untouched when idle.
//!
//! Fed from the promiscuous RX callback (`on_rx_frame`, never allocates or blocks),
//! and drained cooperatively to `/ether/pcaps/CAP_XXXX.PCA` (8.3) via the chunked
//! `WEBUI_SD_REQ` bridge (`WEBUI_SD_BUF` 512 B staging + `WriteChunk`).
//!
//! Captured frames: Beacon / Probe-Response (SSID/BSSID context) and Data
//! frames carrying EAPOL (EtherType `0x888E`, 4-way handshake / PMKID).

#[cfg(target_arch = "xtensa")]
use crate::sys::bus::{
    STORAGE_COMMANDS, StorageCommand, WebUiSdRequest, WebUiSdResponse, webui_sd_rpc,
    webui_sd_rpc_write,
};
#[cfg(any(target_arch = "xtensa", test))]
use core::alloc::Layout;
#[cfg(target_arch = "xtensa")]
use core::alloc::GlobalAlloc;
#[cfg(target_arch = "xtensa")]
use core::cell::RefCell;
#[cfg(any(target_arch = "xtensa", test))]
use core::ptr::NonNull;
#[cfg(any(target_arch = "xtensa", test))]
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
#[cfg(target_arch = "xtensa")]
use core::sync::atomic::AtomicU16;
#[cfg(target_arch = "xtensa")]
use embassy_futures::yield_now;
#[cfg(target_arch = "xtensa")]
use embassy_sync::{
    blocking_mutex::{Mutex as BlockingMutex, raw::CriticalSectionRawMutex},
    mutex::Mutex,
};
#[cfg(target_arch = "xtensa")]
use embassy_time::{Duration, Timer};
use heapless::String;

/// Primary PSRAM-backed PCAP ring capacity (256 × 336 B ≈ 84 KiB in Octal PSRAM).
pub const RING_SLOTS: usize = 256;
/// Fallback ring capacity when external PSRAM is unavailable (e.g. minimal ESP32-S3).
pub const FALLBACK_RING_SLOTS: usize = 16;
pub const SLOT_BYTES: usize = 320;
/// Cooperative SD flush watermark for the 256-slot PSRAM ring.
pub const FLUSH_THRESHOLD_SLOTS: usize = 32;
/// Maximum slots drained per non-forced `flush_pending(false)` call so SD RPCs stay bounded.
#[cfg(target_arch = "xtensa")]
const FLUSH_BATCH_MAX_SLOTS: usize = 48;
pub const PCAP_DIR: &str = "/ether/pcaps";
pub const PCAP_MAGIC: u32 = 0xA1B2_C3D4;
pub const PCAP_VERSION_MAJOR: u16 = 2;
pub const PCAP_VERSION_MINOR: u16 = 4;
pub const PCAP_SNAPLEN: u32 = 2500;
pub const LINKTYPE_IEEE802_11: u32 = 105;
pub const GLOBAL_HDR_LEN: usize = 24;
pub const REC_HDR_LEN: usize = 16;
pub const SD_CHUNK_BYTES: usize = 512;

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureKind {
    Beacon = 0,
    ProbeResponse = 1,
    Eapol = 2,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PcapStats {
    pub beacons: u32,
    pub probe_responses: u32,
    pub eapol: u32,
    pub captured: u32,
    pub dropped: u32,
    pub written_packets: u32,
    pub written_bytes: u32,
    pub flushes: u32,
}

#[cfg(any(target_arch = "xtensa", test))]
#[derive(Clone, Copy)]
struct Slot {
    ts_sec: u32,
    ts_usec: u32,
    incl_len: u16,
    orig_len: u16,
    kind: CaptureKind,
    data: [u8; SLOT_BYTES],
}

/// Computes the cooperative flush threshold for a ring of `capacity` slots.
/// For the 256-slot PSRAM ring this returns `FLUSH_THRESHOLD_SLOTS` (32); for smaller
/// fallback rings it scales to `3/4` of capacity (at least 1 when `capacity > 0`).
#[inline]
pub const fn flush_threshold_for_capacity(capacity: usize) -> usize {
    if capacity == 0 {
        return 0;
    }
    let scaled = (capacity * 3) / 4;
    let clamped = if scaled == 0 { 1 } else { scaled };
    if FLUSH_THRESHOLD_SLOTS < clamped {
        FLUSH_THRESHOLD_SLOTS
    } else {
        clamped
    }
}

/// Dynamically allocated PCAP capture ring buffer.
///
/// On ESP32-S3 (`xtensa`), attempts to allocate `RING_SLOTS` (`256` slots ≈ `84 KiB`)
/// in external Octal PSRAM (`MemoryCapability::External`), falling back to
/// `FALLBACK_RING_SLOTS` (`16` slots) in internal DRAM heap if PSRAM is absent.
#[cfg(any(target_arch = "xtensa", test))]
struct PcapRing {
    ptr: NonNull<Slot>,
    layout: Layout,
    capacity: usize,
    head: usize,
    tail: usize,
    count: usize,
}

// SAFETY: `PcapRing` exclusively owns its heap/PSRAM allocation (`ptr`, `layout`) and is
// only accessed while synchronized under `RING` (`CriticalSectionRawMutex` on Xtensa,
// `std::sync::Mutex` in host tests).
#[cfg(any(target_arch = "xtensa", test))]
unsafe impl Send for PcapRing {}

#[cfg(any(target_arch = "xtensa", test))]
impl PcapRing {
    #[cfg(target_arch = "xtensa")]
    fn try_alloc_slots(capacity: usize, external_only: bool) -> Option<Self> {
        if capacity == 0 {
            return None;
        }
        let layout = Layout::array::<Slot>(capacity).ok()?;
        // SAFETY: `layout` has non-zero size (`capacity * size_of::<Slot>()`) and valid alignment.
        let raw = unsafe {
            if external_only {
                esp_alloc::HEAP.alloc_caps(esp_alloc::MemoryCapability::External.into(), layout)
            } else {
                esp_alloc::HEAP.alloc(layout)
            }
        };
        let ptr = NonNull::new(raw.cast::<Slot>())?;
        // SAFETY: `ptr` points to a freshly allocated `layout.size()`-byte region; all-zero
        // bytes are a valid bit pattern for `Slot` (`CaptureKind::Beacon = 0`).
        unsafe {
            core::ptr::write_bytes(raw, 0, layout.size());
        }
        Some(Self {
            ptr,
            layout,
            capacity,
            head: 0,
            tail: 0,
            count: 0,
        })
    }

    #[cfg(target_arch = "xtensa")]
    fn try_new() -> Option<Self> {
        Self::try_alloc_slots(RING_SLOTS, true)
            .or_else(|| Self::try_alloc_slots(FALLBACK_RING_SLOTS, false))
    }

    #[cfg(all(test, not(target_arch = "xtensa")))]
    fn try_new_with_capacity(capacity: usize) -> Option<Self> {
        if capacity == 0 {
            return None;
        }
        let layout = Layout::array::<Slot>(capacity).ok()?;
        // SAFETY: `layout` has non-zero size and valid `Slot` alignment.
        let raw = unsafe { std::alloc::alloc_zeroed(layout) };
        let ptr = NonNull::new(raw.cast::<Slot>())?;
        Some(Self {
            ptr,
            layout,
            capacity,
            head: 0,
            tail: 0,
            count: 0,
        })
    }

    #[cfg(all(test, not(target_arch = "xtensa")))]
    fn try_new() -> Option<Self> {
        Self::try_new_with_capacity(RING_SLOTS)
    }

    #[inline]
    fn clear(&mut self) {
        self.head = 0;
        self.tail = 0;
        self.count = 0;
    }

    #[inline]
    fn push(
        &mut self,
        data: &[u8],
        orig_len: u16,
        ts_sec: u32,
        ts_usec: u32,
        kind: CaptureKind,
    ) -> bool {
        if self.count >= self.capacity {
            return false;
        }
        let copy_len = data.len().min(SLOT_BYTES);
        // SAFETY: `self.head < self.capacity`, and `&mut self` guarantees exclusive access
        // to the allocated `[Slot; self.capacity]` backing buffer.
        let slot = unsafe { &mut *self.ptr.as_ptr().add(self.head) };
        slot.ts_sec = ts_sec;
        slot.ts_usec = ts_usec;
        slot.incl_len = copy_len as u16;
        slot.orig_len = orig_len;
        slot.kind = kind;
        slot.data[..copy_len].copy_from_slice(&data[..copy_len]);
        self.head = (self.head + 1) % self.capacity;
        self.count += 1;
        true
    }

    #[inline]
    fn pop(&mut self) -> Option<Slot> {
        if self.count == 0 {
            return None;
        }
        // SAFETY: `self.tail < self.capacity` and `self.count > 0`, so this slot was initialized.
        let slot = unsafe { *self.ptr.as_ptr().add(self.tail) };
        self.tail = (self.tail + 1) % self.capacity;
        self.count -= 1;
        Some(slot)
    }
}

#[cfg(any(target_arch = "xtensa", test))]
impl Drop for PcapRing {
    fn drop(&mut self) {
        #[cfg(target_arch = "xtensa")]
        // SAFETY: `self.ptr` was allocated from `esp_alloc::HEAP` with `self.layout`.
        unsafe {
            esp_alloc::HEAP.dealloc(self.ptr.as_ptr().cast::<u8>(), self.layout);
        }
        #[cfg(all(test, not(target_arch = "xtensa")))]
        // SAFETY: `self.ptr` was allocated via `std::alloc::alloc_zeroed` with `self.layout`.
        unsafe {
            std::alloc::dealloc(self.ptr.as_ptr().cast::<u8>(), self.layout);
        }
    }
}

#[cfg(target_arch = "xtensa")]
static RING: BlockingMutex<CriticalSectionRawMutex, RefCell<Option<PcapRing>>> =
    BlockingMutex::new(RefCell::new(None));

#[cfg(all(test, not(target_arch = "xtensa")))]
static RING: std::sync::Mutex<Option<PcapRing>> = std::sync::Mutex::new(None);

#[cfg(any(target_arch = "xtensa", test))]
#[inline]
fn with_ring<R>(f: impl FnOnce(&mut Option<PcapRing>) -> R) -> R {
    #[cfg(target_arch = "xtensa")]
    {
        RING.lock(|cell| f(&mut cell.borrow_mut()))
    }
    #[cfg(all(test, not(target_arch = "xtensa")))]
    {
        let mut guard = match RING.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        f(&mut guard)
    }
}

/// Allocates the PSRAM-backed PCAP ring buffer (`256` slots, or `16`-slot fallback if PSRAM
/// is unavailable). If already open, clears any stale entries in place. Returns `false` on OOM.
#[cfg(any(target_arch = "xtensa", test))]
pub fn open_pcap_ring() -> bool {
    let already_open = with_ring(|slot| {
        if let Some(ring) = slot.as_mut() {
            ring.clear();
            true
        } else {
            false
        }
    });
    if already_open {
        return true;
    }
    let Some(ring) = PcapRing::try_new() else {
        return false;
    };
    let old = with_ring(|slot| slot.replace(ring));
    drop(old);
    true
}

/// Releases the PCAP ring buffer and returns its PSRAM/heap allocation immediately.
/// Callers must disable capture (`set_active(false)`) and flush before closing.
#[cfg(any(target_arch = "xtensa", test))]
pub fn close_pcap_ring() {
    let old = with_ring(|slot| slot.take());
    drop(old);
}

#[cfg(any(target_arch = "xtensa", test))]
static BEACON_COUNT: AtomicU32 = AtomicU32::new(0);
#[cfg(any(target_arch = "xtensa", test))]
static PROBE_RESP_COUNT: AtomicU32 = AtomicU32::new(0);
#[cfg(any(target_arch = "xtensa", test))]
static EAPOL_COUNT: AtomicU32 = AtomicU32::new(0);
#[cfg(any(target_arch = "xtensa", test))]
static CAPTURED_COUNT: AtomicU32 = AtomicU32::new(0);
#[cfg(any(target_arch = "xtensa", test))]
static DROPPED_COUNT: AtomicU32 = AtomicU32::new(0);
#[cfg(any(target_arch = "xtensa", test))]
static WRITTEN_PACKETS: AtomicU32 = AtomicU32::new(0);
#[cfg(any(target_arch = "xtensa", test))]
static WRITTEN_BYTES: AtomicU32 = AtomicU32::new(0);
#[cfg(any(target_arch = "xtensa", test))]
static FLUSH_COUNT: AtomicU32 = AtomicU32::new(0);
#[cfg(any(target_arch = "xtensa", test))]
static CHANNEL_COUNTS: [AtomicU32; 14] = [const { AtomicU32::new(0) }; 14];

#[cfg(target_arch = "xtensa")]
struct WriterState {
    seq: u16,
    header_written: bool,
    file_started: bool,
}

#[cfg(target_arch = "xtensa")]
static WRITER: Mutex<CriticalSectionRawMutex, WriterState> = Mutex::new(WriterState {
    seq: 0,
    header_written: false,
    file_started: false,
});
#[cfg(target_arch = "xtensa")]
static CAPTURE_SEQ: AtomicU16 = AtomicU16::new(1);
#[cfg(target_arch = "xtensa")]
static SESSION_OPEN: AtomicBool = AtomicBool::new(false);
#[cfg(any(target_arch = "xtensa", test))]
pub static PCAP_ACTIVE: AtomicBool = AtomicBool::new(false);

#[cfg(any(target_arch = "xtensa", test))]
pub fn set_active(active: bool) {
    PCAP_ACTIVE.store(active, Ordering::Release);
}

#[cfg(any(target_arch = "xtensa", test))]
pub fn is_active() -> bool {
    PCAP_ACTIVE.load(Ordering::Acquire)
}

/// Classifies a raw 802.11 frame; `Some` only for Beacon/Probe-Response/EAPOL.
pub fn classify_frame(frame: &[u8]) -> Option<CaptureKind> {
    if frame.len() < 24 {
        return None;
    }
    let fc0 = frame[0];
    let frame_type = (fc0 >> 2) & 0x03;
    let subtype = fc0 >> 4;
    match frame_type {
        0 => match subtype {
            8 => Some(CaptureKind::Beacon),
            5 => Some(CaptureKind::ProbeResponse),
            _ => None,
        },
        2 => {
            let from_ds = frame[1] & 0x01 != 0;
            let to_ds = frame[1] & 0x02 != 0;
            let off =
                24 + if (subtype & 0x08) != 0 { 2 } else { 0 } + if from_ds && to_ds { 6 } else { 0 };
            if frame.len() < off + 8 {
                return None;
            }
            let llc = &frame[off..off + 8];
            if llc == [0xAA, 0xAA, 0x03, 0x00, 0x00, 0x00, 0x88, 0x8E] {
                Some(CaptureKind::Eapol)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Computes `(incl_len, orig_len)` for a frame by snap-truncating payloads larger than
/// `SLOT_BYTES` instead of dropping long WPA3 / Wi-Fi 6 Beacons and Probe Responses.
pub const fn snap_frame_len(data_len: usize) -> (u16, u16) {
    let incl = if data_len > SLOT_BYTES {
        SLOT_BYTES as u16
    } else {
        data_len as u16
    };
    let orig = if data_len > u16::MAX as usize {
        u16::MAX
    } else {
        data_len as u16
    };
    (incl, orig)
}

/// RX-callback entry point: strips the trailing 4-byte FCS, classifies, snap-truncates
/// to `SLOT_BYTES`, and try-pushes into the pre-allocated ring. Never allocates or blocks;
/// returns `None` safely if the ring is closed, or increments `dropped` if full.
#[cfg(any(target_arch = "xtensa", test))]
pub fn on_rx_frame(frame: &[u8], ts_sec: u32, ts_usec: u32, channel: u8) -> Option<CaptureKind> {
    if ring_capacity() == 0 {
        return None;
    }
    let kind = classify_frame(frame)?;
    let data = if frame.len() > 28 { &frame[..frame.len() - 4] } else { frame };
    match kind {
        CaptureKind::Beacon => {
            BEACON_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        CaptureKind::ProbeResponse => {
            PROBE_RESP_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        CaptureKind::Eapol => {
            EAPOL_COUNT.fetch_add(1, Ordering::Relaxed);
        }
    }
    if (1..=14).contains(&channel) {
        CHANNEL_COUNTS[(channel - 1) as usize].fetch_add(1, Ordering::Relaxed);
    }
    let (incl_len, orig_len) = snap_frame_len(data.len());
    if !push_slot(&data[..incl_len as usize], orig_len, ts_sec, ts_usec, kind) {
        DROPPED_COUNT.fetch_add(1, Ordering::Relaxed);
        return Some(kind);
    }
    CAPTURED_COUNT.fetch_add(1, Ordering::Relaxed);
    Some(kind)
}

#[cfg(any(target_arch = "xtensa", test))]
fn push_slot(
    data: &[u8],
    orig_len: u16,
    ts_sec: u32,
    ts_usec: u32,
    kind: CaptureKind,
) -> bool {
    with_ring(|slot| match slot.as_mut() {
        Some(ring) => ring.push(data, orig_len, ts_sec, ts_usec, kind),
        None => false,
    })
}

#[cfg(any(target_arch = "xtensa", test))]
fn pop_slot() -> Option<Slot> {
    with_ring(|slot| slot.as_mut().and_then(PcapRing::pop))
}

#[cfg(any(target_arch = "xtensa", test))]
pub fn ring_fill() -> usize {
    with_ring(|slot| slot.as_ref().map_or(0, |r| r.count))
}

#[cfg(any(target_arch = "xtensa", test))]
#[allow(dead_code)]
pub fn ring_capacity() -> usize {
    with_ring(|slot| slot.as_ref().map_or(0, |r| r.capacity))
}

/// True once the ring reaches its cooperative flush watermark (`FLUSH_THRESHOLD_SLOTS`
/// for the 256-slot PSRAM ring, or 75% of capacity for smaller fallback rings).
#[cfg(any(target_arch = "xtensa", test))]
pub fn should_flush() -> bool {
    with_ring(|slot| match slot.as_ref() {
        Some(ring) => {
            let threshold = flush_threshold_for_capacity(ring.capacity);
            threshold > 0 && ring.count >= threshold
        }
        None => false,
    })
}

#[cfg(target_arch = "xtensa")]
#[allow(dead_code)]
pub fn packet_count() -> u32 {
    CAPTURED_COUNT.load(Ordering::Relaxed)
}

#[cfg(target_arch = "xtensa")]
#[allow(dead_code)]
pub fn channel_packet_count(channel: u8) -> u32 {
    if (1..=14).contains(&channel) {
        CHANNEL_COUNTS[(channel - 1) as usize].load(Ordering::Relaxed)
    } else {
        0
    }
}

#[cfg(any(target_arch = "xtensa", test))]
pub fn stats() -> PcapStats {
    PcapStats {
        beacons: BEACON_COUNT.load(Ordering::Relaxed),
        probe_responses: PROBE_RESP_COUNT.load(Ordering::Relaxed),
        eapol: EAPOL_COUNT.load(Ordering::Relaxed),
        captured: CAPTURED_COUNT.load(Ordering::Relaxed),
        dropped: DROPPED_COUNT.load(Ordering::Relaxed),
        written_packets: WRITTEN_PACKETS.load(Ordering::Relaxed),
        written_bytes: WRITTEN_BYTES.load(Ordering::Relaxed),
        flushes: FLUSH_COUNT.load(Ordering::Relaxed),
    }
}

/// Standard 24-byte libpcap global header (LINKTYPE_IEEE802_11 = 105).
pub fn global_header() -> [u8; GLOBAL_HDR_LEN] {
    let mut hdr = [0u8; GLOBAL_HDR_LEN];
    hdr[0..4].copy_from_slice(&PCAP_MAGIC.to_le_bytes());
    hdr[4..6].copy_from_slice(&PCAP_VERSION_MAJOR.to_le_bytes());
    hdr[6..8].copy_from_slice(&PCAP_VERSION_MINOR.to_le_bytes());
    hdr[16..20].copy_from_slice(&PCAP_SNAPLEN.to_le_bytes());
    hdr[20..24].copy_from_slice(&LINKTYPE_IEEE802_11.to_le_bytes());
    hdr
}

/// Builds an 8.3 capture filename, e.g. `CAP_0001.PCA`.
pub fn capture_filename(seq: u16) -> String<16> {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut name = String::<16>::new();
    let _ = name.push_str("CAP_");
    for shift in [12, 8, 4, 0] {
        let _ = name.push(HEX[((seq >> shift) & 0xF) as usize] as char);
    }
    let _ = name.push_str(".PCA");
    name
}

pub fn rec_header(ts_sec: u32, ts_usec: u32, incl_len: u16, orig_len: u16) -> [u8; REC_HDR_LEN] {
    let mut hdr = [0u8; REC_HDR_LEN];
    hdr[0..4].copy_from_slice(&ts_sec.to_le_bytes());
    hdr[4..8].copy_from_slice(&ts_usec.to_le_bytes());
    hdr[8..12].copy_from_slice(&(incl_len as u32).to_le_bytes());
    hdr[12..16].copy_from_slice(&(orig_len as u32).to_le_bytes());
    hdr
}

#[cfg(target_arch = "xtensa")]
async fn sd_rpc(req: WebUiSdRequest) -> Option<WebUiSdResponse> {
    webui_sd_rpc(req).await
}

#[cfg(target_arch = "xtensa")]
async fn write_chunk(data: &[u8], filename: &String<16>, truncate: bool) -> bool {
    let mut path = String::<128>::new();
    let _ = path.push_str(PCAP_DIR);
    let mut name = String::<64>::new();
    let _ = name.push_str(filename.as_str());
    matches!(
        webui_sd_rpc_write(
            data,
            WebUiSdRequest::WriteChunk {
                path,
                filename: name,
                len: data.len() as u16,
                truncate,
            },
        )
        .await,
        Some(WebUiSdResponse::Ok(true))
    )
}

#[cfg(target_arch = "xtensa")]
async fn dir_exists(dir_path: &str) -> bool {
    let mut path = String::<128>::new();
    if path.push_str(dir_path).is_err() {
        return false;
    }
    matches!(
        sd_rpc(WebUiSdRequest::ListDir { path }).await,
        Some(WebUiSdResponse::DirListed { ok: true })
    )
}

#[cfg(target_arch = "xtensa")]
async fn file_exists(filename: &String<16>) -> bool {
    let mut path = String::<128>::new();
    let mut name = String::<64>::new();
    if path.push_str(PCAP_DIR).is_err() || name.push_str(filename.as_str()).is_err() {
        return false;
    }
    matches!(
        sd_rpc(WebUiSdRequest::FileLength {
            path,
            filename: name,
        })
        .await,
        Some(WebUiSdResponse::FileLength(Some(_)))
    )
}

#[cfg(target_arch = "xtensa")]
async fn ensure_pcap_dir() -> bool {
    if SESSION_OPEN.load(Ordering::Relaxed) {
        return true;
    }
    if dir_exists(PCAP_DIR).await {
        SESSION_OPEN.store(true, Ordering::Relaxed);
        return true;
    }
    let mut path = String::<128>::new();
    let mut dirname = String::<16>::new();
    if path.push_str("/ether").is_ok() && dirname.push_str("pcaps").is_ok() {
        let _ = STORAGE_COMMANDS.try_send(StorageCommand::MakeDir {
            path,
            dirname,
            page: 0,
        });
    }
    for _ in 0..25 {
        Timer::after(Duration::from_millis(20)).await;
        if dir_exists(PCAP_DIR).await {
            SESSION_OPEN.store(true, Ordering::Relaxed);
            return true;
        }
    }
    false
}

#[cfg(target_arch = "xtensa")]
async fn next_available_seq() -> u16 {
    let mut seq = CAPTURE_SEQ.load(Ordering::Relaxed).max(1);
    for _ in 0..1024 {
        let name = capture_filename(seq);
        if !file_exists(&name).await {
            break;
        }
        seq = seq.wrapping_add(1).max(1);
        yield_now().await;
    }
    CAPTURE_SEQ.store(seq.wrapping_add(1).max(1), Ordering::Relaxed);
    seq
}

/// Cooperative chunk flush. No-op until `should_flush()` (18/24 slots) unless
/// `force`. Drains the ring into 512 B `storage_task` chunks, yielding between
/// chunks. `force=true` closes the session (next flush opens `CAP_<seq+1>.PCA`).
/// Returns packets written by this call.
#[cfg(target_arch = "xtensa")]
pub async fn flush_pending(force: bool) -> Result<u32, ()> {
    if ring_fill() == 0 && !force {
        return Ok(0);
    }
    if !force && !should_flush() {
        return Ok(0);
    }
    let mut state = WRITER.lock().await;
    if ring_fill() == 0 {
        if force {
            state.file_started = false;
            state.header_written = false;
            SESSION_OPEN.store(false, Ordering::Relaxed);
        }
        return Ok(0);
    }
    if !state.file_started {
        if !ensure_pcap_dir().await {
            if force {
                state.file_started = false;
                state.header_written = false;
                SESSION_OPEN.store(false, Ordering::Relaxed);
            }
            return Err(());
        }
        state.seq = next_available_seq().await;
        state.header_written = false;
        state.file_started = true;
    }
    let filename = capture_filename(state.seq);
    let mut chunk = [0u8; SD_CHUNK_BYTES];
    let mut chunk_len = 0usize;
    let mut pending_pkts = 0u32;
    let mut written = 0u32;
    let max_pops = if force {
        usize::MAX
    } else {
        FLUSH_BATCH_MAX_SLOTS
    };
    let mut popped = 0usize;
    if !state.header_written {
        chunk[..GLOBAL_HDR_LEN].copy_from_slice(&global_header());
        chunk_len = GLOBAL_HDR_LEN;
    }
    while popped < max_pops {
        let Some(slot) = pop_slot() else { break };
        popped += 1;
        let incl_usize = slot.incl_len as usize;
        let rec_len = REC_HDR_LEN + incl_usize;
        if chunk_len + rec_len > SD_CHUNK_BYTES {
            if !write_chunk(&chunk[..chunk_len], &filename, !state.header_written).await {
                DROPPED_COUNT.fetch_add(pending_pkts + 1, Ordering::Relaxed);
                if force {
                    state.file_started = false;
                    state.header_written = false;
                    SESSION_OPEN.store(false, Ordering::Relaxed);
                }
                return Err(());
            }
            state.header_written = true;
            WRITTEN_PACKETS.fetch_add(pending_pkts, Ordering::Relaxed);
            WRITTEN_BYTES.fetch_add(chunk_len as u32, Ordering::Relaxed);
            written += pending_pkts;
            pending_pkts = 0;
            chunk_len = 0;
            yield_now().await;
        }
        chunk[chunk_len..chunk_len + REC_HDR_LEN].copy_from_slice(&rec_header(
            slot.ts_sec,
            slot.ts_usec,
            slot.incl_len,
            slot.orig_len,
        ));
        chunk_len += REC_HDR_LEN;
        chunk[chunk_len..chunk_len + incl_usize]
            .copy_from_slice(&slot.data[..incl_usize]);
        chunk_len += incl_usize;
        pending_pkts += 1;
    }
    if chunk_len > 0 {
        if !write_chunk(&chunk[..chunk_len], &filename, !state.header_written).await {
            DROPPED_COUNT.fetch_add(pending_pkts, Ordering::Relaxed);
            if force {
                state.file_started = false;
                state.header_written = false;
                SESSION_OPEN.store(false, Ordering::Relaxed);
            }
            return Err(());
        }
        state.header_written = true;
        WRITTEN_PACKETS.fetch_add(pending_pkts, Ordering::Relaxed);
        WRITTEN_BYTES.fetch_add(chunk_len as u32, Ordering::Relaxed);
        written += pending_pkts;
    }
    FLUSH_COUNT.fetch_add(1, Ordering::Relaxed);
    if force {
        state.file_started = false;
        state.header_written = false;
        SESSION_OPEN.store(false, Ordering::Relaxed);
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_beacon_and_qos_eapol_frames() {
        // Minimal 24-byte Beacon frame (type=0, subtype=8 -> fc0=0x80)
        let mut beacon = [0u8; 36];
        beacon[0] = 0x80;
        assert_eq!(classify_frame(&beacon), Some(CaptureKind::Beacon));

        // Probe Response (type=0, subtype=5 -> fc0=0x50)
        let mut probe_resp = [0u8; 36];
        probe_resp[0] = 0x50;
        assert_eq!(classify_frame(&probe_resp), Some(CaptureKind::ProbeResponse));

        // QoS Data EAPOL (type=2, subtype=8..=11 -> fc0 = (subtype << 4) | 0x08)
        let llc_eapol = [0xAA, 0xAA, 0x03, 0x00, 0x00, 0x00, 0x88, 0x8E];
        for subtype in 8u8..=11u8 {
            let mut qos_eapol = [0u8; 40];
            qos_eapol[0] = (subtype << 4) | 0x08;
            qos_eapol[1] = 0x02; // FromDS
            // 24-byte MAC header + 2-byte QoS control = offset 26
            qos_eapol[26..34].copy_from_slice(&llc_eapol);
            assert_eq!(classify_frame(&qos_eapol), Some(CaptureKind::Eapol));
        }

        // Non-EAPOL QoS Data (IPv4 0x0800) should be ignored
        let mut qos_ip = [0u8; 40];
        qos_ip[0] = 0x88;
        qos_ip[26..34].copy_from_slice(&[0xAA, 0xAA, 0x03, 0x00, 0x00, 0x00, 0x08, 0x00]);
        assert_eq!(classify_frame(&qos_ip), None);
    }

    #[test]
    fn pcap_global_header_matches_libpcap_ieee80211() {
        let hdr = global_header();
        assert_eq!(hdr.len(), GLOBAL_HDR_LEN);
        assert_eq!(u32::from_le_bytes(hdr[0..4].try_into().unwrap()), PCAP_MAGIC);
        assert_eq!(u16::from_le_bytes(hdr[4..6].try_into().unwrap()), PCAP_VERSION_MAJOR);
        assert_eq!(u16::from_le_bytes(hdr[6..8].try_into().unwrap()), PCAP_VERSION_MINOR);
        assert_eq!(u32::from_le_bytes(hdr[12..16].try_into().unwrap()), 0);
        assert_eq!(u32::from_le_bytes(hdr[16..20].try_into().unwrap()), PCAP_SNAPLEN);
        assert_eq!(u32::from_le_bytes(hdr[20..24].try_into().unwrap()), LINKTYPE_IEEE802_11);
    }

    #[test]
    fn snap_truncation_preserves_orig_len_for_oversized_beacons() {
        // Short EAPOL frame <= SLOT_BYTES (320 B): incl_len == orig_len
        let (incl_short, orig_short) = snap_frame_len(154);
        assert_eq!(incl_short, 154);
        assert_eq!(orig_short, 154);
        let rh_short = rec_header(12, 345_678, incl_short, orig_short);
        assert_eq!(u32::from_le_bytes(rh_short[8..12].try_into().unwrap()), 154);
        assert_eq!(u32::from_le_bytes(rh_short[12..16].try_into().unwrap()), 154);

        // Long Wi-Fi 6 / WPA3 Beacon > SLOT_BYTES (420 B): snap-truncated to 320 B, orig_len = 420 B
        let (incl_long, orig_long) = snap_frame_len(420);
        assert_eq!(incl_long, SLOT_BYTES as u16);
        assert_eq!(orig_long, 420);
        let rh_long = rec_header(99, 1_000, incl_long, orig_long);
        assert_eq!(u32::from_le_bytes(rh_long[0..4].try_into().unwrap()), 99);
        assert_eq!(u32::from_le_bytes(rh_long[4..8].try_into().unwrap()), 1_000);
        assert_eq!(
            u32::from_le_bytes(rh_long[8..12].try_into().unwrap()),
            SLOT_BYTES as u32
        );
        assert_eq!(u32::from_le_bytes(rh_long[12..16].try_into().unwrap()), 420);
    }

    #[test]
    fn pcap_ring_open_close_burst_overflow_and_drain() {
        let mut beacon = [0u8; 40];
        beacon[0] = 0x80; // Beacon
        beacon[10] = 0xDE;
        beacon[11] = 0xAD;

        // Closed ring: on_rx_frame is a safe no-op and does not allocate or increment counters.
        close_pcap_ring();
        assert_eq!(ring_capacity(), 0);
        assert_eq!(ring_fill(), 0);
        assert!(!should_flush());
        let before_closed = stats();
        assert_eq!(on_rx_frame(&beacon, 1, 100, 6), None);
        assert_eq!(stats(), before_closed);

        // Open 256-slot ring, verify capacity and flush thresholds.
        assert!(open_pcap_ring());
        assert_eq!(ring_capacity(), RING_SLOTS);
        assert_eq!(ring_fill(), 0);
        assert!(!should_flush());
        assert_eq!(flush_threshold_for_capacity(RING_SLOTS), FLUSH_THRESHOLD_SLOTS);
        assert_eq!(flush_threshold_for_capacity(FALLBACK_RING_SLOTS), 12);

        let base = stats();
        // Push up to FLUSH_THRESHOLD_SLOTS - 1 -> should_flush() remains false.
        for i in 0..(FLUSH_THRESHOLD_SLOTS - 1) {
            assert_eq!(
                on_rx_frame(&beacon, 10, i as u32, 1),
                Some(CaptureKind::Beacon)
            );
        }
        assert!(!should_flush());
        // Reaching FLUSH_THRESHOLD_SLOTS flips should_flush() to true.
        assert_eq!(
            on_rx_frame(&beacon, 10, 999, 1),
            Some(CaptureKind::Beacon)
        );
        assert!(should_flush());

        // Fill remaining capacity up to RING_SLOTS (256), then push 5 overflow frames.
        for i in FLUSH_THRESHOLD_SLOTS..RING_SLOTS {
            assert_eq!(
                on_rx_frame(&beacon, 11, i as u32, 6),
                Some(CaptureKind::Beacon)
            );
        }
        assert_eq!(ring_fill(), RING_SLOTS);
        for i in 0..5 {
            assert_eq!(
                on_rx_frame(&beacon, 12, i, 11),
                Some(CaptureKind::Beacon)
            );
        }
        let after_burst = stats();
        assert_eq!(after_burst.captured - base.captured, RING_SLOTS as u32);
        assert_eq!(after_burst.dropped - base.dropped, 5);
        assert_eq!(ring_fill(), RING_SLOTS);

        // Drain all RING_SLOTS frames in FIFO order and verify FCS-stripped payload integrity.
        let mut drained = 0usize;
        while let Some(slot) = pop_slot() {
            assert_eq!(slot.kind, CaptureKind::Beacon);
            assert_eq!(slot.incl_len, 36); // 40 - 4-byte FCS
            assert_eq!(slot.data[10], 0xDE);
            assert_eq!(slot.data[11], 0xAD);
            drained += 1;
        }
        assert_eq!(drained, RING_SLOTS);
        assert_eq!(ring_fill(), 0);
        assert!(!should_flush());

        // Close ring and confirm capacity returns to 0 and subsequent on_rx_frame is a no-op.
        close_pcap_ring();
        assert_eq!(ring_capacity(), 0);
        assert_eq!(on_rx_frame(&beacon, 13, 0, 1), None);
    }
}
