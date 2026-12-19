//! Board definition for the LilyGO T-Embed CC1101 (ESP32-S3).

use crate::boards::api::{BoardCapabilities, BoardInfo};

#[allow(dead_code)]
pub const BOARD_NAME: &str = "LilyGO T-Embed CC1101";
pub const BOARD_INFO: BoardInfo = BoardInfo {
    name: BOARD_NAME,
    soc: "ESP32-S3",
};
#[allow(dead_code)]
pub const BOARD_CAPABILITIES: BoardCapabilities = BoardCapabilities::BUILD;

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
#[allow(dead_code)]
pub const SPI_FREQ_NRF24_KHZ: u32 = 4_000;

#[cfg(target_arch = "xtensa")]
#[path = "../common/display.rs"]
mod common_display;

#[cfg(target_arch = "xtensa")]
mod xtensa_impl {
    use super::{*, common_display as display};
    use crate::boards::api::{
        AudioDisplayMuxContract, BoardResourceContract, DisplaySpec, SdSpiProfile,
        SpiFrequencyProfile,
    };
    use crate::hal::bus::{
        I2C_BUS, RecoverableI2c, SPI_BUS, SharedI2cBus, SharedI2cDevice, SharedSpiBus,
        SharedSpiDevice, default_i2c_config, init_spi_freq_cache,
    };
    use crate::sys::bus_logic::{
        I2C_DEFAULT_FILTER_THRES, I2C_DEFAULT_SCL_PULSE_COUNT, I2cRecoveryAction,
        clamp_i2c_filter_setting, escalate_after_hw_scl_pulse, select_i2c_recovery_action,
    };
    use embassy_embedded_hal::shared_bus::asynch::{i2c::I2cDevice, spi::SpiDevice};
    use embassy_sync::{
        blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex, mutex::MutexGuard,
    };
    use embassy_time::Timer;
    use esp_hal::{
        Async,
        dma::{DmaRxBuf, DmaTxBuf},
        dma_buffers,
        gpio::{DriveMode, Flex, Input, InputConfig, Level, Output, OutputConfig, Pull},
        i2c::master::I2c,
        ledc::{
            LSGlobalClkSource, Ledc, LowSpeed,
            channel::{self as ledc_channel, ChannelIFace as _},
            timer::{self as ledc_timer, TimerIFace as _},
        },
        peripherals::{
            BT, CPU_CTRL, DMA_CH0, DMA_CH1, GPIO0, GPIO1, GPIO2, GPIO3, GPIO4, GPIO5, GPIO6, GPIO7,
            GPIO8,
            GPIO9, GPIO10, GPIO11, GPIO12, GPIO13, GPIO14, GPIO15, GPIO16, GPIO17, GPIO18, GPIO19,
            GPIO20, GPIO21, GPIO38, GPIO39, GPIO40, GPIO41, GPIO42, GPIO43, GPIO44, GPIO45, GPIO46,
            GPIO47, GPIO48, I2C0, I2S0, LEDC, LPWR, PCNT, PSRAM, Peripherals, RMT, RNG, SENS, SPI2,
            SW_INTERRUPT, TIMG0, TIMG1, TWAI0, UART1, USB0, WIFI,
        },
        pcnt::{
            Pcnt,
            channel::{CtrlMode, EdgeMode},
            unit::Unit as PcntUnit,
        },
        rmt::{ChannelCreator, Rmt},
        spi::{
            Mode as SpiMode,
            master::{Config as SpiConfig, Spi},
        },
        time::Rate,
    };
    use static_cell::StaticCell;

    #[path = "led.rs"]
    mod led;

    pub type DisplayDevice = display::DisplayDevice<TEmbedAudioDisplayMux>;
    pub type DisplayDriver = display::St7789<TEmbedAudioDisplayMux>;
    pub type LedDevice = led::Ws2812Ring;
    pub type LedTxChannel = ChannelCreator<Async, 0>;
    pub type IrRxChannel = ChannelCreator<Async, 4>;
    pub type Cc1101RxChannel = ChannelCreator<Async, 6>;
    pub type LedPin = GPIO14<'static>;
    pub type IrTxPin = GPIO2<'static>;
    pub type IrRxPin = GPIO1<'static>;
    pub type GrovePinA = GPIO43<'static>;
    pub type GrovePinB = GPIO44<'static>;
    pub type Nrf24CsPin = GPIO44<'static>;
    pub type Nrf24CePin = GPIO43<'static>;
    pub type RfGdoPin = GPIO3<'static>;

    static LEDC_TIMER: StaticCell<ledc_timer::Timer<'static, LowSpeed>> = StaticCell::new();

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

    pub struct PowerGaugeDevices {
        pub pmic: SharedI2cDevice,
        pub gauge: SharedI2cDevice,
        pub i2c_bus: &'static SharedI2cBus,
        pub config: PowerGaugeConfig,
    }

    #[derive(Clone, Copy)]
    pub struct PowerGaugeConfig {
        pub pmic_i2c_addr: u8,
        pub gauge_i2c_addr: u8,
        pub design_capacity_mah: u16,
    }

    /// Placeholder kept for board compatibility; `GPIO43`/`GPIO44` are now owned by `IrTransceiver`
    /// and parked at `GPIO44=HIGH / GPIO43=LOW` whenever `IrPinMode::Onboard` is selected.
    pub struct AuxPins;

    pub struct EncoderInputs {
        pub pcnt_unit: PcntUnit<'static, 0>,
        /// Keeps `GPIO4`/`GPIO5` pull-up input configurations owned for the lifetime of PCNT.
        pub _ina: Input<'static>,
        pub _inb: Input<'static>,
        pub key: Input<'static>,
        pub back: Input<'static>,
    }

    pub struct RmtChannels {
        pub shared_tx: LedTxChannel,
        pub ir_rx: IrRxChannel,
        pub cc1101_rx: Cc1101RxChannel,
        pub ir_tx_pin: IrTxPin,
        pub ir_rx_pin: IrRxPin,
        pub ir_grove43_pin: GrovePinA,
        pub ir_grove44_pin: GrovePinB,
        pub rgb_led_pin: LedPin,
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

        pub async fn wait_for_power_button_release(&mut self) {
            // SAFETY: Invoked only during shutdown after `input_task` has stopped and dropped
            // `EncoderInputs`, so `GPIO6` has no other active owner.
            let mut button = Input::new(
                unsafe { GPIO6::steal() },
                InputConfig::default().with_pull(Pull::Up),
            );
            if button.is_low() {
                button.wait_for_high().await;
            }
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
        /// Speaker WS resource; on this board it is also connected to the display reset.
        pub speaker_ws: GPIO40<'static>,
        pub dout: GPIO7<'static>,
        /// Shared between I2S Speaker `MCLK` and PDM Mic `CLK`.
        pub mclk_mic_clk: GPIO39<'static>,
        pub mic_data: GPIO42<'static>,
        pub display_mux: TEmbedAudioDisplayMux,
    }

    #[derive(Clone, Copy)]
    pub struct TEmbedAudioDisplayMux;

    impl AudioDisplayMuxContract for TEmbedAudioDisplayMux {
        type Guard<'a> = MutexGuard<'a, CriticalSectionRawMutex, ()>;

        async fn lock(&self) -> Self::Guard<'_> {
            crate::sys::bus::AUDIO_DISPLAY_LOCK.lock().await
        }

        fn speaker_active(&self) -> bool {
            crate::sys::bus::AUDIO_SPEAKER_ACTIVE.load(core::sync::atomic::Ordering::Acquire)
        }

        fn set_speaker_active(&self, active: bool) {
            crate::sys::bus::AUDIO_SPEAKER_ACTIVE
                .store(active, core::sync::atomic::Ordering::Release);
        }

        fn notify_display_reinit(&self) {
            crate::sys::bus::DISPLAY_REINIT_NEEDED.signal(());
        }

        async fn wait_display_reinit(&self) {
            crate::sys::bus::DISPLAY_REINIT_NEEDED.wait().await;
        }

        fn display_reinit_pending(&self) -> bool {
            crate::sys::bus::DISPLAY_REINIT_NEEDED.signaled()
        }

        fn clear_display_reinit(&self) {
            crate::sys::bus::DISPLAY_REINIT_NEEDED.reset();
        }
    }

    impl AudioResources {
        pub fn restore_display_idle(&mut self) {
            let _ = Output::new(
                self.speaker_ws.reborrow(),
                Level::High,
                OutputConfig::default(),
            );
            let _ = Output::new(self.bclk.reborrow(), Level::Low, OutputConfig::default());
            let _ = Output::new(self.dout.reborrow(), Level::Low, OutputConfig::default());
            let _ = Output::new(
                self.mclk_mic_clk.reborrow(),
                Level::Low,
                OutputConfig::default(),
            );
        }
    }

    pub struct ExtDevices {
        pub spi_bus: &'static SharedSpiBus,
        pub nrf24_spi_profile: SpiFrequencyProfile,
        pub i2c: SharedI2cDevice,
        pub uart1: UART1<'static>,
        pub twai0: TWAI0<'static>,
        pub grove_pins: GrovePinLease,
    }

    pub struct GrovePinLease;

    impl GrovePinLease {
        /// Caller must hold `GROVE_PINS_LOCK` and verify onboard IR is inactive.
        pub unsafe fn gps_rx(&self) -> GrovePinB {
            // SAFETY: Caller holds `GROVE_PINS_LOCK` with alternate IR pins inactive.
            unsafe { GPIO44::steal() }
        }

        /// Caller must hold `GROVE_PINS_LOCK` and verify onboard IR is inactive.
        pub unsafe fn gps_tx(&self) -> GrovePinA {
            // SAFETY: Caller holds `GROVE_PINS_LOCK` with alternate IR pins inactive.
            unsafe { GPIO43::steal() }
        }

        /// Caller must hold `GROVE_PINS_LOCK` and verify onboard IR is inactive.
        pub unsafe fn can_tx(&self) -> GrovePinA {
            // SAFETY: Caller holds `GROVE_PINS_LOCK` with alternate IR pins inactive.
            unsafe { GPIO43::steal() }
        }

        /// Caller must hold `GROVE_PINS_LOCK` and verify onboard IR is inactive.
        pub unsafe fn can_rx(&self) -> GrovePinB {
            // SAFETY: Caller holds `GROVE_PINS_LOCK` with alternate IR pins inactive.
            unsafe { GPIO44::steal() }
        }

        /// Caller must hold `GROVE_PINS_LOCK` and verify onboard IR is inactive.
        pub unsafe fn nrf24_pins(&self) -> (Nrf24CsPin, Nrf24CePin) {
            // SAFETY: Caller holds `GROVE_PINS_LOCK` with alternate IR pins inactive.
            (unsafe { GPIO44::steal() }, unsafe { GPIO43::steal() })
        }

        /// Caller must hold `GROVE_PINS_LOCK` and verify onboard IR is inactive.
        pub unsafe fn sample_levels(&self) -> (bool, bool) {
            // SAFETY: Caller holds `GROVE_PINS_LOCK` with alternate IR pins inactive; pins are
            // immediately re-parked before returning.
            let a = Input::new(unsafe { GPIO43::steal() }, InputConfig::default()).is_high();
            let b = Input::new(
                unsafe { GPIO44::steal() },
                InputConfig::default().with_pull(Pull::Up),
            )
            .is_high();
            unsafe { self.park() };
            (a, b)
        }

        /// Caller must hold `GROVE_PINS_LOCK`.
        pub unsafe fn park(&self) {
            // SAFETY: Caller holds `GROVE_PINS_LOCK`; parking drives GPIO44 HIGH and GPIO43 LOW.
            let _ = Output::new(
                unsafe { GPIO44::steal() },
                Level::High,
                OutputConfig::default(),
            );
            let _ = Output::new(
                unsafe { GPIO43::steal() },
                Level::Low,
                OutputConfig::default(),
            );
        }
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
        pub pcnt: PCNT<'static>,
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
        pub twai0: TWAI0<'static>,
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
            GPIO11,
            GPIO10,
            GPIO9,
            GPIO41,
            GPIO16,
            GPIO21,
            LEDC,
            GPIO12,
            GPIO3,
            GPIO38,
            GPIO47,
            GPIO48,
            GPIO13,
            GPIO44,
            GPIO43,
            I2C0,
            GPIO8,
            GPIO18,
            GPIO17,
            GPIO45,
            GPIO4,
            GPIO5,
            GPIO0,
            GPIO6,
            PCNT,
            GPIO15,
            RMT,
            GPIO2,
            GPIO1,
            GPIO14,
            USB0,
            GPIO20,
            GPIO19,
            I2S0,
            DMA_CH1,
            GPIO46,
            GPIO40,
            GPIO7,
            GPIO39,
            GPIO42,
            UART1,
            TWAI0,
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
                sck: GPIO11,
                miso: GPIO10,
                mosi: GPIO9,
                tft_cs: GPIO41,
                tft_dc: GPIO16,
                tft_bl: GPIO21,
                ledc: LEDC,
                cc_cs: GPIO12,
                cc_gdo0: GPIO3,
                cc_gdo2: GPIO38,
                cc_sw1: GPIO47,
                cc_sw0: GPIO48,
                sd_cs: GPIO13,
                nrf24_cs: GPIO44,
                nrf24_ce: GPIO43,
                i2c0: I2C0,
                sda: GPIO8,
                scl: GPIO18,
                pn532_irq: GPIO17,
                pn532_rst: GPIO45,
                enc_a: GPIO4,
                enc_b: GPIO5,
                enc_key: GPIO0,
                back_btn: GPIO6,
                pcnt: PCNT,
                power_on: GPIO15,
                rmt: RMT,
                ir_tx: GPIO2,
                ir_rx: GPIO1,
                rgb_led: GPIO14,
                usb0: USB0,
                usb_dp: GPIO20,
                usb_dm: GPIO19,
                i2s0: I2S0,
                dma_ch1: DMA_CH1,
                i2s_bclk: GPIO46,
                i2s_ws_tft_rst: GPIO40,
                i2s_dout: GPIO7,
                i2s_mclk_mic_clk: GPIO39,
                pdm_mic_data: GPIO42,
                uart1: UART1,
                twai0: TWAI0,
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

    pub async fn initialize_board(mut res: BoardResources) -> BoardPeripherals {
        let power_on = Output::new(res.power_on, Level::High, OutputConfig::default());
        // Allow GPIO15 (BOARD_PWR_EN) rail to settle (>= 20 ms per architecture spec) before peripherals and LEDs.
        Timer::after_millis(20).await;

        // Park nRF24 CS (GPIO44 HIGH) and CE (GPIO43 LOW) immediately at boot for SPI2 safety;
        // raw pins are then handed to `RmtChannels` so `IrTransceiver` keeps them parked in Onboard mode.
        let _ = Output::new(
            res.nrf24_cs.reborrow(),
            Level::High,
            OutputConfig::default(),
        );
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

        // Hardware-reset ST7789 via TFT_RST (GPIO40, shared with I2S speaker WS) so the display
        // controller starts in an identical power-on state on BOTH cold boot AND soft-reset
        // (e.g., exiting Dedicated USB Storage Mode while 3.3V stays powered).
        {
            let mut tft_rst = Output::new(
                res.i2s_ws_tft_rst.reborrow(),
                Level::Low,
                OutputConfig::default(),
            );
            Timer::after_millis(15).await;
            tft_rst.set_high();
            Timer::after_millis(120).await;
        }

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
        // Enable ESP32-S3 hardware SCL/SDA glitch filter before sharing I2C0 across tasks.
        configure_i2c0_hardware_filter(I2C_DEFAULT_FILTER_THRES);

        let i2c_mutex = I2C_BUS.init(Mutex::new(RecoverableI2c::new(i2c_bus)));

        let rmt = Rmt::new(res.rmt, Rate::from_mhz(80))
            .expect("RMT init")
            .into_async();

        let enc_pull_up = InputConfig::default().with_pull(Pull::Up);
        let enc_ina = Input::new(res.enc_a, enc_pull_up);
        let enc_inb = Input::new(res.enc_b, enc_pull_up);

        let pcnt = Pcnt::new(res.pcnt);
        let pcnt_unit = pcnt.unit0;
        pcnt_unit.pause();
        pcnt_unit.set_low_limit(None).expect("PCNT low limit");
        pcnt_unit.set_high_limit(None).expect("PCNT high limit");
        // ~10 us hardware glitch filter at 80 MHz APB clock (<= 1023 max).
        pcnt_unit.set_filter(Some(800)).expect("PCNT glitch filter");

        let input_a = enc_ina.peripheral_input();
        let input_b = enc_inb.peripheral_input();
        pcnt_unit
            .channel0
            .set_edge_signal(input_a.clone())
            .set_ctrl_signal(input_b.clone());
        pcnt_unit
            .channel0
            .set_ctrl_mode(CtrlMode::Keep, CtrlMode::Reverse);
        pcnt_unit
            .channel0
            .set_input_mode(EdgeMode::Decrement, EdgeMode::Increment);

        pcnt_unit
            .channel1
            .set_edge_signal(input_b)
            .set_ctrl_signal(input_a);
        pcnt_unit
            .channel1
            .set_ctrl_mode(CtrlMode::Keep, CtrlMode::Reverse);
        pcnt_unit
            .channel1
            .set_input_mode(EdgeMode::Increment, EdgeMode::Decrement);

        pcnt_unit.clear();
        pcnt_unit.resume();

        BoardPeripherals {
            power: PowerHold { power_on },
            aux_pins: AuxPins,
            display: DisplayDevice {
                spi: SpiDevice::new(spi_mutex, tft_cs),
                spi_bus: spi_mutex,
                dc: Output::new(res.tft_dc, Level::Low, OutputConfig::default()),
                bl: tft_bl,
                spi_profile: SpiFrequencyProfile {
                    khz: SPI_FREQ_DISPLAY_KHZ,
                },
                audio_display_mux: TEmbedAudioDisplayMux,
            },
            cc1101: Cc1101Device {
                spi: SpiDevice::new(spi_mutex, cc_cs),
                spi_bus: spi_mutex,
                gdo0_pin: res.cc_gdo0,
                gdo2: Input::new(res.cc_gdo2, InputConfig::default().with_pull(Pull::None)),
                sw1: Output::new(res.cc_sw1, Level::High, OutputConfig::default()),
                sw0: Output::new(res.cc_sw0, Level::High, OutputConfig::default()),
                spi_profile: SpiFrequencyProfile {
                    khz: SPI_FREQ_CC1101_KHZ,
                },
            },
            sdcard: SdCardDevice {
                cs: sd_cs,
                spi_bus: spi_mutex,
                spi_profile: SdSpiProfile {
                    init_khz: SPI_FREQ_SD_INIT_KHZ,
                    data_khz: SPI_FREQ_SD_DATA_KHZ,
                },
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
                config: PowerGaugeConfig {
                    pmic_i2c_addr: BQ25896_I2C_ADDR,
                    gauge_i2c_addr: BQ27220_I2C_ADDR,
                    design_capacity_mah: BATTERY_DESIGN_CAPACITY_MAH,
                },
            },
            encoder: EncoderInputs {
                pcnt_unit,
                _ina: enc_ina,
                _inb: enc_inb,
                key: Input::new(res.enc_key, enc_pull_up),
                back: Input::new(res.back_btn, enc_pull_up),
            },
            rmt: RmtChannels {
                shared_tx: rmt.channel0,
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
                speaker_ws: res.i2s_ws_tft_rst,
                dout: res.i2s_dout,
                mclk_mic_clk: res.i2s_mclk_mic_clk,
                mic_data: res.pdm_mic_data,
                display_mux: TEmbedAudioDisplayMux,
            },
            ext: ExtDevices {
                spi_bus: spi_mutex,
                nrf24_spi_profile: SpiFrequencyProfile {
                    khz: SPI_FREQ_NRF24_KHZ,
                },
                i2c: I2cDevice::new(i2c_mutex),
                uart1: res.uart1,
                twai0: res.twai0,
                grove_pins: GrovePinLease,
            },
        }
    }

    pub async fn recover_i2c_bus(sda_pin: &mut GPIO8<'static>, scl_pin: &mut GPIO18<'static>) {
        let od_cfg = OutputConfig::default().with_drive_mode(DriveMode::OpenDrain);
        let mut sda = Flex::new(sda_pin.reborrow());
        let mut scl = Flex::new(scl_pin.reborrow());
        sda.apply_output_config(&od_cfg);
        scl.apply_output_config(&od_cfg);
        sda.set_output_enable(true);
        scl.set_output_enable(true);
        sda.set_input_enable(true);
        scl.set_input_enable(true);

        sda.set_high();
        scl.set_high();
        Timer::after_micros(5).await;

        for _ in 0..9 {
            if sda.is_high() {
                break;
            }
            scl.set_low();
            Timer::after_micros(5).await;
            scl.set_high();
            Timer::after_micros(5).await;
        }

        sda.set_low();
        Timer::after_micros(5).await;
        scl.set_high();
        Timer::after_micros(5).await;
        sda.set_high();
        Timer::after_micros(5).await;
    }

    /// Configures the ESP32-S3 `I2C0` hardware SCL/SDA noise filter (`I2C_FILTER_CFG_REG`,
    /// TRM Section 27.4.2) and commits it via `I2C_CTR_REG.conf_upgate`.
    ///
    /// Caller must exclusively own `I2C0` (during boot init or while holding `I2C_BUS`).
    pub fn configure_i2c0_hardware_filter(thres: u8) {
        let setting = clamp_i2c_filter_setting(thres);
        let regs = I2C0::regs();
        regs.filter_cfg().modify(|_, w| {
            // SAFETY: `setting.thres` is clamped to the 4-bit hardware limit `0..=15` and `I2C0`
            // is exclusively arbitrated by the caller (`initialize_board` or `I2C_BUS` lock).
            unsafe {
                w.scl_filter_thres()
                    .bits(setting.thres)
                    .sda_filter_thres()
                    .bits(setting.thres)
            }
            .scl_filter_en()
            .bit(setting.enabled)
            .sda_filter_en()
            .bit(setting.enabled)
        });
        regs.ctr().modify(|_, w| w.conf_upgate().set_bit());
    }

    /// Generates 9 idle SCL reset pulses in hardware (`I2C_SCL_SP_CONF_REG`, TRM Section 27.4.4)
    /// to release a stuck slave holding SDA low without detaching `I2C0` from the GPIO matrix.
    ///
    /// Returns `(pulse_completed, bus_busy)` after a bounded wait (<= 4 ms).
    /// Caller must hold `I2C_BUS` with `I2C0` initialized.
    async fn try_hw_scl_pulse_clear() -> (bool, bool) {
        let regs = I2C0::regs();
        regs.scl_sp_conf().modify(|_, w| {
            // SAFETY: `I2C_DEFAULT_SCL_PULSE_COUNT` (9) fits in the 5-bit `scl_rst_slv_num` field,
            // and `I2C0` is exclusively locked under `I2C_BUS`.
            unsafe { w.scl_rst_slv_num().bits(I2C_DEFAULT_SCL_PULSE_COUNT) }
                .scl_rst_slv_en()
                .set_bit()
        });
        regs.ctr().modify(|_, w| w.conf_upgate().set_bit());

        let mut completed = false;
        for _ in 0..40 {
            if regs.scl_sp_conf().read().scl_rst_slv_en().bit_is_clear() {
                completed = true;
                break;
            }
            Timer::after_micros(100).await;
        }

        if !completed {
            regs.scl_sp_conf()
                .modify(|_, w| w.scl_rst_slv_en().clear_bit());
            regs.ctr().modify(|_, w| w.conf_upgate().set_bit());
        }

        let bus_busy = regs.sr().read().bus_busy().bit_is_set();
        (completed, bus_busy)
    }

    pub async fn recover_i2c0_runtime(i2c_bus: &'static SharedI2cBus) {
        struct ReinitGuard<'a>(&'a mut RecoverableI2c);
        impl Drop for ReinitGuard<'_> {
            fn drop(&mut self) {
                // SAFETY: `i2c_bus` mutex is held and the previous `I2c` instance was dropped
                // via `take_inner()`, so `I2C0`, `GPIO8`, and `GPIO18` have no other live owners.
                let sda = unsafe { GPIO8::steal() };
                let scl = unsafe { GPIO18::steal() };
                if let Ok(reinit) = I2c::new(unsafe { I2C0::steal() }, default_i2c_config()) {
                    self.0
                        .replace_inner(Some(reinit.with_sda(sda).with_scl(scl).into_async()));
                    configure_i2c0_hardware_filter(I2C_DEFAULT_FILTER_THRES);
                }
            }
        }

        let mut guard = i2c_bus.lock().await;
        if select_i2c_recovery_action(guard.is_initialized(), guard.consecutive_hw_recoveries())
            == I2cRecoveryAction::HwSclPulse
        {
            let (completed, bus_busy) = try_hw_scl_pulse_clear().await;
            if escalate_after_hw_scl_pulse(completed, bus_busy) == I2cRecoveryAction::HwSclPulse {
                guard.record_hw_recovery();
                return;
            }
        }

        guard.reset_hw_recoveries();
        drop(guard.take_inner());
        let _reinit = ReinitGuard(&mut guard);
        // SAFETY: `I2C0` was dropped above while holding `i2c_bus` mutex; `ReinitGuard`
        // re-creates `I2C0` and re-applies the hardware filter after bit-bang recovery finishes.
        let mut sda = unsafe { GPIO8::steal() };
        let mut scl = unsafe { GPIO18::steal() };
        recover_i2c_bus(&mut sda, &mut scl).await;
    }

    #[allow(dead_code)]
    pub struct TEmbedDisplaySpec;

    impl DisplaySpec for TEmbedDisplaySpec {
        type Color = embedded_graphics_core::pixelcolor::Rgb565;
        type Driver = DisplayDriver;

        const WIDTH: u16 = SCREEN_WIDTH;
        const HEIGHT: u16 = SCREEN_HEIGHT;
        const STRIP_LINES: u16 = STRIP_HEIGHT;
        const PIXEL_BYTES: usize = 2;
        const X_OFFSET: u16 = DISPLAY_X_OFFSET;
        const Y_OFFSET: u16 = DISPLAY_Y_OFFSET;
    }

    #[allow(dead_code)]
    pub type ActiveDisplaySpec = TEmbedDisplaySpec;

    impl BoardResourceContract for BoardPeripherals {
        type Display = DisplayDevice;
        type Cc1101 = Cc1101Device;
        type SdCard = SdCardDevice;
        type Nfc = Pn532Device;
        type Power = PowerGaugeDevices;
        type Input = EncoderInputs;
        type Rmt = RmtChannels;
        type Usb = UsbOtgResources;
        type Audio = AudioResources;
        type External = ExtDevices;
    }
}

#[cfg(target_arch = "xtensa")]
pub use xtensa_impl::*;
