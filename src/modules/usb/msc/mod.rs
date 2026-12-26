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


pub mod engine;
#[cfg(target_arch = "xtensa")]
mod xtensa;
#[cfg(test)]
mod tests;

pub use engine::MscEngine;
#[cfg(target_arch = "xtensa")]
pub use xtensa::*;
