//! Capability-reduced ESP32-S3 board with ST7789 display, encoder, Wi-Fi, BLE, and USB.
#![cfg_attr(feature = "board-minimal-esp32s3", allow(dead_code))]

use crate::boards::api::{BoardCapabilities, BoardInfo};

pub const BOARD_NAME: &str = "Minimal ESP32-S3";
pub const BOARD_INFO: BoardInfo = BoardInfo {
    name: BOARD_NAME,
    soc: "ESP32-S3",
};
pub const BOARD_CAPABILITIES: BoardCapabilities = BoardCapabilities::BUILD;

pub const SCREEN_WIDTH: u16 = 240;
pub const SCREEN_HEIGHT: u16 = 135;
pub const STRIP_HEIGHT: u16 = 10;
pub const DISPLAY_X_OFFSET: u16 = 40;
pub const DISPLAY_Y_OFFSET: u16 = 53;
pub const SPI_FREQ_DISPLAY_KHZ: u32 = 40_000;
const SPI_DMA_BUF_SIZE: usize = 2048;

#[cfg(target_arch = "xtensa")]
#[path = "../common/display.rs"]
mod display;

#[cfg(target_arch = "xtensa")]
mod xtensa_impl {
    use super::{*, display};
    use crate::{
        boards::api::{
            BoardResourceContract, DisplaySpec, NoopAudioDisplayMux, SdSpiProfile,
            SpiFrequencyProfile,
        },
        hal::bus::{
            SPI_BUS, SharedI2cBus, SharedI2cDevice, SharedSpiBus, SharedSpiDevice,
            init_spi_freq_cache,
        },
    };
    use embassy_embedded_hal::shared_bus::asynch::spi::SpiDevice;
    use embassy_sync::mutex::Mutex;
    use esp_hal::{
        dma::{DmaRxBuf, DmaTxBuf},
        dma_buffers,
        gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull},
        ledc::{
            LSGlobalClkSource, Ledc, LowSpeed,
            channel::{self as ledc_channel, ChannelIFace as _},
            timer::{self as ledc_timer, TimerIFace as _},
        },
        peripherals::{
            BT, CPU_CTRL, DMA_CH0, GPIO0, GPIO1, GPIO2, GPIO3, GPIO4, GPIO5, GPIO6, GPIO8, GPIO9,
            GPIO10,
            GPIO11, GPIO12, GPIO13, GPIO19, GPIO20, GPIO43, GPIO44, LEDC, LPWR, PSRAM, Peripherals,
            RNG, SENS, SPI2, SW_INTERRUPT, TIMG0, TIMG1, USB0, WIFI,
        },
        rmt::ChannelCreator,
        spi::{
            Mode as SpiMode,
            master::{Config as SpiConfig, Spi},
        },
        time::Rate,
    };
    use static_cell::StaticCell;
    use esp_hal::Async;

    pub type DisplayDevice = display::DisplayDevice<NoopAudioDisplayMux>;
    pub type DisplayDriver = display::St7789<NoopAudioDisplayMux>;
    pub type LedTxChannel = ChannelCreator<Async, 0>;
    pub type IrRxChannel = ChannelCreator<Async, 4>;
    pub type Cc1101RxChannel = ChannelCreator<Async, 6>;
    pub type IrTxPin = GPIO2<'static>;
    pub type IrRxPin = GPIO1<'static>;
    pub type GrovePinA = GPIO43<'static>;
    pub type GrovePinB = GPIO44<'static>;
    pub type RfGdoPin = GPIO3<'static>;
    pub type Nrf24CsPin = GPIO44<'static>;
    pub type Nrf24CePin = GPIO43<'static>;

    pub const PN532_I2C_ADDR: u8 = 0x24;

    pub struct Cc1101Device {
        pub spi: SharedSpiDevice,
        pub spi_bus: &'static SharedSpiBus,
        pub gdo0_pin: RfGdoPin,
        pub gdo2: Input<'static>,
        pub sw1: Output<'static>,
        pub sw0: Output<'static>,
        pub spi_profile: SpiFrequencyProfile,
    }

    pub struct SdCardDevice {
        pub cs: Output<'static>,
        pub spi_bus: &'static SharedSpiBus,
        pub spi_profile: SdSpiProfile,
    }

    pub struct Pn532Device {
        pub i2c: SharedI2cDevice,
        pub i2c_bus: &'static SharedI2cBus,
        pub irq: Input<'static>,
        pub rst: Output<'static>,
    }

    pub struct PowerGaugeConfig {
        pub pmic_i2c_addr: u8,
        pub gauge_i2c_addr: u8,
        pub design_capacity_mah: u16,
    }

    pub struct PowerGaugeDevices {
        pub pmic: SharedI2cDevice,
        pub gauge: SharedI2cDevice,
        pub i2c_bus: &'static SharedI2cBus,
        pub config: PowerGaugeConfig,
    }

    static LEDC_TIMER: StaticCell<ledc_timer::Timer<'static, LowSpeed>> = StaticCell::new();

    pub struct EncoderInputs {
        pub ina: Input<'static>,
        pub inb: Input<'static>,
        pub key: Input<'static>,
        pub back: Input<'static>,
    }

    pub struct UsbOtgResources {
        pub usb0: USB0<'static>,
        pub dp: GPIO20<'static>,
        pub dm: GPIO19<'static>,
    }

    pub struct BoardPeripherals {
        pub display: DisplayDevice,
        pub encoder: EncoderInputs,
        pub usb: UsbOtgResources,
    }

    pub struct BoardResources {
        pub spi2: SPI2<'static>,
        pub dma_ch0: DMA_CH0<'static>,
        pub sck: GPIO12<'static>,
        pub miso: GPIO13<'static>,
        pub mosi: GPIO11<'static>,
        pub tft_cs: GPIO10<'static>,
        pub tft_dc: GPIO9<'static>,
        pub tft_bl: GPIO8<'static>,
        pub ledc: LEDC<'static>,
        pub enc_a: GPIO4<'static>,
        pub enc_b: GPIO5<'static>,
        pub enc_key: GPIO0<'static>,
        pub back_btn: GPIO6<'static>,
        pub usb0: USB0<'static>,
        pub usb_dp: GPIO20<'static>,
        pub usb_dm: GPIO19<'static>,
    }

    pub struct BoardStartup {
        pub board_resources: BoardResources,
        pub timg0: TIMG0<'static>,
        pub timg1: TIMG1<'static>,
        pub rng: RNG<'static>,
        pub sw_interrupt: SW_INTERRUPT<'static>,
        pub wifi: WIFI<'static>,
        pub bt: BT<'static>,
        pub psram: PSRAM<'static>,
        pub lpwr: LPWR<'static>,
        pub sens: SENS<'static>,
        pub cpu_ctrl: CPU_CTRL<'static>,
    }

    pub fn init(peripherals: Peripherals) -> BoardStartup {
        let Peripherals {
            SPI2,
            DMA_CH0,
            GPIO12,
            GPIO13,
            GPIO11,
            GPIO10,
            GPIO9,
            GPIO8,
            LEDC,
            GPIO4,
            GPIO5,
            GPIO0,
            GPIO6,
            USB0,
            GPIO20,
            GPIO19,
            TIMG0,
            TIMG1,
            RNG,
            SW_INTERRUPT,
            WIFI,
            BT,
            PSRAM,
            LPWR,
            SENS,
            CPU_CTRL,
            ..
        } = peripherals;

        BoardStartup {
            board_resources: BoardResources {
                spi2: SPI2,
                dma_ch0: DMA_CH0,
                sck: GPIO12,
                miso: GPIO13,
                mosi: GPIO11,
                tft_cs: GPIO10,
                tft_dc: GPIO9,
                tft_bl: GPIO8,
                ledc: LEDC,
                enc_a: GPIO4,
                enc_b: GPIO5,
                enc_key: GPIO0,
                back_btn: GPIO6,
                usb0: USB0,
                usb_dp: GPIO20,
                usb_dm: GPIO19,
            },
            timg0: TIMG0,
            timg1: TIMG1,
            rng: RNG,
            sw_interrupt: SW_INTERRUPT,
            wifi: WIFI,
            bt: BT,
            psram: PSRAM,
            lpwr: LPWR,
            sens: SENS,
            cpu_ctrl: CPU_CTRL,
        }
    }

    pub async fn initialize_board(res: BoardResources) -> BoardPeripherals {
        let mut ledc = Ledc::new(res.ledc);
        ledc.set_global_slow_clock(LSGlobalClkSource::APBClk);
        let ledc_timer = LEDC_TIMER.init(ledc.timer::<LowSpeed>(ledc_timer::Number::Timer0));
        ledc_timer
            .configure(ledc_timer::config::Config {
                duty: ledc_timer::config::Duty::Duty8Bit,
                clock_source: ledc_timer::LSClockSource::APBClk,
                frequency: Rate::from_khz(1),
            })
            .expect("LEDC timer config");
        let mut backlight = ledc.channel(ledc_channel::Number::Channel0, res.tft_bl);
        backlight
            .configure(ledc_channel::config::Config {
                timer: ledc_timer,
                duty_pct: 0,
                pin_config: ledc_channel::config::PinConfig::PushPull,
            })
            .expect("LEDC backlight channel config");

        let display_cs = Output::new(res.tft_cs, Level::High, OutputConfig::default());
        #[allow(clippy::manual_div_ceil)]
        let (rx_buffer, rx_descriptors, tx_buffer, tx_descriptors) = dma_buffers!(SPI_DMA_BUF_SIZE);
        let dma_rx_buf = DmaRxBuf::new(rx_descriptors, rx_buffer).expect("valid SPI RX DMA buf");
        let dma_tx_buf = DmaTxBuf::new(tx_descriptors, tx_buffer).expect("valid SPI TX DMA buf");
        let spi_bus = Spi::new(
            res.spi2,
            SpiConfig::default()
                .with_frequency(Rate::from_khz(SPI_FREQ_DISPLAY_KHZ))
                .with_mode(SpiMode::_0),
        )
        .expect("SPI2 init")
        .with_sck(res.sck)
        .with_miso(res.miso)
        .with_mosi(res.mosi)
        .with_dma(res.dma_ch0)
        .with_buffers(dma_rx_buf, dma_tx_buf)
        .into_async();
        let spi_bus = SPI_BUS.init(Mutex::new(spi_bus));
        init_spi_freq_cache(SPI_FREQ_DISPLAY_KHZ);

        BoardPeripherals {
            display: DisplayDevice {
                spi: SpiDevice::new(spi_bus, display_cs),
                spi_bus,
                dc: Output::new(res.tft_dc, Level::Low, OutputConfig::default()),
                bl: display::BacklightDriver::new_ledc(backlight),
                spi_profile: SpiFrequencyProfile {
                    khz: SPI_FREQ_DISPLAY_KHZ,
                },
                audio_display_mux: NoopAudioDisplayMux,
            },
            encoder: EncoderInputs {
                ina: Input::new(res.enc_a, InputConfig::default().with_pull(Pull::Up)),
                inb: Input::new(res.enc_b, InputConfig::default().with_pull(Pull::Up)),
                key: Input::new(res.enc_key, InputConfig::default().with_pull(Pull::Up)),
                back: Input::new(res.back_btn, InputConfig::default().with_pull(Pull::Up)),
            },
            usb: UsbOtgResources {
                usb0: res.usb0,
                dp: res.usb_dp,
                dm: res.usb_dm,
            },
        }
    }

    pub struct MinimalDisplaySpec;

    impl DisplaySpec for MinimalDisplaySpec {
        type Color = embedded_graphics_core::pixelcolor::Rgb565;
        type Driver = DisplayDriver;

        const WIDTH: u16 = SCREEN_WIDTH;
        const HEIGHT: u16 = SCREEN_HEIGHT;
        const STRIP_LINES: u16 = STRIP_HEIGHT;
        const PIXEL_BYTES: usize = 2;
        const X_OFFSET: u16 = DISPLAY_X_OFFSET;
        const Y_OFFSET: u16 = DISPLAY_Y_OFFSET;
    }

    pub type ActiveDisplaySpec = MinimalDisplaySpec;

    impl BoardResourceContract for BoardPeripherals {
        type Display = DisplayDevice;
        type Cc1101 = ();
        type SdCard = ();
        type Nfc = ();
        type Power = ();
        type Input = EncoderInputs;
        type Rmt = ();
        type Usb = UsbOtgResources;
        type Audio = ();
        type External = ();
    }
}

#[cfg(target_arch = "xtensa")]
pub use xtensa_impl::*;
