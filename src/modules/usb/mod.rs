pub mod ducky;
#[cfg(all(target_arch = "xtensa", feature = "has-usb"))]
pub mod hid;
pub mod keymap;
#[cfg(feature = "has-usb")]
pub mod msc;
