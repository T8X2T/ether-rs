use super::protocols::{
    CMD_GETFIRMWAREVERSION, CMD_INDATAEXCHANGE, CMD_INLISTPASSIVETARGET, CMD_POWERDOWN,
    CMD_SAMCONFIGURATION, CMD_TGINITASTARGET, DEFAULT_MIFARE_KEYS, FirmwareVersion, FrameError,
    Iso14443aTag, NfcDeviceType, NfcDump, PN532_I2C_READY, build_pn532_command_frame,
    classify_iso14443a, is_writable_mifare_block, is_writable_ntag_page, mifare_sector_layout,
    parse_firmware_version, parse_in_list_passive_target, parse_pn532_ack, parse_pn532_response,
};
use crate::hal::board::{PN532_I2C_ADDR, Pn532Device, SharedI2cBus, SharedI2cDevice};
use embassy_futures::select::select;
use embassy_time::{Duration, Timer};
use embedded_hal_async::i2c::I2c as AsyncI2c;
use esp_hal::gpio::{Input, Output};
use heapless::Vec;

const MIFARE_CMD_AUTH_A: u8 = 0x60;
const MIFARE_CMD_AUTH_B: u8 = 0x61;
const MIFARE_CMD_READ: u8 = 0x30;
const MIFARE_CMD_WRITE: u8 = 0xA0;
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
    const fn from_frame(err: FrameError) -> Self {
        match err {
            FrameError::NotReady => Self::Timeout,
            FrameError::Nack => Self::Nack,
            FrameError::InvalidFrame => Self::InvalidFrame,
        }
    }
}

pub struct Pn532 {
    i2c: SharedI2cDevice,
    i2c_bus: &'static SharedI2cBus,
    irq: Input<'static>,
    rst: Output<'static>,
}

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
                // Failed MIFARE Classic auth halts the card; re-activate before next key.
                if let Ok(Some(relisted)) = self.in_list_passive_target_once(60).await {
                    *target_num = relisted.target_num;
                } else {
                    return false;
                }
            }
        }
        false
    }

    /// Dumps all sectors/pages (including full MIFARE 4K 256 blocks & NTAG215/216 135/231 pages)
    /// directly into `out` to avoid allocating a large `NfcDump` on the async task stack.
    pub async fn dump_tag_into(
        &mut self,
        tag: &Iso14443aTag,
        custom_keys: &[[u8; 6]],
        out: &mut NfcDump,
    ) {
        let mut cc_byte: Option<u8> = None;
        if tag.sak == 0x00
            && let Ok(page0_3) = self.mifare_read_block(tag.target_num, 0).await
        {
            cc_byte = Some(page0_3[14]);
        }

        let dev_type = classify_iso14443a(tag.atqa, tag.sak, cc_byte);
        out.device_type = dev_type;
        out.uid.clear();
        let _ = out.uid.extend_from_slice(&tag.uid);
        out.atqa = tag.atqa;
        out.sak = tag.sak;
        out.blocks.clear();
        out.pages.clear();

        let mut target_num = tag.target_num;

        match dev_type {
            NfcDeviceType::MifareClassic1K | NfcDeviceType::MifareClassic4K => {
                let sectors = dev_type.mifare_sector_count();
                for sector in 0..sectors {
                    let (first_block, block_count) = mifare_sector_layout(sector);
                    let authed = self
                        .auth_sector(&mut target_num, first_block, &tag.uid, custom_keys)
                        .await;
                    if authed {
                        for b in 0..block_count {
                            let blk = self
                                .mifare_read_block(target_num, first_block + b)
                                .await
                                .unwrap_or([0u8; 16]);
                            let _ = out.blocks.push(blk);
                        }
                    } else {
                        for _ in 0..block_count {
                            let _ = out.blocks.push([0u8; 16]);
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
                    if let Ok(chunk) = self.mifare_read_block(target_num, page).await {
                        for p in 0..4usize {
                            if page as usize + p >= total_pages as usize {
                                break;
                            }
                            let mut pg = [0u8; 4];
                            pg.copy_from_slice(&chunk[p * 4..(p + 1) * 4]);
                            let _ = out.pages.push(pg);
                        }
                    } else {
                        break;
                    }
                    page = page.saturating_add(4);
                }
            }
            NfcDeviceType::Iso14443a => {}
        }
    }

    /// Writes safe data blocks/pages from `dump` to `tag`, skipping UID/trailer/lock/config regions.
    /// Returns `(written, skipped)`.
    pub async fn write_dump(
        &mut self,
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
                if !self
                    .auth_sector(&mut target_num, first_block, &tag.uid, custom_keys)
                    .await
                {
                    skipped = skipped.saturating_add(block_count as u16);
                    continue;
                }
                for b in 0..block_count {
                    let blk_idx = first_block + b;
                    let Some(data) = dump.blocks.get(blk_idx as usize) else {
                        break;
                    };
                    if !is_writable_mifare_block(blk_idx) {
                        skipped = skipped.saturating_add(1);
                        continue;
                    }
                    if self
                        .mifare_write_block(target_num, blk_idx, data)
                        .await
                        .is_ok()
                    {
                        written = written.saturating_add(1);
                    } else {
                        skipped = skipped.saturating_add(1);
                    }
                }
            }
        } else if !dump.pages.is_empty() {
            for (idx, data) in dump.pages.iter().enumerate() {
                let page = idx as u8;
                if !is_writable_ntag_page(dump.device_type, page) {
                    skipped = skipped.saturating_add(1);
                    continue;
                }
                if self.ntag_write_page(target_num, page, data).await.is_ok() {
                    written = written.saturating_add(1);
                } else {
                    skipped = skipped.saturating_add(1);
                }
            }
        }

        (written, skipped)
    }

    pub async fn power_down(
        &mut self,
    ) -> Result<(), Pn532Error<<SharedI2cDevice as embedded_hal_async::i2c::ErrorType>::Error>> {
        let mut resp = [0u8; 8];
        let _ = self
            .command(&[CMD_POWERDOWN, 0x20], &mut resp, 50)
            .await?;
        Ok(())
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
        let mut buf = [0u8; 64];
        for attempt in 0..2 {
            self.i2c.read(PN532_I2C_ADDR, &mut buf).await?;
            match parse_pn532_response(&buf, expected_cmd, out) {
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
