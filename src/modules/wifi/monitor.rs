//! Pure, zero-heap 2.4 GHz Wi-Fi channel utilization monitor and defensive
//! Deauthentication / Disassociation ("jamming") flood detector.

#[cfg(target_arch = "xtensa")]
use core::sync::atomic::{AtomicBool, AtomicU16, Ordering};

/// Number of 2.4 GHz Wi-Fi channels monitored (`1..=13`).
pub const WIFI_MONITOR_CHANNELS: usize = 13;

/// Deauth + Disassoc frames-per-second threshold that triggers `DEAUTH ALERT!`.
pub const DEAUTH_ALERT_THRESHOLD_PER_SEC: u16 = 5;

/// Returns `true` if `frame` is an IEEE 802.11 Management Deauthentication (`0xC0`)
/// or Disassociation (`0xA0`) frame based on Frame Control byte 0 (`frame[0]`).
#[inline]
pub fn is_deauth_or_disassoc(frame: &[u8]) -> bool {
    if frame.is_empty() {
        return false;
    }
    let fc0 = frame[0];
    let frame_type = (fc0 >> 2) & 0x03;
    let subtype = fc0 >> 4;
    frame_type == 0x00 && (subtype == 0x0C || subtype == 0x0A)
}

/// Live 2.4 GHz channel utilization and Deauth/Disassoc alert snapshot (stored in `.bss`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WifiMonitorSnapshot {
    pub ch_packets: [u16; WIFI_MONITOR_CHANNELS],
    pub ch_peak: [u16; WIFI_MONITOR_CHANNELS],
    pub active_channel: u8,
    pub deauth_per_sec: u16,
    pub total_deauth: u32,
    pub total_packets: u32,
    pub alert_active: bool,
}

impl WifiMonitorSnapshot {
    pub const fn new() -> Self {
        Self {
            ch_packets: [0; WIFI_MONITOR_CHANNELS],
            ch_peak: [0; WIFI_MONITOR_CHANNELS],
            active_channel: 1,
            deauth_per_sec: 0,
            total_deauth: 0,
            total_packets: 0,
            alert_active: false,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Records the packet and deauth counts observed during one dwell on `channel` (`1..=13`),
    /// updating rolling peak-hold with gentle decay so bursts remain visible across sweeps.
    pub fn record_dwell(&mut self, channel: u8, pkt_count: u16, deauth_count: u16) {
        if !(1..=WIFI_MONITOR_CHANNELS as u8).contains(&channel) {
            return;
        }
        let idx = (channel - 1) as usize;
        self.active_channel = channel;
        self.ch_packets[idx] = pkt_count;
        if pkt_count >= self.ch_peak[idx] {
            self.ch_peak[idx] = pkt_count;
        } else {
            // Gentle 25% decay per visit (minimum -1) so peaks track live utilization smoothly.
            let decay = (self.ch_peak[idx] / 4).max(1);
            self.ch_peak[idx] = self.ch_peak[idx].saturating_sub(decay).max(pkt_count);
        }
        self.total_packets = self.total_packets.saturating_add(pkt_count as u32);
        self.total_deauth = self.total_deauth.saturating_add(deauth_count as u32);
    }

    /// Computes normalized Deauth/Disassoc frames per second over `window_ms` and updates
    /// `alert_active` against `DEAUTH_ALERT_THRESHOLD_PER_SEC`.
    pub fn update_deauth_rate(&mut self, deauth_in_window: u16, window_ms: u32) {
        if window_ms == 0 {
            self.deauth_per_sec = 0;
            self.alert_active = false;
            return;
        }
        let rate = ((deauth_in_window as u64).saturating_mul(1_000) / (window_ms as u64))
            .min(u16::MAX as u64) as u16;
        self.deauth_per_sec = rate;
        self.alert_active = rate >= DEAUTH_ALERT_THRESHOLD_PER_SEC;
    }

    /// Returns `(channel_1_to_13, peak_packets)` for the busiest channel.
    pub fn busiest_channel(&self) -> (u8, u16) {
        let mut best_idx = 0usize;
        let mut best_val = 0u16;
        for (i, &v) in self.ch_peak.iter().enumerate() {
            if v > best_val {
                best_val = v;
                best_idx = i;
            }
        }
        ((best_idx + 1) as u8, best_val)
    }

    /// Scales channel `channel_idx` (`0..13`) into a vertical bar height in `0..=max_px`.
    pub fn bar_height(&self, channel_idx: usize, max_px: u16) -> u16 {
        if channel_idx >= WIFI_MONITOR_CHANNELS || max_px == 0 {
            return 0;
        }
        let val = self.ch_peak[channel_idx];
        if val == 0 {
            return 0;
        }
        let (_, global_max) = self.busiest_channel();
        // Floor scale at 16 packets/dwell so quiet channels don't peg full-scale on 1 beacon.
        let denom = global_max.max(16) as u32;
        let scaled = ((val as u32) * (max_px as u32) / denom).min(max_px as u32) as u16;
        scaled.max(2).min(max_px)
    }
}

#[cfg(target_arch = "xtensa")]
static MONITOR_ACTIVE: AtomicBool = AtomicBool::new(false);
#[cfg(target_arch = "xtensa")]
static DWELL_PKTS: AtomicU16 = AtomicU16::new(0);
#[cfg(target_arch = "xtensa")]
static DWELL_DEAUTH: AtomicU16 = AtomicU16::new(0);

#[cfg(target_arch = "xtensa")]
pub fn set_active(active: bool) {
    if !active {
        MONITOR_ACTIVE.store(false, Ordering::Release);
        DWELL_PKTS.store(0, Ordering::Relaxed);
        DWELL_DEAUTH.store(0, Ordering::Relaxed);
    } else {
        DWELL_PKTS.store(0, Ordering::Relaxed);
        DWELL_DEAUTH.store(0, Ordering::Relaxed);
        MONITOR_ACTIVE.store(true, Ordering::Release);
    }
}

#[cfg(target_arch = "xtensa")]
#[inline]
pub fn is_active() -> bool {
    MONITOR_ACTIVE.load(Ordering::Acquire)
}

/// Lock-free, zero-allocation RX callback counter invoked from `wifi_sniffer_cb`.
#[cfg(target_arch = "xtensa")]
#[inline]
pub fn on_rx_frame(frame: &[u8]) {
    let _ = DWELL_PKTS.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
        Some(v.saturating_add(1))
    });
    if is_deauth_or_disassoc(frame) {
        let _ = DWELL_DEAUTH.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
            Some(v.saturating_add(1))
        });
    }
}

/// Atomically drains and resets the current dwell's `(packets, deauth_or_disassoc)` counts.
#[cfg(target_arch = "xtensa")]
#[inline]
pub fn take_dwell_counts() -> (u16, u16) {
    let pkts = DWELL_PKTS.swap(0, Ordering::Relaxed);
    let deauth = DWELL_DEAUTH.swap(0, Ordering::Relaxed);
    (pkts, deauth)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_deauth_and_disassoc_frames_only() {
        // Deauth (type=0, subtype=12 -> 0xC0) & Disassoc (type=0, subtype=10 -> 0xA0)
        assert!(is_deauth_or_disassoc(&[0xC0, 0x00]));
        assert!(is_deauth_or_disassoc(&[0xA0, 0x00]));
        // Beacon (0x80), ProbeReq (0x40), Data (0x08), QoS Data (0x88), Control Ack (0xD4)
        assert!(!is_deauth_or_disassoc(&[0x80, 0x00]));
        assert!(!is_deauth_or_disassoc(&[0x40, 0x00]));
        assert!(!is_deauth_or_disassoc(&[0x08, 0x01]));
        assert!(!is_deauth_or_disassoc(&[0x88, 0x02]));
        assert!(!is_deauth_or_disassoc(&[0xD4, 0x00]));
        // Empty slice never panics
        assert!(!is_deauth_or_disassoc(&[]));
    }

    #[test]
    fn dwell_recording_peak_decay_busiest_channel_and_bar_scaling() {
        let mut mon = WifiMonitorSnapshot::new();
        assert_eq!(mon.busiest_channel(), (1, 0));
        assert_eq!(mon.bar_height(0, 60), 0);

        mon.record_dwell(6, 40, 2);
        mon.record_dwell(1, 10, 0);
        mon.record_dwell(11, 20, 1);
        // Out-of-range channel is safely ignored
        mon.record_dwell(0, 99, 99);
        mon.record_dwell(14, 99, 99);

        assert_eq!(mon.active_channel, 11);
        assert_eq!(mon.total_packets, 70);
        assert_eq!(mon.total_deauth, 3);
        assert_eq!(mon.busiest_channel(), (6, 40));
        assert_eq!(mon.bar_height(5, 60), 60); // ch 6 = 40/40 * 60 = 60
        assert_eq!(mon.bar_height(10, 60), 30); // ch 11 = 20/40 * 60 = 30
        assert_eq!(mon.bar_height(0, 60), 15); // ch 1 = 10/40 * 60 = 15
        assert_eq!(mon.bar_height(13, 60), 0); // out-of-bounds index safe

        // Quieter dwell on ch 6 decays peak gently (40 - 10 = 30)
        mon.record_dwell(6, 0, 0);
        assert_eq!(mon.ch_peak[5], 30);
    }

    #[test]
    fn deauth_rate_calculation_and_alert_transitions() {
        let mut mon = WifiMonitorSnapshot::new();
        assert!(!mon.alert_active);

        // 4 deauths in 1000 ms -> 4/s < threshold (5/s) -> no alert
        mon.update_deauth_rate(4, 1_000);
        assert_eq!(mon.deauth_per_sec, 4);
        assert!(!mon.alert_active);

        // 6 deauths in 1000 ms -> 6/s >= threshold -> alert active
        mon.update_deauth_rate(6, 1_000);
        assert_eq!(mon.deauth_per_sec, 6);
        assert!(mon.alert_active);

        // 3 deauths in 500 ms -> 6/s -> still active
        mon.update_deauth_rate(3, 500);
        assert_eq!(mon.deauth_per_sec, 6);
        assert!(mon.alert_active);

        // Quiet window clears alert cleanly
        mon.update_deauth_rate(0, 1_000);
        assert_eq!(mon.deauth_per_sec, 0);
        assert!(!mon.alert_active);

        // Zero window_ms handled safely without division by zero
        mon.update_deauth_rate(10, 0);
        assert_eq!(mon.deauth_per_sec, 0);
        assert!(!mon.alert_active);
    }
}
