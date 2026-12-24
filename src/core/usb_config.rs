//! Persistent USB configuration (Mass Storage + Serial CLI toggles).
//!
//! Serialized into a deterministic, versioned 8-byte record with magic and checksum,
//! and stored in a dedicated ESP32-S3 internal flash sector so settings survive reboots
//! even when the SD card is detached.

pub const USB_CONFIG_MAGIC: [u8; 4] = *b"USBC";
pub const USB_CONFIG_VERSION: u8 = 1;
pub const USB_CONFIG_BYTES: usize = 8;
pub const SKIP_MSC_ONCE_MAGIC: u32 = 0x534B_4950; // "SKIP"

const FLAG_USB_MSC: u8 = 1 << 0;
const FLAG_SERIAL_CLI: u8 = 1 << 1;

/// Pure boot-gate predicate: enters Dedicated USB Storage Mode iff enabled in flash config
/// and the one-shot RTC `SKIP_MSC_ONCE` flag was not set by a prior EXIT reboot.
#[allow(dead_code)]
pub const fn should_enter_dedicated_msc(cfg: UsbConfig, skip_msc_once: bool) -> bool {
    cfg.usb_msc_enabled && !skip_msc_once
}

/// Pure RTC scratch-register helper (shared between hardware `LPWR::store0` and host tests).
pub fn take_skip_msc_once_from_reg(reg_val: &mut u32) -> bool {
    if *reg_val == SKIP_MSC_ONCE_MAGIC {
        *reg_val = 0;
        true
    } else {
        false
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UsbConfig {
    pub usb_msc_enabled: bool,
    pub serial_cli_enabled: bool,
}

impl Default for UsbConfig {
    fn default() -> Self {
        Self {
            usb_msc_enabled: false,
            serial_cli_enabled: true,
        }
    }
}

impl UsbConfig {
    pub const fn new(usb_msc_enabled: bool, serial_cli_enabled: bool) -> Self {
        Self {
            usb_msc_enabled,
            serial_cli_enabled,
        }
    }

    const fn checksum(version: u8, flags: u8) -> u8 {
        USB_CONFIG_MAGIC[0]
            ^ USB_CONFIG_MAGIC[1]
            ^ USB_CONFIG_MAGIC[2]
            ^ USB_CONFIG_MAGIC[3]
            ^ version
            ^ flags
            ^ 0xA5
    }

    pub const fn to_bytes(self) -> [u8; USB_CONFIG_BYTES] {
        let mut flags = 0u8;
        if self.usb_msc_enabled {
            flags |= FLAG_USB_MSC;
        }
        if self.serial_cli_enabled {
            flags |= FLAG_SERIAL_CLI;
        }
        let cksum = Self::checksum(USB_CONFIG_VERSION, flags);
        [
            USB_CONFIG_MAGIC[0],
            USB_CONFIG_MAGIC[1],
            USB_CONFIG_MAGIC[2],
            USB_CONFIG_MAGIC[3],
            USB_CONFIG_VERSION,
            flags,
            cksum,
            !cksum,
        ]
    }

    pub fn from_bytes(raw: &[u8]) -> Option<Self> {
        if raw.len() < USB_CONFIG_BYTES {
            return None;
        }
        if raw[0..4] != USB_CONFIG_MAGIC {
            return None;
        }
        let version = raw[4];
        if version != USB_CONFIG_VERSION {
            return None;
        }
        let flags = raw[5];
        if (flags & !(FLAG_USB_MSC | FLAG_SERIAL_CLI)) != 0 {
            return None;
        }
        let cksum = Self::checksum(version, flags);
        if raw[6] != cksum || raw[7] != !cksum {
            return None;
        }
        Some(Self {
            usb_msc_enabled: (flags & FLAG_USB_MSC) != 0,
            serial_cli_enabled: (flags & FLAG_SERIAL_CLI) != 0,
        })
    }
}

#[cfg(target_arch = "xtensa")]
mod flash_store {
    use super::*;
    use embedded_storage::nor_flash::{NorFlash, ReadNorFlash};
    use esp_storage::FlashStorage;

    /// Dedicated 4 KiB flash sector at the end of the standard 24 KiB NVS partition (`0x9000..0xF000`),
    /// clear of the bootloader, partition table, NVS header, `phy_init` (`0xF000`), and `app0` (`0x10000`).
    const USB_CONFIG_FLASH_OFFSET: u32 = 0xE000;
    const FLASH_SECTOR_SIZE: u32 = 4096;

    /// Sets the one-shot RTC scratch flag (`LPWR::store7`, unused by ESP-IDF bootloader and `esp-hal`)
    /// so the next `software_reset()` skips Dedicated USB Storage Mode.
    pub fn set_skip_msc_once() {
        // SAFETY: `LPWR::store7` is an unused 32-bit RTC scratch register; writing a 32-bit magic
        // value has no side effects on other RTC peripherals.
        esp_hal::peripherals::LPWR::regs()
            .store7()
            .write(|w| unsafe { w.bits(SKIP_MSC_ONCE_MAGIC) });
    }

    /// Explicitly clears `LPWR::store7` to `0` so no stale magic persists across reset cycles.
    pub fn clear_skip_msc_once() {
        // SAFETY: `LPWR::store7` is a dedicated 32-bit RTC scratch register; zeroing it is safe.
        esp_hal::peripherals::LPWR::regs()
            .store7()
            .write(|w| unsafe { w.bits(0) });
    }

    /// Reads the raw `LPWR::store7` register and clears it if it matches `SKIP_MSC_ONCE_MAGIC`.
    /// Returns `(raw_before_clear, was_set)`.
    pub fn take_skip_msc_once_with_raw() -> (u32, bool) {
        let store7 = esp_hal::peripherals::LPWR::regs().store7();
        let raw = store7.read().bits();
        let mut val = raw;
        if take_skip_msc_once_from_reg(&mut val) {
            // SAFETY: Single-owner boot-time clear of the `LPWR::store7` RTC scratch register.
            store7.write(|w| unsafe { w.bits(val) });
            (raw, true)
        } else {
            (raw, false)
        }
    }

    /// Soft-disconnects USB-OTG by asserting `USB0.dctl.sftdiscon = 1` (drops D+ pull-up).
    /// MUST be called BEFORE dropping `UsbDevice`/`OtgDriver`, while `USB0` peripheral clock is enabled!
    pub fn soft_disconnect_usb_otg() {
        esp_hal::peripherals::USB0::regs()
            .dctl()
            .modify(|_, w| w.sftdiscon().set_bit());
    }

    /// Restores the ESP32-S3 internal USB PHY routing back to hardware `USB_SERIAL_JTAG`.
    ///
    /// Touches only RTC `LPWR.usb_conf` and `USB_WRAP.otg_conf` (safe even after `USB0` clock is gated).
    pub fn restore_usb_serial_jtag_phy() {
        esp_hal::peripherals::LPWR::regs().usb_conf().modify(|_, w| {
            w.sw_hw_usb_phy_sel().clear_bit();
            w.sw_usb_phy_sel().clear_bit()
        });
        esp_hal::peripherals::USB_WRAP::regs()
            .otg_conf()
            .modify(|_, w| {
                w.usb_pad_enable().clear_bit();
                w.phy_sel().clear_bit()
            });
    }

    #[repr(C, align(4))]
    struct AlignedConfig([u8; USB_CONFIG_BYTES]);

    /// Reads `UsbConfig` from internal flash, falling back to `UsbConfig::default()` if erased/corrupt.
    pub fn load_from_flash() -> UsbConfig {
        let mut flash = FlashStorage::new();
        let mut buf = AlignedConfig([0xFFu8; USB_CONFIG_BYTES]);
        if flash.read(USB_CONFIG_FLASH_OFFSET, &mut buf.0).is_ok() {
            UsbConfig::from_bytes(&buf.0).unwrap_or_default()
        } else {
            UsbConfig::default()
        }
    }

    /// Erases the dedicated 4 KiB flash sector and writes `UsbConfig`. Returns `true` on success.
    pub fn save_to_flash(cfg: UsbConfig) -> bool {
        let mut flash = FlashStorage::new();
        let aligned = AlignedConfig(cfg.to_bytes());
        flash
            .erase(
                USB_CONFIG_FLASH_OFFSET,
                USB_CONFIG_FLASH_OFFSET + FLASH_SECTOR_SIZE,
            )
            .is_ok()
            && flash.write(USB_CONFIG_FLASH_OFFSET, &aligned.0).is_ok()
    }
}

#[cfg(target_arch = "xtensa")]
pub use flash_store::{
    clear_skip_msc_once, load_from_flash, restore_usb_serial_jtag_phy, save_to_flash,
    set_skip_msc_once, soft_disconnect_usb_otg, take_skip_msc_once_with_raw,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usb_config_defaults() {
        let cfg = UsbConfig::default();
        assert!(!cfg.usb_msc_enabled);
        assert!(cfg.serial_cli_enabled);
    }

    #[test]
    fn usb_config_all_four_roundtrips() {
        for msc in [false, true] {
            for cli in [false, true] {
                let cfg = UsbConfig::new(msc, cli);
                let bytes = cfg.to_bytes();
                assert_eq!(&bytes[0..4], &USB_CONFIG_MAGIC);
                assert_eq!(bytes[4], USB_CONFIG_VERSION);
                assert_eq!(UsbConfig::from_bytes(&bytes), Some(cfg));
            }
        }
    }

    #[test]
    fn usb_config_rejects_corrupted_magic_version_flags_and_checksum() {
        let valid = UsbConfig::new(true, false).to_bytes();

        let mut bad_magic = valid;
        bad_magic[0] = b'X';
        assert_eq!(UsbConfig::from_bytes(&bad_magic), None);

        let mut bad_version = valid;
        bad_version[4] = 99;
        assert_eq!(UsbConfig::from_bytes(&bad_version), None);

        let mut bad_flags = valid;
        bad_flags[5] = 0x80;
        assert_eq!(UsbConfig::from_bytes(&bad_flags), None);

        let mut bad_cksum = valid;
        bad_cksum[6] ^= 0x01;
        assert_eq!(UsbConfig::from_bytes(&bad_cksum), None);

        let mut bad_inv_cksum = valid;
        bad_inv_cksum[7] ^= 0x01;
        assert_eq!(UsbConfig::from_bytes(&bad_inv_cksum), None);

        // Erased flash (0xFF) must be rejected cleanly
        assert_eq!(UsbConfig::from_bytes(&[0xFF; USB_CONFIG_BYTES]), None);
    }

    #[test]
    fn usb_config_rejects_short_slices() {
        let valid = UsbConfig::default().to_bytes();
        for len in 0..USB_CONFIG_BYTES {
            assert_eq!(UsbConfig::from_bytes(&valid[..len]), None);
        }
    }

    #[test]
    fn boot_gate_and_rtc_skip_msc_once_logic() {
        let msc_off = UsbConfig::new(false, true);
        let msc_on = UsbConfig::new(true, true);

        // MSC OFF never enters dedicated USB storage mode
        assert!(!should_enter_dedicated_msc(msc_off, false));
        assert!(!should_enter_dedicated_msc(msc_off, true));

        // MSC ON enters iff SKIP_MSC_ONCE was not set
        assert!(should_enter_dedicated_msc(msc_on, false));
        assert!(!should_enter_dedicated_msc(msc_on, true));

        // One-shot RTC register clears itself on first read
        let mut reg = SKIP_MSC_ONCE_MAGIC;
        assert!(take_skip_msc_once_from_reg(&mut reg));
        assert_eq!(reg, 0);
        assert!(!take_skip_msc_once_from_reg(&mut reg));

        // Random/power-on garbage in RTC register does not falsely skip MSC
        let mut garbage = 0xDEAD_BEEFu32;
        assert!(!take_skip_msc_once_from_reg(&mut garbage));
        assert_eq!(garbage, 0xDEAD_BEEF);

        // Repeated EXIT -> Main Menu -> reboot -> Dedicated MSC cycles never wedge the flag
        let mut rtc_reg = 0u32;
        for _ in 0..3 {
            // Boot into Dedicated MSC
            assert!(!take_skip_msc_once_from_reg(&mut rtc_reg));
            assert!(should_enter_dedicated_msc(msc_on, false));
            // EXIT sets one-shot magic
            rtc_reg = SKIP_MSC_ONCE_MAGIC;
            // Next boot consumes magic and enters Main Menu
            let skipped = take_skip_msc_once_from_reg(&mut rtc_reg);
            assert!(skipped);
            assert_eq!(rtc_reg, 0);
            assert!(!should_enter_dedicated_msc(msc_on, skipped));
        }
    }
}
