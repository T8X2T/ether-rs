//! USB Mass Storage Class (MSC) Bulk-Only Transport (BOT) + SCSI Transparent Command Set.
//!
//! Exposes the SD card's raw 512-byte sectors over USB Full-Speed Bulk IN/OUT (64-byte packets).
//! Sector I/O is dispatched per-sector through `storage_task` under `SPI_TRANSACTION_GATE`
//! so ST7789 display refreshes and encoder input remain responsive while mounted by a host PC.

pub const USB_CLASS_MSC: u8 = 0x08;
pub const USB_SUBCLASS_SCSI: u8 = 0x06;
pub const USB_PROTOCOL_BOT: u8 = 0x50;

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

/// Returns `true` when a BOT Data-In transfer needs a 0-byte ZLP before the 13-byte CSW so the
/// host terminates its Bulk IN URB cleanly instead of consuming the CSW as Data-In payload.
pub const fn needs_data_in_zlp(data_transfer_len: u32, flags: u8, sent_bytes: u32) -> bool {
    (flags & 0x80) != 0
        && data_transfer_len > 0
        && sent_bytes < data_transfer_len
        && (sent_bytes % 64) == 0
}

pub const SECTOR_SIZE: u32 = 512;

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
        if raw.len() < CBW_LEN {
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

#[cfg(target_arch = "xtensa")]
mod xtensa_impl {
    use super::*;
    use crate::hal::bus::{SPI_TRANSACTION_GATE, SharedSpiBus, set_spi_freq_khz};
    #[cfg(feature = "has-sd")]
    use crate::storage::flipper_fs::StorageManager;
    use crate::sys::bus::{
        USB_MSC_ACTIVE, USB_MSC_READ_SECTORS, USB_MSC_WRITE_SECTORS, msc_sd_block_count,
        msc_sd_read_sector, msc_sd_write_sector,
    };
    use core::mem::MaybeUninit;
    use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, signal::Signal};
    use embassy_time::{Duration, Instant};
    #[cfg(feature = "has-sd")]
    use embedded_sdmmc::Block;
    use embassy_usb::{
        Builder, Handler,
        control::{InResponse, OutResponse, Recipient, Request, RequestType},
        driver::{Driver, Endpoint, EndpointIn, EndpointOut},
        types::InterfaceNumber,
    };

    const MSC_REQ_GET_MAX_LUN: u8 = 0xFE;
    const MSC_REQ_BOMSR: u8 = 0xFF;
    const OUT_TRANSFER_TIMEOUT: Duration = Duration::from_secs(5);
    #[cfg(feature = "has-sd")]
    pub const MSC_BATCH_BLOCKS: usize = 16;

    static BOT_RESET_GENERATION: AtomicU32 = AtomicU32::new(0);
    static BOT_RESET_SIGNAL: Signal<CriticalSectionRawMutex, u32> = Signal::new();
    static USB_MSC_CONFIGURED: AtomicBool = AtomicBool::new(false);
    static USB_MSC_CONFIGURED_SIG: Signal<CriticalSectionRawMutex, bool> = Signal::new();

    static MSC_READ_CMDS: AtomicU32 = AtomicU32::new(0);
    static MSC_READ_GAP_US: AtomicU32 = AtomicU32::new(0);
    static MSC_READ_GAP_CNT: AtomicU32 = AtomicU32::new(0);
    static MSC_READ_CMD_US: AtomicU32 = AtomicU32::new(0);
    static MSC_READ_SD_US: AtomicU32 = AtomicU32::new(0);
    static MSC_READ_USB_US: AtomicU32 = AtomicU32::new(0);
    static MSC_ERR_COUNT: AtomicU32 = AtomicU32::new(0);
    static MSC_RETRY_COUNT: AtomicU32 = AtomicU32::new(0);
    static MSC_REINIT_COUNT: AtomicU32 = AtomicU32::new(0);
    static MSC_LAST_ACTIVITY_MS: AtomicU32 = AtomicU32::new(0);

    #[derive(Clone, Copy, Debug, Default)]
    pub struct MscPerfSnapshot {
        pub cmds: u32,
        pub avg_gap_us: u32,
        pub avg_cmd_us: u32,
        pub avg_sd_us: u32,
        pub avg_usb_us: u32,
        pub errs: u32,
        pub retries: u32,
        pub reinits: u32,
        pub last_activity_ms: u32,
    }

    pub fn reset_msc_perf() {
        MSC_READ_CMDS.store(0, Ordering::Relaxed);
        MSC_READ_GAP_US.store(0, Ordering::Relaxed);
        MSC_READ_GAP_CNT.store(0, Ordering::Relaxed);
        MSC_READ_CMD_US.store(0, Ordering::Relaxed);
        MSC_READ_SD_US.store(0, Ordering::Relaxed);
        MSC_READ_USB_US.store(0, Ordering::Relaxed);
        MSC_ERR_COUNT.store(0, Ordering::Relaxed);
        MSC_RETRY_COUNT.store(0, Ordering::Relaxed);
        MSC_REINIT_COUNT.store(0, Ordering::Relaxed);
        MSC_LAST_ACTIVITY_MS.store(0, Ordering::Relaxed);
    }

    pub fn msc_perf_snapshot() -> MscPerfSnapshot {
        let cmds = MSC_READ_CMDS.load(Ordering::Relaxed);
        let denom = cmds.max(1);
        let gap_cnt = MSC_READ_GAP_CNT.load(Ordering::Relaxed).max(1);
        MscPerfSnapshot {
            cmds,
            avg_gap_us: MSC_READ_GAP_US.load(Ordering::Relaxed) / gap_cnt,
            avg_cmd_us: MSC_READ_CMD_US.load(Ordering::Relaxed) / denom,
            avg_sd_us: MSC_READ_SD_US.load(Ordering::Relaxed) / denom,
            avg_usb_us: MSC_READ_USB_US.load(Ordering::Relaxed) / denom,
            errs: MSC_ERR_COUNT.load(Ordering::Relaxed),
            retries: MSC_RETRY_COUNT.load(Ordering::Relaxed),
            reinits: MSC_REINIT_COUNT.load(Ordering::Relaxed),
            last_activity_ms: MSC_LAST_ACTIVITY_MS.load(Ordering::Relaxed),
        }
    }

    pub fn reset_usb_msc_configured() {
        USB_MSC_CONFIGURED.store(false, Ordering::Release);
        USB_MSC_CONFIGURED_SIG.reset();
    }

    pub async fn wait_usb_msc_configured() -> bool {
        USB_MSC_CONFIGURED_SIG.wait().await
    }

    enum MscBackend<'a> {
        Rpc,
        #[cfg(feature = "has-sd")]
        Direct {
            storage: &'a mut StorageManager,
            spi_bus: &'static SharedSpiBus,
            init_khz: u32,
            data_khz: u32,
            batch: &'a mut [Block; MSC_BATCH_BLOCKS],
        },
        #[cfg(not(feature = "has-sd"))]
        _Phantom(core::marker::PhantomData<&'a ()>),
    }

    impl MscBackend<'_> {
        async fn query_blocks(&mut self) -> u32 {
            match self {
                Self::Rpc => msc_sd_block_count().await,
                #[cfg(feature = "has-sd")]
                Self::Direct {
                    storage,
                    spi_bus,
                    init_khz,
                    data_khz,
                    ..
                } => {
                    let _gate = SPI_TRANSACTION_GATE.lock().await;
                    let mut blocks = if set_spi_freq_khz(spi_bus, *data_khz).await.is_ok() {
                        storage.block_count().unwrap_or(0)
                    } else {
                        0
                    };
                    if blocks == 0 {
                        MSC_RETRY_COUNT.fetch_add(1, Ordering::Relaxed);
                        storage.mark_uninit();
                        if set_spi_freq_khz(spi_bus, *init_khz).await.is_ok() {
                            blocks = storage.block_count().unwrap_or(0);
                        }
                    }
                    blocks
                }
                #[cfg(not(feature = "has-sd"))]
                Self::_Phantom(_) => 0,
            }
        }

        async fn read_sector(&mut self, lba: u32, out: &mut [u8; 512]) -> bool {
            match self {
                Self::Rpc => msc_sd_read_sector(lba, out).await,
                #[cfg(feature = "has-sd")]
                Self::Direct {
                    storage,
                    spi_bus,
                    init_khz,
                    data_khz,
                    ..
                } => {
                    let _gate = SPI_TRANSACTION_GATE.lock().await;
                    if set_spi_freq_khz(spi_bus, *data_khz).await.is_ok()
                        && storage.read_raw_sector(lba, out).is_ok()
                    {
                        return true;
                    }
                    MSC_RETRY_COUNT.fetch_add(1, Ordering::Relaxed);
                    storage.mark_uninit();
                    if set_spi_freq_khz(spi_bus, *init_khz).await.is_ok() {
                        let _ = storage.block_count();
                    }
                    let ok = set_spi_freq_khz(spi_bus, *data_khz).await.is_ok()
                        && storage.read_raw_sector(lba, out).is_ok();
                    if !ok {
                        MSC_ERR_COUNT.fetch_add(1, Ordering::Relaxed);
                    }
                    ok
                }
                #[cfg(not(feature = "has-sd"))]
                Self::_Phantom(_) => false,
            }
        }

        async fn write_sector(&mut self, lba: u32, data: &[u8; 512]) -> bool {
            match self {
                Self::Rpc => msc_sd_write_sector(lba, data).await,
                #[cfg(feature = "has-sd")]
                Self::Direct {
                    storage,
                    spi_bus,
                    init_khz,
                    data_khz,
                    ..
                } => {
                    let _gate = SPI_TRANSACTION_GATE.lock().await;
                    if set_spi_freq_khz(spi_bus, *data_khz).await.is_ok()
                        && storage.write_raw_sector(lba, data).is_ok()
                    {
                        return true;
                    }
                    MSC_RETRY_COUNT.fetch_add(1, Ordering::Relaxed);
                    storage.mark_uninit();
                    if set_spi_freq_khz(spi_bus, *init_khz).await.is_ok() {
                        let _ = storage.block_count();
                    }
                    let ok = set_spi_freq_khz(spi_bus, *data_khz).await.is_ok()
                        && storage.write_raw_sector(lba, data).is_ok();
                    if !ok {
                        MSC_ERR_COUNT.fetch_add(1, Ordering::Relaxed);
                    }
                    ok
                }
                #[cfg(not(feature = "has-sd"))]
                Self::_Phantom(_) => false,
            }
        }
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

        fn control_in<'a>(&'a mut self, req: Request, buf: &'a mut [u8]) -> Option<InResponse<'a>> {
            if (req.request_type, req.recipient, req.index)
                != (RequestType::Class, Recipient::Interface, self.if_num.0 as u16)
            {
                return None;
            }
            if req.request == MSC_REQ_GET_MAX_LUN && !buf.is_empty() {
                buf[0] = 0; // Single LUN (LUN 0)
                Some(InResponse::Accepted(&buf[..1]))
            } else {
                Some(InResponse::Rejected)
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
            if req.request == MSC_REQ_BOMSR && req.value == 0 && req.length == 0 {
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

    pub struct MscClass<'d, D: Driver<'d>> {
        ep_in: D::EndpointIn,
        ep_out: D::EndpointOut,
        sense: (u8, u8, u8),
        was_mounted: bool,
        unit_attention: bool,
        cached_blocks: u32,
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
                sense: (0, 0, 0),
                was_mounted: false,
                unit_attention: false,
                cached_blocks: 0,
            }
        }

        /// Pre-populates block count when booting directly into USB Mass Storage mode so the
        /// host OS sees ready media immediately on enumeration without a spurious Unit Attention.
        pub fn set_initial_blocks(&mut self, blocks: u32) {
            if blocks > 0 {
                self.was_mounted = true;
                self.unit_attention = false;
                self.cached_blocks = blocks;
            }
        }

        async fn write_bulk_all(&mut self, data: &[u8]) -> bool {
            for chunk in data.chunks(64) {
                if self.ep_in.write(chunk).await.is_err() {
                    return false;
                }
            }
            true
        }

        async fn read_bulk_exact(&mut self, out: &mut [u8]) -> usize {
            let mut off = 0usize;
            let read = async {
                while off < out.len() {
                    let end = (off + 64).min(out.len());
                    match self.ep_out.read(&mut out[off..end]).await {
                        Ok(n) if n > 0 => off += n,
                        _ => break,
                    }
                }
            };
            let _ = embassy_time::with_timeout(OUT_TRANSFER_TIMEOUT, read).await;
            off
        }

        async fn send_csw(&mut self, tag: u32, residue: u32, status: u8) {
            let csw = build_csw(tag, residue, status);
            let _ = self.ep_in.write(&csw).await;
        }

        /// Terminates a short/failed Data-In phase with a ZLP when required by BOT, then sends CSW.
        async fn finish_data_in(&mut self, cbw: &Cbw, sent_bytes: u32, status: u8) {
            if needs_data_in_zlp(cbw.data_transfer_len, cbw.flags, sent_bytes) {
                let _ = self.ep_in.write(&[]).await;
            }
            let residue = cbw.data_transfer_len.saturating_sub(sent_bytes);
            self.send_csw(cbw.tag, residue, status).await;
        }

        async fn drain_out_bytes(&mut self, total: u32) -> bool {
            let mut rem = total;
            let mut discard = [0u8; 64];
            let drain = async {
                while rem > 0 {
                    let want = (rem as usize).min(discard.len());
                    match self.ep_out.read(&mut discard[..want]).await {
                        Ok(n) if n > 0 => rem = rem.saturating_sub(n as u32),
                        _ => return false,
                    }
                }
                true
            };
            embassy_time::with_timeout(OUT_TRANSFER_TIMEOUT, drain)
                .await
                .unwrap_or(false)
        }

        async fn drain_out_if_needed(&mut self, cbw: &Cbw) -> Option<u32> {
            if cbw.data_transfer_len > 0 && (cbw.flags & 0x80) == 0 {
                self.drain_out_bytes(cbw.data_transfer_len)
                    .await
                    .then_some(0)
            } else {
                Some(cbw.data_transfer_len)
            }
        }

        async fn drain_out_or_wait_for_reset(
            &mut self,
            cbw: &Cbw,
            reset_generation: u32,
        ) -> Option<u32> {
            match self.drain_out_if_needed(cbw).await {
                Some(residue) => Some(residue),
                None => {
                    esp_println::println!("[msc] incomplete OUT drain; waiting for BOT reset");
                    self.wait_for_bot_reset(reset_generation).await;
                    None
                }
            }
        }

        async fn wait_for_bot_reset(&mut self, reset_generation: u32) {
            // Embassy's endpoint abstraction has no device-side stall method. Withhold the CSW
            // and stop consuming bulk data until the host's BOT reset recovery sequence arrives.
            loop {
                if BOT_RESET_GENERATION.load(Ordering::Acquire) != reset_generation {
                    return;
                }
                if BOT_RESET_SIGNAL.wait().await != reset_generation {
                    return;
                }
            }
        }

        /// Runs the Bulk-Only Transport SCSI command loop via inter-task `storage_task` RPC.
        pub async fn run(&mut self) -> ! {
            self.run_with_backend(MscBackend::Rpc).await
        }

        /// Runs the Bulk-Only Transport SCSI command loop with direct SPI SD card access (zero RPC,
        /// multi-block `CMD18`/`CMD25` batching using caller-supplied static buffer).
        #[cfg(feature = "has-sd")]
        pub async fn run_direct(
            &mut self,
            storage: &mut StorageManager,
            spi_bus: &'static SharedSpiBus,
            init_khz: u32,
            data_khz: u32,
            batch: &mut [Block; MSC_BATCH_BLOCKS],
        ) -> ! {
            self.run_with_backend(MscBackend::Direct {
                storage,
                spi_bus,
                init_khz,
                data_khz,
                batch,
            })
            .await
        }

        async fn run_with_backend(&mut self, mut backend: MscBackend<'_>) -> ! {
            let mut cbw_buf = [0u8; 64];
            let mut sector = [0u8; 512];
            let mut prev_read_done: Option<Instant> = None;

            loop {
                self.ep_out.wait_enabled().await;
                self.ep_in.wait_enabled().await;

                let n = match self.ep_out.read(&mut cbw_buf).await {
                    Ok(n) => n,
                    Err(_) => continue,
                };
                let cbw_rx_at = Instant::now();
                let Some(cbw) = Cbw::parse(&cbw_buf[..n]) else {
                    continue;
                };
                let reset_generation = BOT_RESET_GENERATION.load(Ordering::Acquire);

                let mounted = USB_MSC_ACTIVE.load(Ordering::Acquire);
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
                    if (cbw.flags & 0x80) != 0 {
                        self.finish_data_in(&cbw, 0, CSW_STATUS_FAILED).await;
                    } else {
                        let Some(residue) = self
                            .drain_out_or_wait_for_reset(&cbw, reset_generation)
                            .await
                        else {
                            continue;
                        };
                        self.send_csw(cbw.tag, residue, CSW_STATUS_FAILED).await;
                    }
                    continue;
                }

                match cbw.opcode() {
                    SCSI_INQUIRY => {
                        let evpd = (cbw.cb[1] & 0x01) != 0;
                        let alloc_len = if cbw.cb[4] > 0 {
                            (cbw.data_transfer_len as usize).min(cbw.cb[4] as usize)
                        } else {
                            cbw.data_transfer_len as usize
                        };
                        if evpd {
                            if cbw.cb[2] == 0x00 {
                                // Supported VPD Pages (only page 0x00)
                                let vpd = [0x00u8, 0x00, 0x00, 0x01, 0x00];
                                let len = alloc_len.min(vpd.len());
                                let _ = self.write_bulk_all(&vpd[..len]).await;
                                self.finish_data_in(&cbw, len as u32, CSW_STATUS_PASSED)
                                    .await;
                            } else {
                                self.sense = (0x05, 0x24, 0x00); // Illegal Request - Invalid Field in CDB
                                self.finish_data_in(&cbw, 0, CSW_STATUS_FAILED).await;
                            }
                        } else {
                            let resp = build_inquiry_response();
                            let len = alloc_len.min(resp.len());
                            let _ = self.write_bulk_all(&resp[..len]).await;
                            self.finish_data_in(&cbw, len as u32, CSW_STATUS_PASSED)
                                .await;
                        }
                    }
                    SCSI_REQUEST_SENSE => {
                        let (sk, asc, ascq) = self.sense;
                        self.sense = (0, 0, 0);
                        let resp = build_request_sense(sk, asc, ascq);
                        let len = (cbw.data_transfer_len as usize).min(resp.len());
                        let _ = self.write_bulk_all(&resp[..len]).await;
                        self.finish_data_in(&cbw, len as u32, CSW_STATUS_PASSED)
                            .await;
                    }
                    SCSI_TEST_UNIT_READY => {
                        if !mounted || self.cached_blocks == 0 {
                            self.sense = (0x02, 0x3A, 0x00); // Not Ready - Medium Not Present
                            self.send_csw(cbw.tag, 0, CSW_STATUS_FAILED).await;
                        } else if self.unit_attention {
                            self.unit_attention = false;
                            self.sense = (0x06, 0x28, 0x00); // Unit Attention - Medium Changed
                            self.send_csw(cbw.tag, 0, CSW_STATUS_FAILED).await;
                        } else {
                            self.send_csw(cbw.tag, 0, CSW_STATUS_PASSED).await;
                        }
                    }
                    SCSI_PREVENT_ALLOW_MEDIUM_REMOVAL
                    | SCSI_SYNCHRONIZE_CACHE_10
                    | SCSI_VERIFY_10 => {
                        self.send_csw(cbw.tag, 0, CSW_STATUS_PASSED).await;
                    }
                    SCSI_START_STOP_UNIT => {
                        let loej = (cbw.cb[4] & 0x02) != 0;
                        let start = (cbw.cb[4] & 0x01) != 0;
                        if start {
                            USB_MSC_ACTIVE.store(true, Ordering::Release);
                        } else if loej && matches!(backend, MscBackend::Rpc) {
                            // Host safely ejected the drive in on-demand RPC mode
                            USB_MSC_ACTIVE.store(false, Ordering::Release);
                            self.was_mounted = false;
                            USB_MSC_CONFIGURED.store(false, Ordering::Release);
                            USB_MSC_CONFIGURED_SIG.signal(false);
                        }
                        self.send_csw(cbw.tag, 0, CSW_STATUS_PASSED).await;
                    }
                    SCSI_MODE_SENSE_6 => {
                        let resp = [0x03u8, 0x00, 0x00, 0x00];
                        let len = (cbw.data_transfer_len as usize).min(resp.len());
                        let _ = self.write_bulk_all(&resp[..len]).await;
                        self.finish_data_in(&cbw, len as u32, CSW_STATUS_PASSED)
                            .await;
                    }
                    SCSI_MODE_SENSE_10 => {
                        let resp = [0x00u8, 0x06, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];
                        let len = (cbw.data_transfer_len as usize).min(resp.len());
                        let _ = self.write_bulk_all(&resp[..len]).await;
                        self.finish_data_in(&cbw, len as u32, CSW_STATUS_PASSED)
                            .await;
                    }
                    SCSI_READ_FORMAT_CAPACITIES => {
                        if !mounted || self.cached_blocks == 0 {
                            self.sense = (0x02, 0x3A, 0x00);
                            self.finish_data_in(&cbw, 0, CSW_STATUS_FAILED).await;
                        } else {
                            let resp = build_read_format_capacities(self.cached_blocks);
                            let len = (cbw.data_transfer_len as usize).min(resp.len());
                            let _ = self.write_bulk_all(&resp[..len]).await;
                            self.finish_data_in(&cbw, len as u32, CSW_STATUS_PASSED)
                                .await;
                        }
                    }
                    SCSI_READ_CAPACITY_10 => {
                        if !mounted || self.cached_blocks == 0 {
                            self.sense = (0x02, 0x3A, 0x00);
                            self.finish_data_in(&cbw, 0, CSW_STATUS_FAILED).await;
                        } else {
                            let resp = build_read_capacity_10(self.cached_blocks);
                            let len = (cbw.data_transfer_len as usize).min(resp.len());
                            let _ = self.write_bulk_all(&resp[..len]).await;
                            self.finish_data_in(&cbw, len as u32, CSW_STATUS_PASSED)
                                .await;
                        }
                    }
                    SCSI_READ_10 => {
                        let cmd_t0 = cbw_rx_at;
                        if let Some(prev) = prev_read_done {
                            let gap = cmd_t0.saturating_duration_since(prev).as_micros() as u32;
                            // Ignore multi-second user idle gaps between separate benchmarks
                            if gap < 500_000 {
                                MSC_READ_GAP_US.fetch_add(gap, Ordering::Relaxed);
                                MSC_READ_GAP_CNT.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                        let (lba, blocks) = cbw.rw10_params();
                        if !mounted || self.cached_blocks == 0 {
                            self.sense = (0x02, 0x3A, 0x00);
                            MSC_ERR_COUNT.fetch_add(1, Ordering::Relaxed);
                            self.finish_data_in(&cbw, 0, CSW_STATUS_FAILED).await;
                            continue;
                        }
                        let expected_bytes = (blocks as u32).saturating_mul(SECTOR_SIZE);
                        let end_lba = lba.checked_add(blocks as u32);
                        if end_lba.is_none_or(|end| end > self.cached_blocks)
                            || cbw.data_transfer_len < expected_bytes
                        {
                            self.sense = (0x05, 0x21, 0x00); // Illegal Request - LBA Out of Range
                            MSC_ERR_COUNT.fetch_add(1, Ordering::Relaxed);
                            self.finish_data_in(&cbw, 0, CSW_STATUS_FAILED).await;
                            continue;
                        }
                        let mut ok = true;
                        let mut sent_bytes: u32 = 0;
                        let mut ep_err = false;
                        let mut sd_us_total: u32 = 0;
                        let mut usb_us_total: u32 = 0;

                        match &mut backend {
                            #[cfg(feature = "has-sd")]
                            MscBackend::Direct {
                                storage,
                                spi_bus,
                                init_khz,
                                data_khz,
                                batch,
                            } => {
                                let mut done = 0usize;
                                let total = blocks as usize;
                                while done < total {
                                    let chunk = (total - done).min(batch.len());
                                    let cur_lba = lba + done as u32;
                                    let sd_t0 = Instant::now();
                                    let read_ok = {
                                        let _gate = SPI_TRANSACTION_GATE.lock().await;
                                        if set_spi_freq_khz(spi_bus, *data_khz).await.is_ok()
                                            && storage
                                                .read_raw_sectors(cur_lba, &mut batch[..chunk])
                                                .is_ok()
                                        {
                                            true
                                        } else {
                                            // Retry once without full card re-init
                                            MSC_RETRY_COUNT.fetch_add(1, Ordering::Relaxed);
                                            if set_spi_freq_khz(spi_bus, *data_khz).await.is_ok()
                                                && storage
                                                    .read_raw_sectors(cur_lba, &mut batch[..chunk])
                                                    .is_ok()
                                            {
                                                true
                                            } else {
                                                MSC_REINIT_COUNT.fetch_add(1, Ordering::Relaxed);
                                                storage.mark_uninit();
                                                if set_spi_freq_khz(spi_bus, *init_khz).await.is_ok()
                                                {
                                                    let _ = storage.block_count();
                                                }
                                                set_spi_freq_khz(spi_bus, *data_khz).await.is_ok()
                                                    && storage
                                                        .read_raw_sectors(
                                                            cur_lba,
                                                            &mut batch[..chunk],
                                                        )
                                                        .is_ok()
                                            }
                                        }
                                    };
                                    sd_us_total = sd_us_total
                                        .saturating_add(sd_t0.elapsed().as_micros() as u32);
                                    if !read_ok {
                                        ok = false;
                                        MSC_ERR_COUNT.fetch_add(1, Ordering::Relaxed);
                                        self.sense = (0x03, 0x11, 0x00); // Medium Error
                                        break;
                                    }
                                    let usb_t0 = Instant::now();
                                    for blk in &batch[..chunk] {
                                        if !self.write_bulk_all(&blk.contents).await {
                                            ok = false;
                                            ep_err = true;
                                            break;
                                        }
                                        sent_bytes = sent_bytes.saturating_add(SECTOR_SIZE);
                                    }
                                    usb_us_total = usb_us_total
                                        .saturating_add(usb_t0.elapsed().as_micros() as u32);
                                    if ep_err {
                                        break;
                                    }
                                    done += chunk;
                                    USB_MSC_READ_SECTORS
                                        .fetch_add(chunk as u32, Ordering::Relaxed);
                                    embassy_futures::yield_now().await;
                                }
                            }
                            _ => {
                                for b in 0..blocks {
                                    let cur_lba = lba + b as u32;
                                    let sd_t0 = Instant::now();
                                    let read_ok = backend.read_sector(cur_lba, &mut sector).await;
                                    sd_us_total = sd_us_total
                                        .saturating_add(sd_t0.elapsed().as_micros() as u32);
                                    if !read_ok {
                                        ok = false;
                                        self.sense = (0x03, 0x11, 0x00);
                                        break;
                                    }
                                    let usb_t0 = Instant::now();
                                    if !self.write_bulk_all(&sector).await {
                                        ok = false;
                                        ep_err = true;
                                        break;
                                    }
                                    usb_us_total = usb_us_total
                                        .saturating_add(usb_t0.elapsed().as_micros() as u32);
                                    sent_bytes = sent_bytes.saturating_add(SECTOR_SIZE);
                                    USB_MSC_READ_SECTORS.fetch_add(1, Ordering::Relaxed);
                                    if (b & 7) == 7 {
                                        embassy_futures::yield_now().await;
                                    }
                                }
                            }
                        }

                        if !ep_err {
                            let csw_t0 = Instant::now();
                            self.finish_data_in(
                                &cbw,
                                sent_bytes,
                                if ok { CSW_STATUS_PASSED } else { CSW_STATUS_FAILED },
                            )
                            .await;
                            usb_us_total =
                                usb_us_total.saturating_add(csw_t0.elapsed().as_micros() as u32);
                        }
                        let done_at = Instant::now();
                        prev_read_done = Some(done_at);
                        let cmd_us = done_at.saturating_duration_since(cmd_t0).as_micros() as u32;
                        MSC_READ_CMDS.fetch_add(1, Ordering::Relaxed);
                        MSC_READ_CMD_US.fetch_add(cmd_us, Ordering::Relaxed);
                        MSC_READ_SD_US.fetch_add(sd_us_total, Ordering::Relaxed);
                        MSC_READ_USB_US.fetch_add(usb_us_total, Ordering::Relaxed);
                        MSC_LAST_ACTIVITY_MS.store(done_at.as_millis() as u32, Ordering::Relaxed);
                    }
                    SCSI_WRITE_10 => {
                        let (lba, blocks) = cbw.rw10_params();
                        if !mounted || self.cached_blocks == 0 {
                            self.sense = (0x02, 0x3A, 0x00);
                            let Some(residue) = self
                                .drain_out_or_wait_for_reset(&cbw, reset_generation)
                                .await
                            else {
                                continue;
                            };
                            self.send_csw(cbw.tag, residue, CSW_STATUS_FAILED).await;
                            continue;
                        }
                        let expected_bytes = (blocks as u32).saturating_mul(SECTOR_SIZE);
                        let end_lba = lba.checked_add(blocks as u32);
                        if end_lba.is_none_or(|end| end > self.cached_blocks) {
                            self.sense = (0x05, 0x21, 0x00); // Illegal Request - LBA Out of Range
                            let Some(residue) = self
                                .drain_out_or_wait_for_reset(&cbw, reset_generation)
                                .await
                            else {
                                continue;
                            };
                            self.send_csw(cbw.tag, residue, CSW_STATUS_FAILED).await;
                            continue;
                        }
                        if cbw.data_transfer_len != expected_bytes {
                            self.sense = (0x05, 0x24, 0x00); // Illegal Request - Invalid Field in CDB
                            let Some(residue) = self
                                .drain_out_or_wait_for_reset(&cbw, reset_generation)
                                .await
                            else {
                                continue;
                            };
                            self.send_csw(cbw.tag, residue, CSW_STATUS_FAILED).await;
                            continue;
                        }
                        let mut ok = true;
                        let mut recv_bytes: u32 = 0;
                        match &mut backend {
                            #[cfg(feature = "has-sd")]
                            MscBackend::Direct {
                                storage,
                                spi_bus,
                                init_khz,
                                data_khz,
                                batch,
                            } => {
                                let mut done = 0usize;
                                let total = blocks as usize;
                                while done < total {
                                    let chunk = (total - done).min(batch.len());
                                    for blk in &mut batch[..chunk] {
                                        let received = self.read_bulk_exact(&mut blk.contents).await;
                                        recv_bytes = recv_bytes.saturating_add(received as u32);
                                        if received != blk.contents.len() {
                                            ok = false;
                                            break;
                                        }
                                    }
                                    if !ok {
                                        break;
                                    }
                                    let cur_lba = lba + done as u32;
                                    let write_ok = {
                                        let _gate = SPI_TRANSACTION_GATE.lock().await;
                                        if set_spi_freq_khz(spi_bus, *data_khz).await.is_ok()
                                            && storage
                                                .write_raw_sectors(cur_lba, &batch[..chunk])
                                                .is_ok()
                                        {
                                            true
                                        } else {
                                            MSC_RETRY_COUNT.fetch_add(1, Ordering::Relaxed);
                                            if set_spi_freq_khz(spi_bus, *data_khz).await.is_ok()
                                                && storage
                                                    .write_raw_sectors(cur_lba, &batch[..chunk])
                                                    .is_ok()
                                            {
                                                true
                                            } else {
                                                MSC_REINIT_COUNT.fetch_add(1, Ordering::Relaxed);
                                                storage.mark_uninit();
                                                if set_spi_freq_khz(spi_bus, *init_khz).await.is_ok()
                                                {
                                                    let _ = storage.block_count();
                                                }
                                                set_spi_freq_khz(spi_bus, *data_khz).await.is_ok()
                                                    && storage
                                                        .write_raw_sectors(cur_lba, &batch[..chunk])
                                                        .is_ok()
                                            }
                                        }
                                    };
                                    if !write_ok {
                                        ok = false;
                                        MSC_ERR_COUNT.fetch_add(1, Ordering::Relaxed);
                                        self.sense = (0x03, 0x0C, 0x00); // Medium Error - Write Error
                                        break;
                                    }
                                    done += chunk;
                                    USB_MSC_WRITE_SECTORS
                                        .fetch_add(chunk as u32, Ordering::Relaxed);
                                    embassy_futures::yield_now().await;
                                }
                            }
                            _ => {
                                for b in 0..blocks {
                                    let received = self.read_bulk_exact(&mut sector).await;
                                    recv_bytes = recv_bytes.saturating_add(received as u32);
                                    if received != sector.len() {
                                        ok = false;
                                        break;
                                    }
                                    let cur_lba = lba + b as u32;
                                    if !backend.write_sector(cur_lba, &sector).await {
                                        ok = false;
                                        self.sense = (0x03, 0x0C, 0x00); // Medium Error - Write Error
                                        break;
                                    }
                                    USB_MSC_WRITE_SECTORS.fetch_add(1, Ordering::Relaxed);
                                    if (b & 7) == 7 {
                                        embassy_futures::yield_now().await;
                                    }
                                }
                            }
                        }
                        MSC_LAST_ACTIVITY_MS
                            .store(Instant::now().as_millis() as u32, Ordering::Relaxed);
                        let rem_out = cbw.data_transfer_len.saturating_sub(recv_bytes);
                        let residue = if !ok && rem_out > 0 && (cbw.flags & 0x80) == 0 {
                            if !self.drain_out_bytes(rem_out).await {
                                esp_println::println!(
                                    "[msc] incomplete WRITE(10) drain; waiting for BOT reset"
                                );
                                self.wait_for_bot_reset(reset_generation).await;
                                continue;
                            }
                            0
                        } else {
                            rem_out
                        };
                        self.send_csw(
                            cbw.tag,
                            residue,
                            if ok { CSW_STATUS_PASSED } else { CSW_STATUS_FAILED },
                        )
                        .await;
                    }
                    _ => {
                        self.sense = (0x05, 0x20, 0x00); // Illegal Request - Invalid Opcode
                        if (cbw.flags & 0x80) != 0 {
                            self.finish_data_in(&cbw, 0, CSW_STATUS_FAILED).await;
                        } else {
                            let Some(residue) = self
                                .drain_out_or_wait_for_reset(&cbw, reset_generation)
                                .await
                            else {
                                continue;
                            };
                            self.send_csw(cbw.tag, residue, CSW_STATUS_FAILED).await;
                        }
                    }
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

    #[test]
    fn cbw_parse_and_csw_format_roundtrip() {
        let mut raw = [0u8; CBW_LEN];
        raw[0..4].copy_from_slice(&CBW_SIGNATURE.to_le_bytes());
        raw[4..8].copy_from_slice(&0x1122_3344u32.to_le_bytes());
        raw[8..12].copy_from_slice(&1024u32.to_le_bytes());
        raw[12] = 0x80; // IN
        raw[13] = 0;
        raw[14] = 10; // READ(10)
        raw[15] = SCSI_READ_10;
        raw[17..21].copy_from_slice(&0x0000_0040u32.to_be_bytes()); // LBA 64
        raw[22..24].copy_from_slice(&2u16.to_be_bytes()); // 2 blocks

        let cbw = Cbw::parse(&raw).expect("valid CBW");
        assert_eq!(cbw.tag, 0x1122_3344);
        assert_eq!(cbw.data_transfer_len, 1024);
        assert_eq!(cbw.opcode(), SCSI_READ_10);
        assert_eq!(cbw.rw10_params(), (64, 2));

        let csw = build_csw(cbw.tag, 0, CSW_STATUS_PASSED);
        assert_eq!(&csw[0..4], &CSW_SIGNATURE.to_le_bytes());
        assert_eq!(&csw[4..8], &0x1122_3344u32.to_le_bytes());
        assert_eq!(csw[12], CSW_STATUS_PASSED);

        let cap = build_read_capacity_10(62_333_952);
        assert_eq!(u32::from_be_bytes([cap[0], cap[1], cap[2], cap[3]]), 62_333_951);
        assert_eq!(u32::from_be_bytes([cap[4], cap[5], cap[6], cap[7]]), 512);
    }

    #[test]
    fn bot_data_in_zlp_and_scsi_responses() {
        // Failed Data-In (sent 0 of 252) must send ZLP before CSW
        assert!(needs_data_in_zlp(252, 0x80, 0));
        // Exact 64B multiple shorter than expected must send ZLP
        assert!(needs_data_in_zlp(512, 0x80, 64));
        // Short packet (< 64B, not multiple of 64) already terminates URB
        assert!(!needs_data_in_zlp(252, 0x80, 12));
        // Exact full transfer needs no ZLP
        assert!(!needs_data_in_zlp(512, 0x80, 512));
        // Data-Out never sends Bulk IN ZLP
        assert!(!needs_data_in_zlp(512, 0x00, 0));

        let inq = build_inquiry_response();
        assert_eq!(inq.len(), 36);
        assert_eq!(inq[1], 0x80); // Removable media

        let fmt = build_read_format_capacities(1024);
        assert_eq!(fmt.len(), 12);
        assert_eq!(u32::from_be_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]), 1024);
        assert_eq!(fmt[8], 0x02);
        assert_eq!(&fmt[9..12], &[0x00, 0x02, 0x00]); // 512B block size
    }

    #[test]
    fn multi_sector_read10_and_write10_cbw_csw_accounting() {
        for (opcode, flags, tag) in [
            (SCSI_READ_10, 0x80u8, 0xDEAD_BEEFu32),
            (SCSI_WRITE_10, 0x00u8, 0xCAFE_BABEu32),
        ] {
            let lba = 2048u32;
            let transfer_blocks = 8u16;
            let expected_bytes = (transfer_blocks as u32) * SECTOR_SIZE;
            assert_eq!(expected_bytes, 4096);

            let mut raw = [0u8; CBW_LEN];
            raw[0..4].copy_from_slice(&CBW_SIGNATURE.to_le_bytes());
            raw[4..8].copy_from_slice(&tag.to_le_bytes());
            raw[8..12].copy_from_slice(&expected_bytes.to_le_bytes());
            raw[12] = flags;
            raw[13] = 0;
            raw[14] = 10;
            raw[15] = opcode;
            raw[17..21].copy_from_slice(&lba.to_be_bytes());
            raw[22..24].copy_from_slice(&transfer_blocks.to_be_bytes());

            let cbw = Cbw::parse(&raw).expect("valid multi-sector CBW");
            assert_eq!(cbw.opcode(), opcode);
            assert_eq!(cbw.rw10_params(), (lba, transfer_blocks));
            assert_eq!(cbw.data_transfer_len, expected_bytes);

            // Simulate streaming 8 sectors (each 512B = 8 x 64B USB FS packets)
            let mut transferred = 0u32;
            let mut usb_packets = 0u32;
            for i in 0..transfer_blocks {
                let _cur_lba = lba + i as u32;
                let sector = [0u8; SECTOR_SIZE as usize];
                for chunk in sector.chunks(64) {
                    transferred += chunk.len() as u32;
                    usb_packets += 1;
                }
            }
            assert_eq!(transferred, expected_bytes);
            assert_eq!(usb_packets, 64);
            assert!(!needs_data_in_zlp(cbw.data_transfer_len, cbw.flags, transferred));

            let residue = cbw.data_transfer_len.saturating_sub(transferred);
            assert_eq!(residue, 0);
            let csw = build_csw(cbw.tag, residue, CSW_STATUS_PASSED);
            assert_eq!(&csw[0..4], &CSW_SIGNATURE.to_le_bytes());
            assert_eq!(&csw[4..8], &tag.to_le_bytes());
            assert_eq!(u32::from_le_bytes([csw[8], csw[9], csw[10], csw[11]]), 0);
            assert_eq!(csw[12], CSW_STATUS_PASSED);
        }
    }
}
