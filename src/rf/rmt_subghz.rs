use esp_hal::{
    Async,
    gpio::{Flex, Level},
    peripherals::GPIO3,
    rmt::{
        Channel, ChannelCreator, DynChannelAccess, PulseCode, Rx, RxChannelAsync, RxChannelConfig,
        RxChannelCreator, Tx, TxChannelAsync, TxChannelConfig, TxChannelCreator,
    },
};
use heapless::Vec;

pub const MAX_PULSE_TIMINGS: usize = 512;
const RMT_RX_CODES: usize = 48;
const GLITCH_THRESHOLD_US: i32 = 100;
const RX_IDLE_THRESHOLD_US: u16 = 12_000;

pub struct RmtSubGhz {
    gdo0_pin: GPIO3<'static>,
    rx: Channel<Async, DynChannelAccess<Rx>>,
    tx: Channel<Async, DynChannelAccess<Tx>>,
}

unsafe impl Send for RmtSubGhz {}

impl RmtSubGhz {
    pub fn new(
        mut gdo0_pin: GPIO3<'static>,
        rx_creator: ChannelCreator<Async, 5>,
        tx_creator: ChannelCreator<Async, 1>,
    ) -> Self {
        let rx_cfg = RxChannelConfig::default()
            .with_clk_divider(80)
            .with_filter_threshold(GLITCH_THRESHOLD_US as u8)
            .with_idle_threshold(RX_IDLE_THRESHOLD_US)
            .with_memsize(1);

        let tx_cfg = TxChannelConfig::default()
            .with_clk_divider(80)
            .with_idle_output(true)
            .with_idle_output_level(Level::Low)
            .with_memsize(1);

        let rx = rx_creator
            .configure_rx(gdo0_pin.reborrow(), rx_cfg)
            .expect("RMT RX config")
            .degrade();

        let tx = tx_creator
            .configure_tx(gdo0_pin.reborrow(), tx_cfg)
            .expect("RMT TX config")
            .degrade();

        let mut flex = Flex::new(gdo0_pin.reborrow());
        flex.set_output_enable(false);
        flex.set_input_enable(true);

        Self { gdo0_pin, rx, tx }
    }

    pub async fn capture_pulses(&mut self, out: &mut Vec<i32, MAX_PULSE_TIMINGS>) -> usize {
        out.clear();

        let mut flex = Flex::new(self.gdo0_pin.reborrow());
        flex.set_output_enable(false);
        flex.set_input_enable(true);

        let mut raw: [u32; RMT_RX_CODES] = [PulseCode::empty(); RMT_RX_CODES];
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

    fn push_pulse(out: &mut Vec<i32, MAX_PULSE_TIMINGS>, level: Level, len_us: u16) {
        let dur = len_us as i32;
        if dur < GLITCH_THRESHOLD_US {
            return;
        }
        let signed = match level {
            Level::High => dur,
            Level::Low => -dur,
        };
        if let Some(last) = out.last_mut() {
            if (*last > 0 && signed > 0) || (*last < 0 && signed < 0) {
                *last = last.saturating_add(signed);
                return;
            }
        }
        let _ = out.push(signed);
    }

    pub async fn transmit_pulses(&mut self, timings: &[i32]) -> Result<(), esp_hal::rmt::Error> {
        let mut flex = Flex::new(self.gdo0_pin.reborrow());
        flex.set_output_enable(true);

        let mut codes: Vec<u32, 256> = Vec::new();
        let mut i = 0;
        while i < timings.len() {
            let (lvl1, len1) = Self::decode_signed(timings[i]);
            let (lvl2, len2) = if i + 1 < timings.len() {
                Self::decode_signed(timings[i + 1])
            } else {
                (Level::Low, 0)
            };
            let _ = codes.push(PulseCode::new(lvl1, len1, lvl2, len2));
            i += 2;
        }
        let _ = codes.push(PulseCode::empty());

        let res = self.tx.transmit(&codes).await;
        flex.set_output_enable(false);
        res
    }

    fn decode_signed(dur: i32) -> (Level, u16) {
        let lvl = if dur >= 0 { Level::High } else { Level::Low };
        let mag = dur.unsigned_abs().min(0x7FFF) as u16;
        (lvl, mag)
    }
}
