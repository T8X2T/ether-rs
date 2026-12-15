//! Zero-heap PCAP capture: bounded ring buffer fed from the promiscuous RX
//! callback (never blocks on SD), drained cooperatively to
//! `/ether/pcaps/CAP_XXXX.PCA` (8.3) via the chunked `WEBUI_SD_REQ` bridge
//! (`WEBUI_SD_BUF` 512 B staging + `WriteChunk`), i.e. the `storage_task` path.
//!
//! Captured frames: Beacon / Probe-Response (SSID/BSSID context) and Data
//! frames carrying EAPOL (EtherType `0x888E`, 4-way handshake / PMKID).

#[cfg(target_arch = "xtensa")]
use crate::sys::bus::{
    STORAGE_COMMANDS, StorageCommand, WebUiSdRequest, WebUiSdResponse, webui_sd_rpc,
    webui_sd_rpc_write,
};
#[cfg(target_arch = "xtensa")]
use core::cell::RefCell;
#[cfg(target_arch = "xtensa")]
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU16, Ordering};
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

pub const RING_SLOTS: usize = 24;
pub const SLOT_BYTES: usize = 320;
pub const FLUSH_THRESHOLD_SLOTS: usize = 18;
pub const PCAP_DIR: &str = "/ether/pcaps";
pub const PCAP_MAGIC: u32 = 0xA1B2_C3D4;
pub const PCAP_VERSION_MAJOR: u16 = 2;
pub const PCAP_VERSION_MINOR: u16 = 4;
pub const PCAP_SNAPLEN: u32 = 2500;
pub const LINKTYPE_IEEE802_11: u32 = 105;
pub const GLOBAL_HDR_LEN: usize = 24;
pub const REC_HDR_LEN: usize = 16;
pub const SD_CHUNK_BYTES: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureKind {
    Beacon,
    ProbeResponse,
    Eapol,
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

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Copy)]
struct Slot {
    ts_sec: u32,
    ts_usec: u32,
    incl_len: u16,
    orig_len: u16,
    kind: CaptureKind,
    data: [u8; SLOT_BYTES],
}

#[cfg(target_arch = "xtensa")]
const EMPTY_SLOT: Slot = Slot {
    ts_sec: 0,
    ts_usec: 0,
    incl_len: 0,
    orig_len: 0,
    kind: CaptureKind::Beacon,
    data: [0u8; SLOT_BYTES],
};

#[cfg(target_arch = "xtensa")]
struct Ring {
    slots: [Slot; RING_SLOTS],
    head: usize,
    tail: usize,
    count: usize,
}

#[cfg(target_arch = "xtensa")]
impl Ring {
    const fn new() -> Self {
        Self {
            slots: [EMPTY_SLOT; RING_SLOTS],
            head: 0,
            tail: 0,
            count: 0,
        }
    }
}

#[cfg(target_arch = "xtensa")]
static RING: BlockingMutex<CriticalSectionRawMutex, RefCell<Ring>> =
    BlockingMutex::new(RefCell::new(Ring::new()));

#[cfg(target_arch = "xtensa")]
static BEACON_COUNT: AtomicU32 = AtomicU32::new(0);
#[cfg(target_arch = "xtensa")]
static PROBE_RESP_COUNT: AtomicU32 = AtomicU32::new(0);
#[cfg(target_arch = "xtensa")]
static EAPOL_COUNT: AtomicU32 = AtomicU32::new(0);
#[cfg(target_arch = "xtensa")]
static CAPTURED_COUNT: AtomicU32 = AtomicU32::new(0);
#[cfg(target_arch = "xtensa")]
static DROPPED_COUNT: AtomicU32 = AtomicU32::new(0);
#[cfg(target_arch = "xtensa")]
static WRITTEN_PACKETS: AtomicU32 = AtomicU32::new(0);
#[cfg(target_arch = "xtensa")]
static WRITTEN_BYTES: AtomicU32 = AtomicU32::new(0);
#[cfg(target_arch = "xtensa")]
static FLUSH_COUNT: AtomicU32 = AtomicU32::new(0);
#[cfg(target_arch = "xtensa")]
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
#[cfg(target_arch = "xtensa")]
pub static PCAP_ACTIVE: AtomicBool = AtomicBool::new(false);

#[cfg(target_arch = "xtensa")]
pub fn set_active(active: bool) {
    PCAP_ACTIVE.store(active, Ordering::Relaxed);
}

#[cfg(target_arch = "xtensa")]
pub fn is_active() -> bool {
    PCAP_ACTIVE.load(Ordering::Relaxed)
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
/// to `SLOT_BYTES`, and try-pushes into the ring. Never blocks; drops only when full.
#[cfg(target_arch = "xtensa")]
pub fn on_rx_frame(frame: &[u8], ts_sec: u32, ts_usec: u32, channel: u8) -> Option<CaptureKind> {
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

#[cfg(target_arch = "xtensa")]
fn push_slot(
    data: &[u8],
    orig_len: u16,
    ts_sec: u32,
    ts_usec: u32,
    kind: CaptureKind,
) -> bool {
    RING.lock(|cell| {
        let mut ring = cell.borrow_mut();
        if ring.count >= RING_SLOTS {
            return false;
        }
        let head = ring.head;
        let slot = &mut ring.slots[head];
        slot.ts_sec = ts_sec;
        slot.ts_usec = ts_usec;
        slot.incl_len = data.len() as u16;
        slot.orig_len = orig_len;
        slot.kind = kind;
        slot.data[..data.len()].copy_from_slice(data);
        ring.head = (ring.head + 1) % RING_SLOTS;
        ring.count += 1;
        true
    })
}

#[cfg(target_arch = "xtensa")]
fn pop_slot() -> Option<Slot> {
    RING.lock(|cell| {
        let mut ring = cell.borrow_mut();
        if ring.count == 0 {
            return None;
        }
        let slot = ring.slots[ring.tail];
        ring.tail = (ring.tail + 1) % RING_SLOTS;
        ring.count -= 1;
        Some(slot)
    })
}

#[cfg(target_arch = "xtensa")]
pub fn ring_fill() -> usize {
    RING.lock(|cell| cell.borrow().count)
}

#[cfg(target_arch = "xtensa")]
#[allow(dead_code)]
pub const fn ring_capacity() -> usize {
    RING_SLOTS
}

/// True once `FLUSH_THRESHOLD_SLOTS` frames await draining.
#[cfg(target_arch = "xtensa")]
pub fn should_flush() -> bool {
    ring_fill() >= FLUSH_THRESHOLD_SLOTS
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

#[cfg(target_arch = "xtensa")]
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
    let max_pops = if force { usize::MAX } else { RING_SLOTS };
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
}
