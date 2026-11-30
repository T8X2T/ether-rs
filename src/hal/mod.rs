#[cfg(target_arch = "xtensa")]
pub mod board;
pub mod display;
pub mod input;
pub mod led;
#[cfg(target_arch = "xtensa")]
pub mod power;
