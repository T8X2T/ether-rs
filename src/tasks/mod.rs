#[cfg(feature = "has-audio")]
pub mod audio;
#[cfg(feature = "has-ble")]
pub mod ble;
pub mod cli;
#[cfg(any(
    feature = "has-nrf24",
    feature = "has-gps",
    feature = "has-grove-sensors"
))]
pub mod ext;
pub mod input;
#[cfg(feature = "has-ir")]
pub mod ir;
#[cfg(feature = "has-pn532")]
pub mod nfc;
#[cfg(feature = "has-cc1101")]
pub mod rf;
pub mod script;
#[cfg(feature = "has-sd")]
pub mod storage;
#[cfg(any(feature = "has-led", feature = "has-battery-gauge"))]
pub mod system;
pub mod ui;
#[cfg(feature = "has-usb")]
pub mod usb;
#[cfg(feature = "has-wifi")]
pub mod wifi;
