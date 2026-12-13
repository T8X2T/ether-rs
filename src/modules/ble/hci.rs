use super::advert::{
    BleAdvBuilder, BleScanRecord, HCI_CMD_LE_SET_ADV_DATA, HCI_CMD_LE_SET_ADV_ENABLE,
    HCI_CMD_LE_SET_ADV_PARAMS, HCI_CMD_LE_SET_EVENT_MASK, HCI_CMD_LE_SET_RANDOM_ADDRESS,
    HCI_CMD_LE_SET_SCAN_ENABLE, HCI_CMD_LE_SET_SCAN_PARAMS, HCI_CMD_RESET,
    HCI_CMD_SET_EVENT_MASK, HCI_EVT_CMD_COMPLETE, HCI_PKT_EVENT, build_hci_command,
    parse_hci_adv_event,
};
use embassy_futures::yield_now;
use embassy_time::{Duration, Instant};
use embedded_io_async::{Read as _, Write as _};
use esp_hal::peripherals::BT;
use esp_wifi::{EspWifiController, ble::controller::BleConnector};
use heapless::Vec;

pub struct BleRadio<'d> {
    conn: BleConnector<'d>,
    rx_buf: [u8; 258],
    rx_have: usize,
    acl_drain_rem: usize,
}

impl<'d> BleRadio<'d> {
    pub fn new(init: &'d EspWifiController<'d>, bt: BT<'d>) -> Self {
        Self {
            conn: BleConnector::new(init, bt),
            rx_buf: [0; 258],
            rx_have: 0,
            acl_drain_rem: 0,
        }
    }

    pub async fn init_controller(&mut self, random_mac_le: [u8; 6]) -> Result<(), ()> {
        self.send_cmd_wait(HCI_CMD_RESET, &[]).await?;
        // Enable classic/general + LE Meta Events (bit 61)
        self.send_cmd_wait(
            HCI_CMD_SET_EVENT_MASK,
            &[0xFF, 0xFF, 0xFB, 0xFF, 0x07, 0xF8, 0xBF, 0x3D],
        )
        .await?;
        self.send_cmd_wait(
            HCI_CMD_LE_SET_EVENT_MASK,
            &[0x1F, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
        )
        .await?;
        self.set_random_address(random_mac_le).await
    }

    pub async fn set_random_address(&mut self, random_mac_le: [u8; 6]) -> Result<(), ()> {
        self.send_cmd_wait(HCI_CMD_LE_SET_RANDOM_ADDRESS, &random_mac_le)
            .await
    }

    pub async fn start_scan(&mut self) -> Result<(), ()> {
        // Passive scan, interval=0x0060 (60ms), window=0x0030 (30ms), public own addr, accept all
        self.send_cmd_wait(
            HCI_CMD_LE_SET_SCAN_PARAMS,
            &[0x00, 0x60, 0x00, 0x30, 0x00, 0x00, 0x00],
        )
        .await?;
        self.send_cmd_wait(HCI_CMD_LE_SET_SCAN_ENABLE, &[0x01, 0x00])
            .await
    }

    pub async fn stop_scan(&mut self) -> Result<(), ()> {
        self.send_cmd_wait(HCI_CMD_LE_SET_SCAN_ENABLE, &[0x00, 0x00])
            .await
    }

    pub async fn start_advertising(&mut self, adv: &BleAdvBuilder) -> Result<(), ()> {
        // 100ms..160ms ADV_NONCONN_IND (0x03) using random address (0x01), all channels 37/38/39 (0x07)
        self.send_cmd_wait(
            HCI_CMD_LE_SET_ADV_PARAMS,
            &[
                0xA0, 0x00, 0x00, 0x01, 0x03, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x07,
                0x00,
            ],
        )
        .await?;

        let mut payload = [0u8; 32];
        payload[0] = adv.len() as u8;
        payload[1..32].copy_from_slice(&adv.to_padded_31());
        self.send_cmd_wait(HCI_CMD_LE_SET_ADV_DATA, &payload).await?;
        self.send_cmd_wait(HCI_CMD_LE_SET_ADV_ENABLE, &[0x01])
            .await
    }

    pub async fn stop_advertising(&mut self) -> Result<(), ()> {
        self.send_cmd_wait(HCI_CMD_LE_SET_ADV_ENABLE, &[0x00])
            .await
    }

    /// Reads one HCI event packet from `BleConnector` (with bounded timeout) and extracts LE Advertising Reports.
    pub async fn poll_adv_reports<const N: usize>(&mut self, out: &mut Vec<BleScanRecord, N>) {
        if let Ok(Ok(n)) =
            embassy_time::with_timeout(Duration::from_millis(120), self.read_hci_packet()).await
            && n > 0
        {
            let _ = parse_hci_adv_event(&self.rx_buf[..n], out);
        }
    }

    async fn send_cmd_wait(&mut self, opcode: u16, params: &[u8]) -> Result<(), ()> {
        let pkt = build_hci_command(opcode, params);
        embassy_time::with_timeout(Duration::from_millis(200), self.conn.write_all(&pkt))
            .await
            .map_err(|_| ())?
            .map_err(|_| ())?;

        let [lo, hi] = opcode.to_le_bytes();
        let deadline = Instant::now() + Duration::from_millis(250);
        for _ in 0..64 {
            let now = Instant::now();
            if now >= deadline {
                return Err(());
            }
            let remaining = deadline - now;
            match embassy_time::with_timeout(remaining, self.read_hci_packet()).await {
                Ok(Ok(n)) => {
                    if n >= 7
                        && self.rx_buf[0] == HCI_PKT_EVENT
                        && self.rx_buf[1] == HCI_EVT_CMD_COMPLETE
                        && self.rx_buf[4] == lo
                        && self.rx_buf[5] == hi
                    {
                        return if self.rx_buf[6] == 0 { Ok(()) } else { Err(()) };
                    }
                    yield_now().await;
                }
                Ok(Err(())) | Err(_) => return Err(()),
            }
        }
        Err(())
    }

    /// Cancel-safe H4 packet reader: tracks partial byte progress (`rx_have` / `acl_drain_rem`)
    /// inside `self` so dropping `poll_adv_reports` via `select` never desynchronizes H4 framing.
    async fn read_hci_packet(&mut self) -> Result<usize, ()> {
        while self.acl_drain_rem > 0 {
            let mut drain = [0u8; 32];
            let want = self.acl_drain_rem.min(drain.len());
            let n = self.conn.read(&mut drain[..want]).await.map_err(|_| ())?;
            if n == 0 {
                return Err(());
            }
            self.acl_drain_rem -= n;
            if self.acl_drain_rem == 0 {
                self.rx_have = 0;
                return Ok(5);
            }
        }

        while self.rx_have == 0 {
            let n = self.conn.read(&mut self.rx_buf[..1]).await.map_err(|_| ())?;
            if n == 0 {
                return Err(());
            }
            self.rx_have = n;
        }

        match self.rx_buf[0] {
            HCI_PKT_EVENT => {
                // Event header: [0x04, event_code, param_len]
                while self.rx_have < 3 {
                    let n = self
                        .conn
                        .read(&mut self.rx_buf[self.rx_have..3])
                        .await
                        .map_err(|_| ())?;
                    if n == 0 {
                        return Err(());
                    }
                    self.rx_have += n;
                }
                let total = 3 + self.rx_buf[2] as usize;
                while self.rx_have < total {
                    let n = self
                        .conn
                        .read(&mut self.rx_buf[self.rx_have..total])
                        .await
                        .map_err(|_| ())?;
                    if n == 0 {
                        return Err(());
                    }
                    self.rx_have += n;
                }
                self.rx_have = 0;
                Ok(total)
            }
            0x02 => {
                // ACL data packet: [0x02, handle_lo, handle_hi, len_lo, len_hi, payload...]
                while self.rx_have < 5 {
                    let n = self
                        .conn
                        .read(&mut self.rx_buf[self.rx_have..5])
                        .await
                        .map_err(|_| ())?;
                    if n == 0 {
                        return Err(());
                    }
                    self.rx_have += n;
                }
                let rem = u16::from_le_bytes([self.rx_buf[3], self.rx_buf[4]]) as usize;
                self.rx_have = 0;
                if rem == 0 {
                    return Ok(5);
                }
                self.acl_drain_rem = rem;
                let mut drain = [0u8; 32];
                while self.acl_drain_rem > 0 {
                    let want = self.acl_drain_rem.min(drain.len());
                    let n = self.conn.read(&mut drain[..want]).await.map_err(|_| ())?;
                    if n == 0 {
                        return Err(());
                    }
                    self.acl_drain_rem -= n;
                }
                Ok(5)
            }
            _ => {
                self.rx_have = 0;
                Ok(1)
            }
        }
    }
}
