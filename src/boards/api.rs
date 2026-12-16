use embedded_graphics_core::pixelcolor::PixelColor;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoardInfo {
    pub name: &'static str,
    pub soc: &'static str,
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoardCapabilities {
    pub cc1101: bool,
    pub pn532: bool,
    pub ir: bool,
    pub sd: bool,
    pub audio: bool,
    pub led: bool,
    pub battery_gauge: bool,
    pub nrf24: bool,
    pub gps: bool,
    pub usb: bool,
    pub wifi: bool,
    pub ble: bool,
    pub power_hold: bool,
    pub grove_sensors: bool,
}

impl BoardCapabilities {
    #[allow(dead_code)]
    pub const BUILD: Self = Self {
        cc1101: cfg!(feature = "has-cc1101"),
        pn532: cfg!(feature = "has-pn532"),
        ir: cfg!(feature = "has-ir"),
        sd: cfg!(feature = "has-sd"),
        audio: cfg!(feature = "has-audio"),
        led: cfg!(feature = "has-led"),
        battery_gauge: cfg!(feature = "has-battery-gauge"),
        nrf24: cfg!(feature = "has-nrf24"),
        gps: cfg!(feature = "has-gps"),
        usb: cfg!(feature = "has-usb"),
        wifi: cfg!(feature = "has-wifi"),
        ble: cfg!(feature = "has-ble"),
        power_hold: cfg!(feature = "has-power-hold"),
        grove_sensors: cfg!(feature = "has-grove-sensors"),
    };
}

#[allow(dead_code)]
pub trait DisplaySpec {
    type Color: PixelColor;
    type Driver;

    const WIDTH: u16;
    const HEIGHT: u16;
    const STRIP_LINES: u16;
    const PIXEL_BYTES: usize;
    const X_OFFSET: u16;
    const Y_OFFSET: u16;
}

pub const fn strip_buffer_bytes<S: DisplaySpec>() -> usize {
    S::WIDTH as usize * S::STRIP_LINES as usize * S::PIXEL_BYTES
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpiFrequencyProfile {
    pub khz: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SdSpiProfile {
    pub init_khz: u32,
    pub data_khz: u32,
}

pub trait AudioDisplayMuxContract: Copy {
    type Guard<'a>
    where
        Self: 'a;

    async fn lock(&self) -> Self::Guard<'_>;
    fn speaker_active(&self) -> bool;
    fn set_speaker_active(&self, active: bool);
    fn notify_display_reinit(&self);
    async fn wait_display_reinit(&self);
    fn display_reinit_pending(&self) -> bool;
    fn clear_display_reinit(&self);
}

#[allow(dead_code)]
#[derive(Clone, Copy)]
pub struct NoopAudioDisplayMux;

#[allow(dead_code)]
impl AudioDisplayMuxContract for NoopAudioDisplayMux {
    type Guard<'a> = ();

    async fn lock(&self) {}

    fn speaker_active(&self) -> bool {
        false
    }

    fn set_speaker_active(&self, _active: bool) {}

    fn notify_display_reinit(&self) {}

    async fn wait_display_reinit(&self) {
        core::future::pending().await
    }

    fn display_reinit_pending(&self) -> bool {
        false
    }

    fn clear_display_reinit(&self) {}
}

#[allow(dead_code)]
pub trait BoardResourceContract {
    type Display;
    type Cc1101;
    type SdCard;
    type Nfc;
    type Power;
    type Input;
    type Rmt;
    type Usb;
    type Audio;
    type External;
}
