pub mod audio;
pub mod ble;
pub mod cli;
pub mod ext;
pub mod ir;
pub mod nfc;
pub mod nrf24;
pub mod rf;
pub mod script;
pub mod usb;
pub mod wifi;

#[cfg(feature = "has-audio")]
pub use audio::mic as audio_mic;
#[cfg(all(feature = "has-ble", target_arch = "xtensa"))]
pub use ble::hci as ble_hci;
#[cfg(feature = "has-ir")]
pub use ir::rmt_ir as ir_rmt;
#[cfg(all(feature = "has-pn532", target_arch = "xtensa"))]
pub use nfc::pn532 as pn532_hardware;
#[cfg(feature = "has-cc1101")]
pub use rf::rmt_subghz as subghz_rmt;
#[cfg(all(feature = "has-usb", target_arch = "xtensa"))]
pub use usb::hid as usb_hid;
#[cfg(all(feature = "has-wifi", target_arch = "xtensa"))]
pub use wifi::sniffer as wifi_sniffer;
