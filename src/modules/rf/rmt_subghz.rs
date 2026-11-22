#[cfg(target_arch = "xtensa")]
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
const GLITCH_THRESHOLD_US: i32 = 100;
#[cfg(target_arch = "xtensa")]
const RMT_RX_CODES: usize = 96;
#[cfg(target_arch = "xtensa")]
const RX_IDLE_THRESHOLD_US: u16 = 12_000;

pub fn pack_pulse_code(lvl1_high: bool, len1: u16, lvl2_high: bool, len2: u16) -> u32 {
    let p1 = ((lvl1_high as u32) << 15) | (len1 as u32 & 0x7FFF);
    let p2 = ((lvl2_high as u32) << 15) | (len2 as u32 & 0x7FFF);
    p1 | (p2 << 16)
}

pub fn decode_signed_duration(dur: i32) -> (bool, u16) {
    (dur >= 0, dur.unsigned_abs().min(0x7FFF) as u16)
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

pub fn encode_rmt_frames(timings: &[i32]) -> Vec<u32, 256> {
    let mut codes: Vec<u32, 256> = Vec::new();
    let mut i = 0;
    while i < timings.len() {
        let (lvl1, len1) = decode_signed_duration(timings[i]);
        let (lvl2, len2) = if i + 1 < timings.len() {
            decode_signed_duration(timings[i + 1])
        } else {
            (false, 0)
        };
        let _ = codes.push(pack_pulse_code(lvl1, len1, lvl2, len2));
        i += 2;
    }
    let _ = codes.push(0);
    codes
}

#[cfg(target_arch = "xtensa")]
pub struct RmtSubGhz {
    gdo0_pin: GPIO3<'static>,
    rx: Channel<Async, DynChannelAccess<Rx>>,
    tx: Channel<Async, DynChannelAccess<Tx>>,
}

#[cfg(target_arch = "xtensa")]
unsafe impl Send for RmtSubGhz {}

#[cfg(target_arch = "xtensa")]
impl RmtSubGhz {
    pub fn new(
        mut gdo0_pin: GPIO3<'static>,
        rx_creator: ChannelCreator<Async, 6>,
        tx_creator: ChannelCreator<Async, 1>,
    ) -> Self {
        let rx_cfg = RxChannelConfig::default()
            .with_clk_divider(80)
            .with_filter_threshold(GLITCH_THRESHOLD_US as u8)
            .with_idle_threshold(RX_IDLE_THRESHOLD_US)
            .with_memsize(2);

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

        decode_rmt_frames(&raw, out)
    }

    pub async fn transmit_pulses(&mut self, timings: &[i32]) -> Result<(), esp_hal::rmt::Error> {
        let mut flex = Flex::new(self.gdo0_pin.reborrow());
        flex.set_output_enable(true);

        let codes = encode_rmt_frames(timings);
        let res = self.tx.transmit(&codes).await;
        flex.set_output_enable(false);
        res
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
}
