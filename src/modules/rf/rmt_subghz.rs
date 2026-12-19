use super::protocols::MAX_PULSE_TIMINGS;
#[cfg(target_arch = "xtensa")]
use crate::boards::board::{Cc1101RxChannel, LedTxChannel, RfGdoPin};
use crate::sys::bus_logic::{RMT_FILTER_CLK_HZ, compute_rmt_filter_threshold_ticks};
#[cfg(target_arch = "xtensa")]
use embassy_time::{Duration, Timer};
#[cfg(target_arch = "xtensa")]
use esp_hal::{
    Async,
    gpio::{Flex, Level},
    rmt::{
        Channel, DynChannelAccess, PulseCode, Rx, RxChannelAsync, RxChannelConfig,
        RxChannelCreator, TxChannelAsync, TxChannelConfig, TxChannelCreator,
    },
};
use heapless::Vec;

const GLITCH_THRESHOLD_US: i32 = 100;
/// Hardware RMT RX glitch filter target (~3.2 us -> clamps to max 255 APB ticks = 3.187 us at 80 MHz,
/// well below the ~200 us minimum valid OOK pulse width for Princeton/CAME/KeeLoq/Somfy).
pub const SUBGHZ_HW_FILTER_TICKS: u8 = compute_rmt_filter_threshold_ticks(RMT_FILTER_CLK_HZ, 3_200);
#[cfg(target_arch = "xtensa")]
const RMT_RX_MEM_BLOCKS: u8 = 2;
#[cfg(target_arch = "xtensa")]
const RMT_RX_CODES: usize = (RMT_RX_MEM_BLOCKS as usize) * 48;
#[cfg(target_arch = "xtensa")]
const RX_IDLE_THRESHOLD_US: u16 = 12_000;

pub fn pack_pulse_code(lvl1_high: bool, len1: u16, lvl2_high: bool, len2: u16) -> u32 {
    let p1 = ((lvl1_high as u32) << 15) | (len1 as u32 & 0x7FFF);
    let p2 = ((lvl2_high as u32) << 15) | (len2 as u32 & 0x7FFF);
    p1 | (p2 << 16)
}

pub fn push_pulse_raw(out: &mut Vec<i32, MAX_PULSE_TIMINGS>, level_high: bool, len_us: u16) {
    let dur = len_us as i32;
    if dur < GLITCH_THRESHOLD_US {
        return;
    }
    let signed = if level_high { dur } else { -dur };
    if let Some(last) = out.last_mut()
        && ((*last > 0 && signed > 0) || (*last < 0 && signed < 0))
    {
        *last = last.saturating_add(signed);
        return;
    }
    let _ = out.push(signed);
}

pub fn decode_rmt_frames(raw: &[u32], out: &mut Vec<i32, MAX_PULSE_TIMINGS>) -> usize {
    out.clear();
    for &code in raw {
        if code == 0 {
            break;
        }
        let lvl1 = (code & (1 << 15)) != 0;
        let len1 = (code & 0x7FFF) as u16;
        push_pulse_raw(out, lvl1, len1);

        let len2 = ((code >> 16) & 0x7FFF) as u16;
        if len2 == 0 {
            break;
        }
        let lvl2 = (code & (1 << 31)) != 0;
        push_pulse_raw(out, lvl2, len2);
    }
    out.len()
}

pub fn encode_rmt_frames(timings: &[i32]) -> Vec<u32, 192> {
    let mut codes: Vec<u32, 192> = Vec::new();
    let mut pending: Option<(bool, u16)> = None;

    for &dur in timings {
        let lvl = dur >= 0;
        let mut rem = dur.unsigned_abs();
        if rem == 0 {
            continue;
        }
        // Split pulses > 32_767 us into consecutive RMT half-symbols instead of clamping at 0x7FFF.
        while rem > 0 {
            let chunk = rem.min(0x7FFF) as u16;
            rem -= chunk as u32;
            if let Some((lvl1, len1)) = pending.take() {
                if codes.len() >= 191 {
                    break;
                }
                let _ = codes.push(pack_pulse_code(lvl1, len1, lvl, chunk));
            } else {
                pending = Some((lvl, chunk));
            }
        }
        if codes.len() >= 191 {
            break;
        }
    }

    if let Some((lvl1, len1)) = pending
        && codes.len() < 191
    {
        let _ = codes.push(pack_pulse_code(lvl1, len1, false, 0));
    }
    let _ = codes.push(0);
    codes
}

#[cfg(target_arch = "xtensa")]
pub struct RmtSubGhz {
    gdo0_pin: RfGdoPin,
    rx: Option<Channel<Async, DynChannelAccess<Rx>>>,
    #[cfg(not(feature = "has-led"))]
    tx_creator: Option<LedTxChannel>,
}

// SAFETY: `RmtSubGhz` exclusively owns its GDO0 pin and RMT CH6 RX channel and is moved once
// into `rf_task` at boot.
#[cfg(target_arch = "xtensa")]
unsafe impl Send for RmtSubGhz {}

#[cfg(target_arch = "xtensa")]
impl RmtSubGhz {
    #[cfg(feature = "has-led")]
    pub fn new(gdo0_pin: RfGdoPin, rx_creator: Cc1101RxChannel) -> Self {
        let mut rf = Self { gdo0_pin, rx: None };
        rf.reattach_rx(rx_creator);
        rf
    }

    #[cfg(not(feature = "has-led"))]
    pub fn new(gdo0_pin: RfGdoPin, rx_creator: Cc1101RxChannel, tx_creator: LedTxChannel) -> Self {
        let mut rf = Self {
            gdo0_pin,
            rx: None,
            tx_creator: Some(tx_creator),
        };
        rf.reattach_rx(rx_creator);
        rf
    }

    pub fn release_rx(&mut self) -> Option<Cc1101RxChannel> {
        self.rx.take()?;
        // SAFETY: `self.rx` was just dropped, returning CH6 blocks 6..8 to Unconfigured.
        Some(unsafe { Cc1101RxChannel::steal() })
    }

    fn rx_config() -> RxChannelConfig {
        // Blocks 6..=7 (memsize = 2 = 96 RX words at 1 MHz = 1 us/tick), disjoint from LED CH0 (0..=3)
        // and IR RX CH4 (4..=5). `filter_threshold` counts APB_CLK (80 MHz) ticks per TRM 37.3.5.3.
        RxChannelConfig::default()
            .with_clk_divider(80)
            .with_filter_threshold(SUBGHZ_HW_FILTER_TICKS)
            .with_idle_threshold(RX_IDLE_THRESHOLD_US)
            .with_memsize(RMT_RX_MEM_BLOCKS)
    }

    pub fn reattach_rx(&mut self, rx_creator: Cc1101RxChannel) {
        {
            let mut flex = Flex::new(self.gdo0_pin.reborrow());
            flex.set_output_enable(false);
            flex.set_input_enable(true);
        }

        self.rx = rx_creator
            .configure_rx(self.gdo0_pin.reborrow(), Self::rx_config())
            .ok()
            .map(|ch| ch.degrade());
    }

    pub fn reset_rx(&mut self) {
        if let Some(rx_creator) = self.release_rx() {
            self.reattach_rx(rx_creator);
        }
    }

    pub async fn capture_pulses(&mut self, out: &mut Vec<i32, MAX_PULSE_TIMINGS>) -> usize {
        out.clear();
        let Some(rx) = &mut self.rx else {
            embassy_time::Timer::after(embassy_time::Duration::from_millis(10)).await;
            return 0;
        };

        let mut raw: [u32; RMT_RX_CODES] = [PulseCode::empty(); RMT_RX_CODES];
        if rx.receive(&mut raw).await.is_err() {
            embassy_time::Timer::after(embassy_time::Duration::from_millis(5)).await;
            return 0;
        }

        decode_rmt_frames(&raw, out)
    }

    #[cfg(feature = "has-led")]
    pub async fn transmit_with_ch0(
        &mut self,
        tx_creator: LedTxChannel,
        timings: &[i32],
        repeats: u8,
    ) -> (Result<(), esp_hal::rmt::Error>, LedTxChannel) {
        let tx_cfg = TxChannelConfig::default()
            .with_clk_divider(80)
            .with_carrier_modulation(false)
            .with_idle_output(true)
            .with_idle_output_level(Level::Low)
            .with_memsize(4);

        let mut tx = match tx_creator.configure_tx(self.gdo0_pin.reborrow(), tx_cfg) {
            Ok(ch) => ch.degrade(),
            Err(e) => {
                // SAFETY: `configure_tx` failed before claiming CH0; reclaim exclusive creator token.
                return (Err(e), unsafe { LedTxChannel::steal() });
            }
        };

        let mut res = Ok(());
        let reps = repeats.max(1);
        for rep in 0..reps {
            for chunk in timings.chunks(382) {
                let codes = encode_rmt_frames(chunk);
                if let Err(e) = tx.transmit(&codes).await {
                    res = Err(e);
                    break;
                }
            }
            if res.is_err() {
                break;
            }
            if rep + 1 < reps {
                Timer::after(Duration::from_millis(8)).await;
            }
        }
        drop(tx);

        let mut flex = Flex::new(self.gdo0_pin.reborrow());
        flex.set_output_enable(false);
        flex.set_input_enable(true);
        // SAFETY: `tx` was just dropped, returning CH0 blocks 0..4 to Unconfigured.
        (res, unsafe { LedTxChannel::steal() })
    }

    #[cfg(not(feature = "has-led"))]
    pub async fn transmit_dedicated(
        &mut self,
        timings: &[i32],
        repeats: u8,
    ) -> Option<Result<(), esp_hal::rmt::Error>> {
        let tx_cfg = TxChannelConfig::default()
            .with_clk_divider(80)
            .with_carrier_modulation(false)
            .with_idle_output(true)
            .with_idle_output_level(Level::Low)
            .with_memsize(4);
        let tx_creator = self.tx_creator.take()?;
        let mut tx = match tx_creator.configure_tx(self.gdo0_pin.reborrow(), tx_cfg) {
            Ok(ch) => ch.degrade(),
            Err(e) => {
                // SAFETY: `configure_tx` failed and consumed `tx_creator` without leaving an
                // active TX channel, so reclaiming CH0 via `steal()` is exclusive.
                self.tx_creator = Some(unsafe { LedTxChannel::steal() });
                return Some(Err(e));
            }
        };

        let mut res = Ok(());
        let reps = repeats.max(1);
        for rep in 0..reps {
            for chunk in timings.chunks(382) {
                let codes = encode_rmt_frames(chunk);
                if let Err(e) = tx.transmit(&codes).await {
                    res = Err(e);
                    break;
                }
            }
            if res.is_err() {
                break;
            }
            if rep + 1 < reps {
                Timer::after(Duration::from_millis(8)).await;
            }
        }
        drop(tx);

        let mut flex = Flex::new(self.gdo0_pin.reborrow());
        flex.set_output_enable(false);
        flex.set_input_enable(true);
        // SAFETY: `tx` was dropped above, returning RMT CH0 to Unconfigured before reclaiming it.
        self.tx_creator = Some(unsafe { LedTxChannel::steal() });
        Some(res)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pulse_code_roundtrip_and_glitch_rejection() {
        let timings = [450, -900, 900, -450, 450];
        let encoded = encode_rmt_frames(&timings);
        let mut decoded = Vec::new();
        let count = decode_rmt_frames(&encoded, &mut decoded);
        assert_eq!(count, 5);
        assert_eq!(decoded.as_slice(), &timings);

        let noisy = [
            pack_pulse_code(true, 450, false, 50),
            pack_pulse_code(true, 300, false, 900),
            0,
        ];
        let count2 = decode_rmt_frames(&noisy, &mut decoded);
        assert_eq!(count2, 2);
        assert_eq!(decoded.as_slice(), &[750, -900]);
    }

    #[test]
    fn encode_rmt_splits_pulses_exceeding_32767_us() {
        let timings = [450, -70_000, 900];
        let encoded = encode_rmt_frames(&timings);
        let mut decoded = Vec::new();
        let count = decode_rmt_frames(&encoded, &mut decoded);
        assert_eq!(count, 3);
        assert_eq!(decoded.as_slice(), &timings);
    }

    #[test]
    fn subghz_hw_filter_stays_far_below_min_ook_pulse() {
        let effective_ns =
            crate::sys::bus_logic::rmt_filter_ticks_to_ns(RMT_FILTER_CLK_HZ, SUBGHZ_HW_FILTER_TICKS);
        assert_eq!(SUBGHZ_HW_FILTER_TICKS, u8::MAX);
        // 3.187 us << 200 us minimum valid OOK pulse width
        assert!(effective_ns > 0 && effective_ns < 200_000);
    }
}
