use crate::hal::board::{BQ25896_I2C_ADDR, BQ27220_I2C_ADDR, PowerGaugeDevices};
use embedded_hal_async::i2c::I2c as AsyncI2c;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChargeState {
    NotCharging,
    PreCharge,
    FastCharging,
    ChargeDone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BatteryTelemetry {
    pub voltage_mv: u16,
    pub current_ma: i16,
    pub soc_pct: u8,
    pub charge_state: ChargeState,
}

pub struct BatteryMonitor {
    devs: PowerGaugeDevices,
}

impl BatteryMonitor {
    pub fn new(devs: PowerGaugeDevices) -> Self {
        Self { devs }
    }

    pub async fn init(&mut self) {
        // BQ25896 REG02: enable continuous 1Hz ADC conversion (CONV_START=1 | CONV_RATE=1 -> 0xC0)
        let mut reg02 = [0u8; 1];
        if self
            .devs
            .pmic
            .write_read(BQ25896_I2C_ADDR, &[0x02], &mut reg02)
            .await
            .is_ok()
        {
            let _ = self
                .devs
                .pmic
                .write(BQ25896_I2C_ADDR, &[0x02, reg02[0] | 0xC0])
                .await;
        }

        // BQ25896 REG07: disable I2C watchdog timer (bits [5:4] = 00) so settings persist
        let mut reg07 = [0u8; 1];
        if self
            .devs
            .pmic
            .write_read(BQ25896_I2C_ADDR, &[0x07], &mut reg07)
            .await
            .is_ok()
        {
            let _ = self
                .devs
                .pmic
                .write(BQ25896_I2C_ADDR, &[0x07, reg07[0] & !0x30])
                .await;
        }
    }

    pub async fn read_telemetry(&mut self) -> BatteryTelemetry {
        let gauge_mv = self.read_gauge_u16(0x08).await.unwrap_or(0);
        let current_ma = self.read_gauge_u16(0x0C).await.unwrap_or(0) as i16;
        let gauge_soc = self.read_gauge_u16(0x2C).await.unwrap_or(0xFFFF);

        let pmic_vbat = self.read_pmic_vbat_mv().await.unwrap_or(0);
        let voltage_mv = if (2500..=4500).contains(&gauge_mv) {
            gauge_mv
        } else {
            pmic_vbat
        };

        let soc_pct = if gauge_soc <= 100 {
            gauge_soc as u8
        } else if voltage_mv >= 3300 {
            (((voltage_mv.clamp(3300, 4200) - 3300) as u32 * 100) / 900) as u8
        } else {
            0
        };

        let charge_state = self.read_pmic_charge_state().await;

        BatteryTelemetry {
            voltage_mv,
            current_ma,
            soc_pct,
            charge_state,
        }
    }

    async fn read_gauge_u16(&mut self, reg: u8) -> Option<u16> {
        let mut buf = [0u8; 2];
        self.devs
            .gauge
            .write_read(BQ27220_I2C_ADDR, &[reg], &mut buf)
            .await
            .ok()?;
        Some(u16::from_le_bytes(buf))
    }

    async fn read_pmic_vbat_mv(&mut self) -> Option<u16> {
        let mut reg0e = [0u8; 1];
        self.devs
            .pmic
            .write_read(BQ25896_I2C_ADDR, &[0x0E], &mut reg0e)
            .await
            .ok()?;
        let raw = (reg0e[0] & 0x7F) as u16;
        if raw == 0 {
            return None;
        }
        Some(2304 + raw * 20)
    }

    async fn read_pmic_charge_state(&mut self) -> ChargeState {
        let mut status = [0u8; 1];
        if self
            .devs
            .pmic
            .write_read(BQ25896_I2C_ADDR, &[0x0B], &mut status)
            .await
            .is_err()
        {
            return ChargeState::NotCharging;
        }
        match (status[0] >> 3) & 0x03 {
            0x01 => ChargeState::PreCharge,
            0x02 => ChargeState::FastCharging,
            0x03 => ChargeState::ChargeDone,
            _ => ChargeState::NotCharging,
        }
    }
}
