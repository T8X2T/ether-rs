use super::{
    ducky::COMPOSITE_HID_REPORT_DESCRIPTOR,
    msc::{MscClass, MscState},
};
use crate::hal::board::UsbOtgResources;
use embassy_usb::{
    Builder, Config as UsbConfig, UsbDevice,
    class::{
        cdc_acm::{CdcAcmClass, State as CdcAcmState},
        hid::{Config as HidConfig, HidWriter, State as HidState},
    },
};
use esp_hal::otg_fs::{
    Usb,
    asynch::{Config as OtgConfig, Driver as OtgDriver},
};
use static_cell::StaticCell;

static EP_OUT_BUF: StaticCell<[u8; 1024]> = StaticCell::new();
static CONFIG_DESCRIPTOR: StaticCell<[u8; 256]> = StaticCell::new();
static BOS_DESCRIPTOR: StaticCell<[u8; 64]> = StaticCell::new();
static CONTROL_BUF: StaticCell<[u8; 64]> = StaticCell::new();
static HID_STATE: StaticCell<HidState<'static>> = StaticCell::new();
static MSC_STATE: StaticCell<MscState> = StaticCell::new();
static CDC_STATE: StaticCell<CdcAcmState<'static>> = StaticCell::new();

pub struct UsbCompositeDevice<'d> {
    pub device: UsbDevice<'d, OtgDriver<'d>>,
    pub hid_writer: HidWriter<'d, OtgDriver<'d>, 16>,
    pub msc: MscClass<'d, OtgDriver<'d>>,
}

pub struct UsbMscDevice<'d> {
    pub device: UsbDevice<'d, OtgDriver<'d>>,
    pub msc: MscClass<'d, OtgDriver<'d>>,
    pub cdc: Option<CdcAcmClass<'d, OtgDriver<'d>>>,
}

pub fn init_usb_composite(res: UsbOtgResources) -> UsbCompositeDevice<'static> {
    let ep_out_buffer = EP_OUT_BUF.init([0; 1024]);
    let usb = Usb::new(res.usb0, res.dp, res.dm);
    let driver = OtgDriver::new(usb, ep_out_buffer, OtgConfig::default());

    let mut usb_cfg = UsbConfig::new(0x16C0, 0x27DC);
    usb_cfg.manufacturer = Some("Ether-RS");
    usb_cfg.product = Some("T-Embed HID + SD MSC");
    usb_cfg.serial_number = Some("ETHERS3USB02");
    usb_cfg.max_power = 250;
    usb_cfg.max_packet_size_0 = 64;
    usb_cfg.composite_with_iads = false;
    usb_cfg.device_class = 0x00;
    usb_cfg.device_sub_class = 0x00;
    usb_cfg.device_protocol = 0x00;

    let mut builder = Builder::new(
        driver,
        usb_cfg,
        CONFIG_DESCRIPTOR.init([0; 256]),
        BOS_DESCRIPTOR.init([0; 64]),
        &mut [],
        CONTROL_BUF.init([0; 64]),
    );

    let hid_cfg = HidConfig {
        report_descriptor: COMPOSITE_HID_REPORT_DESCRIPTOR,
        request_handler: None,
        poll_ms: 10,
        max_packet_size: 16,
    };

    let hid_state = HID_STATE.init(HidState::new());
    let hid_writer = HidWriter::new(&mut builder, hid_state, hid_cfg);

    let msc_state = MSC_STATE.init(MscState::new());
    let msc = MscClass::new(&mut builder, msc_state);

    let device = builder.build();

    UsbCompositeDevice {
        device,
        hid_writer,
        msc,
    }
}

/// Initializes USB-OTG in persistent Mass Storage mode, optionally adding a CDC-ACM Serial CLI
/// interface on the same composite device when `include_cdc` is `true`.
pub fn init_usb_msc_mode(res: UsbOtgResources, include_cdc: bool) -> UsbMscDevice<'static> {
    let ep_out_buffer = EP_OUT_BUF.init([0; 1024]);
    let usb = Usb::new(res.usb0, res.dp, res.dm);
    let driver = OtgDriver::new(usb, ep_out_buffer, OtgConfig::default());

    let mut usb_cfg = UsbConfig::new(0x16C0, if include_cdc { 0x27DE } else { 0x27DD });
    usb_cfg.manufacturer = Some("Ether-RS");
    usb_cfg.product = Some(if include_cdc {
        "T-Embed SD MSC + CLI"
    } else {
        "T-Embed SD Storage"
    });
    usb_cfg.serial_number = Some("ETHERS3MSC01");
    usb_cfg.max_power = 250;
    usb_cfg.max_packet_size_0 = 64;
    if include_cdc {
        usb_cfg.composite_with_iads = true;
        usb_cfg.device_class = 0xEF;
        usb_cfg.device_sub_class = 0x02;
        usb_cfg.device_protocol = 0x01;
    } else {
        usb_cfg.composite_with_iads = false;
        usb_cfg.device_class = 0x00;
        usb_cfg.device_sub_class = 0x00;
        usb_cfg.device_protocol = 0x00;
    }

    let mut builder = Builder::new(
        driver,
        usb_cfg,
        CONFIG_DESCRIPTOR.init([0; 256]),
        BOS_DESCRIPTOR.init([0; 64]),
        &mut [],
        CONTROL_BUF.init([0; 64]),
    );

    let msc_state = MSC_STATE.init(MscState::new());
    let msc = MscClass::new(&mut builder, msc_state);

    let cdc = if include_cdc {
        let cdc_state = CDC_STATE.init(CdcAcmState::new());
        Some(CdcAcmClass::new(&mut builder, cdc_state, 64))
    } else {
        None
    };

    let device = builder.build();

    UsbMscDevice { device, msc, cdc }
}
