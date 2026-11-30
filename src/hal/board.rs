use core::sync::atomic::{AtomicU32, Ordering};
use embassy_embedded_hal::shared_bus::asynch::{i2c::I2cDevice, spi::SpiDevice};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex};
use embassy_time::Timer;
use esp_hal::{
    Async,
    dma::{DmaRxBuf, DmaTxBuf},
    dma_buffers,
    gpio::{DriveMode, Flex, Input, InputConfig, Level, Output, OutputConfig, Pull},
    i2c::master::{BusTimeout, Config as I2cConfig, FsmTimeout, I2c, SoftwareTimeout},
    ledc::{
        LSGlobalClkSource, Ledc, LowSpeed,
        channel::{self as ledc_channel, ChannelIFace as _},
        timer::{self as ledc_timer, TimerIFace as _},
    },
    peripherals::{
        DMA_CH0, GPIO0, GPIO1, GPIO2, GPIO3, GPIO4, GPIO5, GPIO6, GPIO8, GPIO9, GPIO10, GPIO11,
        GPIO12, GPIO13, GPIO14, GPIO15, GPIO16, GPIO17, GPIO18, GPIO19, GPIO20, GPIO21, GPIO38,
        GPIO41, GPIO43, GPIO44, GPIO45, GPIO47, GPIO48, I2C0, LEDC, RMT, SPI2, USB0,
    },
    rmt::{ChannelCreator, Rmt},
    spi::{
        Mode as SpiMode,
        master::{Config as SpiConfig, Spi, SpiDmaBus},
    },
    time::{Duration as HalDuration, Rate},
};
use static_cell::StaticCell;

pub const PN532_I2C_ADDR: u8 = 0x24;
pub const BQ25896_I2C_ADDR: u8 = 0x6B;
pub const BQ27220_I2C_ADDR: u8 = 0x55;

pub const SPI_DMA_BUF_SIZE: usize = 2048;

pub const SPI_FREQ_DISPLAY_KHZ: u32 = 40_000;
pub const SPI_FREQ_SD_INIT_KHZ: u32 = 400;
pub const SPI_FREQ_SD_DATA_KHZ: u32 = 16_000;
pub const SPI_FREQ_CC1101_KHZ: u32 = 4_000;

pub type SharedSpiBus = Mutex<CriticalSectionRawMutex, SpiDmaBus<'static, Async>>;
pub type SharedSpiDevice =
    SpiDevice<'static, CriticalSectionRawMutex, SpiDmaBus<'static, Async>, Output<'static>>;

pub type SharedI2cBus = Mutex<CriticalSectionRawMutex, I2c<'static, Async>>;
pub type SharedI2cDevice = I2cDevice<'static, CriticalSectionRawMutex, I2c<'static, Async>>;

pub static SPI_BUS: StaticCell<SharedSpiBus> = StaticCell::new();
static CURRENT_SPI_KHZ: AtomicU32 = AtomicU32::new(0);
pub static SPI_TRANSACTION_GATE: Mutex<CriticalSectionRawMutex, ()> = Mutex::new(());
pub static I2C_BUS: StaticCell<SharedI2cBus> = StaticCell::new();
static LEDC_TIMER: StaticCell<ledc_timer::Timer<'static, LowSpeed>> = StaticCell::new();

/// Reconfigure the shared SPI2 clock while the caller holds `SPI_TRANSACTION_GATE`.
/// All CS lines are deasserted (HIGH) between `SpiDevice` transactions.
pub async fn set_spi_freq_khz(bus_mutex: &'static SharedSpiBus, khz: u32) {
    if CURRENT_SPI_KHZ.load(Ordering::Relaxed) == khz {
        return;
    }
    let mut bus = bus_mutex.lock().await;
    let cfg = SpiConfig::default()
        .with_frequency(Rate::from_khz(khz))
        .with_mode(SpiMode::_0);
    if bus.apply_config(&cfg).is_ok() {
        CURRENT_SPI_KHZ.store(khz, Ordering::Relaxed);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RfBand {
    Mhz315,
    Mhz433,
    Mhz868Or915,
}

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

/// Held alive to keep T-Embed CC1101 Plus auxiliary nRF24 CS/CE pins deasserted on shared SPI2.
pub struct AuxPins {
    pub _nrf24_cs: Output<'static>,
    pub _nrf24_ce: Output<'static>,
}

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

fn default_i2c_config() -> I2cConfig {
    I2cConfig::default()
        .with_frequency(Rate::from_khz(100))
        .with_timeout(BusTimeout::Maximum)
        .with_software_timeout(SoftwareTimeout::Transaction(HalDuration::from_millis(50)))
        .with_scl_st_timeout(FsmTimeout::new_const::<23>())
        .with_scl_main_st_timeout(FsmTimeout::new_const::<23>())
}

/// Runtime I2C0 stuck-bus recovery matching Bruce's `checkAndRecoverSysI2CBus()`.
/// Locks `i2c_bus`, clocks 9 SCL pulses + STOP on GPIO8/GPIO18, and re-initializes I2C0.
pub async fn recover_i2c0_runtime(i2c_bus: &'static SharedI2cBus) {
    let mut guard = i2c_bus.lock().await;
    // SAFETY: Caller holds exclusive lock on `I2C_BUS`, so no I2C0 transaction is active.
    let mut sda = unsafe { GPIO8::steal() };
    let mut scl = unsafe { GPIO18::steal() };
    recover_i2c_bus(&mut sda, &mut scl).await;
    if let Ok(reinit) = I2c::new(unsafe { I2C0::steal() }, default_i2c_config()) {
        *guard = reinit.with_sda(sda).with_scl(scl).into_async();
    }
}

pub async fn init_board(mut res: BoardResources) -> BoardPeripherals {
    let power_on = Output::new(res.power_on, Level::High, OutputConfig::default());
    // Allow GPIO15 (BOARD_PWR_EN) rail to settle (>= 20 ms per architecture spec) before peripherals and LEDs.
    Timer::after_millis(20).await;

    // Deassert nRF24 CS (GPIO44 HIGH) and CE (GPIO43 LOW) for T-Embed CC1101 Plus SPI2 safety.
    let nrf24_cs = Output::new(res.nrf24_cs, Level::High, OutputConfig::default());
    let nrf24_ce = Output::new(res.nrf24_ce, Level::Low, OutputConfig::default());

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
            .with_frequency(Rate::from_mhz(4))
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
    CURRENT_SPI_KHZ.store(SPI_FREQ_CC1101_KHZ, Ordering::Relaxed);

    recover_i2c_bus(&mut res.sda, &mut res.scl).await;

    let i2c_bus = I2c::new(res.i2c0, default_i2c_config())
        .expect("I2C0 init")
        .with_sda(res.sda)
        .with_scl(res.scl)
        .into_async();

    let i2c_mutex = I2C_BUS.init(Mutex::new(i2c_bus));

    let rmt = Rmt::new(res.rmt, Rate::from_mhz(80))
        .expect("RMT init")
        .into_async();

    BoardPeripherals {
        power: PowerHold { power_on },
        aux_pins: AuxPins {
            _nrf24_cs: nrf24_cs,
            _nrf24_ce: nrf24_ce,
        },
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
            rgb_led_pin: res.rgb_led,
        },
        usb: UsbOtgResources {
            usb0: res.usb0,
            dp: res.usb_dp,
            dm: res.usb_dm,
        },
    }
}
