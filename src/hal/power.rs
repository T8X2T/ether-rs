use crate::hal::board::{PowerGaugeDevices, SharedI2cBus};
use embassy_time::{Duration, Timer};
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
    pub power_mw: i32,
    pub soc_pct: u8,
    pub charge_state: ChargeState,
    pub temp_c_x10: Option<i16>,
    pub time_to_empty_min: Option<u16>,
    pub time_to_full_min: Option<u16>,
    pub vbus_mv: u16,
    pub vbus_attached: bool,
    pub ichg_limit_ma: u16,
    pub otg_enabled: bool,
}

pub struct BatteryMonitor {
    devs: PowerGaugeDevices,
    last_valid: Option<BatteryTelemetry>,
}

impl BatteryMonitor {
    pub fn new(devs: PowerGaugeDevices) -> Self {
        Self {
            devs,
            last_valid: None,
        }
    }

    pub fn i2c_bus(&self) -> &'static SharedI2cBus {
        self.devs.i2c_bus
    }

    /// Configures BQ25896 operating point (matching Bruce `pmic.cpp`) and ensures
    /// BQ27220 design capacity is 1300 mAh (matching Bruce `gauge.cpp`).
    pub async fn init(&mut self) -> Result<(), ()> {
        // BQ25896 REG07: disable I2C watchdog timer (bits [5:4] = 00) so settings persist.
        self.pmic_modify_reg(0x07, |r| r & !0x30).await?;
        // BQ25896 REG00: disable ILIM pin (bit 6 = 0), set input current limit = 3250 mA (0x3F).
        self.pmic_modify_reg(0x00, |r| (r & 0x80) | 0x3F).await?;
        // BQ25896 REG03: SYS_MIN = 3300 mV (0b011 << 1 = 0x06), OTG = 0, CHG_CONFIG = 1 (0x10).
        self.pmic_modify_reg(0x03, |r| (r & 0xC1) | 0x16).await?;
        // BQ25896 REG04: fast charge constant current = 832 mA (13 * 64 mA = 0x0D).
        self.pmic_modify_reg(0x04, |r| (r & 0x80) | 0x0D).await?;
        // BQ25896 REG05: precharge = 64 mA (0x0), termination = 64 mA (0x0).
        self.pmic_write_reg(0x05, 0x00).await?;
        // BQ25896 REG06: charge target voltage = 4208 mV (23 << 2 = 0x5C).
        self.pmic_modify_reg(0x06, |r| (r & 0x03) | 0x5C).await?;
        // BQ25896 REG02: enable continuous 1 Hz ADC conversion (CONV_START | CONV_RATE = 0xC0).
        self.pmic_modify_reg(0x02, |r| r | 0xC0).await?;
        // BQ25896 REG09: ensure BATFET is enabled (clear BATFET_DIS bit 5) so battery discharges
        // normally if waking from a USB-connected Power Off deep-sleep fallback.
        self.pmic_modify_reg(0x09, |r| r & !0x20).await?;

        // Best-effort programming of the board-configured gauge design capacity.
        let _ = self
            .ensure_gauge_design_capacity(self.devs.config.design_capacity_mah)
            .await;
        Ok(())
    }

    /// Toggles BQ25896 5V OTG boost output (`REG03` bit 5 `OTG_CONFIG`).
    pub async fn set_otg_boost(&mut self, enable: bool) -> Result<(), ()> {
        self.pmic_modify_reg(0x03, |r| {
            if enable {
                (r & !0x10) | 0x20
            } else {
                (r & !0x20) | 0x10
            }
        })
        .await
    }

    /// Enters BQ25896 ship mode (true hardware power off on battery): disables OTG boost,
    /// clears `BATFET_DLY` (`REG09` bit 3 = 0) for immediate disconnect, and sets `BATFET_DIS`
    /// (`REG09` bit 5 = 1). When USB VBUS is absent, power to VSYS/ESP32-S3 is cut immediately.
    pub async fn enter_ship_mode(&mut self) -> Result<(), ()> {
        let _ = self.set_otg_boost(false).await;
        self.pmic_modify_reg(0x09, |r| (r & !0x08) | 0x20).await
    }

    pub async fn read_telemetry(&mut self) -> Result<BatteryTelemetry, ()> {
        let gauge_mv = self.read_gauge_u16(0x08).await;
        let gauge_ma = self.read_gauge_u16(0x0C).await;
        let gauge_soc = self.read_gauge_u16(0x2C).await;
        let gauge_temp = self.read_gauge_u16(0x06).await;
        let gauge_tte = self.read_gauge_u16(0x16).await;
        let gauge_ttf = self.read_gauge_u16(0x18).await;

        let pmic_vbat = self.read_pmic_vbat_mv().await;
        let charge_state = self.read_pmic_charge_state().await;
        let pmic_vbus = self.read_pmic_vbus().await;
        let pmic_ichg = self.read_pmic_ichg_limit_ma().await;
        let pmic_otg = self.read_pmic_otg_enabled().await;

        // If both BQ27220 and BQ25896 fail I2C transactions, signal a bus error for recovery.
        if gauge_mv.is_err() && pmic_vbat.is_err() && charge_state.is_err() {
            return Err(());
        }

        let prev = self.last_valid;

        let g_mv = gauge_mv.unwrap_or(0);
        let p_mv = pmic_vbat.unwrap_or(0);
        let voltage_mv = if (2500..=4500).contains(&g_mv) {
            g_mv
        } else if let Some(last) = prev {
            // Preserve last valid BQ27220 voltage across a transient single-chip NACK instead of
            // jumping to BQ25896 ADC or 0 mV.
            last.voltage_mv
        } else {
            p_mv
        };

        let current_ma = match gauge_ma {
            Ok(raw) => raw as i16,
            Err(()) => prev.map_or(0, |last| last.current_ma),
        };

        let soc_raw = gauge_soc.unwrap_or(0xFFFF);
        let soc_pct = if soc_raw <= 100 {
            soc_raw as u8
        } else if let Some(last) = prev {
            // Preserve last valid BQ27220 SoC across a transient NACK instead of jumping to a
            // coarse linear voltage estimate.
            last.soc_pct
        } else if voltage_mv >= 3300 {
            (((voltage_mv.clamp(3300, 4200) - 3300) as u32 * 100) / 900) as u8
        } else {
            0
        };

        let resolved_charge_state = match charge_state {
            Ok(st) => st,
            Err(()) => prev.map_or(ChargeState::NotCharging, |last| last.charge_state),
        };

        let power_mw = crate::sys::bus_logic::compute_power_mw(voltage_mv, current_ma);
        let temp_c_x10 = match gauge_temp {
            Ok(raw) => crate::sys::bus_logic::bq27220_temp_dk_to_c_x10(raw),
            Err(()) => prev.and_then(|last| last.temp_c_x10),
        };
        let time_to_empty_min = match gauge_tte {
            Ok(raw) if raw < 0xFFFE => Some(raw),
            Ok(_) => None,
            Err(()) => prev.and_then(|last| last.time_to_empty_min),
        };
        let time_to_full_min = match gauge_ttf {
            Ok(raw) if raw < 0xFFFE => Some(raw),
            Ok(_) => None,
            Err(()) => prev.and_then(|last| last.time_to_full_min),
        };
        let (vbus_attached, vbus_mv) = match pmic_vbus {
            Ok(v) => v,
            Err(()) => prev.map_or((false, 0), |last| (last.vbus_attached, last.vbus_mv)),
        };
        let ichg_limit_ma = match pmic_ichg {
            Ok(ma) => ma,
            Err(()) => prev.map_or(832, |last| last.ichg_limit_ma),
        };
        let otg_enabled = match pmic_otg {
            Ok(en) => en,
            Err(()) => prev.is_some_and(|last| last.otg_enabled),
        };

        let telem = BatteryTelemetry {
            voltage_mv,
            current_ma,
            power_mw,
            soc_pct,
            charge_state: resolved_charge_state,
            temp_c_x10,
            time_to_empty_min,
            time_to_full_min,
            vbus_mv,
            vbus_attached,
            ichg_limit_ma,
            otg_enabled,
        };
        if (2500..=4500).contains(&telem.voltage_mv) {
            self.last_valid = Some(telem);
        }
        Ok(telem)
    }

    async fn pmic_read_reg(&mut self, reg: u8) -> Result<u8, ()> {
        let mut buf = [0u8; 1];
        self.devs
            .pmic
            .write_read(self.devs.config.pmic_i2c_addr, &[reg], &mut buf)
            .await
            .map_err(|_| ())?;
        Ok(buf[0])
    }

    async fn pmic_write_reg(&mut self, reg: u8, val: u8) -> Result<(), ()> {
        self.devs
            .pmic
            .write(self.devs.config.pmic_i2c_addr, &[reg, val])
            .await
            .map_err(|_| ())
    }

    async fn pmic_modify_reg<F: FnOnce(u8) -> u8>(&mut self, reg: u8, f: F) -> Result<(), ()> {
        let cur = self.pmic_read_reg(reg).await?;
        self.pmic_write_reg(reg, f(cur)).await
    }

    async fn read_gauge_u16(&mut self, reg: u8) -> Result<u16, ()> {
        let mut buf = [0u8; 2];
        self.devs
            .gauge
            .write_read(self.devs.config.gauge_i2c_addr, &[reg], &mut buf)
            .await
            .map_err(|_| ())?;
        Ok(u16::from_le_bytes(buf))
    }

    async fn write_gauge_u16(&mut self, reg: u8, val: u16) -> Result<(), ()> {
        let [lo, hi] = val.to_le_bytes();
        self.devs
            .gauge
            .write(self.devs.config.gauge_i2c_addr, &[reg, lo, hi])
            .await
            .map_err(|_| ())
    }

    async fn ensure_gauge_design_capacity(&mut self, cap_mah: u16) -> Result<(), ()> {
        let cur_cap = self.read_gauge_u16(0x3C).await?;
        if cur_cap == cap_mah {
            return Ok(());
        }

        let op_status = self.read_gauge_u16(0x3A).await?;
        let was_sealed = ((op_status >> 1) & 0x03) == 0b11;
        let mut unsealed = false;
        let mut cfgupdate_requested = false;

        let update_res: Result<(), ()> = async {
            if was_sealed {
                self.write_gauge_u16(0x00, 0x0414).await?;
                Timer::after(Duration::from_millis(2)).await;
                self.write_gauge_u16(0x00, 0x3672).await?;
                Timer::after(Duration::from_millis(2)).await;
                unsealed = true;
            }

            // Full-access + enter CFGUPDATE
            self.write_gauge_u16(0x00, 0xFFFF).await?;
            Timer::after(Duration::from_millis(2)).await;
            self.write_gauge_u16(0x00, 0xFFFF).await?;
            Timer::after(Duration::from_millis(2)).await;
            self.write_gauge_u16(0x00, 0x0090).await?;
            cfgupdate_requested = true;
            Timer::after(Duration::from_millis(2)).await;

            let mut entered = false;
            for _ in 0..10 {
                if let Ok(st) = self.read_gauge_u16(0x3A).await
                    && ((st >> 10) & 1) != 0
                {
                    entered = true;
                    break;
                }
                Timer::after(Duration::from_millis(50)).await;
            }
            if !entered {
                return Err(());
            }

            for ram_addr in [0x929Fu16, 0x929Du16] {
                self.write_gauge_u16(0x3E, ram_addr).await?;
                Timer::after(Duration::from_millis(2)).await;
                let chksum_len = self.read_gauge_u16(0x60).await?;
                self.write_gauge_u16(0x3E, ram_addr).await?;
                Timer::after(Duration::from_millis(2)).await;
                let old_val = self.read_gauge_u16(0x40).await?;
                let new_be = cap_mah.swap_bytes();
                self.write_gauge_u16(0x40, new_be).await?;
                Timer::after(Duration::from_millis(2)).await;
                let old_chk = (chksum_len & 0xFF) as u8;
                let new_chk = bq27220_checksum(old_chk, old_val, cap_mah);
                self.write_gauge_u16(0x60, (chksum_len & 0xFF00) | new_chk as u16)
                    .await?;
                Timer::after(Duration::from_millis(2)).await;
            }
            Ok(())
        }
        .await;

        // Always unwind CFGUPDATE (0x0091) and restore SEALED (0x0030) on error so
        // BQ27220 is never left halted or unsealed after transient I2C failures.
        let exit_res = if cfgupdate_requested {
            let res = self.write_gauge_u16(0x00, 0x0091).await;
            Timer::after(Duration::from_millis(2)).await;
            for _ in 0..10 {
                if let Ok(st) = self.read_gauge_u16(0x3A).await
                    && ((st >> 10) & 1) == 0
                {
                    break;
                }
                Timer::after(Duration::from_millis(50)).await;
            }
            res
        } else {
            Ok(())
        };

        if was_sealed && unsealed {
            let _ = self.write_gauge_u16(0x00, 0x0030).await;
        }
        update_res?;
        exit_res
    }

    async fn read_pmic_vbat_mv(&mut self) -> Result<u16, ()> {
        let reg0e = self.pmic_read_reg(0x0E).await?;
        let raw = (reg0e & 0x7F) as u16;
        if raw == 0 {
            return Err(());
        }
        Ok(2304 + raw * 20)
    }

    async fn read_pmic_charge_state(&mut self) -> Result<ChargeState, ()> {
        let status = self.pmic_read_reg(0x0B).await?;
        Ok(match (status >> 3) & 0x03 {
            0x01 => ChargeState::PreCharge,
            0x02 => ChargeState::FastCharging,
            0x03 => ChargeState::ChargeDone,
            _ => ChargeState::NotCharging,
        })
    }

    async fn read_pmic_vbus(&mut self) -> Result<(bool, u16), ()> {
        let reg11 = self.pmic_read_reg(0x11).await?;
        let attached = (reg11 & 0x80) != 0;
        let raw = (reg11 & 0x7F) as u16;
        let mv = if attached { 2600 + raw * 100 } else { 0 };
        Ok((attached, mv))
    }

    async fn read_pmic_ichg_limit_ma(&mut self) -> Result<u16, ()> {
        let reg04 = self.pmic_read_reg(0x04).await?;
        Ok(((reg04 & 0x7F) as u16) * 64)
    }

    async fn read_pmic_otg_enabled(&mut self) -> Result<bool, ()> {
        let reg03 = self.pmic_read_reg(0x03).await?;
        Ok((reg03 & 0x20) != 0)
    }
}

fn bq27220_checksum(old_chksum: u8, old_val: u16, new_val: u16) -> u8 {
    let old_sum = 255u16
        .wrapping_sub(old_chksum as u16)
        .wrapping_sub(old_val >> 8)
        .wrapping_sub(old_val & 0xFF)
        & 0xFF;
    let new_sum = (old_sum + (new_val >> 8) + (new_val & 0xFF)) & 0xFF;
    255u8.wrapping_sub(new_sum as u8)
}
