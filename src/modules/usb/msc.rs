//! USB Mass Storage Class (MSC) Bulk-Only Transport (BOT 1.0) + SCSI Transparent Command Set.
//!
//! Exposes raw 512-byte SD card sectors over USB Full-Speed Bulk IN/OUT (64-byte packets).
//! The BOT/SCSI state machine (`MscEngine`) is transport-agnostic and host-testable; on ESP32-S3,
//! `MscClass` binds it to `embassy-usb` with either:
//! - Direct multi-block (`CMD17`/`CMD18`/`CMD24`/`CMD25`) `EspSdCard` I/O (Dedicated USB Storage Mode)
//! - Cooperative `storage_task` RPC (normal composite HID + MSC mode)

pub const USB_CLASS_MSC: u8 = 0x08;
pub const USB_SUBCLASS_SCSI: u8 = 0x06;
pub const USB_PROTOCOL_BOT: u8 = 0x50;

pub const MSC_REQ_GET_MAX_LUN: u8 = 0xFE;
pub const MSC_REQ_BOMSR: u8 = 0xFF;

pub const CBW_SIGNATURE: u32 = 0x4342_5355; // "USBC"
pub const CSW_SIGNATURE: u32 = 0x5342_5355; // "USBS"
pub const CBW_LEN: usize = 31;
pub const CSW_LEN: usize = 13;

pub const CSW_STATUS_PASSED: u8 = 0x00;
pub const CSW_STATUS_FAILED: u8 = 0x01;

pub const SCSI_TEST_UNIT_READY: u8 = 0x00;
pub const SCSI_REQUEST_SENSE: u8 = 0x03;
pub const SCSI_INQUIRY: u8 = 0x12;
pub const SCSI_MODE_SENSE_6: u8 = 0x1A;
pub const SCSI_START_STOP_UNIT: u8 = 0x1B;
pub const SCSI_PREVENT_ALLOW_MEDIUM_REMOVAL: u8 = 0x1E;
pub const SCSI_READ_FORMAT_CAPACITIES: u8 = 0x23;
pub const SCSI_READ_CAPACITY_10: u8 = 0x25;
pub const SCSI_READ_10: u8 = 0x28;
pub const SCSI_WRITE_10: u8 = 0x2A;
pub const SCSI_VERIFY_10: u8 = 0x2F;
pub const SCSI_SYNCHRONIZE_CACHE_10: u8 = 0x35;
pub const SCSI_MODE_SENSE_10: u8 = 0x5A;

pub const SECTOR_SIZE: u32 = 512;
pub const MSC_BATCH_BLOCKS: usize = 128; // 64 KiB per CMD18/CMD25 batch (heap-allocated in Dedicated MSC)

/// Returns `true` when a BOT Data-In transfer needs a 0-byte ZLP before the 13-byte CSW so the
/// host terminates its Bulk IN URB cleanly instead of consuming the CSW as Data-In payload.
///
/// When `sent_bytes == data_transfer_len`, NO ZLP is sent (even if a multiple of 64B, e.g. 512B).
pub const fn needs_data_in_zlp(data_transfer_len: u32, flags: u8, sent_bytes: u32) -> bool {
    (flags & 0x80) != 0
        && data_transfer_len > 0
        && sent_bytes < data_transfer_len
        && sent_bytes.is_multiple_of(64)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cbw {
    pub tag: u32,
    pub data_transfer_len: u32,
    pub flags: u8,
    pub lun: u8,
    pub cb_len: u8,
    pub cb: [u8; 16],
}

impl Cbw {
    pub fn parse(raw: &[u8]) -> Option<Self> {
        if raw.len() != CBW_LEN {
            return None;
        }
        let sig = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
        if sig != CBW_SIGNATURE {
            return None;
        }
        let tag = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
        let data_transfer_len = u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]);
        let flags = raw[12];
        let lun = raw[13] & 0x0F;
        let cb_len = raw[14] & 0x1F;
        if cb_len == 0 || cb_len > 16 {
            return None;
        }
        let mut cb = [0u8; 16];
        cb.copy_from_slice(&raw[15..31]);
        Some(Self {
            tag,
            data_transfer_len,
            flags,
            lun,
            cb_len,
            cb,
        })
    }

    pub const fn opcode(&self) -> u8 {
        self.cb[0]
    }

    pub const fn is_data_in(&self) -> bool {
        (self.flags & 0x80) != 0
    }

    /// Extracts `(lba, transfer_blocks)` for `READ(10)` / `WRITE(10)`.
    pub const fn rw10_params(&self) -> (u32, u16) {
        let lba = u32::from_be_bytes([self.cb[2], self.cb[3], self.cb[4], self.cb[5]]);
        let blocks = u16::from_be_bytes([self.cb[7], self.cb[8]]);
        (lba, blocks)
    }
}

pub fn build_csw(tag: u32, data_residue: u32, status: u8) -> [u8; CSW_LEN] {
    let mut out = [0u8; CSW_LEN];
    out[0..4].copy_from_slice(&CSW_SIGNATURE.to_le_bytes());
    out[4..8].copy_from_slice(&tag.to_le_bytes());
    out[8..12].copy_from_slice(&data_residue.to_le_bytes());
    out[12] = status;
    out
}

pub fn build_inquiry_response() -> [u8; 36] {
    let mut r = [0u8; 36];
    r[0] = 0x00; // Direct-access block device
    r[1] = 0x80; // Removable media (RMB=1)
    r[2] = 0x04; // SPC-2
    r[3] = 0x02; // Response data format = 2
    r[4] = 31; // Additional length
    r[8..16].copy_from_slice(b"ETHER-RS");
    r[16..32].copy_from_slice(b"T-Embed SD Card ");
    r[32..36].copy_from_slice(b"1.0 ");
    r
}

pub fn build_read_capacity_10(block_count: u32) -> [u8; 8] {
    let last_lba = block_count.saturating_sub(1);
    let mut out = [0u8; 8];
    out[0..4].copy_from_slice(&last_lba.to_be_bytes());
    out[4..8].copy_from_slice(&SECTOR_SIZE.to_be_bytes());
    out
}

pub fn build_read_format_capacities(block_count: u32) -> [u8; 12] {
    let mut out = [0u8; 12];
    out[3] = 8; // Capacity list length
    out[4..8].copy_from_slice(&block_count.to_be_bytes());
    out[8] = 0x02; // Formatted media descriptor
    out[9..12].copy_from_slice(&[0x00, 0x02, 0x00]); // 512 bytes/block
    out
}

pub fn build_request_sense(sense_key: u8, asc: u8, ascq: u8) -> [u8; 18] {
    let mut out = [0u8; 18];
    out[0] = 0x70; // Fixed format, current errors
    out[2] = sense_key & 0x0F;
    out[7] = 10; // Additional sense length
    out[12] = asc;
    out[13] = ascq;
    out
}

/// Matches a tagged MSC SD RPC response against the expected monotonic `req_id`,
/// discarding stale/late responses from earlier timed-out RPCs.
pub fn match_msc_rpc_response<T>(expected_req_id: u32, resp_req_id: u32, resp: T) -> Option<T> {
    if resp_req_id == expected_req_id {
        Some(resp)
    } else {
        None
    }
}

/// Evaluates BOT class-specific control IN request (`GET_MAX_LUN = 0xFE`).
pub fn handle_bot_control_in(request: u8, buf: &mut [u8]) -> Option<usize> {
    if request == MSC_REQ_GET_MAX_LUN && !buf.is_empty() {
        buf[0] = 0; // Single LUN (LUN 0)
        Some(1)
    } else {
        None
    }
}

/// Evaluates BOT class-specific control OUT request (`BULK_ONLY_MASS_STORAGE_RESET = 0xFF`).
pub const fn is_valid_bomsr(request: u8, value: u16, length: u16) -> bool {
    request == MSC_REQ_BOMSR && value == 0 && length == 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BulkError {
    Disabled,
    Timeout,
}

/// Computes the batch Bulk-OUT timeout in milliseconds for `block_count` 512-byte sectors.
/// Uses a 5 s base timeout plus 50 ms per sector so large 64 KiB batches never spuriously time
/// out on a busy host while stalled transfers still abort cleanly.
pub const fn batch_out_timeout_ms(block_count: usize) -> u64 {
    5_000 + (block_count as u64) * 50
}

#[allow(async_fn_in_trait)]
pub trait MscBulkIo {
    async fn wait_enabled(&mut self);
    async fn read_cbw(&mut self, buf: &mut [u8; 64]) -> Result<usize, BulkError>;
    async fn read_data_out(&mut self, buf: &mut [u8]) -> Result<usize, BulkError>;
    async fn write_data_in(&mut self, data: &[u8]) -> Result<(), BulkError>;
    async fn write_zlp(&mut self) -> Result<(), BulkError>;
    async fn yield_now(&mut self);
    fn bot_reset_generation(&self) -> u32;
    async fn wait_for_bot_reset(&mut self, prev_generation: u32);

    /// Reads an entire batch of 512-byte sectors from Bulk OUT. Implementations hoist timeouts
    /// out of the 64-byte USB packet inner loop so large batches register a single timer.
    async fn read_blocks_out(&mut self, blocks: &mut [[u8; 512]]) -> Result<u32, (u32, BulkError)> {
        let mut total = 0u32;
        for sec in blocks.iter_mut() {
            let mut off = 0usize;
            while off < sec.len() {
                let end = (off + 64).min(sec.len());
                match self.read_data_out(&mut sec[off..end]).await {
                    Ok(n) if n > 0 => {
                        off += n;
                        total = total.saturating_add(n as u32);
                    }
                    Ok(_) => return Err((total, BulkError::Disabled)),
                    Err(e) => return Err((total, e)),
                }
            }
        }
        Ok(total)
    }

    /// Writes an entire batch of 512-byte sectors to Bulk IN.
    async fn write_blocks_in(&mut self, blocks: &[[u8; 512]]) -> Result<u32, (u32, BulkError)> {
        let mut total = 0u32;
        for sec in blocks.iter() {
            if let Err(e) = self.write_data_in(sec).await {
                return Err((total, e));
            }
            total = total.saturating_add(SECTOR_SIZE);
        }
        Ok(total)
    }

    /// Drains `rem` Bulk-OUT bytes into a discard buffer (used on BOT error recovery).
    async fn drain_data_out(&mut self, mut rem: u32) -> bool {
        let mut discard = [0u8; 64];
        while rem > 0 {
            let want = (rem as usize).min(discard.len());
            match self.read_data_out(&mut discard[..want]).await {
                Ok(n) if n > 0 => rem = rem.saturating_sub(n as u32),
                _ => return false,
            }
        }
        true
    }
}

#[allow(async_fn_in_trait)]
pub trait MscBlockBackend {
    fn is_mounted(&self) -> bool;
    fn allow_host_eject(&self) -> bool;
    fn on_host_eject(&mut self, _start: bool) {}
    fn on_command(&mut self, _opcode: u8) {}
    fn on_read_cmd(&mut self) {}
    fn on_write_cmd(&mut self) {}
    fn on_sectors_read(&mut self, _count: u32) {}
    fn on_sectors_written(&mut self, _count: u32) {}
    fn on_io_error(&mut self) {}
    async fn query_blocks(&mut self) -> u32;
    async fn read_blocks(&mut self, start_lba: u32, blocks: &mut [[u8; 512]]) -> bool;
    async fn write_blocks(&mut self, start_lba: u32, blocks: &[[u8; 512]]) -> bool;
}

/// Polls two independent futures concurrently until both complete (zero-dependency `no_std` join).
async fn join2<F1: core::future::Future, F2: core::future::Future>(
    fut1: F1,
    fut2: F2,
) -> (F1::Output, F2::Output) {
    let mut fut1 = core::pin::pin!(fut1);
    let mut fut2 = core::pin::pin!(fut2);
    let mut out1: Option<F1::Output> = None;
    let mut out2: Option<F2::Output> = None;

    core::future::poll_fn(|cx| {
        if out1.is_none()
            && let core::task::Poll::Ready(v) = fut1.as_mut().poll(cx)
        {
            out1 = Some(v);
        }
        if out2.is_none()
            && let core::task::Poll::Ready(v) = fut2.as_mut().poll(cx)
        {
            out2 = Some(v);
        }
        if out1.is_some()
            && out2.is_some()
            && let (Some(v1), Some(v2)) = (out1.take(), out2.take())
        {
            return core::task::Poll::Ready((v1, v2));
        }
        core::task::Poll::Pending
    })
    .await
}

/// Transport-agnostic USB MSC BOT 1.0 + SCSI command engine.
pub struct MscEngine {
    sense: (u8, u8, u8),
    was_mounted: bool,
    unit_attention: bool,
    ejected: bool,
    last_reset_gen: u32,
    cached_blocks: u32,
}

impl MscEngine {
    pub const fn new() -> Self {
        Self {
            sense: (0, 0, 0),
            was_mounted: false,
            unit_attention: false,
            ejected: false,
            last_reset_gen: 0,
            cached_blocks: 0,
        }
    }

    /// Pre-populates block count when booting directly into Dedicated USB Storage Mode so the
    /// host OS sees ready media immediately on enumeration without a spurious Unit Attention.
    pub fn set_initial_blocks(&mut self, blocks: u32) {
        if blocks > 0 {
            self.was_mounted = true;
            self.unit_attention = false;
            self.ejected = false;
            self.cached_blocks = blocks;
        }
    }

    #[cfg(test)]
    pub const fn sense(&self) -> (u8, u8, u8) {
        self.sense
    }

    #[cfg(test)]
    pub const fn is_ejected(&self) -> bool {
        self.ejected
    }

    async fn send_csw<I: MscBulkIo>(&self, io: &mut I, tag: u32, residue: u32, status: u8) {
        let csw = build_csw(tag, residue, status);
        let _ = io.write_data_in(&csw).await;
    }

    async fn finish_data_in<I: MscBulkIo>(
        &self,
        io: &mut I,
        cbw: &Cbw,
        sent_bytes: u32,
        status: u8,
    ) {
        if needs_data_in_zlp(cbw.data_transfer_len, cbw.flags, sent_bytes) {
            let _ = io.write_zlp().await;
        }
        let residue = cbw.data_transfer_len.saturating_sub(sent_bytes);
        self.send_csw(io, cbw.tag, residue, status).await;
    }

    async fn drain_out_bytes<I: MscBulkIo>(&self, io: &mut I, rem: u32) -> bool {
        io.drain_data_out(rem).await
    }

    async fn drain_out_or_wait_reset<I: MscBulkIo>(
        &self,
        io: &mut I,
        cbw: &Cbw,
        reset_gen: u32,
    ) -> Option<u32> {
        if cbw.data_transfer_len > 0 && !cbw.is_data_in() {
            if self.drain_out_bytes(io, cbw.data_transfer_len).await {
                Some(0)
            } else {
                io.wait_for_bot_reset(reset_gen).await;
                None
            }
        } else {
            Some(cbw.data_transfer_len)
        }
    }

    /// Waits for endpoints, reads and validates one CBW, refreshes mount/reset state, and rejects
    /// non-zero LUNs. Returns `Some((cbw, mounted, reset_gen))` when ready for SCSI dispatch.
    async fn prepare_cbw<I: MscBulkIo, B: MscBlockBackend>(
        &mut self,
        io: &mut I,
        backend: &mut B,
    ) -> Option<(Cbw, bool, u32)> {
        io.wait_enabled().await;

        let mut cbw_buf = [0u8; 64];
        let n = match io.read_cbw(&mut cbw_buf).await {
            Ok(n) => n,
            Err(_) => return None,
        };
        let cbw = Cbw::parse(&cbw_buf[..n])?;
        backend.on_command(cbw.opcode());
        let reset_gen = io.bot_reset_generation();
        if reset_gen != self.last_reset_gen {
            self.last_reset_gen = reset_gen;
            self.ejected = false;
            self.sense = (0, 0, 0);
            self.was_mounted = false;
            self.unit_attention = false;
            self.cached_blocks = 0;
        }

        let mounted = backend.is_mounted() && !self.ejected;
        if mounted && !self.was_mounted {
            self.was_mounted = true;
            self.unit_attention = true;
            self.cached_blocks = backend.query_blocks().await;
        } else if mounted && self.cached_blocks == 0 {
            self.cached_blocks = backend.query_blocks().await;
        } else if !mounted && self.was_mounted {
            self.was_mounted = false;
            self.unit_attention = false;
            self.cached_blocks = 0;
        }

        if cbw.lun != 0 {
            self.sense = (0x05, 0x25, 0x00); // Illegal Request - Logical Unit Not Supported
            if cbw.is_data_in() {
                self.finish_data_in(io, &cbw, 0, CSW_STATUS_FAILED).await;
            } else if let Some(residue) = self.drain_out_or_wait_reset(io, &cbw, reset_gen).await {
                self.send_csw(io, cbw.tag, residue, CSW_STATUS_FAILED).await;
            }
            return None;
        }

        Some((cbw, mounted, reset_gen))
    }

    async fn handle_non_rw10<I: MscBulkIo, B: MscBlockBackend>(
        &mut self,
        io: &mut I,
        backend: &mut B,
        cbw: &Cbw,
        mounted: bool,
        reset_gen: u32,
    ) {
        match cbw.opcode() {
            SCSI_INQUIRY => {
                let evpd = (cbw.cb[1] & 0x01) != 0;
                let cdb_alloc = u16::from_be_bytes([cbw.cb[3], cbw.cb[4]]) as usize;
                let alloc_len = if cdb_alloc > 0 {
                    (cbw.data_transfer_len as usize).min(cdb_alloc)
                } else {
                    cbw.data_transfer_len as usize
                };
                if evpd {
                    if cbw.cb[2] == 0x00 {
                        let vpd = [0x00u8, 0x00, 0x00, 0x01, 0x00];
                        let len = alloc_len.min(vpd.len());
                        let _ = io.write_data_in(&vpd[..len]).await;
                        self.finish_data_in(io, cbw, len as u32, CSW_STATUS_PASSED)
                            .await;
                    } else {
                        self.sense = (0x05, 0x24, 0x00); // Invalid Field in CDB
                        self.finish_data_in(io, cbw, 0, CSW_STATUS_FAILED).await;
                    }
                } else {
                    let resp = build_inquiry_response();
                    let len = alloc_len.min(resp.len());
                    let _ = io.write_data_in(&resp[..len]).await;
                    self.finish_data_in(io, cbw, len as u32, CSW_STATUS_PASSED)
                        .await;
                }
            }
            SCSI_REQUEST_SENSE => {
                let (sk, asc, ascq) = self.sense;
                self.sense = (0, 0, 0);
                let resp = build_request_sense(sk, asc, ascq);
                let cdb_alloc = cbw.cb[4] as usize;
                let alloc = if cdb_alloc > 0 {
                    (cbw.data_transfer_len as usize).min(cdb_alloc)
                } else {
                    cbw.data_transfer_len as usize
                };
                let len = alloc.min(resp.len());
                let _ = io.write_data_in(&resp[..len]).await;
                self.finish_data_in(io, cbw, len as u32, CSW_STATUS_PASSED)
                    .await;
            }
            SCSI_TEST_UNIT_READY => {
                if !mounted || self.cached_blocks == 0 {
                    self.sense = (0x02, 0x3A, 0x00); // Not Ready - Medium Not Present
                    self.send_csw(io, cbw.tag, 0, CSW_STATUS_FAILED).await;
                } else if self.unit_attention {
                    self.unit_attention = false;
                    self.sense = (0x06, 0x28, 0x00); // Unit Attention - Medium Changed
                    self.send_csw(io, cbw.tag, 0, CSW_STATUS_FAILED).await;
                } else {
                    self.send_csw(io, cbw.tag, 0, CSW_STATUS_PASSED).await;
                }
            }
            SCSI_PREVENT_ALLOW_MEDIUM_REMOVAL | SCSI_SYNCHRONIZE_CACHE_10 | SCSI_VERIFY_10 => {
                self.send_csw(io, cbw.tag, 0, CSW_STATUS_PASSED).await;
            }
            SCSI_START_STOP_UNIT => {
                let loej = (cbw.cb[4] & 0x02) != 0;
                let start = (cbw.cb[4] & 0x01) != 0;
                if start {
                    let was_ejected = self.ejected;
                    self.ejected = false;
                    backend.on_host_eject(true);
                    if was_ejected {
                        self.was_mounted = false;
                        self.cached_blocks = 0;
                    }
                } else if loej && backend.allow_host_eject() {
                    self.ejected = true;
                    self.was_mounted = false;
                    self.unit_attention = false;
                    self.cached_blocks = 0;
                    self.sense = (0, 0, 0);
                    backend.on_host_eject(false);
                }
                self.send_csw(io, cbw.tag, 0, CSW_STATUS_PASSED).await;
            }
            SCSI_MODE_SENSE_6 => {
                let resp = [0x03u8, 0x00, 0x00, 0x00];
                let cdb_alloc = cbw.cb[4] as usize;
                let alloc = if cdb_alloc > 0 {
                    (cbw.data_transfer_len as usize).min(cdb_alloc)
                } else {
                    cbw.data_transfer_len as usize
                };
                let len = alloc.min(resp.len());
                let _ = io.write_data_in(&resp[..len]).await;
                self.finish_data_in(io, cbw, len as u32, CSW_STATUS_PASSED)
                    .await;
            }
            SCSI_MODE_SENSE_10 => {
                let resp = [0x00u8, 0x06, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];
                let cdb_alloc = u16::from_be_bytes([cbw.cb[7], cbw.cb[8]]) as usize;
                let alloc = if cdb_alloc > 0 {
                    (cbw.data_transfer_len as usize).min(cdb_alloc)
                } else {
                    cbw.data_transfer_len as usize
                };
                let len = alloc.min(resp.len());
                let _ = io.write_data_in(&resp[..len]).await;
                self.finish_data_in(io, cbw, len as u32, CSW_STATUS_PASSED)
                    .await;
            }
            SCSI_READ_FORMAT_CAPACITIES => {
                if !mounted || self.cached_blocks == 0 {
                    self.sense = (0x02, 0x3A, 0x00);
                    self.finish_data_in(io, cbw, 0, CSW_STATUS_FAILED).await;
                } else {
                    let resp = build_read_format_capacities(self.cached_blocks);
                    let len = (cbw.data_transfer_len as usize).min(resp.len());
                    let _ = io.write_data_in(&resp[..len]).await;
                    self.finish_data_in(io, cbw, len as u32, CSW_STATUS_PASSED)
                        .await;
                }
            }
            SCSI_READ_CAPACITY_10 => {
                if !mounted || self.cached_blocks == 0 {
                    self.sense = (0x02, 0x3A, 0x00);
                    self.finish_data_in(io, cbw, 0, CSW_STATUS_FAILED).await;
                } else {
                    let resp = build_read_capacity_10(self.cached_blocks);
                    let len = (cbw.data_transfer_len as usize).min(resp.len());
                    let _ = io.write_data_in(&resp[..len]).await;
                    self.finish_data_in(io, cbw, len as u32, CSW_STATUS_PASSED)
                        .await;
                }
            }
            _ => {
                self.sense = (0x05, 0x20, 0x00); // Illegal Request - Invalid Opcode
                if cbw.is_data_in() {
                    self.finish_data_in(io, cbw, 0, CSW_STATUS_FAILED).await;
                } else if let Some(residue) = self.drain_out_or_wait_reset(io, cbw, reset_gen).await
                {
                    self.send_csw(io, cbw.tag, residue, CSW_STATUS_FAILED).await;
                }
            }
        }
    }

    /// Processes a single BOT transaction using a single batch buffer (used by Main Menu RPC MSC).
    pub async fn process_one<I: MscBulkIo, B: MscBlockBackend>(
        &mut self,
        io: &mut I,
        backend: &mut B,
        batch_buf: &mut [[u8; 512]],
    ) {
        let Some((cbw, mounted, reset_gen)) = self.prepare_cbw(io, backend).await else {
            return;
        };

        match cbw.opcode() {
            SCSI_READ_10 => {
                backend.on_read_cmd();
                let (lba, blocks) = cbw.rw10_params();
                if !mounted || self.cached_blocks == 0 {
                    self.sense = (0x02, 0x3A, 0x00);
                    self.finish_data_in(io, &cbw, 0, CSW_STATUS_FAILED).await;
                    return;
                }
                if blocks == 0 {
                    self.send_csw(io, cbw.tag, cbw.data_transfer_len, CSW_STATUS_PASSED)
                        .await;
                    return;
                }
                let expected_bytes = (blocks as u32).saturating_mul(SECTOR_SIZE);
                let end_lba = lba.checked_add(blocks as u32);
                if end_lba.is_none_or(|end| end > self.cached_blocks)
                    || cbw.data_transfer_len < expected_bytes
                {
                    self.sense = (0x05, 0x21, 0x00); // Illegal Request - LBA Out of Range
                    self.finish_data_in(io, &cbw, 0, CSW_STATUS_FAILED).await;
                    return;
                }

                let mut ok = true;
                let mut ep_err = false;
                let mut sent_bytes: u32 = 0;
                let mut done: u16 = 0;

                let max_batch = batch_buf.len().max(1);
                while done < blocks {
                    let batch = ((blocks - done) as usize).min(max_batch);
                    let cur_lba = lba + done as u32;
                    if !backend.read_blocks(cur_lba, &mut batch_buf[..batch]).await {
                        ok = false;
                        self.sense = (0x03, 0x11, 0x00); // Medium Error - Unrecovered Read
                        backend.on_io_error();
                        break;
                    }
                    match io.write_blocks_in(&batch_buf[..batch]).await {
                        Ok(n) => {
                            sent_bytes = sent_bytes.saturating_add(n);
                        }
                        Err((n, _)) => {
                            sent_bytes = sent_bytes.saturating_add(n);
                            ok = false;
                            ep_err = true;
                            break;
                        }
                    }
                    backend.on_sectors_read(batch as u32);
                    done += batch as u16;
                    if done < blocks {
                        io.yield_now().await;
                    }
                }

                if !ep_err {
                    self.finish_data_in(
                        io,
                        &cbw,
                        sent_bytes,
                        if ok {
                            CSW_STATUS_PASSED
                        } else {
                            CSW_STATUS_FAILED
                        },
                    )
                    .await;
                }
            }
            SCSI_WRITE_10 => {
                backend.on_write_cmd();
                let (lba, blocks) = cbw.rw10_params();
                if !mounted || self.cached_blocks == 0 {
                    self.sense = (0x02, 0x3A, 0x00);
                    if let Some(residue) = self.drain_out_or_wait_reset(io, &cbw, reset_gen).await {
                        self.send_csw(io, cbw.tag, residue, CSW_STATUS_FAILED).await;
                    }
                    return;
                }
                if blocks == 0 {
                    self.send_csw(io, cbw.tag, cbw.data_transfer_len, CSW_STATUS_PASSED)
                        .await;
                    return;
                }
                let expected_bytes = (blocks as u32).saturating_mul(SECTOR_SIZE);
                let end_lba = lba.checked_add(blocks as u32);
                if end_lba.is_none_or(|end| end > self.cached_blocks) {
                    self.sense = (0x05, 0x21, 0x00); // LBA Out of Range
                    if let Some(residue) = self.drain_out_or_wait_reset(io, &cbw, reset_gen).await {
                        self.send_csw(io, cbw.tag, residue, CSW_STATUS_FAILED).await;
                    }
                    return;
                }
                if cbw.data_transfer_len != expected_bytes {
                    self.sense = (0x05, 0x24, 0x00); // Invalid Field in CDB
                    if let Some(residue) = self.drain_out_or_wait_reset(io, &cbw, reset_gen).await {
                        self.send_csw(io, cbw.tag, residue, CSW_STATUS_FAILED).await;
                    }
                    return;
                }

                let mut ok = true;
                let mut recv_bytes: u32 = 0;
                let mut done: u16 = 0;

                let max_batch = batch_buf.len().max(1);
                while done < blocks {
                    let batch = ((blocks - done) as usize).min(max_batch);
                    match io.read_blocks_out(&mut batch_buf[..batch]).await {
                        Ok(n) => {
                            recv_bytes = recv_bytes.saturating_add(n);
                        }
                        Err((n, _)) => {
                            recv_bytes = recv_bytes.saturating_add(n);
                            ok = false;
                            break;
                        }
                    }
                    let cur_lba = lba + done as u32;
                    if !backend.write_blocks(cur_lba, &batch_buf[..batch]).await {
                        ok = false;
                        self.sense = (0x03, 0x0C, 0x00); // Medium Error - Write Error
                        backend.on_io_error();
                        break;
                    }
                    backend.on_sectors_written(batch as u32);
                    done += batch as u16;
                    if done < blocks {
                        io.yield_now().await;
                    }
                }

                let rem_out = cbw.data_transfer_len.saturating_sub(recv_bytes);
                let residue = if !ok && rem_out > 0 && !cbw.is_data_in() {
                    if !self.drain_out_bytes(io, rem_out).await {
                        io.wait_for_bot_reset(reset_gen).await;
                        return;
                    }
                    0
                } else {
                    rem_out
                };
                self.send_csw(
                    io,
                    cbw.tag,
                    residue,
                    if ok {
                        CSW_STATUS_PASSED
                    } else {
                        CSW_STATUS_FAILED
                    },
                )
                .await;
            }
            _ => {
                self.handle_non_rw10(io, backend, &cbw, mounted, reset_gen)
                    .await;
            }
        }
    }

    /// Executes `SCSI_READ_10` with double-buffered ping-pong pipelining so SPI2 SD reads of
    /// batch `N + 1` overlap concurrently with USB Bulk-IN transmission of batch `N`.
    #[inline(never)]
    async fn exec_read10_pipelined<I: MscBulkIo, B: MscBlockBackend>(
        &mut self,
        io: &mut I,
        backend: &mut B,
        cbw: &Cbw,
        mounted: bool,
        buf_a: &mut [[u8; 512]],
        buf_b: &mut [[u8; 512]],
    ) {
        backend.on_read_cmd();
        let (lba, blocks) = cbw.rw10_params();
        if !mounted || self.cached_blocks == 0 {
            self.sense = (0x02, 0x3A, 0x00);
            self.finish_data_in(io, cbw, 0, CSW_STATUS_FAILED).await;
            return;
        }
        if blocks == 0 {
            self.send_csw(io, cbw.tag, cbw.data_transfer_len, CSW_STATUS_PASSED)
                .await;
            return;
        }
        let expected_bytes = (blocks as u32).saturating_mul(SECTOR_SIZE);
        let end_lba = lba.checked_add(blocks as u32);
        if end_lba.is_none_or(|end| end > self.cached_blocks)
            || cbw.data_transfer_len < expected_bytes
        {
            self.sense = (0x05, 0x21, 0x00); // Illegal Request - LBA Out of Range
            self.finish_data_in(io, cbw, 0, CSW_STATUS_FAILED).await;
            return;
        }

        let half = buf_a.len().min(buf_b.len());
        if half == 0 {
            self.sense = (0x03, 0x11, 0x00);
            backend.on_io_error();
            self.finish_data_in(io, cbw, 0, CSW_STATUS_FAILED).await;
            return;
        }

        let mut ok = true;
        let mut ep_err = false;
        let mut sent_bytes: u32 = 0;

        // 1. Prime pipeline: read first batch from SD into `buf_a`.
        let first_n = (blocks as usize).min(half);
        if !backend.read_blocks(lba, &mut buf_a[..first_n]).await {
            self.sense = (0x03, 0x11, 0x00); // Medium Error - Unrecovered Read
            backend.on_io_error();
            self.finish_data_in(io, cbw, 0, CSW_STATUS_FAILED).await;
            return;
        }
        backend.on_sectors_read(first_n as u32);

        let mut done_read = first_n as u16;
        let mut pending_len = first_n;
        let mut send_from_a = true;

        // 2. Overlap loop: transmit the ready buffer over USB IN while prefetching the next
        // batch from SD into the alternate buffer.
        while done_read < blocks {
            let next_n = ((blocks - done_read) as usize).min(half);
            let next_lba = lba + done_read as u32;
            let (usb_res, sd_ok) = if send_from_a {
                join2(
                    io.write_blocks_in(&buf_a[..pending_len]),
                    backend.read_blocks(next_lba, &mut buf_b[..next_n]),
                )
                .await
            } else {
                join2(
                    io.write_blocks_in(&buf_b[..pending_len]),
                    backend.read_blocks(next_lba, &mut buf_a[..next_n]),
                )
                .await
            };

            match usb_res {
                Ok(n) => {
                    sent_bytes = sent_bytes.saturating_add(n);
                }
                Err((n, _)) => {
                    sent_bytes = sent_bytes.saturating_add(n);
                    ok = false;
                    ep_err = true;
                    break;
                }
            }

            if !sd_ok {
                ok = false;
                self.sense = (0x03, 0x11, 0x00); // Medium Error - Unrecovered Read
                backend.on_io_error();
                break;
            }

            backend.on_sectors_read(next_n as u32);
            done_read += next_n as u16;
            pending_len = next_n;
            send_from_a = !send_from_a;
            io.yield_now().await;
        }

        // 3. Drain final prefetched buffer over USB IN.
        if ok {
            let final_slice = if send_from_a {
                &buf_a[..pending_len]
            } else {
                &buf_b[..pending_len]
            };
            match io.write_blocks_in(final_slice).await {
                Ok(n) => {
                    sent_bytes = sent_bytes.saturating_add(n);
                }
                Err((n, _)) => {
                    sent_bytes = sent_bytes.saturating_add(n);
                    ok = false;
                    ep_err = true;
                }
            }
        }

        if !ep_err {
            self.finish_data_in(
                io,
                cbw,
                sent_bytes,
                if ok {
                    CSW_STATUS_PASSED
                } else {
                    CSW_STATUS_FAILED
                },
            )
            .await;
        }
    }

    /// Executes `SCSI_WRITE_10` with double-buffered ping-pong pipelining so SPI2 SD writes of
    /// batch `N` overlap concurrently with USB Bulk-OUT reception of batch `N + 1`.
    #[inline(never)]
    async fn exec_write10_pipelined<I: MscBulkIo, B: MscBlockBackend>(
        &mut self,
        io: &mut I,
        backend: &mut B,
        cbw: &Cbw,
        mounted: bool,
        reset_gen: u32,
        bufs: (&mut [[u8; 512]], &mut [[u8; 512]]),
    ) {
        let (buf_a, buf_b) = bufs;
        backend.on_write_cmd();
        let (lba, blocks) = cbw.rw10_params();
        if !mounted || self.cached_blocks == 0 {
            self.sense = (0x02, 0x3A, 0x00);
            if let Some(residue) = self.drain_out_or_wait_reset(io, cbw, reset_gen).await {
                self.send_csw(io, cbw.tag, residue, CSW_STATUS_FAILED).await;
            }
            return;
        }
        if blocks == 0 {
            self.send_csw(io, cbw.tag, cbw.data_transfer_len, CSW_STATUS_PASSED)
                .await;
            return;
        }
        let expected_bytes = (blocks as u32).saturating_mul(SECTOR_SIZE);
        let end_lba = lba.checked_add(blocks as u32);
        if end_lba.is_none_or(|end| end > self.cached_blocks) {
            self.sense = (0x05, 0x21, 0x00); // LBA Out of Range
            if let Some(residue) = self.drain_out_or_wait_reset(io, cbw, reset_gen).await {
                self.send_csw(io, cbw.tag, residue, CSW_STATUS_FAILED).await;
            }
            return;
        }
        if cbw.data_transfer_len != expected_bytes {
            self.sense = (0x05, 0x24, 0x00); // Invalid Field in CDB
            if let Some(residue) = self.drain_out_or_wait_reset(io, cbw, reset_gen).await {
                self.send_csw(io, cbw.tag, residue, CSW_STATUS_FAILED).await;
            }
            return;
        }

        let half = buf_a.len().min(buf_b.len());
        if half == 0 {
            self.sense = (0x03, 0x0C, 0x00);
            backend.on_io_error();
            if let Some(residue) = self.drain_out_or_wait_reset(io, cbw, reset_gen).await {
                self.send_csw(io, cbw.tag, residue, CSW_STATUS_FAILED).await;
            }
            return;
        }

        let mut ok = true;
        let mut recv_bytes: u32 = 0;

        // 1. Prime pipeline: receive first batch from USB OUT into `buf_a`.
        let first_n = (blocks as usize).min(half);
        match io.read_blocks_out(&mut buf_a[..first_n]).await {
            Ok(n) => {
                recv_bytes = recv_bytes.saturating_add(n);
            }
            Err((n, _)) => {
                recv_bytes = recv_bytes.saturating_add(n);
                ok = false;
            }
        }

        let mut done_recv = first_n as u16;
        let mut write_lba = lba;
        let mut write_len = first_n;
        let mut write_from_a = true;

        // 2. Overlap loop: flush the filled buffer to SD while receiving the next batch over USB
        // OUT into the alternate buffer.
        while ok && done_recv < blocks {
            let next_n = ((blocks - done_recv) as usize).min(half);
            let (sd_ok, usb_res) = if write_from_a {
                join2(
                    backend.write_blocks(write_lba, &buf_a[..write_len]),
                    io.read_blocks_out(&mut buf_b[..next_n]),
                )
                .await
            } else {
                join2(
                    backend.write_blocks(write_lba, &buf_b[..write_len]),
                    io.read_blocks_out(&mut buf_a[..next_n]),
                )
                .await
            };

            let usb_ok = match usb_res {
                Ok(n) => {
                    recv_bytes = recv_bytes.saturating_add(n);
                    true
                }
                Err((n, _)) => {
                    recv_bytes = recv_bytes.saturating_add(n);
                    false
                }
            };

            if sd_ok {
                backend.on_sectors_written(write_len as u32);
            } else {
                ok = false;
                self.sense = (0x03, 0x0C, 0x00); // Medium Error - Write Error
                backend.on_io_error();
                break;
            }

            if !usb_ok {
                ok = false;
                break;
            }

            write_lba += write_len as u32;
            write_len = next_n;
            done_recv += next_n as u16;
            write_from_a = !write_from_a;
            io.yield_now().await;
        }

        // 3. Flush final received buffer to SD.
        if ok {
            let final_slice = if write_from_a {
                &buf_a[..write_len]
            } else {
                &buf_b[..write_len]
            };
            if backend.write_blocks(write_lba, final_slice).await {
                backend.on_sectors_written(write_len as u32);
            } else {
                ok = false;
                self.sense = (0x03, 0x0C, 0x00); // Medium Error - Write Error
                backend.on_io_error();
            }
        }

        let rem_out = cbw.data_transfer_len.saturating_sub(recv_bytes);
        let residue = if !ok && rem_out > 0 && !cbw.is_data_in() {
            if !self.drain_out_bytes(io, rem_out).await {
                io.wait_for_bot_reset(reset_gen).await;
                return;
            }
            0
        } else {
            rem_out
        };
        self.send_csw(
            io,
            cbw.tag,
            residue,
            if ok {
                CSW_STATUS_PASSED
            } else {
                CSW_STATUS_FAILED
            },
        )
        .await;
    }

    /// Processes a single BOT transaction using double-buffered ping-pong SD/USB pipelining
    /// (used by Dedicated USB MSC mode).
    pub async fn process_one_pipelined<I: MscBulkIo, B: MscBlockBackend>(
        &mut self,
        io: &mut I,
        backend: &mut B,
        buf_a: &mut [[u8; 512]],
        buf_b: &mut [[u8; 512]],
    ) {
        let Some((cbw, mounted, reset_gen)) = self.prepare_cbw(io, backend).await else {
            return;
        };

        match cbw.opcode() {
            SCSI_READ_10 => {
                self.exec_read10_pipelined(io, backend, &cbw, mounted, buf_a, buf_b)
                    .await;
            }
            SCSI_WRITE_10 => {
                self.exec_write10_pipelined(io, backend, &cbw, mounted, reset_gen, (buf_a, buf_b))
                    .await;
            }
            _ => {
                self.handle_non_rw10(io, backend, &cbw, mounted, reset_gen)
                    .await;
            }
        }
    }
}

#[cfg(target_arch = "xtensa")]
mod xtensa_impl {
    use super::*;
    #[cfg(feature = "has-sd")]
    use crate::storage::sd_spi::EspSdCard;
    use crate::sys::bus::{
        USB_MSC_ACTIVE, USB_MSC_READ_SECTORS, USB_MSC_WRITE_SECTORS, msc_sd_block_count,
        msc_sd_read_sector, msc_sd_write_sector,
    };
    use core::mem::MaybeUninit;
    use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, signal::Signal};
    use embassy_time::{Duration, Instant};
    use embassy_usb::{
        Builder, Handler,
        control::{InResponse, OutResponse, Recipient, Request, RequestType},
        driver::{Driver, Endpoint, EndpointIn, EndpointOut},
        types::InterfaceNumber,
    };

    const OUT_TRANSFER_TIMEOUT: Duration = Duration::from_secs(5);

    static BOT_RESET_GENERATION: AtomicU32 = AtomicU32::new(0);
    static BOT_RESET_SIGNAL: Signal<CriticalSectionRawMutex, u32> = Signal::new();
    static USB_MSC_CONFIGURED: AtomicBool = AtomicBool::new(false);
    static USB_MSC_CONFIGURED_SIG: Signal<CriticalSectionRawMutex, bool> = Signal::new();
    static MSC_READ_CMDS: AtomicU32 = AtomicU32::new(0);
    static MSC_WRITE_CMDS: AtomicU32 = AtomicU32::new(0);
    static MSC_IO_ERRORS: AtomicU32 = AtomicU32::new(0);
    static MSC_LAST_OPCODE: AtomicU32 = AtomicU32::new(0);
    static MSC_LAST_ACTIVITY_MS: AtomicU32 = AtomicU32::new(0);

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct MscDiagSnapshot {
        pub reads: u32,
        pub writes: u32,
        pub errs: u32,
        pub last_opcode: u8,
        pub last_activity_ms: u32,
    }

    pub fn reset_usb_msc_state() {
        USB_MSC_CONFIGURED.store(false, Ordering::Release);
        USB_MSC_CONFIGURED_SIG.reset();
        MSC_READ_CMDS.store(0, Ordering::Relaxed);
        MSC_WRITE_CMDS.store(0, Ordering::Relaxed);
        MSC_IO_ERRORS.store(0, Ordering::Relaxed);
        MSC_LAST_OPCODE.store(0, Ordering::Relaxed);
        MSC_LAST_ACTIVITY_MS.store(0, Ordering::Relaxed);
    }

    pub fn is_usb_msc_configured() -> bool {
        USB_MSC_CONFIGURED.load(Ordering::Acquire)
    }

    pub fn msc_diag_snapshot() -> MscDiagSnapshot {
        MscDiagSnapshot {
            reads: MSC_READ_CMDS.load(Ordering::Relaxed),
            writes: MSC_WRITE_CMDS.load(Ordering::Relaxed),
            errs: MSC_IO_ERRORS.load(Ordering::Relaxed),
            last_opcode: MSC_LAST_OPCODE.load(Ordering::Relaxed) as u8,
            last_activity_ms: MSC_LAST_ACTIVITY_MS.load(Ordering::Relaxed),
        }
    }

    pub async fn wait_usb_msc_configured() -> bool {
        USB_MSC_CONFIGURED_SIG.wait().await
    }

    pub struct MscState {
        control: MaybeUninit<MscControl>,
    }

    impl MscState {
        pub const fn new() -> Self {
            Self {
                control: MaybeUninit::uninit(),
            }
        }
    }

    struct MscControl {
        if_num: InterfaceNumber,
    }

    impl Handler for MscControl {
        fn configured(&mut self, configured: bool) {
            USB_MSC_CONFIGURED.store(configured, Ordering::Release);
            USB_MSC_CONFIGURED_SIG.signal(configured);
        }

        fn reset(&mut self) {
            USB_MSC_CONFIGURED.store(false, Ordering::Release);
            USB_MSC_CONFIGURED_SIG.signal(false);
        }

        fn suspended(&mut self, suspended: bool) {
            if suspended {
                USB_MSC_CONFIGURED.store(false, Ordering::Release);
                USB_MSC_CONFIGURED_SIG.signal(false);
            }
        }

        fn control_in<'a>(&'a mut self, req: Request, buf: &'a mut [u8]) -> Option<InResponse<'a>> {
            if (req.request_type, req.recipient, req.index)
                != (RequestType::Class, Recipient::Interface, self.if_num.0 as u16)
            {
                return None;
            }
            match handle_bot_control_in(req.request, buf) {
                Some(len) => Some(InResponse::Accepted(&buf[..len])),
                None => Some(InResponse::Rejected),
            }
        }

        fn control_out(&mut self, req: Request, _data: &[u8]) -> Option<OutResponse> {
            if (req.request_type, req.recipient, req.index)
                != (
                    RequestType::Class,
                    Recipient::Interface,
                    self.if_num.0 as u16,
                )
            {
                return None;
            }
            if is_valid_bomsr(req.request, req.value, req.length) {
                let generation = BOT_RESET_GENERATION
                    .fetch_add(1, Ordering::AcqRel)
                    .wrapping_add(1);
                BOT_RESET_SIGNAL.signal(generation);
                Some(OutResponse::Accepted)
            } else {
                Some(OutResponse::Rejected)
            }
        }
    }

    struct EmbassyBulkIo<'a, 'd, D: Driver<'d>> {
        ep_in: &'a mut D::EndpointIn,
        ep_out: &'a mut D::EndpointOut,
    }

    impl<'d, D: Driver<'d>> MscBulkIo for EmbassyBulkIo<'_, 'd, D> {
        async fn wait_enabled(&mut self) {
            self.ep_out.wait_enabled().await;
            self.ep_in.wait_enabled().await;
        }

        async fn read_cbw(&mut self, buf: &mut [u8; 64]) -> Result<usize, BulkError> {
            self.ep_out.read(buf).await.map_err(|_| BulkError::Disabled)
        }

        async fn read_data_out(&mut self, buf: &mut [u8]) -> Result<usize, BulkError> {
            match embassy_time::with_timeout(OUT_TRANSFER_TIMEOUT, self.ep_out.read(buf)).await {
                Ok(Ok(n)) => Ok(n),
                Ok(Err(_)) => Err(BulkError::Disabled),
                Err(_) => Err(BulkError::Timeout),
            }
        }

        async fn write_data_in(&mut self, data: &[u8]) -> Result<(), BulkError> {
            for chunk in data.chunks(64) {
                self.ep_in
                    .write(chunk)
                    .await
                    .map_err(|_| BulkError::Disabled)?;
            }
            Ok(())
        }

        async fn write_zlp(&mut self) -> Result<(), BulkError> {
            self.ep_in
                .write(&[])
                .await
                .map_err(|_| BulkError::Disabled)
        }

        async fn read_blocks_out(
            &mut self,
            blocks: &mut [[u8; 512]],
        ) -> Result<u32, (u32, BulkError)> {
            let mut total = 0u32;
            let timeout = Duration::from_millis(batch_out_timeout_ms(blocks.len()));
            let res = embassy_time::with_timeout(timeout, async {
                for sec in blocks.iter_mut() {
                    let mut off = 0usize;
                    while off < sec.len() {
                        let end = (off + 64).min(sec.len());
                        match self.ep_out.read(&mut sec[off..end]).await {
                            Ok(n) if n > 0 => {
                                off += n;
                                total = total.saturating_add(n as u32);
                            }
                            _ => return Err(BulkError::Disabled),
                        }
                    }
                }
                Ok(())
            })
            .await;
            match res {
                Ok(Ok(())) => Ok(total),
                Ok(Err(e)) => Err((total, e)),
                Err(_) => Err((total, BulkError::Timeout)),
            }
        }

        async fn write_blocks_in(&mut self, blocks: &[[u8; 512]]) -> Result<u32, (u32, BulkError)> {
            let mut total = 0u32;
            for sec in blocks.iter() {
                for chunk in sec.chunks(64) {
                    if self.ep_in.write(chunk).await.is_err() {
                        return Err((total, BulkError::Disabled));
                    }
                    total = total.saturating_add(chunk.len() as u32);
                }
            }
            Ok(total)
        }

        async fn drain_data_out(&mut self, mut rem: u32) -> bool {
            let blocks = rem.div_ceil(SECTOR_SIZE) as usize;
            let timeout = Duration::from_millis(batch_out_timeout_ms(blocks));
            let res = embassy_time::with_timeout(timeout, async {
                let mut discard = [0u8; 64];
                while rem > 0 {
                    let want = (rem as usize).min(discard.len());
                    match self.ep_out.read(&mut discard[..want]).await {
                        Ok(n) if n > 0 => rem = rem.saturating_sub(n as u32),
                        _ => return false,
                    }
                }
                true
            })
            .await;
            matches!(res, Ok(true))
        }

        async fn yield_now(&mut self) {
            embassy_futures::yield_now().await;
        }

        fn bot_reset_generation(&self) -> u32 {
            BOT_RESET_GENERATION.load(Ordering::Acquire)
        }

        async fn wait_for_bot_reset(&mut self, prev_generation: u32) {
            loop {
                if BOT_RESET_GENERATION.load(Ordering::Acquire) != prev_generation {
                    return;
                }
                if BOT_RESET_SIGNAL.wait().await != prev_generation {
                    return;
                }
            }
        }
    }

    struct RpcBackend;

    impl MscBlockBackend for RpcBackend {
        fn is_mounted(&self) -> bool {
            USB_MSC_ACTIVE.load(Ordering::Acquire)
        }

        fn allow_host_eject(&self) -> bool {
            true
        }

        fn on_host_eject(&mut self, start: bool) {
            USB_MSC_ACTIVE.store(start, Ordering::Release);
            if !start {
                USB_MSC_CONFIGURED.store(false, Ordering::Release);
                USB_MSC_CONFIGURED_SIG.signal(false);
            }
        }

        fn on_command(&mut self, opcode: u8) {
            MSC_LAST_OPCODE.store(opcode as u32, Ordering::Relaxed);
            MSC_LAST_ACTIVITY_MS.store(Instant::now().as_millis() as u32, Ordering::Relaxed);
        }

        fn on_read_cmd(&mut self) {
            MSC_READ_CMDS.fetch_add(1, Ordering::Relaxed);
        }

        fn on_write_cmd(&mut self) {
            MSC_WRITE_CMDS.fetch_add(1, Ordering::Relaxed);
        }

        fn on_sectors_read(&mut self, count: u32) {
            USB_MSC_READ_SECTORS.fetch_add(count, Ordering::Relaxed);
        }

        fn on_sectors_written(&mut self, count: u32) {
            USB_MSC_WRITE_SECTORS.fetch_add(count, Ordering::Relaxed);
        }

        fn on_io_error(&mut self) {
            MSC_IO_ERRORS.fetch_add(1, Ordering::Relaxed);
        }

        async fn query_blocks(&mut self) -> u32 {
            msc_sd_block_count().await
        }

        async fn read_blocks(&mut self, start_lba: u32, blocks: &mut [[u8; 512]]) -> bool {
            for (i, sec) in blocks.iter_mut().enumerate() {
                if !msc_sd_read_sector(start_lba + i as u32, sec).await {
                    return false;
                }
            }
            true
        }

        async fn write_blocks(&mut self, start_lba: u32, blocks: &[[u8; 512]]) -> bool {
            for (i, sec) in blocks.iter().enumerate() {
                if !msc_sd_write_sector(start_lba + i as u32, sec).await {
                    return false;
                }
            }
            true
        }
    }

    #[cfg(feature = "has-sd")]
    struct DirectSdBackend<'a> {
        sd: &'a mut EspSdCard,
    }

    #[cfg(feature = "has-sd")]
    impl MscBlockBackend for DirectSdBackend<'_> {
        fn is_mounted(&self) -> bool {
            USB_MSC_ACTIVE.load(Ordering::Acquire)
        }

        fn allow_host_eject(&self) -> bool {
            true
        }

        fn on_command(&mut self, opcode: u8) {
            MSC_LAST_OPCODE.store(opcode as u32, Ordering::Relaxed);
            MSC_LAST_ACTIVITY_MS.store(Instant::now().as_millis() as u32, Ordering::Relaxed);
        }

        fn on_read_cmd(&mut self) {
            MSC_READ_CMDS.fetch_add(1, Ordering::Relaxed);
        }

        fn on_write_cmd(&mut self) {
            MSC_WRITE_CMDS.fetch_add(1, Ordering::Relaxed);
        }

        fn on_sectors_read(&mut self, count: u32) {
            USB_MSC_READ_SECTORS.fetch_add(count, Ordering::Relaxed);
        }

        fn on_sectors_written(&mut self, count: u32) {
            USB_MSC_WRITE_SECTORS.fetch_add(count, Ordering::Relaxed);
        }

        fn on_io_error(&mut self) {
            MSC_IO_ERRORS.fetch_add(1, Ordering::Relaxed);
        }

        async fn query_blocks(&mut self) -> u32 {
            self.sd.init_and_query_blocks().await.unwrap_or(0)
        }

        async fn read_blocks(&mut self, start_lba: u32, blocks: &mut [[u8; 512]]) -> bool {
            if self.sd.read_blocks(start_lba, blocks).await.is_ok() {
                return true;
            }
            // Retry once before full card re-initialization
            if self.sd.read_blocks(start_lba, blocks).await.is_ok() {
                return true;
            }
            let _ = self.sd.init_and_query_blocks().await;
            self.sd.read_blocks(start_lba, blocks).await.is_ok()
        }

        async fn write_blocks(&mut self, start_lba: u32, blocks: &[[u8; 512]]) -> bool {
            if self.sd.write_blocks(start_lba, blocks).await.is_ok() {
                return true;
            }
            if self.sd.write_blocks(start_lba, blocks).await.is_ok() {
                return true;
            }
            let _ = self.sd.init_and_query_blocks().await;
            self.sd.write_blocks(start_lba, blocks).await.is_ok()
        }
    }

    pub struct MscClass<'d, D: Driver<'d>> {
        ep_in: D::EndpointIn,
        ep_out: D::EndpointOut,
        engine: MscEngine,
    }

    impl<'d, D: Driver<'d>> MscClass<'d, D> {
        pub fn new(builder: &mut Builder<'d, D>, state: &'d mut MscState) -> Self {
            let mut func = builder.function(USB_CLASS_MSC, USB_SUBCLASS_SCSI, USB_PROTOCOL_BOT);
            let mut iface = func.interface();
            let if_num = iface.interface_number();
            let mut alt = iface.alt_setting(USB_CLASS_MSC, USB_SUBCLASS_SCSI, USB_PROTOCOL_BOT, None);
            let ep_in = alt.endpoint_bulk_in(64);
            let ep_out = alt.endpoint_bulk_out(64);
            drop(func);

            let control = state.control.write(MscControl { if_num });
            builder.handler(control);

            Self {
                ep_in,
                ep_out,
                engine: MscEngine::new(),
            }
        }

        pub fn set_initial_blocks(&mut self, blocks: u32) {
            self.engine.set_initial_blocks(blocks);
        }

        /// Runs the Bulk-Only Transport SCSI command loop via inter-task `storage_task` RPC.
        /// Uses a 1-sector buffer to keep `usb_hid_task`'s Embassy arena footprint minimal.
        pub async fn run(&mut self) -> ! {
            let mut one_sector = [[0u8; 512]; 1];
            let mut backend = RpcBackend;
            let mut io = EmbassyBulkIo::<D> {
                ep_in: &mut self.ep_in,
                ep_out: &mut self.ep_out,
            };
            loop {
                self.engine
                    .process_one(&mut io, &mut backend, &mut one_sector)
                    .await;
            }
        }

        /// Runs the Bulk-Only Transport SCSI command loop directly against `EspSdCard`
        /// using double-buffered ping-pong SD/USB pipelining (2 × 32 KiB when 64 KiB is allocated,
        /// falling back cleanly to single-buffer mode if `batch_buf.len() < 2`).
        #[cfg(feature = "has-sd")]
        pub async fn run_direct(
            &mut self,
            sd: &mut EspSdCard,
            batch_buf: &mut [[u8; 512]],
        ) -> ! {
            let mut backend = DirectSdBackend { sd };
            let mut io = EmbassyBulkIo::<D> {
                ep_in: &mut self.ep_in,
                ep_out: &mut self.ep_out,
            };
            if batch_buf.len() >= 2 {
                let half = batch_buf.len() / 2;
                let (buf_a, buf_b) = batch_buf.split_at_mut(half);
                loop {
                    self.engine
                        .process_one_pipelined(&mut io, &mut backend, buf_a, buf_b)
                        .await;
                }
            } else {
                loop {
                    self.engine
                        .process_one(&mut io, &mut backend, batch_buf)
                        .await;
                }
            }
        }
    }
}

#[cfg(target_arch = "xtensa")]
pub use xtensa_impl::*;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
    use std::vec;
    use std::vec::Vec;

    fn block_on_host<F: Future>(fut: F) -> F::Output {
        fn no_op(_: *const ()) {}
        fn clone(p: *const ()) -> RawWaker {
            RawWaker::new(p, &VTABLE)
        }
        static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, no_op, no_op, no_op);
        let waker = unsafe { Waker::from_raw(RawWaker::new(core::ptr::null(), &VTABLE)) };
        let mut cx = Context::from_waker(&waker);
        let mut fut = Box::pin(fut);
        loop {
            if let Poll::Ready(val) = Pin::as_mut(&mut fut).poll(&mut cx) {
                return val;
            }
        }
    }

    fn make_cbw(tag: u32, transfer_len: u32, flags: u8, lun: u8, cb: &[u8]) -> [u8; CBW_LEN] {
        let mut raw = [0u8; CBW_LEN];
        raw[0..4].copy_from_slice(&CBW_SIGNATURE.to_le_bytes());
        raw[4..8].copy_from_slice(&tag.to_le_bytes());
        raw[8..12].copy_from_slice(&transfer_len.to_le_bytes());
        raw[12] = flags;
        raw[13] = lun;
        raw[14] = cb.len() as u8;
        raw[15..15 + cb.len()].copy_from_slice(cb);
        raw
    }

    struct MockBulkIo {
        cbw_queue: VecDeque<Result<Vec<u8>, BulkError>>,
        out_data: VecDeque<u8>,
        in_data: Vec<u8>,
        zlp_count: usize,
        reset_gen: u32,
        waited_for_reset: bool,
    }

    impl MockBulkIo {
        fn new() -> Self {
            Self {
                cbw_queue: VecDeque::new(),
                out_data: VecDeque::new(),
                in_data: Vec::new(),
                zlp_count: 0,
                reset_gen: 0,
                waited_for_reset: false,
            }
        }

        fn push_cbw(&mut self, cbw: [u8; CBW_LEN]) {
            self.cbw_queue.push_back(Ok(cbw.to_vec()));
        }

        fn take_in(&mut self) -> Vec<u8> {
            core::mem::take(&mut self.in_data)
        }
    }

    impl MscBulkIo for MockBulkIo {
        async fn wait_enabled(&mut self) {}

        async fn read_cbw(&mut self, buf: &mut [u8; 64]) -> Result<usize, BulkError> {
            match self.cbw_queue.pop_front().unwrap_or(Err(BulkError::Disabled)) {
                Ok(v) => {
                    buf[..v.len()].copy_from_slice(&v);
                    Ok(v.len())
                }
                Err(e) => Err(e),
            }
        }

        async fn read_data_out(&mut self, buf: &mut [u8]) -> Result<usize, BulkError> {
            if self.out_data.is_empty() {
                return Err(BulkError::Timeout);
            }
            let n = buf.len().min(self.out_data.len());
            for b in &mut buf[..n] {
                *b = self.out_data.pop_front().unwrap();
            }
            Ok(n)
        }

        async fn write_data_in(&mut self, data: &[u8]) -> Result<(), BulkError> {
            self.in_data.extend_from_slice(data);
            Ok(())
        }

        async fn write_zlp(&mut self) -> Result<(), BulkError> {
            self.zlp_count += 1;
            Ok(())
        }

        async fn yield_now(&mut self) {}

        fn bot_reset_generation(&self) -> u32 {
            self.reset_gen
        }

        async fn wait_for_bot_reset(&mut self, _prev_generation: u32) {
            self.waited_for_reset = true;
            self.reset_gen = self.reset_gen.wrapping_add(1);
        }
    }

    struct MockBackend {
        mounted: bool,
        sectors: Vec<[u8; 512]>,
        read_calls: Vec<(u32, usize)>,
        write_calls: Vec<(u32, usize)>,
    }

    impl MockBackend {
        fn new(num_sectors: usize) -> Self {
            let mut sectors = vec![[0u8; 512]; num_sectors];
            for (i, sec) in sectors.iter_mut().enumerate() {
                sec.fill((i & 0xFF) as u8);
            }
            Self {
                mounted: true,
                sectors,
                read_calls: Vec::new(),
                write_calls: Vec::new(),
            }
        }
    }

    impl MscBlockBackend for MockBackend {
        fn is_mounted(&self) -> bool {
            self.mounted
        }

        fn allow_host_eject(&self) -> bool {
            true
        }

        async fn query_blocks(&mut self) -> u32 {
            self.sectors.len() as u32
        }

        async fn read_blocks(&mut self, start_lba: u32, blocks: &mut [[u8; 512]]) -> bool {
            self.read_calls.push((start_lba, blocks.len()));
            let start = start_lba as usize;
            if start + blocks.len() > self.sectors.len() {
                return false;
            }
            for (i, dst) in blocks.iter_mut().enumerate() {
                *dst = self.sectors[start + i];
            }
            true
        }

        async fn write_blocks(&mut self, start_lba: u32, blocks: &[[u8; 512]]) -> bool {
            self.write_calls.push((start_lba, blocks.len()));
            let start = start_lba as usize;
            if start + blocks.len() > self.sectors.len() {
                return false;
            }
            for (i, src) in blocks.iter().enumerate() {
                self.sectors[start + i] = *src;
            }
            true
        }
    }

    fn parse_csw(raw: &[u8]) -> (u32, u32, u8) {
        assert_eq!(raw.len(), CSW_LEN);
        assert_eq!(&raw[0..4], &CSW_SIGNATURE.to_le_bytes());
        let tag = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
        let residue = u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]);
        (tag, residue, raw[12])
    }

    #[test]
    fn bot_control_requests_and_cbw_validation() {
        let mut buf = [0xFFu8; 1];
        assert_eq!(handle_bot_control_in(MSC_REQ_GET_MAX_LUN, &mut buf), Some(1));
        assert_eq!(buf[0], 0);
        assert_eq!(handle_bot_control_in(0x01, &mut buf), None);

        assert!(is_valid_bomsr(MSC_REQ_BOMSR, 0, 0));
        assert!(!is_valid_bomsr(MSC_REQ_BOMSR, 1, 0));
        assert!(!is_valid_bomsr(MSC_REQ_BOMSR, 0, 1));

        // Invalid signature or length rejected
        assert!(Cbw::parse(&[0u8; 30]).is_none());
        assert!(Cbw::parse(&[0u8; 32]).is_none());
        assert!(Cbw::parse(&[0u8; 31]).is_none());
    }

    #[test]
    fn scsi_probe_commands_and_truncation() {
        let mut engine = MscEngine::new();
        engine.set_initial_blocks(1024);
        let mut backend = MockBackend::new(1024);
        let mut io = MockBulkIo::new();
        let mut batch = [[0u8; 512]; MSC_BATCH_BLOCKS];

        // TEST_UNIT_READY -> PASSED
        io.push_cbw(make_cbw(1, 0, 0, 0, &[SCSI_TEST_UNIT_READY, 0, 0, 0, 0, 0]));
        block_on_host(engine.process_one(&mut io, &mut backend, &mut batch));
        assert_eq!(parse_csw(&io.take_in()), (1, 0, CSW_STATUS_PASSED));

        // INQUIRY truncated to 16 bytes -> 16B + CSW, residue = 0
        io.push_cbw(make_cbw(2, 16, 0x80, 0, &[SCSI_INQUIRY, 0, 0, 0, 16, 0]));
        block_on_host(engine.process_one(&mut io, &mut backend, &mut batch));
        let inq = io.take_in();
        assert_eq!(inq.len(), 16 + CSW_LEN);
        assert_eq!(&inq[8..16], b"ETHER-RS");
        assert_eq!(parse_csw(&inq[16..]), (2, 0, CSW_STATUS_PASSED));

        // READ_CAPACITY_10 -> last_lba = N - 1 = 1023, block_size = 512
        io.push_cbw(make_cbw(
            3,
            8,
            0x80,
            0,
            &[SCSI_READ_CAPACITY_10, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        ));
        block_on_host(engine.process_one(&mut io, &mut backend, &mut batch));
        let cap = io.take_in();
        assert_eq!(cap.len(), 8 + CSW_LEN);
        assert_eq!(u32::from_be_bytes([cap[0], cap[1], cap[2], cap[3]]), 1023);
        assert_eq!(u32::from_be_bytes([cap[4], cap[5], cap[6], cap[7]]), 512);
        assert_eq!(parse_csw(&cap[8..]), (3, 0, CSW_STATUS_PASSED));

        // MODE_SENSE_6 and MODE_SENSE_10
        io.push_cbw(make_cbw(4, 4, 0x80, 0, &[SCSI_MODE_SENSE_6, 0, 0x3F, 0, 4, 0]));
        block_on_host(engine.process_one(&mut io, &mut backend, &mut batch));
        let ms6 = io.take_in();
        assert_eq!(&ms6[..4], &[0x03, 0x00, 0x00, 0x00]);
        assert_eq!(parse_csw(&ms6[4..]), (4, 0, CSW_STATUS_PASSED));

        io.push_cbw(make_cbw(
            5,
            8,
            0x80,
            0,
            &[SCSI_MODE_SENSE_10, 0, 0x3F, 0, 0, 0, 0, 0, 8, 0],
        ));
        block_on_host(engine.process_one(&mut io, &mut backend, &mut batch));
        let ms10 = io.take_in();
        assert_eq!(&ms10[..8], &[0x00, 0x06, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(parse_csw(&ms10[8..]), (5, 0, CSW_STATUS_PASSED));
    }

    #[test]
    fn scsi_read10_write10_single_multi_batch_and_oob_sense() {
        let mut engine = MscEngine::new();
        engine.set_initial_blocks(32);
        let mut backend = MockBackend::new(32);
        let mut io = MockBulkIo::new();
        let mut batch = [[0u8; 512]; 16];

        // Multi-batch READ_10: 20 sectors starting at LBA 2 -> batches of 16 + 4, NO ZLP!
        let mut cdb = [0u8; 10];
        cdb[0] = SCSI_READ_10;
        cdb[2..6].copy_from_slice(&2u32.to_be_bytes());
        cdb[7..9].copy_from_slice(&20u16.to_be_bytes());
        io.push_cbw(make_cbw(10, 20 * 512, 0x80, 0, &cdb));
        block_on_host(engine.process_one(&mut io, &mut backend, &mut batch));
        let resp = io.take_in();
        assert_eq!(resp.len(), 20 * 512 + CSW_LEN);
        assert_eq!(io.zlp_count, 0);
        assert_eq!(backend.read_calls, vec![(2, 16), (18, 4)]);
        for i in 0..20 {
            assert!(resp[i * 512..(i + 1) * 512].iter().all(|&b| b == (2 + i) as u8));
        }
        assert_eq!(parse_csw(&resp[20 * 512..]), (10, 0, CSW_STATUS_PASSED));

        // Single-sector WRITE_10 (1 sector at LBA 1)
        cdb[0] = SCSI_WRITE_10;
        cdb[2..6].copy_from_slice(&1u32.to_be_bytes());
        cdb[7..9].copy_from_slice(&1u16.to_be_bytes());
        io.push_cbw(make_cbw(101, 512, 0x00, 0, &cdb));
        io.out_data.extend(core::iter::repeat_n(0x5Au8, 512));
        block_on_host(engine.process_one(&mut io, &mut backend, &mut batch));
        assert_eq!(parse_csw(&io.take_in()), (101, 0, CSW_STATUS_PASSED));
        assert!(backend.sectors[1].iter().all(|&b| b == 0x5A));

        // Multi-batch WRITE_10: 20 sectors at LBA 5 -> batches of 16 + 4
        cdb[0] = SCSI_WRITE_10;
        cdb[2..6].copy_from_slice(&5u32.to_be_bytes());
        cdb[7..9].copy_from_slice(&20u16.to_be_bytes());
        io.push_cbw(make_cbw(11, 20 * 512, 0x00, 0, &cdb));
        for i in 0..20 {
            io.out_data.extend(core::iter::repeat_n(0x90 + i as u8, 512));
        }
        block_on_host(engine.process_one(&mut io, &mut backend, &mut batch));
        assert_eq!(parse_csw(&io.take_in()), (11, 0, CSW_STATUS_PASSED));
        assert_eq!(backend.write_calls, vec![(1, 1), (5, 16), (21, 4)]);
        for i in 0..20 {
            assert!(backend.sectors[5 + i].iter().all(|&b| b == 0x90 + i as u8));
        }

        // Out-of-range READ_10 (LBA 30, 4 blocks > 32) -> ZLP + FAILED + REQUEST_SENSE (05/21/00)
        cdb[0] = SCSI_READ_10;
        cdb[2..6].copy_from_slice(&30u32.to_be_bytes());
        cdb[7..9].copy_from_slice(&4u16.to_be_bytes());
        io.push_cbw(make_cbw(12, 4 * 512, 0x80, 0, &cdb));
        block_on_host(engine.process_one(&mut io, &mut backend, &mut batch));
        assert_eq!(io.zlp_count, 1);
        assert_eq!(parse_csw(&io.take_in()), (12, 4 * 512, CSW_STATUS_FAILED));
        assert_eq!(engine.sense(), (0x05, 0x21, 0x00));

        io.push_cbw(make_cbw(13, 18, 0x80, 0, &[SCSI_REQUEST_SENSE, 0, 0, 0, 18, 0]));
        block_on_host(engine.process_one(&mut io, &mut backend, &mut batch));
        let sense = io.take_in();
        assert_eq!(sense[0], 0x70);
        assert_eq!(sense[2], 0x05);
        assert_eq!(sense[12], 0x21);
        assert_eq!(sense[13], 0x00);
        assert_eq!(parse_csw(&sense[18..]), (13, 0, CSW_STATUS_PASSED));
        assert_eq!(engine.sense(), (0, 0, 0));

        // Endpoint disabled / USB reset recovery: process_one returns cleanly without panic
        io.cbw_queue.push_back(Err(BulkError::Disabled));
        block_on_host(engine.process_one(&mut io, &mut backend, &mut batch));
        assert!(io.take_in().is_empty());
    }

    #[test]
    fn bot_data_in_zlp_rules() {
        assert!(needs_data_in_zlp(252, 0x80, 0));
        assert!(needs_data_in_zlp(512, 0x80, 64));
        assert!(!needs_data_in_zlp(252, 0x80, 12));
        assert!(!needs_data_in_zlp(512, 0x80, 512));
        assert!(!needs_data_in_zlp(512, 0x00, 0));
    }

    #[test]
    fn msc_rpc_ignores_stale_req_id_responses() {
        // Simulate a late response from req_id=41 arriving while caller is awaiting req_id=42
        let incoming = [(41u32, true), (40u32, false), (42u32, true)];
        let mut matched = None;
        for (id, payload) in incoming {
            if let Some(val) = match_msc_rpc_response(42, id, payload) {
                matched = Some((id, val));
                break;
            }
        }
        assert_eq!(matched, Some((42, true)));
        assert_eq!(match_msc_rpc_response(43, 42, true), None);
    }

    #[test]
    fn msc_start_stop_unit_eject_reload_and_bot_reset_transitions() {
        let mut engine = MscEngine::new();
        engine.set_initial_blocks(32);
        let mut io = MockBulkIo::new();
        let mut backend = MockBackend::new(32);
        let mut batch = [[0u8; 512]; 4];

        // 1. Initial TUR passes immediately
        io.push_cbw(make_cbw(1, 0, 0x00, 0, &[SCSI_TEST_UNIT_READY; 6]));
        block_on_host(engine.process_one(&mut io, &mut backend, &mut batch));
        assert_eq!(parse_csw(&io.take_in()), (1, 0, CSW_STATUS_PASSED));
        assert!(!engine.is_ejected());

        // 2. Host eject via START_STOP_UNIT (LoEj=1, Start=0 -> byte4 = 0x02)
        io.push_cbw(make_cbw(2, 0, 0x00, 0, &[SCSI_START_STOP_UNIT, 0, 0, 0, 0x02, 0]));
        block_on_host(engine.process_one(&mut io, &mut backend, &mut batch));
        assert_eq!(parse_csw(&io.take_in()), (2, 0, CSW_STATUS_PASSED));
        assert!(engine.is_ejected());

        // 3. Subsequent TUR and READ_CAPACITY_10 cleanly report NOT READY (02/3A/00)
        io.push_cbw(make_cbw(3, 0, 0x00, 0, &[SCSI_TEST_UNIT_READY; 6]));
        block_on_host(engine.process_one(&mut io, &mut backend, &mut batch));
        assert_eq!(parse_csw(&io.take_in()), (3, 0, CSW_STATUS_FAILED));
        assert_eq!(engine.sense(), (0x02, 0x3A, 0x00));

        io.push_cbw(make_cbw(4, 8, 0x80, 0, &[SCSI_READ_CAPACITY_10, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        block_on_host(engine.process_one(&mut io, &mut backend, &mut batch));
        assert_eq!(parse_csw(&io.take_in()), (4, 8, CSW_STATUS_FAILED));
        assert_eq!(engine.sense(), (0x02, 0x3A, 0x00));

        // 4. Host load via START_STOP_UNIT (LoEj=1, Start=1 -> byte4 = 0x03) restores readiness
        io.push_cbw(make_cbw(5, 0, 0x00, 0, &[SCSI_START_STOP_UNIT, 0, 0, 0, 0x03, 0]));
        block_on_host(engine.process_one(&mut io, &mut backend, &mut batch));
        assert_eq!(parse_csw(&io.take_in()), (5, 0, CSW_STATUS_PASSED));
        assert!(!engine.is_ejected());

        // Next TUR reports Unit Attention (06/28/00), then PASSED
        io.push_cbw(make_cbw(6, 0, 0x00, 0, &[SCSI_TEST_UNIT_READY; 6]));
        block_on_host(engine.process_one(&mut io, &mut backend, &mut batch));
        assert_eq!(parse_csw(&io.take_in()), (6, 0, CSW_STATUS_FAILED));
        assert_eq!(engine.sense(), (0x06, 0x28, 0x00));

        io.push_cbw(make_cbw(7, 0, 0x00, 0, &[SCSI_TEST_UNIT_READY; 6]));
        block_on_host(engine.process_one(&mut io, &mut backend, &mut batch));
        assert_eq!(parse_csw(&io.take_in()), (7, 0, CSW_STATUS_PASSED));

        // 5. Eject again, then simulate USB/BOT reset (bot_reset_gen++) -> clears ejected state
        io.push_cbw(make_cbw(8, 0, 0x00, 0, &[SCSI_START_STOP_UNIT, 0, 0, 0, 0x02, 0]));
        block_on_host(engine.process_one(&mut io, &mut backend, &mut batch));
        assert_eq!(parse_csw(&io.take_in()), (8, 0, CSW_STATUS_PASSED));
        assert!(engine.is_ejected());

        backend.mounted = true;
        io.reset_gen = 1;
        io.push_cbw(make_cbw(9, 0, 0x00, 0, &[SCSI_TEST_UNIT_READY; 6]));
        block_on_host(engine.process_one(&mut io, &mut backend, &mut batch));
        assert!(!engine.is_ejected());
        assert_eq!(parse_csw(&io.take_in()), (9, 0, CSW_STATUS_FAILED));
        assert_eq!(engine.sense(), (0x06, 0x28, 0x00));

        io.push_cbw(make_cbw(10, 0, 0x00, 0, &[SCSI_TEST_UNIT_READY; 6]));
        block_on_host(engine.process_one(&mut io, &mut backend, &mut batch));
        assert_eq!(parse_csw(&io.take_in()), (10, 0, CSW_STATUS_PASSED));
    }

    #[test]
    fn scsi_read10_write10_64k_batch_and_partial_lengths() {
        assert_eq!(MSC_BATCH_BLOCKS, 128);
        let mut engine = MscEngine::new();
        engine.set_initial_blocks(512);
        let mut backend = MockBackend::new(512);
        let mut io = MockBulkIo::new();
        let mut batch = vec![[0u8; 512]; MSC_BATCH_BLOCKS];

        // 200-sector READ_10 starting at LBA 10 -> 128 (64 KiB) + 72 partial tail
        let mut cdb = [0u8; 10];
        cdb[0] = SCSI_READ_10;
        cdb[2..6].copy_from_slice(&10u32.to_be_bytes());
        cdb[7..9].copy_from_slice(&200u16.to_be_bytes());
        io.push_cbw(make_cbw(41, 200 * 512, 0x80, 0, &cdb));
        block_on_host(engine.process_one(&mut io, &mut backend, &mut batch));
        let resp = io.take_in();
        assert_eq!(resp.len(), 200 * 512 + CSW_LEN);
        assert_eq!(io.zlp_count, 0);
        assert_eq!(backend.read_calls, vec![(10, 128), (138, 72)]);
        for i in 0..200 {
            assert!(resp[i * 512..(i + 1) * 512].iter().all(|&b| b == ((10 + i) as u8)));
        }
        assert_eq!(parse_csw(&resp[200 * 512..]), (41, 0, CSW_STATUS_PASSED));

        // 129-sector WRITE_10 starting at LBA 3 -> 128 (64 KiB) + 1 unaligned tail
        cdb[0] = SCSI_WRITE_10;
        cdb[2..6].copy_from_slice(&3u32.to_be_bytes());
        cdb[7..9].copy_from_slice(&129u16.to_be_bytes());
        io.push_cbw(make_cbw(42, 129 * 512, 0x00, 0, &cdb));
        for i in 0..129 {
            io.out_data.extend(core::iter::repeat_n((0xA0u8).wrapping_add(i as u8), 512));
        }
        block_on_host(engine.process_one(&mut io, &mut backend, &mut batch));
        assert_eq!(parse_csw(&io.take_in()), (42, 0, CSW_STATUS_PASSED));
        assert_eq!(backend.write_calls, vec![(3, 128), (131, 1)]);
        for i in 0..129 {
            let expected = (0xA0u8).wrapping_add(i as u8);
            assert!(backend.sectors[3 + i].iter().all(|&b| b == expected));
        }

        // Exact 128-sector (64 KiB) boundary READ_10 -> single CMD18 batch
        backend.read_calls.clear();
        cdb[0] = SCSI_READ_10;
        cdb[2..6].copy_from_slice(&0u32.to_be_bytes());
        cdb[7..9].copy_from_slice(&128u16.to_be_bytes());
        io.push_cbw(make_cbw(43, 128 * 512, 0x80, 0, &cdb));
        block_on_host(engine.process_one(&mut io, &mut backend, &mut batch));
        let exact = io.take_in();
        assert_eq!(exact.len(), 128 * 512 + CSW_LEN);
        assert_eq!(backend.read_calls, vec![(0, 128)]);
        assert_eq!(parse_csw(&exact[128 * 512..]), (43, 0, CSW_STATUS_PASSED));
    }

    #[test]
    fn batch_out_timeout_and_partial_short_read_accounting() {
        assert_eq!(batch_out_timeout_ms(0), 5_000);
        assert_eq!(batch_out_timeout_ms(1), 5_050);
        assert_eq!(batch_out_timeout_ms(128), 11_400);

        let mut io = MockBulkIo::new();
        // Feed 1.5 sectors (768 B) when caller requests 2 sectors (1024 B):
        // read_blocks_out must report exact partial byte count (768) + Timeout.
        io.out_data.extend(core::iter::repeat_n(0xCCu8, 768));
        let mut buf = [[0u8; 512]; 2];
        let res = block_on_host(io.read_blocks_out(&mut buf));
        assert_eq!(res, Err((768, BulkError::Timeout)));
        assert!(buf[0].iter().all(|&b| b == 0xCC));
        assert!(buf[1][..256].iter().all(|&b| b == 0xCC));
    }

    async fn yield_once_host() {
        let mut yielded = false;
        core::future::poll_fn(|cx| {
            if yielded {
                Poll::Ready(())
            } else {
                yielded = true;
                cx.waker().wake_by_ref();
                Poll::Pending
            }
        })
        .await;
    }

    struct PipelinedMockIo<'a> {
        inner: MockBulkIo,
        active: &'a core::sync::atomic::AtomicUsize,
        max_active: &'a core::sync::atomic::AtomicUsize,
    }

    impl MscBulkIo for PipelinedMockIo<'_> {
        async fn wait_enabled(&mut self) {}

        async fn read_cbw(&mut self, buf: &mut [u8; 64]) -> Result<usize, BulkError> {
            self.inner.read_cbw(buf).await
        }

        async fn read_data_out(&mut self, buf: &mut [u8]) -> Result<usize, BulkError> {
            self.inner.read_data_out(buf).await
        }

        async fn write_data_in(&mut self, data: &[u8]) -> Result<(), BulkError> {
            self.inner.write_data_in(data).await
        }

        async fn write_zlp(&mut self) -> Result<(), BulkError> {
            self.inner.write_zlp().await
        }

        async fn read_blocks_out(
            &mut self,
            blocks: &mut [[u8; 512]],
        ) -> Result<u32, (u32, BulkError)> {
            let cur = self.active.fetch_add(1, core::sync::atomic::Ordering::SeqCst) + 1;
            self.max_active.fetch_max(cur, core::sync::atomic::Ordering::SeqCst);
            yield_once_host().await;
            let res = self.inner.read_blocks_out(blocks).await;
            self.active.fetch_sub(1, core::sync::atomic::Ordering::SeqCst);
            res
        }

        async fn write_blocks_in(&mut self, blocks: &[[u8; 512]]) -> Result<u32, (u32, BulkError)> {
            let cur = self.active.fetch_add(1, core::sync::atomic::Ordering::SeqCst) + 1;
            self.max_active.fetch_max(cur, core::sync::atomic::Ordering::SeqCst);
            yield_once_host().await;
            let res = self.inner.write_blocks_in(blocks).await;
            self.active.fetch_sub(1, core::sync::atomic::Ordering::SeqCst);
            res
        }

        async fn yield_now(&mut self) {}

        fn bot_reset_generation(&self) -> u32 {
            self.inner.bot_reset_generation()
        }

        async fn wait_for_bot_reset(&mut self, prev_generation: u32) {
            self.inner.wait_for_bot_reset(prev_generation).await;
        }
    }

    struct PipelinedMockBackend<'a> {
        inner: MockBackend,
        fail_read_lba: Option<u32>,
        fail_write_lba: Option<u32>,
        active: &'a core::sync::atomic::AtomicUsize,
        max_active: &'a core::sync::atomic::AtomicUsize,
    }

    impl MscBlockBackend for PipelinedMockBackend<'_> {
        fn is_mounted(&self) -> bool {
            self.inner.is_mounted()
        }

        fn allow_host_eject(&self) -> bool {
            self.inner.allow_host_eject()
        }

        async fn query_blocks(&mut self) -> u32 {
            self.inner.query_blocks().await
        }

        async fn read_blocks(&mut self, start_lba: u32, blocks: &mut [[u8; 512]]) -> bool {
            let cur = self.active.fetch_add(1, core::sync::atomic::Ordering::SeqCst) + 1;
            self.max_active.fetch_max(cur, core::sync::atomic::Ordering::SeqCst);
            yield_once_host().await;
            let ok = if self.fail_read_lba == Some(start_lba) {
                self.inner.read_calls.push((start_lba, blocks.len()));
                false
            } else {
                self.inner.read_blocks(start_lba, blocks).await
            };
            self.active.fetch_sub(1, core::sync::atomic::Ordering::SeqCst);
            ok
        }

        async fn write_blocks(&mut self, start_lba: u32, blocks: &[[u8; 512]]) -> bool {
            let cur = self.active.fetch_add(1, core::sync::atomic::Ordering::SeqCst) + 1;
            self.max_active.fetch_max(cur, core::sync::atomic::Ordering::SeqCst);
            yield_once_host().await;
            let ok = if self.fail_write_lba == Some(start_lba) {
                self.inner.write_calls.push((start_lba, blocks.len()));
                false
            } else {
                self.inner.write_blocks(start_lba, blocks).await
            };
            self.active.fetch_sub(1, core::sync::atomic::Ordering::SeqCst);
            ok
        }
    }

    #[test]
    fn pipelined_read10_write10_boundaries_and_true_overlap() {
        use core::sync::atomic::{AtomicUsize, Ordering};

        let active = AtomicUsize::new(0);
        let max_active = AtomicUsize::new(0);
        let mut engine = MscEngine::new();
        engine.set_initial_blocks(128);
        let mut io = PipelinedMockIo {
            inner: MockBulkIo::new(),
            active: &active,
            max_active: &max_active,
        };
        let mut backend = PipelinedMockBackend {
            inner: MockBackend::new(128),
            fail_read_lba: None,
            fail_write_lba: None,
            active: &active,
            max_active: &max_active,
        };
        let mut buf_a = [[0u8; 512]; 8];
        let mut buf_b = [[0u8; 512]; 8];

        // 1. Multi-half + unaligned tail READ_10: 21 sectors (8 + 8 + 5) starting at LBA 4
        let mut cdb = [0u8; 10];
        cdb[0] = SCSI_READ_10;
        cdb[2..6].copy_from_slice(&4u32.to_be_bytes());
        cdb[7..9].copy_from_slice(&21u16.to_be_bytes());
        io.inner.push_cbw(make_cbw(51, 21 * 512, 0x80, 0, &cdb));
        block_on_host(engine.process_one_pipelined(&mut io, &mut backend, &mut buf_a, &mut buf_b));
        let resp = io.inner.take_in();
        assert_eq!(resp.len(), 21 * 512 + CSW_LEN);
        assert_eq!(io.inner.zlp_count, 0);
        assert_eq!(backend.inner.read_calls, vec![(4, 8), (12, 8), (20, 5)]);
        assert_eq!(max_active.load(Ordering::SeqCst), 2, "SD read and USB IN must overlap");
        for i in 0..21 {
            assert!(resp[i * 512..(i + 1) * 512].iter().all(|&b| b == (4 + i) as u8));
        }
        assert_eq!(parse_csw(&resp[21 * 512..]), (51, 0, CSW_STATUS_PASSED));

        // 2. Single-half READ_10: 5 sectors (<= half) -> single SD read, zero overlap needed
        backend.inner.read_calls.clear();
        cdb[2..6].copy_from_slice(&30u32.to_be_bytes());
        cdb[7..9].copy_from_slice(&5u16.to_be_bytes());
        io.inner.push_cbw(make_cbw(52, 5 * 512, 0x80, 0, &cdb));
        block_on_host(engine.process_one_pipelined(&mut io, &mut backend, &mut buf_a, &mut buf_b));
        let resp5 = io.inner.take_in();
        assert_eq!(resp5.len(), 5 * 512 + CSW_LEN);
        assert_eq!(backend.inner.read_calls, vec![(30, 5)]);
        assert_eq!(parse_csw(&resp5[5 * 512..]), (52, 0, CSW_STATUS_PASSED));

        // 3. Multi-half + unaligned tail WRITE_10: 21 sectors (8 + 8 + 5) starting at LBA 10
        max_active.store(0, Ordering::SeqCst);
        cdb[0] = SCSI_WRITE_10;
        cdb[2..6].copy_from_slice(&10u32.to_be_bytes());
        cdb[7..9].copy_from_slice(&21u16.to_be_bytes());
        io.inner.push_cbw(make_cbw(53, 21 * 512, 0x00, 0, &cdb));
        for i in 0..21 {
            io.inner
                .out_data
                .extend(core::iter::repeat_n((0x40u8).wrapping_add(i as u8), 512));
        }
        block_on_host(engine.process_one_pipelined(&mut io, &mut backend, &mut buf_a, &mut buf_b));
        assert_eq!(parse_csw(&io.inner.take_in()), (53, 0, CSW_STATUS_PASSED));
        assert_eq!(backend.inner.write_calls, vec![(10, 8), (18, 8), (26, 5)]);
        assert_eq!(max_active.load(Ordering::SeqCst), 2, "USB OUT and SD write must overlap");
        for i in 0..21 {
            let expected = (0x40u8).wrapping_add(i as u8);
            assert!(backend.inner.sectors[10 + i].iter().all(|&b| b == expected));
        }
    }

    #[test]
    fn pipelined_read10_mid_transfer_sd_error_propagates_sense_and_zlp() {
        use core::sync::atomic::AtomicUsize;

        let active = AtomicUsize::new(0);
        let max_active = AtomicUsize::new(0);
        let mut engine = MscEngine::new();
        engine.set_initial_blocks(64);
        let mut io = PipelinedMockIo {
            inner: MockBulkIo::new(),
            active: &active,
            max_active: &max_active,
        };
        let mut backend = PipelinedMockBackend {
            inner: MockBackend::new(64),
            fail_read_lba: Some(8), // Fail Batch 1 while Batch 0 streams over USB
            fail_write_lba: None,
            active: &active,
            max_active: &max_active,
        };
        let mut buf_a = [[0u8; 512]; 8];
        let mut buf_b = [[0u8; 512]; 8];

        let mut cdb = [0u8; 10];
        cdb[0] = SCSI_READ_10;
        cdb[2..6].copy_from_slice(&0u32.to_be_bytes());
        cdb[7..9].copy_from_slice(&24u16.to_be_bytes());
        io.inner.push_cbw(make_cbw(61, 24 * 512, 0x80, 0, &cdb));
        block_on_host(engine.process_one_pipelined(&mut io, &mut backend, &mut buf_a, &mut buf_b));

        let resp = io.inner.take_in();
        // Batch 0 (8 sectors = 4096 B) sent + ZLP + CSW with 16-sector residue and FAILED status
        assert_eq!(resp.len(), 8 * 512 + CSW_LEN);
        assert_eq!(io.inner.zlp_count, 1);
        assert_eq!(parse_csw(&resp[8 * 512..]), (61, 16 * 512, CSW_STATUS_FAILED));
        assert_eq!(engine.sense(), (0x03, 0x11, 0x00));
    }

    #[test]
    fn pipelined_write10_mid_and_final_sd_errors_and_usb_timeout() {
        use core::sync::atomic::AtomicUsize;

        let active = AtomicUsize::new(0);
        let max_active = AtomicUsize::new(0);
        let mut engine = MscEngine::new();
        engine.set_initial_blocks(64);
        let mut io = PipelinedMockIo {
            inner: MockBulkIo::new(),
            active: &active,
            max_active: &max_active,
        };
        let mut backend = PipelinedMockBackend {
            inner: MockBackend::new(64),
            fail_read_lba: None,
            fail_write_lba: Some(0), // Fail Batch 0 while USB receives Batch 1
            active: &active,
            max_active: &max_active,
        };
        let mut buf_a = [[0u8; 512]; 8];
        let mut buf_b = [[0u8; 512]; 8];

        // 1. Mid-transfer SD write error on 24-sector WRITE_10: must NOT write Batch 1, must drain Batch 2
        let mut cdb = [0u8; 10];
        cdb[0] = SCSI_WRITE_10;
        cdb[2..6].copy_from_slice(&0u32.to_be_bytes());
        cdb[7..9].copy_from_slice(&24u16.to_be_bytes());
        io.inner.push_cbw(make_cbw(71, 24 * 512, 0x00, 0, &cdb));
        io.inner.out_data.extend(core::iter::repeat_n(0x77u8, 24 * 512));
        block_on_host(engine.process_one_pipelined(&mut io, &mut backend, &mut buf_a, &mut buf_b));
        assert_eq!(parse_csw(&io.inner.take_in()), (71, 0, CSW_STATUS_FAILED));
        assert_eq!(engine.sense(), (0x03, 0x0C, 0x00));
        assert_eq!(backend.inner.write_calls, vec![(0, 8)]);
        assert!(io.inner.out_data.is_empty(), "remaining OUT bytes must be drained");

        // 2. Final-batch SD write error (LBA 16 fails after all 24 sectors received from USB)
        backend.inner.write_calls.clear();
        backend.fail_write_lba = Some(16);
        io.inner.push_cbw(make_cbw(72, 24 * 512, 0x00, 0, &cdb));
        io.inner.out_data.extend(core::iter::repeat_n(0x88u8, 24 * 512));
        block_on_host(engine.process_one_pipelined(&mut io, &mut backend, &mut buf_a, &mut buf_b));
        assert_eq!(parse_csw(&io.inner.take_in()), (72, 0, CSW_STATUS_FAILED));
        assert_eq!(engine.sense(), (0x03, 0x0C, 0x00));
        assert_eq!(backend.inner.write_calls, vec![(0, 8), (8, 8), (16, 8)]);

        // 3. USB Bulk-OUT timeout mid-Batch 1: Batch 0 committed, partial Batch 1 NOT written, BOT reset awaited
        backend.inner.write_calls.clear();
        backend.fail_write_lba = None;
        io.inner.waited_for_reset = false;
        io.inner.push_cbw(make_cbw(73, 16 * 512, 0x00, 0, &{
            let mut c = [0u8; 10];
            c[0] = SCSI_WRITE_10;
            c[2..6].copy_from_slice(&32u32.to_be_bytes());
            c[7..9].copy_from_slice(&16u16.to_be_bytes());
            c
        }));
        // Feed Batch 0 (8 sectors) + only 2 sectors of Batch 1 -> USB timeout
        io.inner.out_data.extend(core::iter::repeat_n(0x55u8, 10 * 512));
        block_on_host(engine.process_one_pipelined(&mut io, &mut backend, &mut buf_a, &mut buf_b));
        assert_eq!(backend.inner.write_calls, vec![(32, 8)]);
        assert!(io.inner.waited_for_reset);
        assert!(io.inner.take_in().is_empty());
    }
}
