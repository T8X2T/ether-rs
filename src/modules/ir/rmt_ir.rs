#[cfg(target_arch = "xtensa")]
use super::protocols::{IrFrame, decode_ir};
#[cfg(target_arch = "xtensa")]
use esp_hal::{
    Async,
    gpio::{Level, Output, OutputConfig},
    peripherals::{GPIO1, GPIO2},
    rmt::{
        Channel, ChannelCreator, DynChannelAccess, PulseCode, Rx, RxChannelAsync, RxChannelConfig,
        RxChannelCreator, TxChannelAsync, TxChannelConfig, TxChannelCreator,
    },
};
#[cfg(target_arch = "xtensa")]
use heapless::Vec;

#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const MAX_IR_TIMINGS: usize = 256;
#[cfg(target_arch = "xtensa")]
const RMT_IR_CODES: usize = 96;

#[cfg(target_arch = "xtensa")]
pub struct IrTransceiver {
    tx_pin: GPIO2<'static>,
    rx: Channel<Async, DynChannelAccess<Rx>>,
}

#[cfg(target_arch = "xtensa")]
unsafe impl Send for IrTransceiver {}

#[cfg(target_arch = "xtensa")]
impl IrTransceiver {
    pub fn new(
        mut tx_pin: GPIO2<'static>,
        rx_pin: GPIO1<'static>,
        rx_creator: ChannelCreator<Async, 4>,
    ) -> Self {
        let _ = Output::new(tx_pin.reborrow(), Level::Low, OutputConfig::default());

        // Blocks 4..=5 (memsize = 2 = 96 RX words at 1 MHz = 1 us/tick), disjoint from LED CH0 & RF RX CH6.
        let rx_cfg = RxChannelConfig::default()
            .with_clk_divider(80)
            .with_filter_threshold(100)
            .with_idle_threshold(15_000)
            .with_memsize(2);

        let rx = rx_creator
            .configure_rx(rx_pin, rx_cfg)
            .expect("IR RMT RX config")
            .degrade();

        Self { tx_pin, rx }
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

        let mut tx = match tx_creator.configure_tx(self.tx_pin.reborrow(), tx_cfg) {
            Ok(ch) => ch.degrade(),
            Err(e) => {
                // SAFETY: `configure_tx` failed before claiming CH0; reclaim exclusive creator token.
                return (Err(e), unsafe { ChannelCreator::<Async, 0>::steal() });
            }
        };

        let mut res = Ok(());
        for chunk in timings.chunks(382) {
            let mut codes: Vec<u32, 192> = Vec::new();
            let mut i = 0;
            while i < chunk.len() && codes.len() < 191 {
                let (lvl1, len1) = Self::decode_signed(chunk[i]);
                let (lvl2, len2) = if i + 1 < chunk.len() {
                    Self::decode_signed(chunk[i + 1])
                } else {
                    (Level::Low, 0)
                };
                let _ = codes.push(PulseCode::new(lvl1, len1, lvl2, len2));
                i += 2;
            }
            let _ = codes.push(PulseCode::empty());
            if let Err(e) = tx.transmit(&codes).await {
                res = Err(e);
                break;
            }
        }
        drop(tx);
        // Ensure IR diode stays off when releasing RMT TX back to Ws2812Ring.
        let _ = Output::new(self.tx_pin.reborrow(), Level::Low, OutputConfig::default());
        // SAFETY: `tx` was just dropped, returning CH0 blocks 0..4 to Unconfigured.
        (res, unsafe { ChannelCreator::<Async, 0>::steal() })
    }

    pub async fn capture_raw(&mut self, out: &mut Vec<i32, MAX_IR_TIMINGS>) -> usize {
        out.clear();
        let mut raw: [u32; RMT_IR_CODES] = [PulseCode::empty(); RMT_IR_CODES];
        if self.rx.receive(&mut raw).await.is_err() {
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
        if len_us < 100 {
            return;
        }
        let signed = match level {
            Level::High => len_us as i32,
            Level::Low => -(len_us as i32),
        };
        let _ = out.push(signed);
    }

    fn decode_signed(dur: i32) -> (Level, u16) {
        let lvl = if dur >= 0 { Level::High } else { Level::Low };
        let mag = dur.unsigned_abs().min(0x7FFF) as u16;
        (lvl, mag)
    }
}
