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
