#[cfg(target_arch = "xtensa")]
use super::protocols::{IrFrame, IrProtocol, decode_ir, encode_ir};
#[cfg(target_arch = "xtensa")]
use esp_hal::{
    Async,
    gpio::Level,
    peripherals::{GPIO1, GPIO2},
    rmt::{
        Channel, ChannelCreator, DynChannelAccess, PulseCode, Rx, RxChannelAsync, RxChannelConfig,
        RxChannelCreator, Tx, TxChannelAsync, TxChannelConfig, TxChannelCreator,
    },
};
#[cfg(target_arch = "xtensa")]
use heapless::Vec;

pub const MAX_IR_TIMINGS: usize = 256;
#[cfg(target_arch = "xtensa")]
const RMT_IR_CODES: usize = 96;
#[cfg(target_arch = "xtensa")]
const CARRIER_HIGH_TICKS: u16 = 702;
#[cfg(target_arch = "xtensa")]
const CARRIER_LOW_TICKS: u16 = 1403;

#[cfg(target_arch = "xtensa")]
pub struct IrTransceiver {
    tx: Channel<Async, DynChannelAccess<Tx>>,
    rx: Channel<Async, DynChannelAccess<Rx>>,
    current_carrier_hz: u32,
}

#[cfg(target_arch = "xtensa")]
unsafe impl Send for IrTransceiver {}

#[cfg(target_arch = "xtensa")]
impl IrTransceiver {
    pub fn new(
        tx_pin: GPIO2<'static>,
        rx_pin: GPIO1<'static>,
        tx_creator: ChannelCreator<Async, 0>,
        rx_creator: ChannelCreator<Async, 4>,
    ) -> Self {
        let tx_cfg = TxChannelConfig::default()
            .with_clk_divider(80)
            .with_idle_output(true)
            .with_idle_output_level(Level::Low)
            .with_carrier_modulation(true)
            .with_carrier_high(CARRIER_HIGH_TICKS)
            .with_carrier_low(CARRIER_LOW_TICKS)
            .with_carrier_level(Level::High)
            .with_memsize(1);

        let rx_cfg = RxChannelConfig::default()
            .with_clk_divider(80)
            .with_filter_threshold(100)
            .with_idle_threshold(15_000)
            .with_memsize(2);

        let tx = tx_creator
            .configure_tx(tx_pin, tx_cfg)
            .expect("IR RMT TX config")
            .degrade();

        let rx = rx_creator
            .configure_rx(rx_pin, rx_cfg)
            .expect("IR RMT RX config")
            .degrade();

        Self {
            tx,
            rx,
            current_carrier_hz: 38_000,
        }
    }

    pub fn set_carrier_hz(&mut self, freq_hz: u32) {
        if self.current_carrier_hz == freq_hz {
            return;
        }
        let total_ticks = 80_000_000u32 / freq_hz.clamp(30_000, 56_000);
        let high = (total_ticks / 3) as u16;
        let low = (total_ticks - high as u32) as u16;
        esp_hal::peripherals::RMT::regs()
            .chcarrier_duty(0)
            .write(|w| unsafe { w.carrier_high().bits(high).carrier_low().bits(low) });
        self.current_carrier_hz = freq_hz;
    }

    pub async fn transmit_raw(
        &mut self,
        freq_hz: u32,
        timings: &[i32],
    ) -> Result<(), esp_hal::rmt::Error> {
        self.set_carrier_hz(freq_hz);
        let mut codes: Vec<u32, 192> = Vec::new();
        let mut i = 0;
        while i < timings.len() {
            let (lvl1, len1) = Self::decode_signed(timings[i]);
            let (lvl2, len2) = if i + 1 < timings.len() {
                Self::decode_signed(timings[i + 1])
            } else {
                (Level::Low, 0)
            };
            if codes.push(PulseCode::new(lvl1, len1, lvl2, len2)).is_err() {
                break;
            }
            i += 2;
        }
        let _ = codes.push(PulseCode::empty());
        self.tx.transmit(&codes).await
    }

    pub async fn transmit_frame(&mut self, frame: &IrFrame) -> Result<(), esp_hal::rmt::Error> {
        let timings = encode_ir(frame);
        self.transmit_raw(frame.protocol.carrier_hz(), &timings)
            .await
    }

    #[allow(dead_code)]
    pub async fn transmit_nec(&mut self, address: u16, command: u8) -> Result<(), esp_hal::rmt::Error> {
        let protocol = if address <= 0xFF {
            IrProtocol::Nec
        } else {
            IrProtocol::NecExt
        };
        self.transmit_frame(&IrFrame {
            protocol,
            address,
            command,
            repeat: false,
        })
        .await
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
