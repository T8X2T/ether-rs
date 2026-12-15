//! Board definition for the LilyGO T-Embed CC1101 (ESP32-S3).

#[allow(dead_code)]
pub const BOARD_NAME: &str = "LilyGO T-Embed CC1101";

#[allow(dead_code)]
pub const HAS_CC1101: bool = true;
#[allow(dead_code)]
pub const HAS_PN532: bool = true;
#[allow(dead_code)]
pub const HAS_PMIC: bool = true;
#[allow(dead_code)]
pub const HAS_FUEL_GAUGE: bool = true;
#[allow(dead_code)]
pub const HAS_RGB_RING: bool = true;
#[allow(dead_code)]
pub const HAS_IR: bool = true;
#[allow(dead_code)]
pub const HAS_SD: bool = true;
#[allow(dead_code)]
pub const HAS_USB_OTG: bool = true;
#[allow(dead_code)]
pub const HAS_AUDIO: bool = true;

#[allow(dead_code)]
pub const SCREEN_WIDTH: u16 = 320;
#[allow(dead_code)]
pub const SCREEN_HEIGHT: u16 = 170;
#[allow(dead_code)]
pub const STRIP_HEIGHT: u16 = 10;
#[allow(dead_code)]
pub const DISPLAY_X_OFFSET: u16 = 0;
#[allow(dead_code)]
pub const DISPLAY_Y_OFFSET: u16 = 35;

#[allow(dead_code)]
pub const LED_COUNT: usize = 8;
#[allow(dead_code)]
pub const BATTERY_DESIGN_CAPACITY_MAH: u16 = 1300;

#[allow(dead_code)]
pub const PN532_I2C_ADDR: u8 = 0x24;
#[allow(dead_code)]
pub const BQ25896_I2C_ADDR: u8 = 0x6B;
#[allow(dead_code)]
pub const BQ27220_I2C_ADDR: u8 = 0x55;

#[allow(dead_code)]
pub const SPI_DMA_BUF_SIZE: usize = 2048;
#[allow(dead_code)]
pub const SPI_FREQ_DISPLAY_KHZ: u32 = 40_000;
#[allow(dead_code)]
pub const SPI_FREQ_SD_INIT_KHZ: u32 = 400;
#[allow(dead_code)]
pub const SPI_FREQ_SD_DATA_KHZ: u32 = 16_000;
#[allow(dead_code)]
pub const SPI_FREQ_CC1101_KHZ: u32 = 4_000;

#[cfg(target_arch = "xtensa")]
mod xtensa_impl {
    use super::*;
    use crate::hal::board::{
        I2C_BUS, RecoverableI2c, SPI_BUS, SharedI2cBus, SharedI2cDevice, SharedSpiBus, SharedSpiDevice,
        default_i2c_config, init_spi_freq_cache, recover_i2c_bus,
    };
    use embassy_embedded_hal::shared_bus::asynch::{i2c::I2cDevice, spi::SpiDevice};
    use embassy_sync::mutex::Mutex;
    use embassy_time::Timer;
    use esp_hal::{
        Async,
        dma::{DmaRxBuf, DmaTxBuf},
        dma_buffers,
        gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull},
        i2c::master::I2c,
        ledc::{
            LSGlobalClkSource, Ledc, LowSpeed,
            channel::{self as ledc_channel, ChannelIFace as _},
            timer::{self as ledc_timer, TimerIFace as _},
        },
        peripherals::{
            DMA_CH0, DMA_CH1, GPIO0, GPIO1, GPIO2, GPIO3, GPIO4, GPIO5, GPIO6, GPIO7, GPIO8, GPIO9,
            GPIO10, GPIO11, GPIO12, GPIO13, GPIO14, GPIO15, GPIO16, GPIO17, GPIO18, GPIO19, GPIO20,
            GPIO21, GPIO38, GPIO39, GPIO40, GPIO41, GPIO42, GPIO43, GPIO44, GPIO45, GPIO46, GPIO47,
            GPIO48, I2C0, I2S0, LEDC, RMT, SPI2, UART1, USB0,
        },
        rmt::{ChannelCreator, Rmt},
        spi::{
            Mode as SpiMode,
            master::{Config as SpiConfig, Spi},
        },
        time::Rate,
    };
    use static_cell::StaticCell;

    static LEDC_TIMER: StaticCell<ledc_timer::Timer<'static, LowSpeed>> = StaticCell::new();

    pub struct DisplayDevice {
        pub spi: SharedSpiDevice,
        pub spi_bus: &'static SharedSpiBus,
        pub dc: Output<'static>,
        pub bl: ledc_channel::Channel<'static, LowSpeed>,
    }

    pub struct Cc1101Device {
        pub spi: SharedSpiDevice,
        pub spi_bus: &'static SharedSpiBus,
        pub gdo0_pin: GPIO3<'static>,
        pub gdo2: Input<'static>,
        pub sw1: Output<'static>,
        pub sw0: Output<'static>,
    }

    pub struct SdCardDevice {
        pub spi: SharedSpiDevice,
        pub spi_bus: &'static SharedSpiBus,
    }

    pub struct Pn532Device {
        pub i2c: SharedI2cDevice,
        pub i2c_bus: &'static SharedI2cBus,
        pub irq: Input<'static>,
        pub rst: Output<'static>,
    }

    pub struct PowerGaugeDevices {
        pub pmic: SharedI2cDevice,
        pub gauge: SharedI2cDevice,
        pub i2c_bus: &'static SharedI2cBus,
    }

    /// Placeholder kept for board compatibility; `GPIO43`/`GPIO44` are now owned by `IrTransceiver`
    /// and parked at `GPIO44=HIGH / GPIO43=LOW` whenever `IrPinMode::Onboard` is selected.
    pub struct AuxPins;

    pub struct EncoderInputs {
        pub ina: Input<'static>,
        pub inb: Input<'static>,
        pub key: Input<'static>,
        pub back: Input<'static>,
    }

    pub struct RmtChannels {
        pub rgb_led_tx: ChannelCreator<Async, 0>,
        pub ir_rx: ChannelCreator<Async, 4>,
        pub cc1101_rx: ChannelCreator<Async, 6>,
        pub ir_tx_pin: GPIO2<'static>,
        pub ir_rx_pin: GPIO1<'static>,
        pub ir_grove43_pin: GPIO43<'static>,
        pub ir_grove44_pin: GPIO44<'static>,
        pub rgb_led_pin: GPIO14<'static>,
    }

    pub struct PowerHold {
        pub power_on: Output<'static>,
    }

    impl PowerHold {
        pub fn latch_on(&mut self) {
            self.power_on.set_high();
        }

        pub fn power_off(&mut self) {
            self.power_on.set_low();
        }
    }

    pub struct UsbOtgResources {
        pub usb0: USB0<'static>,
        pub dp: GPIO20<'static>,
        pub dm: GPIO19<'static>,
    }

    pub struct AudioResources {
        pub i2s0: I2S0<'static>,
        pub dma_ch1: DMA_CH1<'static>,
        pub bclk: GPIO46<'static>,
        /// Shared between ST7789 `TFT_RST` (active-LOW) and I2S Speaker `WS` (`LRCK`).
        pub ws_tft_rst: GPIO40<'static>,
        pub dout: GPIO7<'static>,
        /// Shared between I2S Speaker `MCLK` and PDM Mic `CLK`.
        pub mclk_mic_clk: GPIO39<'static>,
        pub mic_data: GPIO42<'static>,
    }

    pub struct ExtDevices {
        pub spi_bus: &'static SharedSpiBus,
        pub i2c: SharedI2cDevice,
        pub uart1: UART1<'static>,
    }

    pub struct BoardPeripherals {
        pub power: PowerHold,
        pub aux_pins: AuxPins,
        pub display: DisplayDevice,
        pub cc1101: Cc1101Device,
        pub sdcard: SdCardDevice,
        pub pn532: Pn532Device,
        pub power_gauge: PowerGaugeDevices,
        pub encoder: EncoderInputs,
        pub rmt: RmtChannels,
        pub usb: UsbOtgResources,
        pub audio: AudioResources,
        pub ext: ExtDevices,
    }

    pub struct BoardResources {
        pub spi2: SPI2<'static>,
        pub dma_ch0: DMA_CH0<'static>,
        pub sck: GPIO11<'static>,
        pub miso: GPIO10<'static>,
        pub mosi: GPIO9<'static>,
        pub tft_cs: GPIO41<'static>,
        pub tft_dc: GPIO16<'static>,
        pub tft_bl: GPIO21<'static>,
        pub ledc: LEDC<'static>,
        pub cc_cs: GPIO12<'static>,
        pub cc_gdo0: GPIO3<'static>,
        pub cc_gdo2: GPIO38<'static>,
        pub cc_sw1: GPIO47<'static>,
        pub cc_sw0: GPIO48<'static>,
        pub sd_cs: GPIO13<'static>,
        pub nrf24_cs: GPIO44<'static>,
        pub nrf24_ce: GPIO43<'static>,
        pub i2c0: I2C0<'static>,
        pub sda: GPIO8<'static>,
        pub scl: GPIO18<'static>,
        pub pn532_irq: GPIO17<'static>,
        pub pn532_rst: GPIO45<'static>,
        pub enc_a: GPIO4<'static>,
        pub enc_b: GPIO5<'static>,
        pub enc_key: GPIO0<'static>,
        pub back_btn: GPIO6<'static>,
        pub power_on: GPIO15<'static>,
        pub rmt: RMT<'static>,
        pub ir_tx: GPIO2<'static>,
        pub ir_rx: GPIO1<'static>,
        pub rgb_led: GPIO14<'static>,
        pub usb0: USB0<'static>,
        pub usb_dp: GPIO20<'static>,
        pub usb_dm: GPIO19<'static>,
        pub i2s0: I2S0<'static>,
        pub dma_ch1: DMA_CH1<'static>,
        pub i2s_bclk: GPIO46<'static>,
        pub i2s_ws_tft_rst: GPIO40<'static>,
        pub i2s_dout: GPIO7<'static>,
        pub i2s_mclk_mic_clk: GPIO39<'static>,
        pub pdm_mic_data: GPIO42<'static>,
        pub uart1: UART1<'static>,
    }

    pub async fn init_board(mut res: BoardResources) -> BoardPeripherals {
        let power_on = Output::new(res.power_on, Level::High, OutputConfig::default());
        // Allow GPIO15 (BOARD_PWR_EN) rail to settle (>= 20 ms per architecture spec) before peripherals and LEDs.
        Timer::after_millis(20).await;

        // Park nRF24 CS (GPIO44 HIGH) and CE (GPIO43 LOW) immediately at boot for SPI2 safety;
        // raw pins are then handed to `RmtChannels` so `IrTransceiver` keeps them parked in Onboard mode.
        let _ = Output::new(res.nrf24_cs.reborrow(), Level::High, OutputConfig::default());
        let _ = Output::new(res.nrf24_ce.reborrow(), Level::Low, OutputConfig::default());

        let mut ledc = Ledc::new(res.ledc);
        ledc.set_global_slow_clock(LSGlobalClkSource::APBClk);
        let lstimer0 = LEDC_TIMER.init(ledc.timer::<LowSpeed>(ledc_timer::Number::Timer0));
        lstimer0
            .configure(ledc_timer::config::Config {
                duty: ledc_timer::config::Duty::Duty8Bit,
                clock_source: ledc_timer::LSClockSource::APBClk,
                frequency: Rate::from_khz(1),
            })
            .expect("LEDC timer config");
        let mut tft_bl = ledc.channel(ledc_channel::Number::Channel0, res.tft_bl);
        tft_bl
            .configure(ledc_channel::config::Config {
                timer: lstimer0,
                duty_pct: 0,
                pin_config: ledc_channel::config::PinConfig::PushPull,
            })
            .expect("LEDC backlight channel config");

        let tft_cs = Output::new(res.tft_cs, Level::High, OutputConfig::default());
        let cc_cs = Output::new(res.cc_cs, Level::High, OutputConfig::default());
        let sd_cs = Output::new(res.sd_cs, Level::High, OutputConfig::default());

        #[allow(clippy::manual_div_ceil)]
        let (rx_buffer, rx_descriptors, tx_buffer, tx_descriptors) = dma_buffers!(SPI_DMA_BUF_SIZE);
        let dma_rx_buf = DmaRxBuf::new(rx_descriptors, rx_buffer).expect("valid SPI RX DMA buf");
        let dma_tx_buf = DmaTxBuf::new(tx_descriptors, tx_buffer).expect("valid SPI TX DMA buf");

        let spi_bus = Spi::new(
            res.spi2,
            SpiConfig::default()
                .with_frequency(Rate::from_khz(SPI_FREQ_CC1101_KHZ))
                .with_mode(SpiMode::_0),
        )
        .expect("SPI2 init")
        .with_sck(res.sck)
        .with_miso(res.miso)
        .with_mosi(res.mosi)
        .with_dma(res.dma_ch0)
        .with_buffers(dma_rx_buf, dma_tx_buf)
        .into_async();

        let spi_mutex = SPI_BUS.init(Mutex::new(spi_bus));
        init_spi_freq_cache(SPI_FREQ_CC1101_KHZ);

        recover_i2c_bus(&mut res.sda, &mut res.scl).await;

        let i2c_bus = I2c::new(res.i2c0, default_i2c_config())
            .expect("I2C0 init")
            .with_sda(res.sda)
            .with_scl(res.scl)
            .into_async();

        let i2c_mutex = I2C_BUS.init(Mutex::new(RecoverableI2c::new(i2c_bus)));

        let rmt = Rmt::new(res.rmt, Rate::from_mhz(80))
            .expect("RMT init")
            .into_async();

        BoardPeripherals {
            power: PowerHold { power_on },
            aux_pins: AuxPins,
            display: DisplayDevice {
                spi: SpiDevice::new(spi_mutex, tft_cs),
                spi_bus: spi_mutex,
                dc: Output::new(res.tft_dc, Level::Low, OutputConfig::default()),
                bl: tft_bl,
            },
            cc1101: Cc1101Device {
                spi: SpiDevice::new(spi_mutex, cc_cs),
                spi_bus: spi_mutex,
                gdo0_pin: res.cc_gdo0,
                gdo2: Input::new(res.cc_gdo2, InputConfig::default().with_pull(Pull::None)),
                sw1: Output::new(res.cc_sw1, Level::High, OutputConfig::default()),
                sw0: Output::new(res.cc_sw0, Level::High, OutputConfig::default()),
            },
            sdcard: SdCardDevice {
                spi: SpiDevice::new(spi_mutex, sd_cs),
                spi_bus: spi_mutex,
            },
            pn532: Pn532Device {
                i2c: I2cDevice::new(i2c_mutex),
                i2c_bus: i2c_mutex,
                irq: Input::new(res.pn532_irq, InputConfig::default().with_pull(Pull::Up)),
                rst: Output::new(res.pn532_rst, Level::High, OutputConfig::default()),
            },
            power_gauge: PowerGaugeDevices {
                pmic: I2cDevice::new(i2c_mutex),
                gauge: I2cDevice::new(i2c_mutex),
                i2c_bus: i2c_mutex,
            },
            encoder: EncoderInputs {
                ina: Input::new(res.enc_a, InputConfig::default().with_pull(Pull::Up)),
                inb: Input::new(res.enc_b, InputConfig::default().with_pull(Pull::Up)),
                key: Input::new(res.enc_key, InputConfig::default().with_pull(Pull::Up)),
                back: Input::new(res.back_btn, InputConfig::default().with_pull(Pull::Up)),
            },
            rmt: RmtChannels {
                rgb_led_tx: rmt.channel0,
                ir_rx: rmt.channel4,
                cc1101_rx: rmt.channel6,
                ir_tx_pin: res.ir_tx,
                ir_rx_pin: res.ir_rx,
                ir_grove43_pin: res.nrf24_ce,
                ir_grove44_pin: res.nrf24_cs,
                rgb_led_pin: res.rgb_led,
            },
            usb: UsbOtgResources {
                usb0: res.usb0,
                dp: res.usb_dp,
                dm: res.usb_dm,
            },
            audio: AudioResources {
                i2s0: res.i2s0,
                dma_ch1: res.dma_ch1,
                bclk: res.i2s_bclk,
                ws_tft_rst: res.i2s_ws_tft_rst,
                dout: res.i2s_dout,
                mclk_mic_clk: res.i2s_mclk_mic_clk,
                mic_data: res.pdm_mic_data,
            },
            ext: ExtDevices {
                spi_bus: spi_mutex,
                i2c: I2cDevice::new(i2c_mutex),
                uart1: res.uart1,
            },
        }
    }
}

#[cfg(target_arch = "xtensa")]
pub use xtensa_impl::*;
