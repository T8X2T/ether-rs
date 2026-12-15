//! Zero-heap Grove I2C & GPIO external sensor drivers:
//! - BMP280 / BME280 (`0x76` / `0x77`): Temperature, Barometric Pressure, Humidity
//! - BH1750 (`0x23` / `0x5C`): Ambient Light (lux)
//! - INA219 (`0x40`): Bus Voltage & Shunt Current
//! - Raw Grove GPIO digital level monitor (`GPIO43` / `GPIO44` when idle)

pub const BMP_BME_ADDR_LO: u8 = 0x76;
pub const BMP_BME_ADDR_HI: u8 = 0x77;
pub const BH1750_ADDR_LO: u8 = 0x23;
pub const BH1750_ADDR_HI: u8 = 0x5C;
pub const INA219_ADDR: u8 = 0x40;

pub const CHIP_ID_BMP280: u8 = 0x58;
pub const CHIP_ID_BME280: u8 = 0x60;

/// Calibration trimming parameters for BMP280 / BME280 (Bosch datasheet).
#[derive(Clone, Copy, Debug, Default)]
pub struct Bme280Calib {
    pub dig_t1: u16,
    pub dig_t2: i16,
    pub dig_t3: i16,
    pub dig_p1: u16,
    pub dig_p2: i16,
    pub dig_p3: i16,
    pub dig_p4: i16,
    pub dig_p5: i16,
    pub dig_p6: i16,
    pub dig_p7: i16,
    pub dig_p8: i16,
    pub dig_p9: i16,
    pub dig_h1: u8,
    pub dig_h2: i16,
    pub dig_h3: u8,
    pub dig_h4: i16,
    pub dig_h5: i16,
    pub dig_h6: i8,
}

impl Bme280Calib {
    /// Parses the 24-byte `0x88..=0x9F` T/P calibration block + optional `0xA1` & `0xE1..=0xE7` H block.
    pub fn from_raw(tp: &[u8; 24], h1: u8, h_ext: Option<&[u8; 7]>) -> Self {
        let u16_le = |i: usize| u16::from_le_bytes([tp[i], tp[i + 1]]);
        let i16_le = |i: usize| i16::from_le_bytes([tp[i], tp[i + 1]]);
        let mut cal = Self {
            dig_t1: u16_le(0),
            dig_t2: i16_le(2),
            dig_t3: i16_le(4),
            dig_p1: u16_le(6),
            dig_p2: i16_le(8),
            dig_p3: i16_le(10),
            dig_p4: i16_le(12),
            dig_p5: i16_le(14),
            dig_p6: i16_le(16),
            dig_p7: i16_le(18),
            dig_p8: i16_le(20),
            dig_p9: i16_le(22),
            dig_h1: h1,
            dig_h2: 0,
            dig_h3: 0,
            dig_h4: 0,
            dig_h5: 0,
            dig_h6: 0,
        };
        if let Some(h) = h_ext {
            cal.dig_h2 = i16::from_le_bytes([h[0], h[1]]);
            cal.dig_h3 = h[2];
            cal.dig_h4 = ((h[3] as i16) << 4) | ((h[4] as i16) & 0x0F);
            cal.dig_h5 = ((h[5] as i16) << 4) | (((h[4] as i16) >> 4) & 0x0F);
            cal.dig_h6 = h[6] as i8;
        }
        cal
    }

    /// Returns `(temp_c_x100, t_fine)` using Bosch's 32-bit integer compensation formula.
    pub fn compensate_temp(&self, adc_t: i32) -> (i32, i32) {
        let var1 = (((adc_t >> 3) - ((self.dig_t1 as i32) << 1)) * (self.dig_t2 as i32)) >> 11;
        let t_diff = (adc_t >> 4) - (self.dig_t1 as i32);
        let var2 = (((t_diff * t_diff) >> 12) * (self.dig_t3 as i32)) >> 14;
        let t_fine = var1 + var2;
        let temp_c_x100 = (t_fine * 5 + 128) >> 8;
        (temp_c_x100, t_fine)
    }

    /// Returns barometric pressure in Pascals (Pa) using Bosch's 64-bit integer formula.
    pub fn compensate_press_pa(&self, adc_p: i32, t_fine: i32) -> u32 {
        let mut var1: i64 = (t_fine as i64) - 128_000;
        let mut var2: i64 = var1 * var1 * (self.dig_p6 as i64);
        var2 += (var1 * (self.dig_p5 as i64)) << 17;
        var2 += (self.dig_p4 as i64) << 35;
        var1 = ((var1 * var1 * (self.dig_p3 as i64)) >> 8) + ((var1 * (self.dig_p2 as i64)) << 12);
        var1 = (((1i64 << 47) + var1) * (self.dig_p1 as i64)) >> 33;
        if var1 == 0 {
            return 0;
        }
        let mut p: i64 = 1_048_576 - (adc_p as i64);
        p = (((p << 31) - var2) * 3125) / var1;
        var1 = ((self.dig_p9 as i64) * (p >> 13) * (p >> 13)) >> 25;
        var2 = ((self.dig_p8 as i64) * p) >> 19;
        p = ((p + var1 + var2) >> 8) + ((self.dig_p7 as i64) << 4);
        (p >> 8).max(0) as u32
    }

    /// Returns relative humidity in `0.01%` units (`0..=10000`) for BME280.
    pub fn compensate_hum_x100(&self, adc_h: i32, t_fine: i32) -> u16 {
        let mut v = t_fine - 76_800;
        v = ((((adc_h << 14) - ((self.dig_h4 as i32) << 20) - ((self.dig_h5 as i32) * v))
            + 16_384)
            >> 15)
            * (((((((v * (self.dig_h6 as i32)) >> 10)
                * (((v * (self.dig_h3 as i32)) >> 11) + 32_768))
                >> 10)
                + 2_097_152)
                * (self.dig_h2 as i32)
                + 8192)
                >> 14);
        v -= ((((v >> 15) * (v >> 15)) >> 7) * (self.dig_h1 as i32)) >> 4;
        let clamped = v.clamp(0, 419_430_400);
        // Convert Q22.10 %RH to %RH * 100
        let pct_x100 = (((clamped >> 12) as i64) * 100) >> 10;
        pct_x100.clamp(0, 10_000) as u16
    }
}

/// Converts raw 16-bit BH1750 reading to ambient light in `0.1 lux` units (`raw / 1.2`).
pub const fn bh1750_raw_to_lux_x10(raw: u16) -> u32 {
    ((raw as u32) * 100) / 12
}

/// Converts raw INA219 Bus Voltage register (`0x02`) to millivolts (`LSB = 4 mV`).
pub const fn ina219_bus_mv(raw: u16) -> u16 {
    (raw >> 3).saturating_mul(4)
}

/// Converts raw INA219 Shunt Voltage register (`0x01`) to milliamps assuming a standard `0.1 Ω` shunt (`10 uV / 0.1 Ω = 0.1 mA`).
pub const fn ina219_shunt_ma_0r1(raw: i16) -> i32 {
    (raw as i32) / 10
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExtSensorSnapshot {
    pub has_bme280: bool,
    pub has_bmp280: bool,
    pub bme_addr: u8,
    pub temp_c_x100: i32,
    pub press_hpa_x10: u32,
    pub hum_pct_x100: u16,
    pub has_bh1750: bool,
    pub bh1750_addr: u8,
    pub lux_x10: u32,
    pub has_ina219: bool,
    pub ina_bus_mv: u16,
    pub ina_shunt_ma: i32,
    pub grove_gpio_valid: bool,
    pub gpio43_high: bool,
    pub gpio44_high: bool,
}

#[cfg(target_arch = "xtensa")]
mod xtensa_impl {
    use super::*;
    use crate::hal::board::SharedI2cDevice;
    use embassy_time::{Duration, Timer};
    use embedded_hal_async::i2c::I2c;
    use esp_hal::{
        gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull},
        peripherals::{GPIO43, GPIO44},
    };

    async fn read_bme_or_bmp(
        i2c: &mut SharedI2cDevice,
        addr: u8,
        out: &mut ExtSensorSnapshot,
    ) -> bool {
        let mut id = [0u8; 1];
        if i2c.write_read(addr, &[0xD0], &mut id).await.is_err() {
            return false;
        }
        let is_bme = id[0] == CHIP_ID_BME280;
        let is_bmp = id[0] == CHIP_ID_BMP280;
        if !is_bme && !is_bmp {
            return false;
        }

        let mut tp = [0u8; 24];
        if i2c.write_read(addr, &[0x88], &mut tp).await.is_err() {
            return false;
        }
        let mut h1 = [0u8; 1];
        let mut h_ext = [0u8; 7];
        let h_opt = if is_bme
            && i2c.write_read(addr, &[0xA1], &mut h1).await.is_ok()
            && i2c.write_read(addr, &[0xE1], &mut h_ext).await.is_ok()
        {
            Some(&h_ext)
        } else {
            None
        };
        let cal = Bme280Calib::from_raw(&tp, h1[0], h_opt);

        // Trigger forced 1x oversampling measurement
        if is_bme {
            let _ = i2c.write(addr, &[0xF2, 0x01]).await; // ctrl_hum osrs_h = 1x
        }
        if i2c.write(addr, &[0xF4, 0x25]).await.is_err() {
            return false;
        }
        Timer::after(Duration::from_millis(12)).await;

        let mut raw = [0u8; 8];
        let read_len = if is_bme { 8 } else { 6 };
        if i2c
            .write_read(addr, &[0xF7], &mut raw[..read_len])
            .await
            .is_err()
        {
            return false;
        }
        let adc_p = ((raw[0] as i32) << 12) | ((raw[1] as i32) << 4) | ((raw[2] as i32) >> 4);
        let adc_t = ((raw[3] as i32) << 12) | ((raw[4] as i32) << 4) | ((raw[5] as i32) >> 4);
        let (temp_c_x100, t_fine) = cal.compensate_temp(adc_t);
        let press_pa = cal.compensate_press_pa(adc_p, t_fine);

        out.has_bme280 = is_bme;
        out.has_bmp280 = is_bmp;
        out.bme_addr = addr;
        out.temp_c_x100 = temp_c_x100;
        out.press_hpa_x10 = press_pa / 10;
        if is_bme {
            let adc_h = ((raw[6] as i32) << 8) | (raw[7] as i32);
            out.hum_pct_x100 = cal.compensate_hum_x100(adc_h, t_fine);
        }
        true
    }

    async fn read_bh1750(
        i2c: &mut SharedI2cDevice,
        addr: u8,
        out: &mut ExtSensorSnapshot,
    ) -> bool {
        // Power On + One-Time H-Resolution Mode (0x20)
        if i2c.write(addr, &[0x01]).await.is_err() {
            return false;
        }
        if i2c.write(addr, &[0x20]).await.is_err() {
            return false;
        }
        Timer::after(Duration::from_millis(125)).await;
        let mut buf = [0u8; 2];
        if i2c.read(addr, &mut buf).await.is_err() {
            return false;
        }
        let raw = u16::from_be_bytes(buf);
        out.has_bh1750 = true;
        out.bh1750_addr = addr;
        out.lux_x10 = bh1750_raw_to_lux_x10(raw);
        true
    }

    async fn read_ina219(i2c: &mut SharedI2cDevice, out: &mut ExtSensorSnapshot) -> bool {
        let mut bus_raw = [0u8; 2];
        let mut shunt_raw = [0u8; 2];
        if i2c.write_read(INA219_ADDR, &[0x02], &mut bus_raw).await.is_err() {
            return false;
        }
        if i2c
            .write_read(INA219_ADDR, &[0x01], &mut shunt_raw)
            .await
            .is_err()
        {
            return false;
        }
        out.has_ina219 = true;
        out.ina_bus_mv = ina219_bus_mv(u16::from_be_bytes(bus_raw));
        out.ina_shunt_ma = ina219_shunt_ma_0r1(i16::from_be_bytes(shunt_raw));
        true
    }

    /// Probes BMP280/BME280, BH1750, and INA219 on shared `I2C_BUS` (`SDA=8, SCL=18`)
    /// and optionally samples Grove `GPIO43`/`GPIO44` digital levels when `read_grove_gpio` is true.
    pub async fn probe_and_read_sensors(
        i2c: &mut SharedI2cDevice,
        read_grove_gpio: bool,
    ) -> ExtSensorSnapshot {
        let mut snap = ExtSensorSnapshot::default();
        if !read_bme_or_bmp(i2c, BMP_BME_ADDR_LO, &mut snap).await {
            let _ = read_bme_or_bmp(i2c, BMP_BME_ADDR_HI, &mut snap).await;
        }
        if !read_bh1750(i2c, BH1750_ADDR_LO, &mut snap).await {
            let _ = read_bh1750(i2c, BH1750_ADDR_HI, &mut snap).await;
        }
        let _ = read_ina219(i2c, &mut snap).await;

        if read_grove_gpio {
            // Sample GPIO43/GPIO44 briefly, then immediately re-park GPIO44 HIGH / GPIO43 LOW for SPI2 safety.
            let in43 = Input::new(
                unsafe { GPIO43::steal() },
                InputConfig::default().with_pull(Pull::None),
            );
            let in44 = Input::new(
                unsafe { GPIO44::steal() },
                InputConfig::default().with_pull(Pull::Up),
            );
            snap.grove_gpio_valid = true;
            snap.gpio43_high = in43.is_high();
            snap.gpio44_high = in44.is_high();
            drop(in43);
            drop(in44);
            let _ = Output::new(unsafe { GPIO44::steal() }, Level::High, OutputConfig::default());
            let _ = Output::new(unsafe { GPIO43::steal() }, Level::Low, OutputConfig::default());
        }
        snap
    }
}

#[cfg(target_arch = "xtensa")]
pub use xtensa_impl::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bme280_bosch_datasheet_compensation_math() {
        // Official Bosch BME280 datasheet reference calibration & ADC sample values
        let cal = Bme280Calib {
            dig_t1: 27504,
            dig_t2: 26435,
            dig_t3: -1000,
            dig_p1: 36477,
            dig_p2: -10685,
            dig_p3: 3024,
            dig_p4: 2855,
            dig_p5: 140,
            dig_p6: -7,
            dig_p7: 15500,
            dig_p8: -14600,
            dig_p9: 6000,
            dig_h1: 75,
            dig_h2: 365,
            dig_h3: 0,
            dig_h4: 300,
            dig_h5: 50,
            dig_h6: 30,
        };
        let (temp_x100, t_fine) = cal.compensate_temp(519_888);
        assert_eq!(temp_x100, 2508); // 25.08 C
        let press_pa = cal.compensate_press_pa(415_148, t_fine);
        assert!((100_650..=100_660).contains(&press_pa)); // ~1006.53 hPa
        let hum_x100 = cal.compensate_hum_x100(28_000, t_fine);
        assert!(hum_x100 <= 10_000);
    }

    #[test]
    fn bh1750_and_ina219_conversions() {
        assert_eq!(bh1750_raw_to_lux_x10(120), 1000); // 100.0 lux
        assert_eq!(bh1750_raw_to_lux_x10(600), 5000); // 500.0 lux
        assert_eq!(ina219_bus_mv(1000 << 3), 4000); // 4.000 V
        assert_eq!(ina219_shunt_ma_0r1(2500), 250); // 250 mA across 0.1 ohm
    }
}
