#[cfg(all(target_arch = "xtensa", feature = "has-pn532"))]
use super::emv::{
    EmvCardInfo, SELECT_PPSE_APDU, build_gpo_apdu, build_read_record_apdu, build_select_aid_apdu,
    parse_emv_tlv,
};
use super::protocols::{
    FrameError, Iso14443aTag, NfcDeviceType, NfcDump, classify_iso14443a, is_writable_mifare_block,
    is_writable_ntag_page, mifare_sector_layout,
};
#[cfg(all(target_arch = "xtensa", feature = "has-pn532"))]
use super::protocols::{
    CMD_GETFIRMWAREVERSION, CMD_INCOMMUNICATETHRU, CMD_INDATAEXCHANGE, CMD_INLISTPASSIVETARGET,
    CMD_POWERDOWN, CMD_SAMCONFIGURATION, CMD_TGINITASTARGET, DEFAULT_MIFARE_KEYS, FirmwareVersion,
    PN532_I2C_READY, PN532_WAKEUP_I2C, build_pn532_command_frame, parse_firmware_version,
    parse_in_list_passive_target, parse_pn532_ack, parse_pn532_response,
};
#[cfg(all(target_arch = "xtensa", feature = "has-pn532"))]
use crate::hal::board::{PN532_I2C_ADDR, Pn532Device, SharedI2cBus, SharedI2cDevice};
#[cfg(all(target_arch = "xtensa", feature = "has-pn532"))]
use embassy_futures::select::select;
#[cfg(all(target_arch = "xtensa", feature = "has-pn532"))]
use embassy_time::{Duration, Timer};
#[cfg(all(target_arch = "xtensa", feature = "has-pn532"))]
use embedded_hal_async::i2c::I2c as AsyncI2c;
#[cfg(all(target_arch = "xtensa", feature = "has-pn532"))]
use esp_hal::gpio::{Input, Output};
use heapless::Vec;

#[cfg(all(target_arch = "xtensa", feature = "has-pn532"))]
const MIFARE_CMD_AUTH_A: u8 = 0x60;
#[cfg(all(target_arch = "xtensa", feature = "has-pn532"))]
const MIFARE_CMD_AUTH_B: u8 = 0x61;
#[cfg(all(target_arch = "xtensa", feature = "has-pn532"))]
const MIFARE_CMD_READ: u8 = 0x30;
#[cfg(all(target_arch = "xtensa", feature = "has-pn532"))]
const MIFARE_CMD_WRITE: u8 = 0xA0;
#[cfg(all(target_arch = "xtensa", feature = "has-pn532"))]
const NTAG_CMD_WRITE: u8 = 0xA2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pn532Error<E> {
    I2c(E),
    Timeout,
    Nack,
    InvalidFrame,
    CardError(u8),
}

impl<E> From<E> for Pn532Error<E> {
    fn from(err: E) -> Self {
        Self::I2c(err)
    }
}

impl<E> Pn532Error<E> {
    pub const fn from_frame(err: FrameError) -> Self {
        match err {
            FrameError::NotReady => Self::Timeout,
            FrameError::Nack => Self::Nack,
            FrameError::InvalidFrame => Self::InvalidFrame,
        }
    }
}

/// Transport-agnostic tag I/O operations shared between the ESP32-S3 PN532 driver and host tests.
#[allow(async_fn_in_trait)]
pub trait Pn532TagOps {
    async fn auth_sector_op(
        &mut self,
        target_num: &mut u8,
        first_block: u8,
        uid: &[u8],
        custom_keys: &[[u8; 6]],
    ) -> bool;
    async fn read_block16_op(&mut self, target_num: u8, block: u8) -> Option<[u8; 16]>;
    async fn write_block16_op(&mut self, target_num: u8, block: u8, data: &[u8; 16]) -> bool;
    async fn write_ntag_page_op(&mut self, target_num: u8, page: u8, data: &[u8; 4]) -> bool;
    async fn read_emv_into_op(&mut self, tag: &Iso14443aTag, out: &mut NfcDump) -> bool;
    async fn srix_read_block_op(&mut self, block: u8) -> Option<[u8; 4]>;
    async fn srix_write_block_op(&mut self, block: u8, data: &[u8; 4]) -> bool;
}

/// Dumps all sectors/pages (MIFARE 1K/4K, NTAG213/215/216, Ultralight, EMV) into `out`.
/// Calls `should_cancel()` between sector/block/page reads so the caller can abort cooperatively.
/// Returns `true` if aborted early by `should_cancel`.
pub async fn dump_tag_into_with<T: Pn532TagOps, F: FnMut() -> bool>(
    ops: &mut T,
    tag: &Iso14443aTag,
    custom_keys: &[[u8; 6]],
    out: &mut NfcDump,
    mut should_cancel: F,
) -> bool {
    let mut cc_byte: Option<u8> = None;
    if tag.sak == 0x00
        && let Some(page0_3) = ops.read_block16_op(tag.target_num, 0).await
    {
        cc_byte = Some(page0_3[14]);
    }

    let dev_type = classify_iso14443a(tag.atqa, tag.sak, cc_byte);
    out.device_type = dev_type;
    out.uid.clear();
    let _ = out.uid.extend_from_slice(&tag.uid);
    out.atqa = tag.atqa;
    out.sak = tag.sak;
    out.ats.clear();
    let _ = out.ats.extend_from_slice(&tag.ats);
    out.blocks.clear();
    out.pages.clear();
    out.reset_validity(false);
    out.incomplete = false;
    out.emv = None;

    let mut target_num = tag.target_num;

    match dev_type {
        NfcDeviceType::MifareClassic1K | NfcDeviceType::MifareClassic4K => {
            let sectors = dev_type.mifare_sector_count();
            for sector in 0..sectors {
                if should_cancel() {
                    out.incomplete = true;
                    return true;
                }
                let (first_block, block_count) = mifare_sector_layout(sector);
                let authed = ops
                    .auth_sector_op(&mut target_num, first_block, &tag.uid, custom_keys)
                    .await;
                if authed {
                    for b in 0..block_count {
                        if should_cancel() {
                            out.incomplete = true;
                            return true;
                        }
                        let blk_idx = out.blocks.len();
                        match ops.read_block16_op(target_num, first_block + b).await {
                            Some(blk) => {
                                let _ = out.blocks.push(blk);
                                out.mark_block_valid(blk_idx, true);
                            }
                            None => {
                                let _ = out.blocks.push([0u8; 16]);
                                out.mark_block_valid(blk_idx, false);
                            }
                        }
                    }
                } else {
                    for _ in 0..block_count {
                        let blk_idx = out.blocks.len();
                        let _ = out.blocks.push([0u8; 16]);
                        out.mark_block_valid(blk_idx, false);
                    }
                }
            }
        }
        NfcDeviceType::Ntag213
        | NfcDeviceType::Ntag215
        | NfcDeviceType::Ntag216
        | NfcDeviceType::Ultralight => {
            let total_pages = dev_type.ntag_page_count();
            let mut page = 0u8;
            while page < total_pages {
                if should_cancel() {
                    out.incomplete = true;
                    return true;
                }
                if let Some(chunk) = ops.read_block16_op(target_num, page).await {
                    for p in 0..4usize {
                        if page as usize + p >= total_pages as usize {
                            break;
                        }
                        let mut pg = [0u8; 4];
                        pg.copy_from_slice(&chunk[p * 4..(p + 1) * 4]);
                        let pg_idx = out.pages.len();
                        let _ = out.pages.push(pg);
                        out.mark_page_valid(pg_idx, true);
                    }
                } else {
                    for p in 0..4usize {
                        if page as usize + p >= total_pages as usize {
                            break;
                        }
                        let pg_idx = out.pages.len();
                        let _ = out.pages.push([0u8; 4]);
                        out.mark_page_valid(pg_idx, false);
                    }
                }
                page = page.saturating_add(4);
            }
        }
        NfcDeviceType::EmvIsoDep => {
            ops.read_emv_into_op(tag, out).await;
        }
        NfcDeviceType::Iso14443a | NfcDeviceType::Srix4k => {}
    }
    false
}

/// Dumps all 128 × 32-bit blocks (512 B) of a selected SRIX4K tag into `out.pages`.
/// Calls `should_cancel()` between block reads so the caller can abort cooperatively.
/// Returns `true` if aborted early by `should_cancel`.
pub async fn dump_srix_into_with<T: Pn532TagOps, F: FnMut() -> bool>(
    ops: &mut T,
    uid: &Vec<u8, 10>,
    out: &mut NfcDump,
    mut should_cancel: F,
) -> bool {
    out.device_type = NfcDeviceType::Srix4k;
    out.uid.clear();
    let _ = out.uid.extend_from_slice(uid);
    out.atqa = [0x00, 0x00];
    out.sak = 0x00;
    out.ats.clear();
    out.blocks.clear();
    out.pages.clear();
    out.reset_validity(false);
    out.incomplete = false;
    out.emv = None;

    for blk in 0..128u8 {
        if should_cancel() {
            out.incomplete = true;
            return true;
        }
        match ops.srix_read_block_op(blk).await {
            Some(data) => {
                let _ = out.pages.push(data);
                out.mark_page_valid(blk as usize, true);
            }
            None => {
                let _ = out.pages.push([0xFF; 4]);
                out.mark_page_valid(blk as usize, false);
            }
        }
    }
    false
}

/// Writes safe SRIX4K EEPROM blocks (`7..128`, skipping OTP/counter blocks `0..=6` and invalid blocks).
pub async fn write_srix_dump_with<T: Pn532TagOps>(ops: &mut T, dump: &NfcDump) -> (u16, u16) {
    let mut written: u16 = 0;
    let mut skipped: u16 = 0;
    for (idx, data) in dump.pages.iter().enumerate() {
        let blk = idx as u8;
        if !dump.is_page_valid(idx) || !is_writable_ntag_page(NfcDeviceType::Srix4k, blk) {
            skipped = skipped.saturating_add(1);
            continue;
        }
        if ops.srix_write_block_op(blk, data).await {
            written = written.saturating_add(1);
        } else {
            skipped = skipped.saturating_add(1);
        }
    }
    (written, skipped)
}

/// Writes safe data blocks/pages from `dump` to `tag`, skipping UID/trailer/lock/config regions.
/// Returns `(written, skipped)`.
pub async fn write_dump_with<T: Pn532TagOps>(
    ops: &mut T,
    tag: &Iso14443aTag,
    dump: &NfcDump,
    custom_keys: &[[u8; 6]],
) -> (u16, u16) {
    let mut target_num = tag.target_num;
    let mut written: u16 = 0;
    let mut skipped: u16 = 0;

    if !dump.blocks.is_empty() {
        let sectors = dump.device_type.mifare_sector_count().max(16);
        for sector in 0..sectors {
            let (first_block, block_count) = mifare_sector_layout(sector);
            if (first_block as usize) >= dump.blocks.len() {
                break;
            }
            if !ops
                .auth_sector_op(&mut target_num, first_block, &tag.uid, custom_keys)
                .await
            {
                let avail = dump
                    .blocks
                    .len()
                    .saturating_sub(first_block as usize)
                    .min(block_count as usize);
                skipped = skipped.saturating_add(avail as u16);
                continue;
            }
            for b in 0..block_count {
                let blk_idx = first_block + b;
                let Some(data) = dump.blocks.get(blk_idx as usize) else {
                    break;
                };
                if !dump.is_block_valid(blk_idx as usize) || !is_writable_mifare_block(blk_idx) {
                    skipped = skipped.saturating_add(1);
                    continue;
                }
                if ops.write_block16_op(target_num, blk_idx, data).await {
                    written = written.saturating_add(1);
                } else {
                    skipped = skipped.saturating_add(1);
                }
            }
        }
    } else if !dump.pages.is_empty() {
        for (idx, data) in dump.pages.iter().enumerate() {
            let page = idx as u8;
            if !dump.is_page_valid(idx) || !is_writable_ntag_page(dump.device_type, page) {
                skipped = skipped.saturating_add(1);
                continue;
            }
            if ops.write_ntag_page_op(target_num, page, data).await {
                written = written.saturating_add(1);
            } else {
                skipped = skipped.saturating_add(1);
            }
        }
    }
    (written, skipped)
}

#[cfg(all(target_arch = "xtensa", feature = "has-pn532"))]
pub struct Pn532 {
    i2c: SharedI2cDevice,
    i2c_bus: &'static SharedI2cBus,
    irq: Input<'static>,
    rst: Output<'static>,
}

#[cfg(all(target_arch = "xtensa", feature = "has-pn532"))]
impl Pn532TagOps for Pn532 {
    async fn auth_sector_op(
        &mut self,
        target_num: &mut u8,
        first_block: u8,
        uid: &[u8],
        custom_keys: &[[u8; 6]],
    ) -> bool {
        self.auth_sector(target_num, first_block, uid, custom_keys)
            .await
    }

    async fn read_block16_op(&mut self, target_num: u8, block: u8) -> Option<[u8; 16]> {
        self.mifare_read_block(target_num, block).await.ok()
    }

    async fn write_block16_op(&mut self, target_num: u8, block: u8, data: &[u8; 16]) -> bool {
        self.mifare_write_block(target_num, block, data)
            .await
            .is_ok()
    }

    async fn write_ntag_page_op(&mut self, target_num: u8, page: u8, data: &[u8; 4]) -> bool {
        self.ntag_write_page(target_num, page, data).await.is_ok()
    }

    async fn read_emv_into_op(&mut self, tag: &Iso14443aTag, out: &mut NfcDump) -> bool {
        self.read_emv_into(tag, out).await
    }

    async fn srix_read_block_op(&mut self, block: u8) -> Option<[u8; 4]> {
        self.srix_read_block(block).await
    }

    async fn srix_write_block_op(&mut self, block: u8, data: &[u8; 4]) -> bool {
        self.srix_write_block(block, data).await
    }
}

#[cfg(all(target_arch = "xtensa", feature = "has-pn532"))]
impl Pn532 {
    pub fn new(dev: Pn532Device) -> Self {
        Self {
            i2c: dev.i2c,
            i2c_bus: dev.i2c_bus,
            irq: dev.irq,
            rst: dev.rst,
        }
    }

    pub fn i2c_bus(&self) -> &'static SharedI2cBus {
        self.i2c_bus
    }

    pub fn irq_is_low(&self) -> bool {
        self.irq.is_low()
    }

    /// Hardware reset matching Bruce PN532 / T-Embed CC1101 (RST=GPIO45):
    /// 10 ms LOW pulse followed by 80 ms oscillator wakeup settle.
    pub async fn reset(&mut self) {
        self.rst.set_low();
        Timer::after(Duration::from_millis(10)).await;
        self.rst.set_high();
        Timer::after(Duration::from_millis(80)).await;
    }

    pub async fn get_firmware_version(
        &mut self,
    ) -> Result<
        FirmwareVersion,
        Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>,
    > {
        let mut resp = [0u8; 16];
        let mut last_err = Pn532Error::Timeout;
        // Bruce i2cLeaseDevice(retries=3): asleep PN532 may NACK initial probe.
        for attempt in 0..3 {
            match self.command(&[CMD_GETFIRMWAREVERSION], &mut resp, 80).await {
                Ok(len) => return parse_firmware_version(&resp[..len]).map_err(Pn532Error::from_frame),
                Err(e) => {
                    last_err = e;
                    if attempt < 2 {
                        Timer::after(Duration::from_millis(15)).await;
                    }
                }
            }
        }
        Err(last_err)
    }

    pub async fn sam_configuration(
        &mut self,
    ) -> Result<(), Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>> {
        let mut resp = [0u8; 8];
        let _ = self
            .command(&[CMD_SAMCONFIGURATION, 0x01, 0x14, 0x01], &mut resp, 80)
            .await?;
        Ok(())
    }

    /// Sends `InListPassiveTarget (0x4A, MaxTg=1, BrTy=0)` and verifies ACK only.
    /// PN532 keeps the RF field active and asserts IRQ LOW once a card enters.
    pub async fn start_passive_target_detection(
        &mut self,
    ) -> Result<(), Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>> {
        self.send_command_check_ack(&[CMD_INLISTPASSIVETARGET, 0x01, 0x00], 80)
            .await
    }

    /// Cancel-safe wait for `IRQ == LOW` up to `poll_interval_ms`.
    pub async fn wait_irq_low_or_tick(&mut self, poll_interval_ms: u64) -> bool {
        if self.irq.is_low() {
            return true;
        }
        let _ = select(
            self.irq.wait_for_low(),
            Timer::after(Duration::from_millis(poll_interval_ms)),
        )
        .await;
        self.irq.is_low()
    }

    /// Reads the leading PN532 I2C status byte (`0x01` = RDY). Run outside `select` so I2C never cancels mid-byte.
    pub async fn poll_i2c_ready(&mut self) -> bool {
        if self.irq.is_low() {
            return true;
        }
        let mut status = [0u8; 1];
        self.i2c.read(PN532_I2C_ADDR, &mut status).await.is_ok()
            && status[0] == PN532_I2C_READY
    }

    /// Reads the `InListPassiveTarget` response frame after `IRQ == LOW`.
    pub async fn read_detected_passive_target(
        &mut self,
    ) -> Result<
        Option<Iso14443aTag>,
        Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>,
    > {
        let mut resp = [0u8; 56];
        let len = self
            .read_response(CMD_INLISTPASSIVETARGET, &mut resp)
            .await?;
        parse_in_list_passive_target(&resp[..len]).map_err(Pn532Error::from_frame)
    }

    pub async fn in_list_passive_target_once(
        &mut self,
        timeout_ms: u32,
    ) -> Result<
        Option<Iso14443aTag>,
        Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>,
    > {
        self.start_passive_target_detection().await?;
        self.wait_ready(timeout_ms).await?;
        self.read_detected_passive_target().await
    }

    pub async fn mifare_auth_block(
        &mut self,
        target_num: u8,
        block: u8,
        key_b: bool,
        key: &[u8; 6],
        uid: &[u8],
    ) -> Result<(), Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>> {
        let mut payload: Vec<u8, 24> = Vec::new();
        let _ = payload.push(CMD_INDATAEXCHANGE);
        let _ = payload.push(target_num);
        let _ = payload.push(if key_b { MIFARE_CMD_AUTH_B } else { MIFARE_CMD_AUTH_A });
        let _ = payload.push(block);
        let _ = payload.extend_from_slice(key);
        let uid_tail = if uid.len() > 4 { &uid[uid.len() - 4..] } else { uid };
        let _ = payload.extend_from_slice(uid_tail);

        let mut resp = [0u8; 8];
        let len = self.command(&payload, &mut resp, 100).await?;
        if len == 0 || (resp[0] & 0x3F) != 0 {
            return Err(Pn532Error::CardError(*resp.first().unwrap_or(&0xFF)));
        }
        Ok(())
    }

    pub async fn mifare_read_block(
        &mut self,
        target_num: u8,
        block: u8,
    ) -> Result<[u8; 16], Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>>
    {
        let mut resp = [0u8; 24];
        let len = self
            .command(
                &[CMD_INDATAEXCHANGE, target_num, MIFARE_CMD_READ, block],
                &mut resp,
                100,
            )
            .await?;
        if len < 17 || (resp[0] & 0x3F) != 0 {
            return Err(Pn532Error::CardError(resp[0]));
        }
        let mut out = [0u8; 16];
        out.copy_from_slice(&resp[1..17]);
        Ok(out)
    }

    pub async fn mifare_write_block(
        &mut self,
        target_num: u8,
        block: u8,
        data: &[u8; 16],
    ) -> Result<(), Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>> {
        let mut payload = [0u8; 20];
        payload[0] = CMD_INDATAEXCHANGE;
        payload[1] = target_num;
        payload[2] = MIFARE_CMD_WRITE;
        payload[3] = block;
        payload[4..20].copy_from_slice(data);

        let mut resp = [0u8; 8];
        let len = self.command(&payload, &mut resp, 120).await?;
        if len == 0 || (resp[0] & 0x3F) != 0 {
            return Err(Pn532Error::CardError(*resp.first().unwrap_or(&0xFF)));
        }
        Ok(())
    }

    pub async fn ntag_write_page(
        &mut self,
        target_num: u8,
        page: u8,
        data: &[u8; 4],
    ) -> Result<(), Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>> {
        let payload = [
            CMD_INDATAEXCHANGE,
            target_num,
            NTAG_CMD_WRITE,
            page,
            data[0],
            data[1],
            data[2],
            data[3],
        ];
        let mut resp = [0u8; 8];
        let len = self.command(&payload, &mut resp, 120).await?;
        if len == 0 || (resp[0] & 0x3F) != 0 {
            return Err(Pn532Error::CardError(*resp.first().unwrap_or(&0xFF)));
        }
        Ok(())
    }

    /// Arms PN532 in ISO14443A PICC target emulation mode (`TgInitAsTarget`, 0x8C).
    pub async fn start_emulate_iso14443a(
        &mut self,
        uid: &[u8],
        atqa: [u8; 2],
        sak: u8,
    ) -> Result<(), Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>> {
        let mut cmd = [0u8; 38];
        cmd[0] = CMD_TGINITASTARGET;
        cmd[1] = 0x05; // PICC-only + Passive-only
        // MIFARE Params (6 bytes): SENS_RES (ATQA LSB, MSB), NFCID1t (3 bytes), SEL_RES (SAK)
        cmd[2] = atqa[1];
        cmd[3] = atqa[0];
        let uid_off = if uid.len() >= 4 { 1 } else { 0 };
        for i in 0..3usize {
            cmd[4 + i] = uid.get(uid_off + i).copied().unwrap_or(0x11 + i as u8);
        }
        cmd[7] = sak;
        // Remaining bytes (FeliCa 18B, NFCID3t 10B, GeneralLen 1B, HistLen 1B) stay 0.
        self.send_command_check_ack(&cmd, 150).await
    }

    async fn auth_sector(
        &mut self,
        target_num: &mut u8,
        first_block: u8,
        uid: &[u8],
        custom_keys: &[[u8; 6]],
    ) -> bool {
        for key_b in [false, true] {
            for key in custom_keys.iter().chain(DEFAULT_MIFARE_KEYS.iter()) {
                if self
                    .mifare_auth_block(*target_num, first_block, key_b, key, uid)
                    .await
                    .is_ok()
                {
                    return true;
                }
                // Failed MIFARE Classic auth halts the card; re-activate with brief retry before next key.
                for retry in 0..2 {
                    if let Ok(Some(relisted)) = self.in_list_passive_target_once(60).await {
                        *target_num = relisted.target_num;
                        break;
                    }
                    if retry == 0 {
                        Timer::after(Duration::from_millis(10)).await;
                    }
                }
            }
        }
        false
    }

    /// Dumps all sectors/pages (including full MIFARE 4K 256 blocks & NTAG215/216 135/231 pages)
    /// directly into `out` to avoid allocating a large `NfcDump` on the async task stack.
    ///
    /// Calls `should_cancel()` between sector/block/page I2C transactions so the caller can abort
    /// cooperatively without ever cancelling an in-flight I2C0 transfer mid-byte.
    /// Returns `true` if aborted early by `should_cancel`.
    pub async fn dump_tag_into<F: FnMut() -> bool>(
        &mut self,
        tag: &Iso14443aTag,
        custom_keys: &[[u8; 6]],
        out: &mut NfcDump,
        should_cancel: F,
    ) -> bool {
        dump_tag_into_with(self, tag, custom_keys, out, should_cancel).await
    }

    /// Transceives an ISO14443-4 APDU via PN532 `InDataExchange (0x40)` and strips the status byte.
    pub async fn in_data_exchange_apdu(
        &mut self,
        target_num: u8,
        apdu: &[u8],
        out: &mut [u8],
    ) -> Result<usize, Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>>
    {
        let mut payload: Vec<u8, 56> = Vec::new();
        let _ = payload.push(CMD_INDATAEXCHANGE);
        let _ = payload.push(target_num);
        if payload.extend_from_slice(apdu).is_err() {
            return Err(Pn532Error::InvalidFrame);
        }
        let mut resp = [0u8; 192];
        let len = self.command(&payload, &mut resp, 200).await?;
        if len == 0 || (resp[0] & 0x3F) != 0 {
            return Err(Pn532Error::CardError(*resp.first().unwrap_or(&0xFF)));
        }
        let data_len = (len - 1).min(out.len());
        out[..data_len].copy_from_slice(&resp[1..1 + data_len]);
        Ok(data_len)
    }

    /// Transceives an EMV APDU with `61xx` (`GET RESPONSE`) chaining, returning payload length (excluding SW1/SW2).
    async fn in_data_exchange_apdu_chained(
        &mut self,
        target_num: u8,
        apdu: &[u8],
        out: &mut [u8],
    ) -> Option<usize> {
        let mut chunk = [0u8; 192];
        let mut n = self
            .in_data_exchange_apdu(target_num, apdu, &mut chunk)
            .await
            .ok()?;
        let mut total = 0usize;
        for _ in 0..4 {
            if n < 2 {
                return None;
            }
            let sw1 = chunk[n - 2];
            let sw2 = chunk[n - 1];
            let pay = n - 2;
            let copy_len = pay.min(out.len().saturating_sub(total));
            out[total..total + copy_len].copy_from_slice(&chunk[..copy_len]);
            total += copy_len;
            if sw1 == 0x90 && sw2 == 0x00 {
                return Some(total);
            }
            if sw1 != 0x61 {
                return None;
            }
            let get_resp = [0x00, 0xC0, 0x00, 0x00, sw2];
            n = self
                .in_data_exchange_apdu(target_num, &get_resp, &mut chunk)
                .await
                .ok()?;
        }
        None
    }

    /// Executes contactless EMV flow: `SELECT PPSE` -> `SELECT AID` -> `GPO` -> `READ RECORD`.
    pub async fn read_emv_into(&mut self, tag: &Iso14443aTag, out: &mut NfcDump) -> bool {
        out.device_type = NfcDeviceType::EmvIsoDep;
        out.uid.clear();
        let _ = out.uid.extend_from_slice(&tag.uid);
        out.atqa = tag.atqa;
        out.sak = tag.sak;
        out.ats.clear();
        let _ = out.ats.extend_from_slice(&tag.ats);
        out.blocks.clear();
        out.pages.clear();

        let mut info = EmvCardInfo::empty();
        let mut buf = [0u8; 384];

        // 1. SELECT PPSE (2PAY.SYS.DDF01)
        if let Some(n) = self
            .in_data_exchange_apdu_chained(tag.target_num, &SELECT_PPSE_APDU, &mut buf)
            .await
        {
            parse_emv_tlv(&buf[..n], &mut info);
        }

        // 2. SELECT AID (parsed from PPSE, or probe Visa/MC/Amex/JCB/UnionPay AIDs as fallback)
        const FALLBACK_AIDS: [&[u8]; 5] = [
            &[0xA0, 0x00, 0x00, 0x00, 0x03, 0x10, 0x10], // Visa
            &[0xA0, 0x00, 0x00, 0x00, 0x04, 0x10, 0x10], // Mastercard
            &[0xA0, 0x00, 0x00, 0x00, 0x25, 0x01],       // Amex
            &[0xA0, 0x00, 0x00, 0x00, 0x65, 0x10, 0x10], // JCB
            &[0xA0, 0x00, 0x00, 0x03, 0x33, 0x01, 0x01, 0x01], // UnionPay
        ];
        let mut aid_selected = false;
        if !info.aid.is_empty()
            && let Some(apdu) = build_select_aid_apdu(&info.aid)
            && let Some(n) = self
                .in_data_exchange_apdu_chained(tag.target_num, &apdu, &mut buf)
                .await
        {
            parse_emv_tlv(&buf[..n], &mut info);
            aid_selected = true;
        }
        if !aid_selected {
            for &aid in &FALLBACK_AIDS {
                if let Some(apdu) = build_select_aid_apdu(aid)
                    && let Some(n) = self
                        .in_data_exchange_apdu_chained(tag.target_num, &apdu, &mut buf)
                        .await
                {
                    info.aid.clear();
                    let _ = info.aid.extend_from_slice(aid);
                    parse_emv_tlv(&buf[..n], &mut info);
                    aid_selected = true;
                    break;
                }
            }
        }

        // 3. GET PROCESSING OPTIONS (GPO)
        if aid_selected {
            let gpo = build_gpo_apdu(info.pdol_total_len as usize);
            if let Some(n) = self
                .in_data_exchange_apdu_chained(tag.target_num, &gpo, &mut buf)
                .await
            {
                parse_emv_tlv(&buf[..n], &mut info);
            }

            // 4. READ RECORD across AFL entries (bounded to max 8 records)
            let mut reads = 0u8;
            if !info.afl.is_empty() {
                let afl_copy = info.afl.clone();
                for entry in &afl_copy {
                    let sfi = entry[0] >> 3;
                    let first_rec = entry[1].max(1);
                    let last_rec = entry[2].min(first_rec.saturating_add(3));
                    for rec in first_rec..=last_rec {
                        if reads >= 8 {
                            break;
                        }
                        let apdu = build_read_record_apdu(sfi, rec);
                        if let Some(n) = self
                            .in_data_exchange_apdu_chained(tag.target_num, &apdu, &mut buf)
                            .await
                        {
                            parse_emv_tlv(&buf[..n], &mut info);
                        }
                        reads += 1;
                    }
                }
            } else {
                for sfi in 1..=2u8 {
                    for rec in 1..=2u8 {
                        let apdu = build_read_record_apdu(sfi, rec);
                        if let Some(n) = self
                            .in_data_exchange_apdu_chained(tag.target_num, &apdu, &mut buf)
                            .await
                        {
                            parse_emv_tlv(&buf[..n], &mut info);
                        }
                    }
                }
            }
        }

        let ok = aid_selected
            && (!info.pan_bcd.is_empty()
                || info.has_expiry
                || !info.afl.is_empty()
                || info.atc.is_some());
        out.emv = Some(info);
        ok
    }

    /// Raw PN532 `InCommunicateThru (0x42)` exchange for ST25TB / SRIX4K (ISO14443-2B).
    async fn in_communicate_thru(
        &mut self,
        tx: &[u8],
        out: &mut [u8],
    ) -> Result<usize, Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>>
    {
        let mut payload: Vec<u8, 24> = Vec::new();
        let _ = payload.push(CMD_INCOMMUNICATETHRU);
        if payload.extend_from_slice(tx).is_err() {
            return Err(Pn532Error::InvalidFrame);
        }
        let mut resp = [0u8; 24];
        let len = self.command(&payload, &mut resp, 80).await?;
        if len == 0 || (resp[0] & 0x3F) != 0 {
            return Err(Pn532Error::CardError(*resp.first().unwrap_or(&0xFF)));
        }
        let n = (len - 1).min(out.len());
        out[..n].copy_from_slice(&resp[1..1 + n]);
        Ok(n)
    }

    /// Detects and selects an ST25TB / SRIX4K tag (Type-B field + `INITIATE` + `SELECT`).
    /// Returns the 8-byte MSB-first UID if a tag responds.
    pub async fn srix_initiate_and_select(&mut self) -> Option<Vec<u8, 10>> {
        // Activate 106 kbps Type-B modulation via InListPassiveTarget(MaxTg=1, BrTy=0x03, AFI=0x00)
        let mut dummy = [0u8; 24];
        let _ = self
            .command(&[CMD_INLISTPASSIVETARGET, 0x01, 0x03, 0x00], &mut dummy, 40)
            .await;

        // ST25TB INITIATE (0x06, 0x00) -> 1-byte Chip_ID
        let mut id_buf = [0u8; 4];
        let n = self.in_communicate_thru(&[0x06, 0x00], &mut id_buf).await.ok()?;
        if n < 1 {
            return None;
        }
        let chip_id = id_buf[0];

        // ST25TB SELECT (0x0E, chip_id) -> echoes chip_id
        let mut sel_buf = [0u8; 4];
        let sn = self
            .in_communicate_thru(&[0x0E, chip_id], &mut sel_buf)
            .await
            .ok()?;
        if sn < 1 || sel_buf[0] != chip_id {
            return None;
        }

        // ST25TB GET_UID (0x0B) -> 8-byte UID (LSB first on air -> store MSB first)
        let mut uid_raw = [0u8; 8];
        let un = self.in_communicate_thru(&[0x0B], &mut uid_raw).await.ok()?;
        let mut uid: Vec<u8, 10> = Vec::new();
        if un == 8 {
            for &b in uid_raw.iter().rev() {
                let _ = uid.push(b);
            }
        } else {
            let _ = uid.push(chip_id);
        }
        Some(uid)
    }

    /// Reads one 32-bit block (`0..128`) from a selected SRIX4K tag (`0x08 <blk>`).
    pub async fn srix_read_block(&mut self, block: u8) -> Option<[u8; 4]> {
        let mut buf = [0u8; 4];
        let n = self.in_communicate_thru(&[0x08, block], &mut buf).await.ok()?;
        if n == 4 { Some(buf) } else { None }
    }

    /// Writes one 32-bit block to a selected SRIX4K tag (`0x09 <blk> <4 bytes>`).
    pub async fn srix_write_block(&mut self, block: u8, data: &[u8; 4]) -> bool {
        let mut buf = [0u8; 4];
        let _ = self
            .in_communicate_thru(
                &[0x09, block, data[0], data[1], data[2], data[3]],
                &mut buf,
            )
            .await;
        Timer::after(Duration::from_millis(7)).await;
        self.srix_read_block(block).await == Some(*data)
    }

    /// Dumps all 128 × 32-bit blocks (512 B) of a selected SRIX4K tag into `out.pages`.
    /// Returns `true` if aborted early by `should_cancel`.
    pub async fn dump_srix_into<F: FnMut() -> bool>(
        &mut self,
        uid: &Vec<u8, 10>,
        out: &mut NfcDump,
        should_cancel: F,
    ) -> bool {
        dump_srix_into_with(self, uid, out, should_cancel).await
    }

    /// Writes safe SRIX4K EEPROM blocks (`7..128`, skipping OTP/counter blocks `0..=6` and invalid blocks).
    pub async fn write_srix_dump(&mut self, dump: &NfcDump) -> (u16, u16) {
        write_srix_dump_with(self, dump).await
    }

    /// Writes safe data blocks/pages from `dump` to `tag`, skipping UID/trailer/lock/config regions.
    /// Returns `(written, skipped)`.
    pub async fn write_dump(
        &mut self,
        tag: &Iso14443aTag,
        dump: &NfcDump,
        custom_keys: &[[u8; 6]],
    ) -> (u16, u16) {
        write_dump_with(self, tag, dump, custom_keys).await
    }

    /// Sends PN532 `PowerDown (0x16)` with I2C-only wakeup (`0x80`, RF detector OFF) under a
    /// strict bounded timeout so an absent or busy PN532 never stalls Deep Sleep entry.
    pub async fn power_down(
        &mut self,
    ) -> Result<(), Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>> {
        let mut resp = [0u8; 8];
        match embassy_time::with_timeout(
            Duration::from_millis(120),
            self.command(&[CMD_POWERDOWN, PN532_WAKEUP_I2C], &mut resp, 50),
        )
        .await
        {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(Pn532Error::Timeout),
        }
    }

    async fn send_command_check_ack(
        &mut self,
        payload: &[u8],
        timeout_ms: u32,
    ) -> Result<(), Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>> {
        self.write_frame(payload).await?;
        // Bruce PN532.cpp:46 & 55: 1 ms settle lets PN532 release/re-drive IRQ cleanly.
        Timer::after(Duration::from_millis(1)).await;
        self.wait_ready(timeout_ms).await?;
        self.read_ack().await?;
        Timer::after(Duration::from_millis(1)).await;
        Ok(())
    }

    async fn command(
        &mut self,
        payload: &[u8],
        out: &mut [u8],
        timeout_ms: u32,
    ) -> Result<usize, Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>>
    {
        self.send_command_check_ack(payload, timeout_ms).await?;
        self.wait_ready(timeout_ms).await?;
        self.read_response(payload[0], out).await
    }

    async fn write_frame(
        &mut self,
        payload: &[u8],
    ) -> Result<(), Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>> {
        let frame = build_pn532_command_frame(payload).map_err(Pn532Error::from_frame)?;
        self.i2c.write(PN532_I2C_ADDR, &frame).await?;
        Ok(())
    }

    async fn wait_ready(
        &mut self,
        timeout_ms: u32,
    ) -> Result<(), Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>> {
        let mut elapsed = 0u32;
        let mut status = [0u8; 1];
        while elapsed < timeout_ms {
            if self.irq.is_low() {
                return Ok(());
            }
            let step = (timeout_ms - elapsed).min(10) as u64;
            let _ = select(
                self.irq.wait_for_low(),
                Timer::after(Duration::from_millis(step)),
            )
            .await;
            if self.irq.is_low() {
                return Ok(());
            }
            if self.i2c.read(PN532_I2C_ADDR, &mut status).await.is_ok()
                && status[0] == PN532_I2C_READY
            {
                return Ok(());
            }
            elapsed += step as u32;
        }
        Err(Pn532Error::Timeout)
    }

    async fn read_ack(
        &mut self,
    ) -> Result<(), Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>> {
        let mut buf = [0u8; 7];
        for attempt in 0..2 {
            self.i2c.read(PN532_I2C_ADDR, &mut buf).await?;
            match parse_pn532_ack(&buf) {
                Ok(()) => return Ok(()),
                Err(FrameError::NotReady) if attempt == 0 => {
                    Timer::after(Duration::from_millis(2)).await;
                }
                Err(e) => return Err(Pn532Error::from_frame(e)),
            }
        }
        Err(Pn532Error::Nack)
    }

    async fn read_response(
        &mut self,
        expected_cmd: u8,
        out: &mut [u8],
    ) -> Result<usize, Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>>
    {
        let mut buf = [0u8; 256];
        let read_len = (out.len() + 12).clamp(32, 256);
        for attempt in 0..2 {
            self.i2c.read(PN532_I2C_ADDR, &mut buf[..read_len]).await?;
            match parse_pn532_response(&buf[..read_len], expected_cmd, out) {
                Ok(n) => return Ok(n),
                Err(FrameError::NotReady) if attempt == 0 => {
                    Timer::after(Duration::from_millis(2)).await;
                }
                Err(e) => return Err(Pn532Error::from_frame(e)),
            }
        }
        Err(Pn532Error::InvalidFrame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::nfc::protocols::{
        CMD_GETFIRMWAREVERSION, PN532_ACK_FRAME, build_pn532_command_frame, parse_pn532_ack,
        parse_pn532_response, strip_i2c_ready,
    };
    use core::future::Future;
    use core::pin::Pin;
    use core::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

    fn block_on_host<F: Future>(mut fut: F) -> F::Output {
        fn clone(_: *const ()) -> RawWaker {
            RawWaker::new(core::ptr::null(), &VTABLE)
        }
        fn noop(_: *const ()) {}
        static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
        let waker = unsafe { Waker::from_raw(RawWaker::new(core::ptr::null(), &VTABLE)) };
        let mut cx = Context::from_waker(&waker);
        let mut pinned = unsafe { Pin::new_unchecked(&mut fut) };
        loop {
            if let Poll::Ready(v) = pinned.as_mut().poll(&mut cx) {
                return v;
            }
        }
    }

    struct MockPn532Ops {
        authed_sectors: [bool; 40],
        fail_read_block: Option<u8>,
        fail_srix_block: Option<u8>,
        ntag_cc: u8,
        written_blocks: std::vec::Vec<u8>,
        written_pages: std::vec::Vec<u8>,
        written_srix: std::vec::Vec<u8>,
    }

    impl MockPn532Ops {
        fn new() -> Self {
            Self {
                authed_sectors: [true; 40],
                fail_read_block: None,
                fail_srix_block: None,
                ntag_cc: 0x3E, // NTAG215
                written_blocks: std::vec::Vec::new(),
                written_pages: std::vec::Vec::new(),
                written_srix: std::vec::Vec::new(),
            }
        }
    }

    impl Pn532TagOps for MockPn532Ops {
        async fn auth_sector_op(
            &mut self,
            _target_num: &mut u8,
            first_block: u8,
            _uid: &[u8],
            _custom_keys: &[[u8; 6]],
        ) -> bool {
            let sector = if first_block < 128 {
                (first_block / 4) as usize
            } else {
                32 + ((first_block - 128) / 16) as usize
            };
            self.authed_sectors.get(sector).copied().unwrap_or(false)
        }

        async fn read_block16_op(&mut self, _target_num: u8, block: u8) -> Option<[u8; 16]> {
            if self.fail_read_block == Some(block) {
                return None;
            }
            let mut blk = [block; 16];
            if block == 0 {
                blk[12] = 0xE1;
                blk[13] = 0x10;
                blk[14] = self.ntag_cc;
                blk[15] = 0x00;
            }
            Some(blk)
        }

        async fn write_block16_op(&mut self, _target_num: u8, block: u8, _data: &[u8; 16]) -> bool {
            self.written_blocks.push(block);
            true
        }

        async fn write_ntag_page_op(&mut self, _target_num: u8, page: u8, _data: &[u8; 4]) -> bool {
            self.written_pages.push(page);
            true
        }

        async fn read_emv_into_op(&mut self, _tag: &Iso14443aTag, _out: &mut NfcDump) -> bool {
            true
        }

        async fn srix_read_block_op(&mut self, block: u8) -> Option<[u8; 4]> {
            if self.fail_srix_block == Some(block) {
                return None;
            }
            Some([block, block ^ 0x55, 0xAA, 127 - block])
        }

        async fn srix_write_block_op(&mut self, block: u8, _data: &[u8; 4]) -> bool {
            self.written_srix.push(block);
            true
        }
    }

    #[test]
    fn pn532_frame_ack_ready_and_error_paths() {
        assert_eq!(build_pn532_command_frame(&[]), Err(FrameError::InvalidFrame));
        assert_eq!(
            build_pn532_command_frame(&[0u8; 57]),
            Err(FrameError::InvalidFrame)
        );
        let cmd_frame = build_pn532_command_frame(&[CMD_GETFIRMWAREVERSION]).unwrap();
        assert_eq!(&cmd_frame[..3], &[0x00, 0x00, 0xFF]);

        assert_eq!(strip_i2c_ready(&[]), Err(FrameError::NotReady));
        assert_eq!(strip_i2c_ready(&[0x00, 0x00, 0xFF]), Err(FrameError::NotReady));
        assert_eq!(strip_i2c_ready(&[0x01, 0xAA]), Ok(&[0xAA][..]));

        let mut ack_raw = [0u8; 7];
        ack_raw[0] = 0x01;
        ack_raw[1..7].copy_from_slice(&PN532_ACK_FRAME);
        assert_eq!(parse_pn532_ack(&ack_raw), Ok(()));
        assert_eq!(parse_pn532_ack(&ack_raw[..6]), Err(FrameError::Nack));
        let mut nack_raw = ack_raw;
        nack_raw[4] = 0xFF;
        assert_eq!(parse_pn532_ack(&nack_raw), Err(FrameError::Nack));

        let mut resp_with_preamble = [
            0x01u8, 0x00, 0x00, 0x00, 0xFF, 0x06, 0xFA, 0xD5, 0x03, 0x32, 0x01, 0x06, 0x07, 0xE8,
            0x00,
        ];
        let mut out = [0u8; 8];
        assert_eq!(
            parse_pn532_response(&resp_with_preamble, CMD_GETFIRMWAREVERSION, &mut out),
            Ok(4)
        );
        assert_eq!(&out[..4], &[0x32, 0x01, 0x06, 0x07]);

        // Small output buffer truncates cleanly without panic; truncated input frame returns InvalidFrame
        let mut tiny = [0u8; 2];
        assert_eq!(
            parse_pn532_response(&resp_with_preamble, CMD_GETFIRMWAREVERSION, &mut tiny),
            Ok(2)
        );
        assert_eq!(&tiny, &[0x32, 0x01]);
        assert_eq!(
            parse_pn532_response(&resp_with_preamble[..8], CMD_GETFIRMWAREVERSION, &mut out),
            Err(FrameError::InvalidFrame)
        );
        assert_eq!(
            parse_pn532_response(&resp_with_preamble, 0x14, &mut out),
            Err(FrameError::InvalidFrame)
        );
        resp_with_preamble[6] ^= 0x01;
        assert_eq!(
            parse_pn532_response(&resp_with_preamble, CMD_GETFIRMWAREVERSION, &mut out),
            Err(FrameError::InvalidFrame)
        );

        assert_eq!(Pn532Error::<()>::from_frame(FrameError::NotReady), Pn532Error::Timeout);
        assert_eq!(Pn532Error::<()>::from_frame(FrameError::Nack), Pn532Error::Nack);
        assert_eq!(
            Pn532Error::<()>::from_frame(FrameError::InvalidFrame),
            Pn532Error::InvalidFrame
        );
    }

    #[test]
    fn dump_tag_into_mifare_1k_validity_and_cooperative_cancel() {
        let mut uid: Vec<u8, 10> = Vec::new();
        let _ = uid.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
        let tag = Iso14443aTag {
            target_num: 1,
            atqa: [0x00, 0x04],
            sak: 0x08,
            uid,
            ats: Vec::new(),
        };

        let mut ops = MockPn532Ops::new();
        ops.authed_sectors[1] = false;
        ops.fail_read_block = Some(9);

        let mut dump = NfcDump::new(NfcDeviceType::Iso14443a, Vec::new(), [0, 0], 0);
        let cancelled = block_on_host(dump_tag_into_with(&mut ops, &tag, &[], &mut dump, || false));
        assert!(!cancelled);
        assert!(dump.incomplete); // Sector 1 auth fail + block 9 read fail marks dump incomplete
        assert_eq!(dump.device_type, NfcDeviceType::MifareClassic1K);
        assert_eq!(dump.blocks.len(), 64);
        assert!(dump.is_block_valid(0));
        assert!(!dump.is_block_valid(4));
        assert!(!dump.is_block_valid(7));
        assert!(dump.is_block_valid(8));
        assert!(!dump.is_block_valid(9));
        assert!(dump.is_block_valid(10));

        let mut checks = 0u32;
        let cancelled = block_on_host(dump_tag_into_with(&mut ops, &tag, &[], &mut dump, || {
            checks += 1;
            checks >= 6
        }));
        assert!(cancelled);
        assert!(dump.incomplete);
        assert!(dump.blocks.len() < 64);
    }

    #[test]
    fn dump_tag_into_ntag215_validity_and_cooperative_cancel() {
        let mut uid: Vec<u8, 10> = Vec::new();
        let _ = uid.extend_from_slice(&[0x04, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66]);
        let tag = Iso14443aTag {
            target_num: 1,
            atqa: [0x00, 0x44],
            sak: 0x00,
            uid,
            ats: Vec::new(),
        };

        let mut ops = MockPn532Ops::new();
        ops.fail_read_block = Some(8);

        let mut dump = NfcDump::new(NfcDeviceType::Iso14443a, Vec::new(), [0, 0], 0);
        let cancelled = block_on_host(dump_tag_into_with(&mut ops, &tag, &[], &mut dump, || false));
        assert!(!cancelled);
        assert_eq!(dump.device_type, NfcDeviceType::Ntag215);
        assert_eq!(dump.pages.len(), 135);
        assert!(dump.is_page_valid(4));
        assert!(!dump.is_page_valid(8));
        assert!(!dump.is_page_valid(11));
        assert!(dump.is_page_valid(12));

        let mut checks = 0u32;
        let cancelled = block_on_host(dump_tag_into_with(&mut ops, &tag, &[], &mut dump, || {
            checks += 1;
            checks > 3
        }));
        assert!(cancelled);
        assert!(dump.incomplete);
        assert_eq!(dump.pages.len(), 12);
    }

    #[test]
    fn dump_srix_and_write_srix_skips_otp_and_invalid_blocks() {
        let mut uid: Vec<u8, 10> = Vec::new();
        let _ = uid.extend_from_slice(&[0xD0, 0x02, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66]);
        let mut ops = MockPn532Ops::new();
        ops.fail_srix_block = Some(20);

        let mut dump = NfcDump::new(NfcDeviceType::Iso14443a, Vec::new(), [0, 0], 0);
        let cancelled = block_on_host(dump_srix_into_with(&mut ops, &uid, &mut dump, || false));
        assert!(!cancelled);
        assert_eq!(dump.device_type, NfcDeviceType::Srix4k);
        assert_eq!(dump.pages.len(), 128);
        assert!(dump.is_page_valid(7));
        assert!(!dump.is_page_valid(20));
        assert_eq!(dump.pages[20], [0xFF; 4]);

        let (written, skipped) = block_on_host(write_srix_dump_with(&mut ops, &dump));
        assert_eq!(written, 120);
        assert_eq!(skipped, 8);
        assert!(!ops.written_srix.contains(&0));
        assert!(!ops.written_srix.contains(&6));
        assert!(ops.written_srix.contains(&7));
        assert!(!ops.written_srix.contains(&20));

        // Cooperative cancellation mid-SRIX dump aborts cleanly with incomplete = true
        let mut checks = 0u32;
        let cancelled = block_on_host(dump_srix_into_with(&mut ops, &uid, &mut dump, || {
            checks += 1;
            checks > 10
        }));
        assert!(cancelled);
        assert!(dump.incomplete);
        assert_eq!(dump.pages.len(), 10);
    }

    #[test]
    fn write_dump_mifare_and_ntag_respects_protected_and_invalid_regions() {
        let mut uid: Vec<u8, 10> = Vec::new();
        let _ = uid.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
        let tag = Iso14443aTag {
            target_num: 1,
            atqa: [0x00, 0x04],
            sak: 0x08,
            uid,
            ats: Vec::new(),
        };

        let mut ops = MockPn532Ops::new();
        ops.authed_sectors[1] = false;

        let mut dump = NfcDump::new(NfcDeviceType::MifareClassic1K, tag.uid.clone(), [0, 4], 0x08);
        for blk in 0..8u8 {
            let _ = dump.blocks.push([blk; 16]);
        }
        dump.reset_validity(true);
        dump.mark_block_valid(2, false);

        let (written, skipped) = block_on_host(write_dump_with(&mut ops, &tag, &dump, &[]));
        assert_eq!(written, 1);
        assert_eq!(skipped, 7);
        assert_eq!(ops.written_blocks, std::vec![1]);

        // Partial dump (6 blocks): failed auth on sector 1 only counts the 2 available blocks
        let mut partial = NfcDump::new(NfcDeviceType::MifareClassic1K, tag.uid.clone(), [0, 4], 0x08);
        for blk in 0..6u8 {
            let _ = partial.blocks.push([blk; 16]);
        }
        partial.reset_validity(true);
        ops.written_blocks.clear();
        let (pw, ps) = block_on_host(write_dump_with(&mut ops, &tag, &partial, &[]));
        // Sector 0: blk 1 & 2 written (2), blk 0 & 3 skipped (2); Sector 1: 2 blocks skipped (not 4)
        assert_eq!(pw, 2);
        assert_eq!(ps, 4);

        let mut ntag_dump = NfcDump::new(NfcDeviceType::Ntag213, tag.uid.clone(), [0, 0x44], 0x00);
        for pg in 0..45u8 {
            let _ = ntag_dump.pages.push([pg; 4]);
        }
        ntag_dump.reset_validity(true);
        ntag_dump.mark_page_valid(5, false);
        let (w2, s2) = block_on_host(write_dump_with(&mut ops, &tag, &ntag_dump, &[]));
        assert_eq!(w2, 35);
        assert_eq!(s2, 10);
        assert!(!ops.written_pages.contains(&3));
        assert!(ops.written_pages.contains(&4));
        assert!(!ops.written_pages.contains(&5));
        assert!(!ops.written_pages.contains(&40));
    }

    #[test]
    fn pn532_powerdown_i2c_command_frame_encoding() {
        use super::super::protocols::{
            CMD_POWERDOWN, PN532_WAKEUP_I2C, build_pn532_command_frame,
        };
        let frame = build_pn532_command_frame(&[CMD_POWERDOWN, PN532_WAKEUP_I2C]).unwrap();
        // Preamble(00) Start(00 FF) Len(03) LCS(FD) TFI(D4) Cmd(16) WakeUp(80) DCS(96) Post(00)
        assert_eq!(
            frame.as_slice(),
            &[0x00, 0x00, 0xFF, 0x03, 0xFD, 0xD4, 0x16, 0x80, 0x96, 0x00]
        );
    }
}
