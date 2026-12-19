#[cfg(target_arch = "xtensa")]
use super::protocols::{IrFrame, decode_ir};
pub use super::types::IrPinMode;
use super::types::MAX_IR_TIMINGS;
#[cfg(target_arch = "xtensa")]
use crate::boards::board::{GrovePinA, GrovePinB, IrRxChannel, IrRxPin, IrTxPin, LedTxChannel};
use crate::sys::bus_logic::{RMT_FILTER_CLK_HZ, compute_rmt_filter_threshold_ticks};
#[cfg(target_arch = "xtensa")]
use esp_hal::{
    Async,
    gpio::{Level, Output, OutputConfig},
    rmt::{
        Channel, DynChannelAccess, PulseCode, Rx, RxChannelAsync, RxChannelConfig,
        RxChannelCreator, TxChannelAsync, TxChannelConfig, TxChannelCreator,
    },
};
use heapless::Vec;
const IR_GLITCH_THRESHOLD_US: u16 = 100;
/// Hardware RMT RX glitch filter target (~3.2 us -> clamps to max 255 APB ticks = 3.187 us at 80 MHz,
/// well below the ~300 us minimum valid IR pulse width for NEC/RC5/RC6/Sony/Samsung).
pub const IR_HW_FILTER_TICKS: u8 = compute_rmt_filter_threshold_ticks(RMT_FILTER_CLK_HZ, 3_200);
#[cfg(target_arch = "xtensa")]
const RMT_IR_MEM_BLOCKS: u8 = 2;
#[cfg(target_arch = "xtensa")]
const RMT_IR_CODES: usize = (RMT_IR_MEM_BLOCKS as usize) * 48;

/// Encodes one RMT pulse from an active-LOW IR demodulator (LOW = carrier mark `+`,
/// HIGH = space `-`), rejecting `< 100 us` glitches and merging consecutive same-polarity pulses.
pub fn push_active_low_pulse(out: &mut Vec<i32, MAX_IR_TIMINGS>, level_low: bool, len_us: u16) {
    if len_us < IR_GLITCH_THRESHOLD_US {
        return;
    }
    let dur = len_us as i32;
    let signed = if level_low { dur } else { -dur };
    if let Some(last) = out.last_mut()
        && ((*last > 0 && signed > 0) || (*last < 0 && signed < 0))
    {
        *last = last.saturating_add(signed);
        return;
    }
    let _ = out.push(signed);
}

#[cfg(target_arch = "xtensa")]
pub struct IrTransceiver {
    tx_onboard: IrTxPin,
    rx_onboard: IrRxPin,
    grove43: GrovePinA,
    grove44: GrovePinB,
    pin_mode: IrPinMode,
    rx: Option<Channel<Async, DynChannelAccess<Rx>>>,
}

// SAFETY: `IrTransceiver` owns its GPIO pins and RMT RX channel exclusively and is moved
// once into `ir_task` at boot.
#[cfg(target_arch = "xtensa")]
unsafe impl Send for IrTransceiver {}

#[cfg(target_arch = "xtensa")]
impl IrTransceiver {
    fn rx_config() -> RxChannelConfig {
        // Blocks 4..=5 (memsize = 2 = 96 RX words at 1 MHz = 1 us/tick), disjoint from LED CH0 (0..=3)
        // and RF RX CH6 (6..=7). `filter_threshold` counts APB_CLK (80 MHz) ticks per TRM 37.3.5.3.
        RxChannelConfig::default()
            .with_clk_divider(80)
            .with_filter_threshold(IR_HW_FILTER_TICKS)
            .with_idle_threshold(15_000)
            .with_memsize(RMT_IR_MEM_BLOCKS)
    }

    pub fn new(
        mut tx_onboard: IrTxPin,
        mut rx_onboard: IrRxPin,
        mut grove43: GrovePinA,
        mut grove44: GrovePinB,
        rx_creator: IrRxChannel,
    ) -> Self {
        // Park the IR emitter and alternate-pin users at safe idle levels.
        let _ = Output::new(tx_onboard.reborrow(), Level::Low, OutputConfig::default());
        let _ = Output::new(grove44.reborrow(), Level::High, OutputConfig::default());
        let _ = Output::new(grove43.reborrow(), Level::Low, OutputConfig::default());

        let rx = rx_creator
            .configure_rx(rx_onboard.reborrow(), Self::rx_config())
            .ok()
            .map(|ch| ch.degrade());

        Self {
            tx_onboard,
            rx_onboard,
            grove43,
            grove44,
            pin_mode: IrPinMode::Onboard,
            rx,
        }
    }

    /// Cleanly re-attaches RMT RX and TX routing after changing the selected pin mode.
    /// Returns the actual active `IrPinMode` (which falls back to `Onboard` if Grove attach fails).
    pub fn set_pin_mode(&mut self, mode: IrPinMode) -> IrPinMode {
        if self.pin_mode == mode && self.rx.is_some() {
            return self.pin_mode;
        }
        self.reattach_rx(mode);
        self.pin_mode
    }

    /// Drops and re-attaches RMT RX on the active pin mode after a cancelled receive.
    pub fn reset_rx(&mut self) {
        self.reattach_rx(self.pin_mode);
    }

    fn reattach_rx(&mut self, mode: IrPinMode) {
        // Drop existing RX channel first so CH4 returns to Unconfigured before re-attaching.
        drop(self.rx.take());

        // Park unused pins safely before attaching new routing.
        let _ = Output::new(
            self.tx_onboard.reborrow(),
            Level::Low,
            OutputConfig::default(),
        );
        match mode {
            IrPinMode::Onboard => {
                // Restore the board's nRF24-safe idle levels.
                let _ = Output::new(
                    self.grove44.reborrow(),
                    Level::High,
                    OutputConfig::default(),
                );
                let _ = Output::new(self.grove43.reborrow(), Level::Low, OutputConfig::default());
            }
            IrPinMode::Grove4344 => {
                let _ = Output::new(self.grove43.reborrow(), Level::Low, OutputConfig::default());
            }
            IrPinMode::Grove4443 => {
                let _ = Output::new(self.grove44.reborrow(), Level::Low, OutputConfig::default());
            }
        }

        // SAFETY: `self.rx` was just dropped above, returning RMT CH4 blocks 4..=5 to Unconfigured.
        let rx_creator = unsafe { IrRxChannel::steal() };
        let cfg = Self::rx_config();
        let new_rx = match mode {
            IrPinMode::Onboard => rx_creator.configure_rx(self.rx_onboard.reborrow(), cfg),
            IrPinMode::Grove4344 => rx_creator.configure_rx(self.grove44.reborrow(), cfg),
            IrPinMode::Grove4443 => rx_creator.configure_rx(self.grove43.reborrow(), cfg),
        };
        if let Ok(ch) = new_rx {
            self.rx = Some(ch.degrade());
            self.pin_mode = mode;
        } else {
            // SAFETY: Failed `configure_rx` consumed `rx_creator` without leaving an active RX
            // channel, so stealing CH4 to attach the onboard fallback is exclusive.
            let fallback = unsafe { IrRxChannel::steal() };
            self.rx = fallback
                .configure_rx(self.rx_onboard.reborrow(), cfg)
                .ok()
                .map(|ch| ch.degrade());
            self.pin_mode = IrPinMode::Onboard;
        }
    }

    pub async fn transmit_raw_with_ch0(
        &mut self,
        tx_creator: LedTxChannel,
        freq_hz: u32,
        timings: &[i32],
    ) -> (Result<(), esp_hal::rmt::Error>, LedTxChannel) {
        let total_ticks = 80_000_000u32 / freq_hz.clamp(30_000, 56_000);
        let high = (total_ticks / 3) as u16;
        let low = (total_ticks - high as u32) as u16;

        let tx_cfg = TxChannelConfig::default()
            .with_clk_divider(80)
            .with_idle_output(true)
            .with_idle_output_level(Level::Low)
            .with_carrier_modulation(true)
            .with_carrier_high(high)
            .with_carrier_low(low)
            .with_carrier_level(Level::High)
            .with_memsize(4);

        let tx_res = match self.pin_mode {
            IrPinMode::Onboard => tx_creator.configure_tx(self.tx_onboard.reborrow(), tx_cfg),
            IrPinMode::Grove4344 => tx_creator.configure_tx(self.grove43.reborrow(), tx_cfg),
            IrPinMode::Grove4443 => tx_creator.configure_tx(self.grove44.reborrow(), tx_cfg),
        };
        let mut tx = match tx_res {
            Ok(ch) => ch.degrade(),
            Err(e) => {
                // SAFETY: `configure_tx` failed before claiming CH0; reclaim exclusive creator token.
                return (Err(e), unsafe { LedTxChannel::steal() });
            }
        };

        let mut res = Ok(());
        let mut codes: Vec<u32, 192> = Vec::new();
        let mut pending_half: Option<(Level, u16)> = None;

        for &t in timings {
            let lvl = if t >= 0 { Level::High } else { Level::Low };
            let mut rem = t.unsigned_abs().max(1);
            while rem > 0 {
                let take = rem.min(32_767) as u16;
                rem -= take as u32;
                if let Some((lvl1, len1)) = pending_half.take() {
                    let _ = codes.push(PulseCode::new(lvl1, len1, lvl, take));
                    if codes.len() >= 191 {
                        let _ = codes.push(PulseCode::empty());
                        if let Err(e) = tx.transmit(&codes).await {
                            res = Err(e);
                            break;
                        }
                        codes.clear();
                    }
                } else {
                    pending_half = Some((lvl, take));
                }
            }
            if res.is_err() {
                break;
            }
        }
        if res.is_ok() {
            if let Some((lvl1, len1)) = pending_half.take() {
                let _ = codes.push(PulseCode::new(lvl1, len1, Level::Low, 0));
            }
            if !codes.is_empty() {
                let _ = codes.push(PulseCode::empty());
                if let Err(e) = tx.transmit(&codes).await {
                    res = Err(e);
                }
            }
        }
        drop(tx);
        // Ensure active IR emitter stays off when releasing RMT TX back to Ws2812Ring.
        match self.pin_mode {
            IrPinMode::Onboard => {
                let _ = Output::new(
                    self.tx_onboard.reborrow(),
                    Level::Low,
                    OutputConfig::default(),
                );
            }
            IrPinMode::Grove4344 => {
                let _ = Output::new(self.grove43.reborrow(), Level::Low, OutputConfig::default());
            }
            IrPinMode::Grove4443 => {
                let _ = Output::new(self.grove44.reborrow(), Level::Low, OutputConfig::default());
            }
        }
        // SAFETY: `tx` was just dropped, returning CH0 blocks 0..4 to Unconfigured.
        (res, unsafe { LedTxChannel::steal() })
    }

    pub async fn capture_raw(&mut self, out: &mut Vec<i32, MAX_IR_TIMINGS>) -> usize {
        out.clear();
        let Some(rx) = self.rx.as_mut() else {
            embassy_time::Timer::after(embassy_time::Duration::from_millis(10)).await;
            return 0;
        };
        let mut raw: [u32; RMT_IR_CODES] = [PulseCode::empty(); RMT_IR_CODES];
        if rx.receive(&mut raw).await.is_err() {
            embassy_time::Timer::after(embassy_time::Duration::from_millis(5)).await;
            return 0;
        }

        for code in raw {
            if code == 0 {
                break;
            }
            Self::push_pulse(out, code.level1(), code.length1());
            if code.length2() == 0 {
                break;
            }
            Self::push_pulse(out, code.level2(), code.length2());
        }
        out.len()
    }

    pub fn decode(timings: &[i32]) -> Option<IrFrame> {
        decode_ir(timings)
    }

    fn push_pulse(out: &mut Vec<i32, MAX_IR_TIMINGS>, level: Level, len_us: u16) {
        push_active_low_pulse(out, matches!(level, Level::Low), len_us);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::ir::protocols::{IrFrame, IrProtocol, decode_ir, encode_ir};

    #[test]
    fn active_low_pulse_polarity_glitch_filter_and_merging() {
        let mut out: Vec<i32, MAX_IR_TIMINGS> = Vec::new();
        // Glitch (<100 us) ignored
        push_active_low_pulse(&mut out, true, 45);
        assert!(out.is_empty());

        // Active-LOW carrier mark (LOW -> +) split across two RMT half-words merges cleanly
        push_active_low_pulse(&mut out, true, 4500);
        push_active_low_pulse(&mut out, true, 4500);
        // Idle space (HIGH -> -)
        push_active_low_pulse(&mut out, false, 4500);
        // Sub-100 us noise during space ignored, subsequent space merges
        push_active_low_pulse(&mut out, true, 60);
        push_active_low_pulse(&mut out, false, 500);
        push_active_low_pulse(&mut out, true, 560);

        assert_eq!(out.as_slice(), &[9000, -5000, 560]);
    }

    #[test]
    fn active_low_capture_decodes_rc5_and_rc6() {
        for frame in [
            IrFrame {
                protocol: IrProtocol::Rc5,
                address: 0x05,
                command: 0x2A,
                repeat: false,
            },
            IrFrame {
                protocol: IrProtocol::Rc6,
                address: 0x80,
                command: 0x0C,
                repeat: false,
            },
        ] {
            let tx_timings = encode_ir(&frame);
            let mut rx_captured: Vec<i32, MAX_IR_TIMINGS> = Vec::new();
            for &dur in &tx_timings {
                // Simulate active-LOW receiver behavior during transmit.
                let gpio_low = dur > 0;
                push_active_low_pulse(&mut rx_captured, gpio_low, dur.unsigned_abs() as u16);
            }
            assert_eq!(decode_ir(&rx_captured), Some(frame));
        }
    }

    #[test]
    fn ir_hw_filter_stays_far_below_min_ir_pulse() {
        let effective_ns =
            crate::sys::bus_logic::rmt_filter_ticks_to_ns(RMT_FILTER_CLK_HZ, IR_HW_FILTER_TICKS);
        assert_eq!(IR_HW_FILTER_TICKS, u8::MAX);
        // 3.187 us << 300 us minimum valid IR pulse width
        assert!(effective_ns > 0 && effective_ns < 300_000);
    }
}
