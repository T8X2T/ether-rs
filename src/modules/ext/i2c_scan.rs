//! Pure `no_std` I2C0 7-bit bus scanner model (`0x08..=0x77`) and known-chip lookup table.

use core::fmt::Write as _;
use heapless::String;

pub const I2C_SCAN_MIN_ADDR: u8 = 0x08;
pub const I2C_SCAN_MAX_ADDR: u8 = 0x77;
pub const I2C_SCAN_MAX_DEVICES: usize = 32;

/// Returns a human-readable label for common on-board and Grove/maker 7-bit I2C addresses.
pub const fn known_i2c_chip_name(addr: u8) -> &'static str {
    match addr {
        0x24 => "PN532 NFC",
        0x55 => "BQ27220 Gauge",
        0x6B => "BQ25896 PMIC",
        0x23 | 0x5C => "BH1750 Lux",
        0x40 => "INA219 / HTU21",
        0x3C | 0x3D => "SSD1306 OLED",
        0x48 => "ADS1115 / TMP102",
        0x68 => "DS3231 / MPU6050",
        0x76 | 0x77 => "BME280 / BMP280",
        0x20..=0x27 => "PCF8574 / MCP23017",
        0x50..=0x57 => "AT24Cxx EEPROM",
        _ => "Unknown",
    }
}

/// Bounded `.bss`-backed snapshot of an I2C0 7-bit address scan.
#[derive(Clone, Copy, Debug)]
pub struct I2cScanResult {
    pub addrs: [u8; I2C_SCAN_MAX_DEVICES],
    pub count: u8,
    pub scanning: bool,
    pub scan_runs: u16,
}

impl Default for I2cScanResult {
    fn default() -> Self {
        Self::new()
    }
}

impl I2cScanResult {
    pub const fn new() -> Self {
        Self {
            addrs: [0; I2C_SCAN_MAX_DEVICES],
            count: 0,
            scanning: false,
            scan_runs: 0,
        }
    }

    pub fn reset(&mut self) {
        self.addrs = [0; I2C_SCAN_MAX_DEVICES];
        self.count = 0;
    }

    /// Inserts a valid 7-bit I2C address (`0x08..=0x77`) in ascending order without duplicates.
    /// Returns `true` if inserted, `false` if out-of-range, already present, or full.
    pub fn push_addr(&mut self, addr: u8) -> bool {
        if !(I2C_SCAN_MIN_ADDR..=I2C_SCAN_MAX_ADDR).contains(&addr) {
            return false;
        }
        let len = (self.count as usize).min(I2C_SCAN_MAX_DEVICES);
        let mut insert_at = len;
        for i in 0..len {
            if self.addrs[i] == addr {
                return false;
            }
            if self.addrs[i] > addr {
                insert_at = i;
                break;
            }
        }
        if len >= I2C_SCAN_MAX_DEVICES {
            return false;
        }
        let mut j = len;
        while j > insert_at {
            self.addrs[j] = self.addrs[j - 1];
            j -= 1;
        }
        self.addrs[insert_at] = addr;
        self.count = (len + 1) as u8;
        true
    }

    pub fn as_slice(&self) -> &[u8] {
        let len = (self.count as usize).min(I2C_SCAN_MAX_DEVICES);
        &self.addrs[..len]
    }
}

/// Formats a single scan row as `0xXX  <Chip Name>`.
pub fn format_entry(addr: u8, out: &mut String<32>) {
    out.clear();
    let _ = write!(out, "0x{:02X}  {}", addr, known_i2c_chip_name(addr));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_chip_lookup_covers_onboard_grove_and_ranges() {
        assert_eq!(known_i2c_chip_name(0x24), "PN532 NFC");
        assert_eq!(known_i2c_chip_name(0x55), "BQ27220 Gauge");
        assert_eq!(known_i2c_chip_name(0x6B), "BQ25896 PMIC");
        assert_eq!(known_i2c_chip_name(0x23), "BH1750 Lux");
        assert_eq!(known_i2c_chip_name(0x5C), "BH1750 Lux");
        assert_eq!(known_i2c_chip_name(0x40), "INA219 / HTU21");
        assert_eq!(known_i2c_chip_name(0x3C), "SSD1306 OLED");
        assert_eq!(known_i2c_chip_name(0x3D), "SSD1306 OLED");
        assert_eq!(known_i2c_chip_name(0x48), "ADS1115 / TMP102");
        assert_eq!(known_i2c_chip_name(0x68), "DS3231 / MPU6050");
        assert_eq!(known_i2c_chip_name(0x76), "BME280 / BMP280");
        assert_eq!(known_i2c_chip_name(0x77), "BME280 / BMP280");
        assert_eq!(known_i2c_chip_name(0x20), "PCF8574 / MCP23017");
        assert_eq!(known_i2c_chip_name(0x27), "PCF8574 / MCP23017");
        assert_eq!(known_i2c_chip_name(0x50), "AT24Cxx EEPROM");
        assert_eq!(known_i2c_chip_name(0x57), "AT24Cxx EEPROM");
        assert_eq!(known_i2c_chip_name(0x11), "Unknown");
    }

    #[test]
    fn scan_result_deduplicates_sorts_and_saturates_cleanly() {
        let mut res = I2cScanResult::new();
        assert!(!res.push_addr(0x00));
        assert!(!res.push_addr(0x07));
        assert!(!res.push_addr(0x78));

        assert!(res.push_addr(0x6B));
        assert!(res.push_addr(0x24));
        assert!(res.push_addr(0x55));
        assert!(!res.push_addr(0x55));
        assert_eq!(res.as_slice(), &[0x24, 0x55, 0x6B]);

        res.reset();
        assert!(res.as_slice().is_empty());

        for addr in I2C_SCAN_MIN_ADDR..(I2C_SCAN_MIN_ADDR + I2C_SCAN_MAX_DEVICES as u8) {
            assert!(res.push_addr(addr));
        }
        assert_eq!(res.as_slice().len(), I2C_SCAN_MAX_DEVICES);
        assert!(!res.push_addr(0x76));
    }

    #[test]
    fn format_entry_formats_hex_and_label() {
        let mut line: String<32> = String::new();
        format_entry(0x24, &mut line);
        assert_eq!(line.as_str(), "0x24  PN532 NFC");
        format_entry(0x09, &mut line);
        assert_eq!(line.as_str(), "0x09  Unknown");
    }
}
