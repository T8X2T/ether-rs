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
use heapless::Vec;

pub const MAX_IR_TIMINGS: usize = 256;
#[cfg(target_arch = "xtensa")]
const RMT_IR_CODES: usize = 96;
#[cfg(target_arch = "xtensa")]
const CARRIER_HIGH_TICKS: u16 = 702;
#[cfg(target_arch = "xtensa")]
const CARRIER_LOW_TICKS: u16 = 1403;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NecFrame {
    pub address: u16,
    pub command: u8,
    pub repeat: bool,
}

pub fn encode_nec_timings(address: u16, command: u8) -> Vec<i32, 70> {
    let mut out: Vec<i32, 70> = Vec::new();
    let _ = out.push(9000);
    let _ = out.push(-4500);

    let word: u32 = if address <= 0xFF {
        let a = (address & 0xFF) as u32;
        let a_inv = (!a) & 0xFF;
        let c = command as u32;
        let c_inv = (!c) & 0xFF;
        a | (a_inv << 8) | (c << 16) | (c_inv << 24)
    } else {
        let a = address as u32;
        let c = command as u32;
        let c_inv = (!c) & 0xFF;
        (a & 0xFFFF) | (c << 16) | (c_inv << 24)
    };

    for bit in 0..32 {
        let _ = out.push(562);
        let space = if (word >> bit) & 1 == 1 { -1687 } else { -562 };
        let _ = out.push(space);
    }
    let _ = out.push(562);
    out
}

pub fn decode_nec_timings(timings: &[i32]) -> Option<NecFrame> {
    if timings.len() < 3 {
        return None;
    }
    let hdr_mark = timings[0].abs();
    let hdr_space = timings[1].abs();
    if !(8000..=10_000).contains(&hdr_mark) {
        return None;
    }
    if (1800..=2700).contains(&hdr_space) {
        return Some(NecFrame {
            address: 0,
            command: 0,
            repeat: true,
        });
    }
    if !(3800..=5200).contains(&hdr_space) || timings.len() < 67 {
        return None;
    }

    let mut word: u32 = 0;
    for bit in 0..32 {
        let mark = timings[2 + bit * 2].abs();
        let space = timings[3 + bit * 2].abs();
        if !(350..=800).contains(&mark) {
            return None;
        }
        if (1300..=2000).contains(&space) {
            word |= 1 << bit;
        } else if !(350..=800).contains(&space) {
            return None;
        }
    }

    let b0 = (word & 0xFF) as u8;
    let b1 = ((word >> 8) & 0xFF) as u8;
    let b2 = ((word >> 16) & 0xFF) as u8;
    let b3 = ((word >> 24) & 0xFF) as u8;

    if b2 ^ b3 != 0xFF {
        return None;
    }
    let address = if b0 ^ b1 == 0xFF {
        b0 as u16
    } else {
        (b0 as u16) | ((b1 as u16) << 8)
    };

    Some(NecFrame {
        address,
        command: b2,
        repeat: false,
    })
}

#[cfg(target_arch = "xtensa")]
pub struct IrTransceiver {
    tx: Channel<Async, DynChannelAccess<Tx>>,
    rx: Channel<Async, DynChannelAccess<Rx>>,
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

        Self { tx, rx }
    }

    pub async fn transmit_raw(&mut self, timings: &[i32]) -> Result<(), esp_hal::rmt::Error> {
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

    pub async fn transmit_nec(&mut self, address: u16, command: u8) -> Result<(), esp_hal::rmt::Error> {
        let timings = encode_nec_timings(address, command);
        self.transmit_raw(&timings).await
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

    pub fn decode_nec(timings: &[i32]) -> Option<NecFrame> {
        decode_nec_timings(timings)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nec_standard_and_extended_roundtrip() {
        let std_timings = encode_nec_timings(0x0004, 0x08);
        assert_eq!(
            decode_nec_timings(&std_timings),
            Some(NecFrame {
                address: 0x0004,
                command: 0x08,
                repeat: false
            })
        );

        let ext_timings = encode_nec_timings(0x1234, 0xAB);
        assert_eq!(
            decode_nec_timings(&ext_timings),
            Some(NecFrame {
                address: 0x1234,
                command: 0xAB,
                repeat: false
            })
        );
    }

    #[test]
    fn nec_repeat_and_invalid_frame() {
        let repeat_timings = [9000, -2250, 562];
        assert_eq!(
            decode_nec_timings(&repeat_timings),
            Some(NecFrame {
                address: 0,
                command: 0,
                repeat: true
            })
        );

        assert_eq!(decode_nec_timings(&[1000, -1000, 500]), None);
    }
}
