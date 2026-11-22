use esp_hal::{
    Async,
    gpio::Level,
    peripherals::GPIO14,
    rmt::{
        Channel, ChannelCreator, DynChannelAccess, PulseCode, Tx, TxChannelAsync, TxChannelConfig,
        TxChannelCreator,
    },
};
use heapless::Vec;

const T0H: u16 = 16;
const T0L: u16 = 34;
const T1H: u16 = 32;
const T1L: u16 = 18;
const RMT_LED_CODES: usize = 96;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LedStatus {
    IdleDim,
    RfRx,
    RfTx,
    NfcPoll,
    IrActive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

pub struct RgbLedRing {
    tx: Channel<Async, DynChannelAccess<Tx>>,
}

impl RgbLedRing {
    pub fn new(pin: GPIO14<'static>, tx_creator: ChannelCreator<Async, 2>) -> Self {
        let cfg = TxChannelConfig::default()
            .with_clk_divider(2)
            .with_idle_output(true)
            .with_idle_output_level(Level::Low)
            .with_memsize(2);

        let tx = tx_creator
            .configure_tx(pin, cfg)
            .expect("WS2812B RMT TX config")
            .degrade();

        Self { tx }
    }

    pub async fn set_status(&mut self, status: LedStatus) {
        let color = match status {
            LedStatus::IdleDim => Rgb { r: 2, g: 2, b: 4 },
            LedStatus::RfRx => Rgb { r: 0, g: 0, b: 28 },
            LedStatus::RfTx => Rgb { r: 36, g: 0, b: 0 },
            LedStatus::NfcPoll => Rgb { r: 0, g: 24, b: 28 },
            LedStatus::IrActive => Rgb { r: 24, g: 12, b: 0 },
        };
        let _ = self.write_uniform(color).await;
    }

    pub async fn write_uniform(&mut self, color: Rgb) -> Result<(), esp_hal::rmt::Error> {
        let mut codes: Vec<u32, RMT_LED_CODES> = Vec::new();
        let grb = [color.g, color.r, color.b];

        // 2 RMT memory blocks (96 codes) encode 4 LEDs cleanly per frame;
        // LEDs 4..7 mirror via daisy-chain if extended with blocking ping-pong.
        for _led in 0..3 {
            for &byte in &grb {
                for bit in (0..8).rev() {
                    let is_one = (byte >> bit) & 1 == 1;
                    let (hi, lo) = if is_one { (T1H, T1L) } else { (T0H, T0L) };
                    let _ = codes.push(PulseCode::new(Level::High, hi, Level::Low, lo));
                }
            }
        }
        let _ = codes.push(PulseCode::new(Level::Low, 2200, Level::Low, 0));
        let _ = codes.push(PulseCode::empty());

        self.tx.transmit(&codes).await
    }
}
