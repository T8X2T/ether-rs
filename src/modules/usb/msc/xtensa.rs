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
