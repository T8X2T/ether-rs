#[cfg(target_arch = "xtensa")]
use super::protocols::{IrFrame, decode_ir};
#[cfg(target_arch = "xtensa")]
use esp_hal::{
    Async,
    gpio::{Level, Output, OutputConfig},
    peripherals::{GPIO1, GPIO2, GPIO43, GPIO44},
    rmt::{
        Channel, ChannelCreator, DynChannelAccess, PulseCode, Rx, RxChannelAsync, RxChannelConfig,
        RxChannelCreator, TxChannelAsync, TxChannelConfig, TxChannelCreator,
    },
};
use heapless::Vec;

/// Selects IR TX/RX GPIO routing between Onboard IR (`TX=GPIO2, RX=GPIO1`) and
/// the T-Embed CC1101 Grove/Header alternate pins (`GPIO43` / `GPIO44`).
/// Note: `GPIO8`/`GPIO18` host the active system I2C0 bus (PMIC/Gauge/PN532) and stay reserved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrPinMode {
    Onboard,
    Grove4344,
    Grove4443,
}

impl IrPinMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Onboard => "Onboard",
            Self::Grove4344 => "Grove43/44",
            Self::Grove4443 => "Grove44/43",
        }
    }

    pub const fn short_pins(self) -> &'static str {
        match self {
            Self::Onboard => "TX2/RX1",
            Self::Grove4344 => "TX43/RX44",
            Self::Grove4443 => "TX44/RX43",
        }
    }

    pub fn from_label(s: &str) -> Option<Self> {
        let t = s.trim();
        if t.eq_ignore_ascii_case("Onboard") {
            Some(Self::Onboard)
        } else if t.eq_ignore_ascii_case("Grove43/44") || t.eq_ignore_ascii_case("Grove") {
            Some(Self::Grove4344)
        } else if t.eq_ignore_ascii_case("Grove44/43") {
            Some(Self::Grove4443)
        } else {
            None
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Onboard => Self::Grove4344,
            Self::Grove4344 => Self::Grove4443,
            Self::Grove4443 => Self::Onboard,
        }
    }
}

pub const MAX_IR_TIMINGS: usize = 256;
const IR_GLITCH_THRESHOLD_US: u16 = 100;
#[cfg(target_arch = "xtensa")]
const RMT_IR_CODES: usize = 96;

/// Encodes one RMT pulse from an active-LOW IR demodulator (`GPIO1`: LOW = carrier mark `+`,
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
    tx_onboard: GPIO2<'static>,
    rx_onboard: GPIO1<'static>,
    grove43: GPIO43<'static>,
    grove44: GPIO44<'static>,
    pin_mode: IrPinMode,
    rx: Option<Channel<Async, DynChannelAccess<Rx>>>,
}

#[cfg(target_arch = "xtensa")]
unsafe impl Send for IrTransceiver {}

#[cfg(target_arch = "xtensa")]
impl IrTransceiver {
    fn rx_config() -> RxChannelConfig {
        // Blocks 4..=5 (memsize = 2 = 96 RX words at 1 MHz = 1 us/tick), disjoint from LED CH0 & RF RX CH6.
        RxChannelConfig::default()
            .with_clk_divider(80)
            .with_filter_threshold(100)
            .with_idle_threshold(15_000)
            .with_memsize(2)
    }

    pub fn new(
        mut tx_onboard: GPIO2<'static>,
        mut rx_onboard: GPIO1<'static>,
        mut grove43: GPIO43<'static>,
        mut grove44: GPIO44<'static>,
        rx_creator: ChannelCreator<Async, 4>,
    ) -> Self {
        // Park onboard IR TX LOW, and park Grove/nRF24 pins safely (GPIO44 HIGH = CS deassert, GPIO43 LOW = CE low).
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

    /// Cleanly re-attaches RMT RX (`CH4`) and TX routing between Onboard (`GPIO2`/`GPIO1`)
    /// and Grove (`GPIO43`/`GPIO44`) without panicking.
    pub fn set_pin_mode(&mut self, mode: IrPinMode) {
        if self.pin_mode == mode && self.rx.is_some() {
            return;
        }
        self.reattach_rx(mode);
    }

    /// Drops and re-attaches RMT RX (`CH4`) on the active pin mode after a cancelled receive.
    pub fn reset_rx(&mut self) {
        self.reattach_rx(self.pin_mode);
    }

    fn reattach_rx(&mut self, mode: IrPinMode) {
        // Drop existing RX channel first so CH4 returns to Unconfigured before re-attaching.
        drop(self.rx.take());

        // Park unused pins safely before attaching new routing.
        let _ = Output::new(self.tx_onboard.reborrow(), Level::Low, OutputConfig::default());
        match mode {
            IrPinMode::Onboard => {
                // Restore T-Embed Plus nRF24 safe idle levels (CS=GPIO44 HIGH, CE=GPIO43 LOW).
                let _ = Output::new(self.grove44.reborrow(), Level::High, OutputConfig::default());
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
        let rx_creator = unsafe { ChannelCreator::<Async, 4>::steal() };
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
            // Fallback cleanly to Onboard if Grove RX attach ever returned an error.
            let fallback = unsafe { ChannelCreator::<Async, 4>::steal() };
            self.rx = fallback
                .configure_rx(self.rx_onboard.reborrow(), cfg)
                .ok()
                .map(|ch| ch.degrade());
            self.pin_mode = IrPinMode::Onboard;
        }
    }

    pub async fn transmit_raw_with_ch0(
        &mut self,
        tx_creator: ChannelCreator<Async, 0>,
        freq_hz: u32,
        timings: &[i32],
    ) -> (Result<(), esp_hal::rmt::Error>, ChannelCreator<Async, 0>) {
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
                return (Err(e), unsafe { ChannelCreator::<Async, 0>::steal() });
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
                let _ = Output::new(self.tx_onboard.reborrow(), Level::Low, OutputConfig::default());
            }
            IrPinMode::Grove4344 => {
                let _ = Output::new(self.grove43.reborrow(), Level::Low, OutputConfig::default());
            }
            IrPinMode::Grove4443 => {
                let _ = Output::new(self.grove44.reborrow(), Level::Low, OutputConfig::default());
            }
        }
        // SAFETY: `tx` was just dropped, returning CH0 blocks 0..4 to Unconfigured.
        (res, unsafe { ChannelCreator::<Async, 0>::steal() })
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
                // Simulate active-LOW receiver: TX carrier mark (+dur) pulls GPIO1 LOW
                let gpio_low = dur > 0;
                push_active_low_pulse(&mut rx_captured, gpio_low, dur.unsigned_abs() as u16);
            }
            assert_eq!(decode_ir(&rx_captured), Some(frame));
        }
    }
}
