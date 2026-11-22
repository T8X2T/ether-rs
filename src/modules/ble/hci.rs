use super::advert::{
    BleAdvBuilder, BleScanRecord, HCI_CMD_LE_SET_ADV_DATA, HCI_CMD_LE_SET_ADV_ENABLE,
    HCI_CMD_LE_SET_ADV_PARAMS, HCI_CMD_LE_SET_EVENT_MASK, HCI_CMD_LE_SET_RANDOM_ADDRESS,
    HCI_CMD_LE_SET_SCAN_ENABLE, HCI_CMD_LE_SET_SCAN_PARAMS, HCI_CMD_RESET,
    HCI_CMD_SET_EVENT_MASK, HCI_EVT_CMD_COMPLETE, HCI_PKT_EVENT, build_hci_command,
    parse_hci_adv_event,
};
use embassy_time::{Duration, Timer};
use embedded_io_async::{Read as _, Write as _};
use esp_hal::peripherals::BT;
use esp_wifi::{EspWifiController, ble::controller::BleConnector};
use heapless::Vec;

pub struct BleRadio<'d> {
    conn: BleConnector<'d>,
    rx_buf: [u8; 258],
}

impl<'d> BleRadio<'d> {
    pub fn new(init: &'d EspWifiController<'d>, bt: BT<'d>) -> Self {
        Self {
            conn: BleConnector::new(init, bt),
            rx_buf: [0; 258],
        }
    }

    pub async fn init_controller(&mut self) -> Result<(), ()> {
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
        // Valid static random MAC (MSB top 2 bits = 11 -> 0xE2)
        self.send_cmd_wait(
            HCI_CMD_LE_SET_RANDOM_ADDRESS,
            &[0x4B, 0x1E, 0x55, 0xC0, 0xDE, 0xE2],
        )
        .await?;
        Ok(())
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

    pub async fn stop_scan(&mut self) {
        let _ = self
            .send_cmd_wait(HCI_CMD_LE_SET_SCAN_ENABLE, &[0x00, 0x00])
            .await;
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

    pub async fn stop_advertising(&mut self) {
        let _ = self
            .send_cmd_wait(HCI_CMD_LE_SET_ADV_ENABLE, &[0x00])
            .await;
    }

    /// Reads one HCI event packet from `BleConnector` and extracts any LE Advertising Reports.
    pub async fn poll_adv_reports<const N: usize>(&mut self, out: &mut Vec<BleScanRecord, N>) {
        if let Ok(n) = self.read_hci_packet().await
            && n > 0
        {
            let _ = parse_hci_adv_event(&self.rx_buf[..n], out);
        }
    }

    async fn send_cmd_wait(&mut self, opcode: u16, params: &[u8]) -> Result<(), ()> {
        let pkt = build_hci_command(opcode, params);
        self.conn.write(&pkt).await.map_err(|_| ())?;

        let [lo, hi] = opcode.to_le_bytes();
        for _ in 0..8 {
            let res = embassy_time::with_timeout(
                Duration::from_millis(120),
                self.read_hci_packet(),
            )
            .await;
            if let Ok(Ok(n)) = res
                && n >= 7
                && self.rx_buf[0] == HCI_PKT_EVENT
                && self.rx_buf[1] == HCI_EVT_CMD_COMPLETE
                && self.rx_buf[4] == lo
                && self.rx_buf[5] == hi
            {
                return if self.rx_buf[6] == 0 { Ok(()) } else { Err(()) };
            }
            Timer::after(Duration::from_millis(2)).await;
        }
        Err(())
    }

    async fn read_hci_packet(&mut self) -> Result<usize, ()> {
        let mut total = 0usize;
        while total < 3 {
            let n = self.conn.read(&mut self.rx_buf[total..]).await.map_err(|_| ())?;
            if n == 0 {
                return Err(());
            }
            total += n;
        }
        if self.rx_buf[0] == HCI_PKT_EVENT {
            let target = 3 + self.rx_buf[2] as usize;
            let capped = target.min(self.rx_buf.len());
            while total < capped {
                let n = self
                    .conn
                    .read(&mut self.rx_buf[total..capped])
                    .await
                    .map_err(|_| ())?;
                if n == 0 {
                    break;
                }
                total += n;
            }
        }
        Ok(total)
    }
}
