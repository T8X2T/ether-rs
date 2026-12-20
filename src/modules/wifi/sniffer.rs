use super::{
    monitor, pcap,
    probe::{self, ProbeRequestHit},
    raw_tx::{self, RawTxInterface},
    scan::{WifiApRecord, parse_mgmt_frame},
};
use core::sync::atomic::{AtomicU8, Ordering};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel};
use embassy_time::{Duration, Instant, Timer};
use esp_hal::peripherals::WIFI;
use esp_wifi::{
    EspWifiController,
    wifi::{
        ClientConfiguration, Configuration, PromiscuousPkt, Sniffer, WifiController, WifiError,
    },
};

static ACTIVE_WIFI_CH: AtomicU8 = AtomicU8::new(1);
pub static WIFI_SNIFFER_QUEUE: Channel<CriticalSectionRawMutex, WifiApRecord, 16> = Channel::new();
pub static WIFI_PROBE_QUEUE: Channel<CriticalSectionRawMutex, ProbeRequestHit, 8> = Channel::new();

fn wifi_sniffer_cb(pkt: PromiscuousPkt<'_>) {
    let ch = ACTIVE_WIFI_CH.load(Ordering::Relaxed);
    if let Some(ap) = parse_mgmt_frame(pkt.data, pkt.rx_cntl.rssi as i8, ch) {
        let _ = WIFI_SNIFFER_QUEUE.try_send(ap);
    }
    // Zero-heap, non-blocking: parse non-wildcard Probe Request frames when Probe Sniffer is active.
    if probe::is_active()
        && let Some(hit) = probe::parse_probe_request(pkt.data, pkt.rx_cntl.rssi as i8)
    {
        let _ = WIFI_PROBE_QUEUE.try_send(hit);
    }
    // Zero-heap, non-blocking: count raw frames + Deauth/Disassoc when Channel/Jam Monitor is active.
    if monitor::is_active() {
        monitor::on_rx_frame(pkt.data);
    }
    // Zero-heap, non-blocking: classify + try-push into the PCAP ring only when active.
    if pcap::is_active() {
        let ts_us = Instant::now().as_micros();
        let _ = pcap::on_rx_frame(
            pkt.data,
            (ts_us / 1_000_000) as u32,
            (ts_us % 1_000_000) as u32,
            ch,
        );
    }
}

pub struct WifiScanner<'d> {
    controller: WifiController<'d>,
    sniffer: Sniffer,
    promiscuous: bool,
}

impl<'d> WifiScanner<'d> {
    pub async fn start(
        init: &'d EspWifiController<'d>,
        wifi: WIFI<'d>,
    ) -> Result<Self, WifiError> {
        let (mut controller, interfaces) = esp_wifi::wifi::new(init, wifi)?;
        controller.set_configuration(&Configuration::Client(ClientConfiguration::default()))?;
        esp_println::println!(
            "[wifi] start STA sniffer (internal_free={} B)",
            esp_alloc::HEAP.free_caps(esp_alloc::MemoryCapability::Internal.into())
        );
        controller.start_async().await?;

        let mut sniffer = interfaces.sniffer;
        sniffer.set_receive_cb(wifi_sniffer_cb);
        sniffer.set_promiscuous_mode(true)?;

        Ok(Self {
            controller,
            sniffer,
            promiscuous: true,
        })
    }

    /// Starts STA `WifiController` for raw 802.11 frame injection without enabling
    /// promiscuous RX callbacks (avoids RX parsing overhead during Deauth / Beacon Spam).
    pub async fn start_tx_only(
        init: &'d EspWifiController<'d>,
        wifi: WIFI<'d>,
    ) -> Result<Self, WifiError> {
        let (mut controller, interfaces) = esp_wifi::wifi::new(init, wifi)?;
        controller.set_configuration(&Configuration::Client(ClientConfiguration::default()))?;
        esp_println::println!(
            "[wifi] start TX-only STA (internal_free={} B)",
            esp_alloc::HEAP.free_caps(esp_alloc::MemoryCapability::Internal.into())
        );
        controller.start_async().await?;

        Ok(Self {
            controller,
            sniffer: interfaces.sniffer,
            promiscuous: false,
        })
    }

    /// Switches directly to `channel` (`1..=14`) via `esp_wifi_set_channel` and dwells passively.
    pub async fn dwell_channel(&mut self, channel: u8) {
        self.dwell_channel_ms(channel, 120).await;
    }

    /// Switches directly to `channel` (`1..=14`) and dwells passively for `ms` milliseconds.
    pub async fn dwell_channel_ms(&mut self, channel: u8, ms: u64) {
        ACTIVE_WIFI_CH.store(channel, Ordering::Relaxed);
        let _ = raw_tx::set_channel(channel);
        Timer::after(Duration::from_millis(ms)).await;
    }

    /// Injects a raw IEEE 802.11 management frame while the sniffer is active.
    #[allow(dead_code)]
    pub fn send_raw(
        &mut self,
        iface: RawTxInterface,
        frame: &[u8],
        use_sys_seq: bool,
    ) -> Result<(), WifiError> {
        raw_tx::send_raw_80211_sniffer(&mut self.sniffer, iface, frame, use_sys_seq)
    }

    pub async fn stop(mut self) {
        if self.promiscuous {
            if pcap::is_active() {
                let _ = pcap::flush_pending(true).await;
            }
            let _ = self.sniffer.set_promiscuous_mode(false);
        }
        let _ = self.controller.stop_async().await;
    }
}
