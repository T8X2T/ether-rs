use crate::board::{BQ25896_I2C_ADDR, BQ27220_I2C_ADDR, PowerGaugeDevices};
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

    pub async fn read_telemetry(&mut self) -> BatteryTelemetry {
        let voltage_mv = self.read_gauge_u16(0x08).await.unwrap_or(0);
        let current_ma = self.read_gauge_u16(0x0C).await.unwrap_or(0) as i16;
        let soc_pct = self.read_gauge_u16(0x2C).await.unwrap_or(0).min(100) as u8;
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
