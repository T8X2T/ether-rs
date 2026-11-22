use super::ducky::BOOT_KEYBOARD_REPORT_DESCRIPTOR;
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

static EP_OUT_BUF: StaticCell<[u8; 256]> = StaticCell::new();
static CONFIG_DESCRIPTOR: StaticCell<[u8; 128]> = StaticCell::new();
static BOS_DESCRIPTOR: StaticCell<[u8; 64]> = StaticCell::new();
static CONTROL_BUF: StaticCell<[u8; 64]> = StaticCell::new();
static HID_STATE: StaticCell<HidState<'static>> = StaticCell::new();

pub struct UsbHidKeyboard<'d> {
    pub device: UsbDevice<'d, OtgDriver<'d>>,
    pub writer: HidWriter<'d, OtgDriver<'d>, 8>,
}

pub fn init_usb_hid(res: UsbOtgResources) -> UsbHidKeyboard<'static> {
    let ep_out_buffer = EP_OUT_BUF.init([0; 256]);
    let usb = Usb::new(res.usb0, res.dp, res.dm);
    let driver = OtgDriver::new(usb, ep_out_buffer, OtgConfig::default());

    let mut usb_cfg = UsbConfig::new(0x16C0, 0x27DB);
    usb_cfg.manufacturer = Some("Ether-RS");
    usb_cfg.product = Some("T-Embed HID Keyboard");
    usb_cfg.serial_number = Some("ETHERS3HID01");
    usb_cfg.max_power = 100;
    usb_cfg.max_packet_size_0 = 64;
    usb_cfg.composite_with_iads = false;
    usb_cfg.device_class = 0x00;
    usb_cfg.device_sub_class = 0x00;
    usb_cfg.device_protocol = 0x00;

    let mut builder = Builder::new(
        driver,
        usb_cfg,
        CONFIG_DESCRIPTOR.init([0; 128]),
        BOS_DESCRIPTOR.init([0; 64]),
        &mut [],
        CONTROL_BUF.init([0; 64]),
    );

    let hid_cfg = HidConfig {
        report_descriptor: BOOT_KEYBOARD_REPORT_DESCRIPTOR,
        request_handler: None,
        poll_ms: 10,
        max_packet_size: 8,
    };

    let state = HID_STATE.init(HidState::new());
    let writer = HidWriter::new(&mut builder, state, hid_cfg);
    let device = builder.build();

    UsbHidKeyboard { device, writer }
}
