#[cfg(target_arch = "xtensa")]
use crate::{
    boards::api::{AudioDisplayMuxContract, SpiFrequencyProfile},
    hal::{
        bus::{SPI_TRANSACTION_GATE, SharedSpiBus, SharedSpiDevice, set_spi_freq_khz},
        display::{DisplayBrightness, DisplayPort, ScreenRotation, StripCanvas},
    },
};
#[cfg(all(target_arch = "xtensa", feature = "board-t-embed-cc1101"))]
use crate::hal::display::{
    AW9364_DIM_LEVEL, AW9364_MAX_LEVEL, AW9364_MIN_LEVEL, AW9364_PULSE_HIGH_US,
    AW9364_PULSE_LOW_US, AW9364_SHUTDOWN_US, AW9364_START_US, aw9364_pulses_for_level,
};
#[cfg(all(target_arch = "xtensa", feature = "board-t-embed-cc1101"))]
use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, RawMutex as _};
#[cfg(target_arch = "xtensa")]
use embassy_time::{Duration, Timer};
#[cfg(target_arch = "xtensa")]
use embedded_graphics_core::{
    Pixel,
    draw_target::DrawTarget,
    geometry::{OriginDimensions, Size},
    pixelcolor::Rgb565,
};
#[cfg(target_arch = "xtensa")]
use embedded_hal_async::spi::SpiDevice;
#[cfg(target_arch = "xtensa")]
use esp_hal::gpio::Output;
#[cfg(all(target_arch = "xtensa", not(feature = "board-t-embed-cc1101")))]
use esp_hal::ledc::{
    LowSpeed,
    channel::{self as ledc_channel, ChannelHW as _},
};

#[cfg(target_arch = "xtensa")]
use crate::boards::board::{
    DISPLAY_X_OFFSET as X_OFFSET, DISPLAY_Y_OFFSET as Y_OFFSET, SCREEN_HEIGHT, SCREEN_WIDTH,
    STRIP_HEIGHT,
};

#[cfg(all(target_arch = "xtensa", not(feature = "board-t-embed-cc1101")))]
const IDLE_DIM_DUTY_8BIT: u32 = 18;

#[cfg(all(target_arch = "xtensa", feature = "board-t-embed-cc1101"))]
pub struct BacklightDriver {
    pin: Output<'static>,
    /// Cached AW9364 current level (`0` = off, `1..=16` = active).
    current_level: u8,
}

#[cfg(all(target_arch = "xtensa", feature = "board-t-embed-cc1101"))]
impl BacklightDriver {
    pub fn new_aw9364(mut pin: Output<'static>) -> Self {
        pin.set_low();
        Self {
            pin,
            current_level: 0,
        }
    }

    /// Programs the AW9364 1-wire LED driver to `level` (`1..=16`, where `16` = 100% full current).
    /// Resets via `>= 3 ms` LOW before pulsing so the selected current level is always deterministic.
    pub fn set_level(&mut self, level: u8) {
        let target = level.clamp(AW9364_MIN_LEVEL, AW9364_MAX_LEVEL);
        if self.current_level == target {
            return;
        }
        let delay = esp_hal::delay::Delay::new();
        self.pin.set_low();
        delay.delay_micros(AW9364_SHUTDOWN_US);

        let pulses = aw9364_pulses_for_level(target);
        // Mask interrupts only for the short (< 100 us) start + pulse burst so no ISR can stretch
        // a 2 us LOW pulse past AW9364's 500 us shutdown threshold.
        CriticalSectionRawMutex::new().lock(|| {
            self.pin.set_high();
            delay.delay_micros(AW9364_START_US);
            for _ in 0..pulses {
                self.pin.set_low();
                delay.delay_micros(AW9364_PULSE_LOW_US);
                self.pin.set_high();
                delay.delay_micros(AW9364_PULSE_HIGH_US);
            }
        });
        self.current_level = target;
    }

    pub fn set_brightness(&mut self, level: DisplayBrightness) {
        self.set_level(level.aw9364_level());
    }

    pub fn set_dim(&mut self) {
        self.set_level(AW9364_DIM_LEVEL);
    }

    pub fn set_off(&mut self) {
        self.pin.set_low();
        if self.current_level != 0 {
            esp_hal::delay::Delay::new().delay_micros(AW9364_SHUTDOWN_US);
            self.current_level = 0;
        }
    }

    /// Unconditionally holds `IO21` LOW for `>= 3.5 ms` to guarantee AW9364 hardware shutdown
    /// even when `current_level` starts at `0` after a soft reset.
    pub fn force_off(&mut self) {
        self.pin.set_low();
        esp_hal::delay::Delay::new().delay_micros(AW9364_SHUTDOWN_US);
        self.current_level = 0;
    }
}

#[cfg(all(target_arch = "xtensa", not(feature = "board-t-embed-cc1101")))]
pub struct BacklightDriver {
    channel: ledc_channel::Channel<'static, LowSpeed>,
}

#[cfg(all(target_arch = "xtensa", not(feature = "board-t-embed-cc1101")))]
impl BacklightDriver {
    pub fn new_ledc(channel: ledc_channel::Channel<'static, LowSpeed>) -> Self {
        Self { channel }
    }

    pub fn set_brightness(&mut self, level: DisplayBrightness) {
        self.channel.set_duty_hw(level.gamma_duty_8bit());
    }

    pub fn set_dim(&mut self) {
        self.channel.set_duty_hw(IDLE_DIM_DUTY_8BIT);
    }

    pub fn set_off(&mut self) {
        self.channel.set_duty_hw(0);
    }

    pub fn force_off(&mut self) {
        self.channel.set_duty_hw(0);
    }
}

#[cfg(target_arch = "xtensa")]
mod cmd {
    pub const SWRESET: u8 = 0x01;
    pub const SLPIN: u8 = 0x10;
    pub const SLPOUT: u8 = 0x11;
    pub const NORON: u8 = 0x13;
    pub const INVON: u8 = 0x21;
    pub const DISPOFF: u8 = 0x28;
    pub const DISPON: u8 = 0x29;
    pub const CASET: u8 = 0x2A;
    pub const RASET: u8 = 0x2B;
    pub const RAMWR: u8 = 0x2C;
    pub const MADCTL: u8 = 0x36;
    pub const COLMOD: u8 = 0x3A;
}

#[cfg(target_arch = "xtensa")]
pub struct DisplayDevice<M: AudioDisplayMuxContract> {
    pub spi: SharedSpiDevice,
    pub spi_bus: &'static SharedSpiBus,
    pub dc: Output<'static>,
    pub bl: BacklightDriver,
    pub spi_profile: SpiFrequencyProfile,
    pub audio_display_mux: M,
}

#[cfg(target_arch = "xtensa")]
pub struct St7789<M: AudioDisplayMuxContract> {
    spi: SharedSpiDevice,
    spi_bus: &'static SharedSpiBus,
    dc: Output<'static>,
    bl: BacklightDriver,
    canvas: StripCanvas,
    spi_profile: SpiFrequencyProfile,
    audio_mux: M,
}

#[cfg(target_arch = "xtensa")]
impl<M: AudioDisplayMuxContract> St7789<M> {
    pub fn new(dev: DisplayDevice<M>, strip_buf: &'static mut [u8]) -> Self {
        Self {
            spi: dev.spi,
            spi_bus: dev.spi_bus,
            dc: dev.dc,
            bl: dev.bl,
            canvas: StripCanvas::new(strip_buf),
            spi_profile: dev.spi_profile,
            audio_mux: dev.audio_display_mux,
        }
    }

    #[inline(never)]
    pub async fn set_rotation(&mut self, rotation: ScreenRotation) {
        let _gate = SPI_TRANSACTION_GATE.lock().await;
        if set_spi_freq_khz(self.spi_bus, self.spi_profile.khz)
            .await
            .is_err()
        {
            return;
        }
        let _ = self
            .write_cmd_data_locked(cmd::MADCTL, &[rotation_madctl(rotation)])
            .await;
    }

    pub fn set_brightness(&mut self, level: DisplayBrightness) {
        self.bl.set_brightness(level);
    }

    pub fn set_backlight_dim(&mut self) {
        self.bl.set_dim();
    }

    pub fn set_backlight_off(&mut self) {
        self.bl.set_off();
    }

    #[inline(never)]
    pub async fn init(&mut self) {
        self.bl.force_off();
        let _ = self.write_cmd(cmd::SWRESET).await;
        Timer::after(Duration::from_millis(150)).await;

        let _ = self.write_cmd(cmd::SLPOUT).await;
        Timer::after(Duration::from_millis(120)).await;

        {
            let _gate = SPI_TRANSACTION_GATE.lock().await;
            if set_spi_freq_khz(self.spi_bus, self.spi_profile.khz)
                .await
                .is_ok()
            {
                let _ = self.write_cmd_locked(cmd::NORON).await;
                let _ = self.write_cmd_data_locked(cmd::MADCTL, &[0xA0]).await;
                let _ = self.write_cmd_data_locked(cmd::COLMOD, &[0x55]).await;
            }
        }
        Timer::after(Duration::from_millis(10)).await;

        {
            let _gate = SPI_TRANSACTION_GATE.lock().await;
            if set_spi_freq_khz(self.spi_bus, self.spi_profile.khz)
                .await
                .is_ok()
            {
                let _ = self.write_cmd_locked(cmd::INVON).await;
                let _ = self
                    .set_window_locked(0, 0, SCREEN_WIDTH - 1, SCREEN_HEIGHT - 1)
                    .await;
            }
        }
        Timer::after(Duration::from_millis(120)).await;

        let _ = self.write_cmd(cmd::DISPON).await;
        Timer::after(Duration::from_millis(120)).await;
    }

    /// Re-initializes ST7789 registers and orientation after shared audio/display pin use.
    #[inline(never)]
    pub async fn reinit_after_audio(
        &mut self,
        rotation: ScreenRotation,
        brightness: DisplayBrightness,
    ) {
        let _ = self.write_cmd(cmd::SWRESET).await;
        Timer::after(Duration::from_millis(120)).await;

        let _ = self.write_cmd(cmd::SLPOUT).await;
        Timer::after(Duration::from_millis(120)).await;

        {
            let _gate = SPI_TRANSACTION_GATE.lock().await;
            if set_spi_freq_khz(self.spi_bus, self.spi_profile.khz)
                .await
                .is_ok()
            {
                let _ = self.write_cmd_locked(cmd::NORON).await;
                let _ = self
                    .write_cmd_data_locked(cmd::MADCTL, &[rotation_madctl(rotation)])
                    .await;
                let _ = self.write_cmd_data_locked(cmd::COLMOD, &[0x55]).await;
            }
        }
        Timer::after(Duration::from_millis(10)).await;

        {
            let _gate = SPI_TRANSACTION_GATE.lock().await;
            if set_spi_freq_khz(self.spi_bus, self.spi_profile.khz)
                .await
                .is_ok()
            {
                let _ = self.write_cmd_locked(cmd::INVON).await;
                let _ = self
                    .set_window_locked(0, 0, SCREEN_WIDTH - 1, SCREEN_HEIGHT - 1)
                    .await;
            }
        }
        Timer::after(Duration::from_millis(60)).await;

        let _ = self.write_cmd(cmd::DISPON).await;
        Timer::after(Duration::from_millis(60)).await;
        self.set_brightness(brightness);
    }

    pub async fn sleep(&mut self) {
        self.bl.force_off();
        let _ = self.write_cmd(cmd::DISPOFF).await;
        let _ = self.write_cmd(cmd::SLPIN).await;
        Timer::after(Duration::from_millis(120)).await;
    }

    pub fn begin_strip(&mut self, y_start: u16, bg: Rgb565) {
        self.canvas.begin_strip(y_start, bg);
    }

    #[inline(never)]
    pub async fn flush_strip(&mut self) -> Result<(), ()> {
        let y0 = self.canvas.y().min(SCREEN_HEIGHT.saturating_sub(1));
        let rows = STRIP_HEIGHT.min(SCREEN_HEIGHT.saturating_sub(y0));
        if rows == 0 {
            return Ok(());
        }

        let _gate = SPI_TRANSACTION_GATE.lock().await;
        if self.audio_mux.speaker_active() {
            return Err(());
        }
        set_spi_freq_khz(self.spi_bus, self.spi_profile.khz)
            .await
            .map_err(|_| ())?;
        self.set_window_locked(0, y0, SCREEN_WIDTH - 1, y0 + rows - 1)
            .await?;

        let byte_len = SCREEN_WIDTH as usize * rows as usize * 2;
        self.write_cmd_locked(cmd::RAMWR).await?;
        self.dc.set_high();
        self.spi
            .write(&self.canvas.bytes()[..byte_len])
            .await
            .map_err(|_| ())
    }

    async fn set_window_locked(&mut self, x0: u16, y0: u16, x1: u16, y1: u16) -> Result<(), ()> {
        let cx0 = X_OFFSET + x0;
        let cx1 = X_OFFSET + x1;
        let ry0 = Y_OFFSET + y0;
        let ry1 = Y_OFFSET + y1;

        self.write_cmd_data_locked(
            cmd::CASET,
            &[
                (cx0 >> 8) as u8,
                (cx0 & 0xFF) as u8,
                (cx1 >> 8) as u8,
                (cx1 & 0xFF) as u8,
            ],
        )
        .await?;
        self.write_cmd_data_locked(
            cmd::RASET,
            &[
                (ry0 >> 8) as u8,
                (ry0 & 0xFF) as u8,
                (ry1 >> 8) as u8,
                (ry1 & 0xFF) as u8,
            ],
        )
        .await
    }

    async fn write_cmd(&mut self, c: u8) -> Result<(), ()> {
        let _gate = SPI_TRANSACTION_GATE.lock().await;
        if self.audio_mux.speaker_active() {
            return Err(());
        }
        set_spi_freq_khz(self.spi_bus, self.spi_profile.khz)
            .await
            .map_err(|_| ())?;
        self.write_cmd_locked(c).await
    }

    async fn write_cmd_locked(&mut self, c: u8) -> Result<(), ()> {
        self.dc.set_low();
        self.spi.write(&[c]).await.map_err(|_| ())
    }

    async fn write_cmd_data_locked(&mut self, c: u8, data: &[u8]) -> Result<(), ()> {
        self.dc.set_low();
        self.spi.write(&[c]).await.map_err(|_| ())?;
        if !data.is_empty() {
            self.dc.set_high();
            self.spi.write(data).await.map_err(|_| ())?;
        }
        Ok(())
    }
}

#[cfg(target_arch = "xtensa")]
impl<M: AudioDisplayMuxContract> OriginDimensions for St7789<M> {
    fn size(&self) -> Size {
        Size::new(SCREEN_WIDTH as u32, SCREEN_HEIGHT as u32)
    }
}

#[cfg(target_arch = "xtensa")]
impl<M: AudioDisplayMuxContract> DrawTarget for St7789<M> {
    type Color = Rgb565;
    type Error = core::convert::Infallible;

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Pixel<Self::Color>>,
    {
        self.canvas.draw_iter(pixels)
    }

    fn fill_solid(
        &mut self,
        area: &embedded_graphics_core::primitives::Rectangle,
        color: Self::Color,
    ) -> Result<(), Self::Error> {
        self.canvas.fill_solid(area, color)
    }
}

#[cfg(target_arch = "xtensa")]
fn rotation_madctl(rotation: ScreenRotation) -> u8 {
    match rotation {
        ScreenRotation::Deg0 => 0xA0,
        ScreenRotation::Deg180 => 0x60,
    }
}

#[cfg(target_arch = "xtensa")]
impl<M: AudioDisplayMuxContract> DisplayPort for St7789<M> {
    type AudioMux = M;

    fn begin_strip(&mut self, y: u16, bg: Rgb565) {
        St7789::begin_strip(self, y, bg);
    }

    async fn flush_strip(&mut self) -> Result<(), ()> {
        St7789::flush_strip(self).await
    }

    #[inline(never)]
    async fn init(&mut self) {
        St7789::init(self).await;
    }

    async fn set_rotation(&mut self, rotation: ScreenRotation) {
        St7789::set_rotation(self, rotation).await;
    }

    fn set_brightness(&mut self, brightness: DisplayBrightness) {
        St7789::set_brightness(self, brightness);
    }

    fn set_backlight_dim(&mut self) {
        St7789::set_backlight_dim(self);
    }

    fn set_backlight_off(&mut self) {
        St7789::set_backlight_off(self);
    }

    async fn sleep(&mut self) {
        St7789::sleep(self).await;
    }

    async fn reinit_after_audio(
        &mut self,
        rotation: ScreenRotation,
        brightness: DisplayBrightness,
    ) {
        St7789::reinit_after_audio(self, rotation, brightness).await;
    }

    fn audio_mux(&self) -> &Self::AudioMux {
        &self.audio_mux
    }
}
