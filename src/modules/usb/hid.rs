use super::{
    ducky::COMPOSITE_HID_REPORT_DESCRIPTOR,
    msc::{MscClass, MscState},
};
use crate::hal::board::UsbOtgResources;
use embassy_usb::{
    Builder, Config as UsbConfig, UsbDevice,
    class::hid::{Config as HidConfig, HidWriter, State as HidState},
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

pub struct UsbCompositeDevice<'d> {
    pub device: UsbDevice<'d, OtgDriver<'d>>,
    pub hid_writer: HidWriter<'d, OtgDriver<'d>, 16>,
    pub msc: MscClass<'d, OtgDriver<'d>>,
}

#[cfg(feature = "has-sd")]
pub struct UsbMscOnlyDevice<'d> {
    pub device: UsbDevice<'d, OtgDriver<'d>>,
    pub msc: MscClass<'d, OtgDriver<'d>>,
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

/// Initializes pure single-interface USB-OTG Mass Storage (no HID/CDC composite overhead).
#[cfg(feature = "has-sd")]
pub fn init_usb_msc_only(res: UsbOtgResources) -> UsbMscOnlyDevice<'static> {
    let ep_out_buffer = EP_OUT_BUF.init([0; 1024]);
    let usb = Usb::new(res.usb0, res.dp, res.dm);
    let driver = OtgDriver::new(usb, ep_out_buffer, OtgConfig::default());

    let mut usb_cfg = UsbConfig::new(0x16C0, 0x27DD);
    usb_cfg.manufacturer = Some("Ether-RS");
    usb_cfg.product = Some("T-Embed SD Storage");
    usb_cfg.serial_number = Some("ETHERS3MSC01");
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

    let msc_state = MSC_STATE.init(MscState::new());
    let msc = MscClass::new(&mut builder, msc_state);

    let device = builder.build();

    UsbMscOnlyDevice { device, msc }
}
