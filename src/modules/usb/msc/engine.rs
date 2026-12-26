use super::*;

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
