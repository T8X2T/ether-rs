//! System background tasks: PMIC/fuel gauge monitor, SoC temperature sensor, and board RGB LED controller.

#[cfg(feature = "has-battery-gauge")]
use crate::{
    boards::board::PowerGaugeDevices,
    hal::{board::recover_i2c0_runtime, power::BatteryMonitor},
    sys::bus::{
        BATTERY_TELEMETRY, POWER_COMMANDS, POWER_OFF_DONE, PowerCommand, WDT_FEED_SIGNAL,
        i2c_recovery_backoff_ticks,
    },
};
#[cfg(feature = "has-led")]
use crate::{
    boards::board::{LED_COUNT, LedDevice, LedPin, LedTxChannel},
    hal::led::{LedBrightness, LedControllerState, Rgb},
    sys::bus::{
        LED_COMMANDS, LED_CONFIG_READY, LED_RMT_RELEASED, LED_RMT_RETURN, LedCommand,
        RMT_BORROW_STATE, RmtBorrowState, SendCh0,
    },
};
#[cfg(feature = "has-led")]
use embassy_futures::select::{Either, select};
use crate::sys::{
    bus::{TELEMETRY_SNAPSHOT, store_soc_temp_c_x10},
    bus_logic::{celsius_to_decidegrees, tsens_raw_to_celsius},
};
#[cfg(feature = "has-battery-gauge")]
use embassy_futures::select::{Either3, select3};
#[cfg(feature = "has-battery-gauge")]
use embassy_time::Instant;
use embassy_time::{Duration, Timer};
use esp_hal::peripherals::SENS;
#[cfg(feature = "has-battery-gauge")]
use esp_hal::{peripherals::TIMG0, timer::timg::Wdt};
#[cfg(any(feature = "has-battery-gauge", feature = "has-led"))]
use esp_println::println;

/// ESP32-S3 on-chip temperature sensor driver (`SENS.SAR_TSENS_CTRL`, TRM Section 39.4).
pub struct SocTempSensor<'d> {
    _sens: SENS<'d>,
}

impl<'d> SocTempSensor<'d> {
    pub fn new(sens: SENS<'d>) -> Self {
        let regs = SENS::regs();
        regs.sar_peri_reset_conf()
            .modify(|_, w| w.sar_tsens_reset().clear_bit());
        regs.sar_tsens_ctrl().modify(|_, w| {
            // SAFETY: `6` is the ESP32-S3 TRM default 8-bit TSENS clock divider.
            unsafe { w.sar_tsens_clk_div().bits(6) }
                .sar_tsens_in_inv()
                .clear_bit()
                .sar_tsens_power_up_force()
                .set_bit()
                .sar_tsens_power_up()
                .clear_bit()
                .sar_tsens_dump_out()
                .clear_bit()
        });
        regs.sar_peri_clk_gate_conf()
            .modify(|_, w| w.tsens_clk_en().clear_bit());
        Self { _sens: sens }
    }

    pub async fn sample_c_x10(&mut self) -> Option<i16> {
        struct TsensPowerGuard;
        impl Drop for TsensPowerGuard {
            fn drop(&mut self) {
                let regs = SENS::regs();
                regs.sar_tsens_ctrl().modify(|_, w| {
                    w.sar_tsens_dump_out()
                        .clear_bit()
                        .sar_tsens_power_up()
                        .clear_bit()
                });
                regs.sar_peri_clk_gate_conf()
                    .modify(|_, w| w.tsens_clk_en().clear_bit());
            }
        }

        let regs = SENS::regs();
        regs.sar_peri_clk_gate_conf()
            .modify(|_, w| w.tsens_clk_en().set_bit());
        let _power_guard = TsensPowerGuard;
        regs.sar_tsens_ctrl().modify(|_, w| {
            w.sar_tsens_power_up_force()
                .set_bit()
                .sar_tsens_power_up()
                .set_bit()
                .sar_tsens_dump_out()
                .clear_bit()
        });
        Timer::after(Duration::from_micros(300)).await;
        regs.sar_tsens_ctrl()
            .modify(|_, w| w.sar_tsens_dump_out().set_bit());

        let mut raw = None;
        for _ in 0..40 {
            let r = regs.sar_tsens_ctrl().read();
            if r.sar_tsens_ready().bit_is_set() {
                raw = Some(r.sar_tsens_out().bits());
                break;
            }
            Timer::after(Duration::from_micros(50)).await;
        }

        drop(_power_guard);
        raw.and_then(|v| celsius_to_decidegrees(tsens_raw_to_celsius(v)))
    }
}

#[cfg(not(feature = "has-battery-gauge"))]
#[embassy_executor::task]
pub async fn soc_temp_task(mut tsens: SocTempSensor<'static>) {
    loop {
        let soc_temp = tsens.sample_c_x10().await;
        store_soc_temp_c_x10(soc_temp);
        {
            let mut snap = TELEMETRY_SNAPSHOT.lock().await;
            snap.soc_temp_c_x10 = soc_temp;
        }
        Timer::after(Duration::from_secs(2)).await;
    }
}

#[cfg(feature = "has-battery-gauge")]
#[embassy_executor::task]
pub async fn power_gauge_task(
    devs: PowerGaugeDevices,
    mut wdt: Wdt<TIMG0<'static>>,
    mut tsens: SocTempSensor<'static>,
) {
    wdt.feed();
    let init_temp = tsens.sample_c_x10().await;
    store_soc_temp_c_x10(init_temp);
    {
        let mut snap = TELEMETRY_SNAPSHOT.lock().await;
        snap.soc_temp_c_x10 = init_temp;
    }
    let mut mon = BatteryMonitor::new(devs);
    let _ = mon.init().await;
    wdt.feed();
    Timer::after(Duration::from_millis(50)).await;
    if let Ok(Ok(init)) =
        embassy_time::with_timeout(Duration::from_secs(2), mon.read_telemetry()).await
    {
        println!(
            "[bat] BQ27220 soc={}% v={}mV i={}mA chg={:?}",
            init.soc_pct, init.voltage_mv, init.current_ma, init.charge_state
        );
        {
            let mut snap = TELEMETRY_SNAPSHOT.lock().await;
            snap.voltage_mv = init.voltage_mv;
            snap.current_ma = init.current_ma;
            snap.soc_pct = init.soc_pct;
            snap.charge_state = init.charge_state;
        }
        let _ = BATTERY_TELEMETRY.try_send(init);
    }

    let mut consecutive_i2c_errs: u8 = 0;
    let mut consecutive_recoveries: u8 = 0;
    let mut backoff_ticks_remaining: u8 = 0;
    let mut next_poll = Instant::now() + Duration::from_secs(2);

    loop {
        wdt.feed();
        match select3(
            Timer::at(next_poll),
            POWER_COMMANDS.receive(),
            WDT_FEED_SIGNAL.wait(),
        )
        .await
        {
            Either3::First(()) => {
                next_poll = Instant::now() + Duration::from_secs(2);
                let soc_temp = tsens.sample_c_x10().await;
                store_soc_temp_c_x10(soc_temp);
                if backoff_ticks_remaining > 0 {
                    backoff_ticks_remaining -= 1;
                    let mut snap = TELEMETRY_SNAPSHOT.lock().await;
                    snap.soc_temp_c_x10 = soc_temp;
                    continue;
                }
                match embassy_time::with_timeout(Duration::from_secs(2), mon.read_telemetry()).await
                {
                    Ok(Ok(telem)) => {
                        consecutive_i2c_errs = 0;
                        consecutive_recoveries = 0;
                        {
                            let mut snap = TELEMETRY_SNAPSHOT.lock().await;
                            snap.voltage_mv = telem.voltage_mv;
                            snap.current_ma = telem.current_ma;
                            snap.soc_pct = telem.soc_pct;
                            snap.charge_state = telem.charge_state;
                            snap.soc_temp_c_x10 = soc_temp;
                        }
                        let _ = BATTERY_TELEMETRY.try_send(telem);
                    }
                    Ok(Err(())) | Err(_) => {
                        {
                            let mut snap = TELEMETRY_SNAPSHOT.lock().await;
                            snap.soc_temp_c_x10 = soc_temp;
                        }
                        consecutive_i2c_errs = consecutive_i2c_errs.saturating_add(1);
                        if consecutive_i2c_errs >= 3 {
                            wdt.feed();
                            recover_i2c0_runtime(mon.i2c_bus()).await;
                            wdt.feed();
                            let _ = embassy_time::with_timeout(Duration::from_secs(2), mon.init())
                                .await;
                            wdt.feed();
                            consecutive_i2c_errs = 0;
                            consecutive_recoveries = consecutive_recoveries.saturating_add(1);
                            backoff_ticks_remaining =
                                i2c_recovery_backoff_ticks(consecutive_recoveries);
                        }
                    }
                }
            }
            Either3::Second(PowerCommand::SetOtg(enable)) => {
                if embassy_time::with_timeout(Duration::from_secs(2), mon.set_otg_boost(enable))
                    .await
                    .is_ok_and(|r| r.is_ok())
                {
                    consecutive_i2c_errs = 0;
                    consecutive_recoveries = 0;
                    backoff_ticks_remaining = 0;
                    if let Ok(Ok(telem)) =
                        embassy_time::with_timeout(Duration::from_secs(1), mon.read_telemetry())
                            .await
                    {
                        {
                            let mut snap = TELEMETRY_SNAPSHOT.lock().await;
                            snap.voltage_mv = telem.voltage_mv;
                            snap.current_ma = telem.current_ma;
                            snap.soc_pct = telem.soc_pct;
                            snap.charge_state = telem.charge_state;
                        }
                        let _ = BATTERY_TELEMETRY.try_send(telem);
                    }
                } else {
                    consecutive_i2c_errs = consecutive_i2c_errs.saturating_add(1);
                    if consecutive_i2c_errs >= 3 {
                        wdt.feed();
                        recover_i2c0_runtime(mon.i2c_bus()).await;
                        wdt.feed();
                        let _ = embassy_time::with_timeout(Duration::from_secs(2), mon.init())
                            .await;
                        wdt.feed();
                        consecutive_i2c_errs = 0;
                        consecutive_recoveries = consecutive_recoveries.saturating_add(1);
                        backoff_ticks_remaining =
                            i2c_recovery_backoff_ticks(consecutive_recoveries);
                    }
                }
            }
            Either3::Second(PowerCommand::EnterShipMode) => {
                wdt.feed();
                let ok = embassy_time::with_timeout(Duration::from_secs(2), mon.enter_ship_mode())
                    .await
                    .is_ok_and(|r| r.is_ok());
                POWER_OFF_DONE.signal(ok);
            }
            Either3::Third(()) => {
                wdt.feed();
            }
        }
    }
}

#[cfg(feature = "has-led")]
#[embassy_executor::task]
pub async fn rgb_led_task(pin: LedPin, tx_creator: LedTxChannel) {
    let mut ring = LedDevice::new(pin, tx_creator);
    let mut state = LedControllerState::new_boot_dark();

    // Clean reset delay + double all-zero flush so WS2812C strip is guaranteed dark on boot
    // (eliminates spurious blue/teal latch before SD /ether/CONFIG.CFG finishes loading).
    Timer::after(Duration::from_millis(15)).await;
    let _ = ring.write_all([Rgb { r: 0, g: 0, b: 0 }; LED_COUNT]).await;
    Timer::after(Duration::from_millis(2)).await;
    if ring.write_all(state.render_pixels::<LED_COUNT>()).await {
        println!("[led] init ok ({} pixels, dark)", LED_COUNT);
    }

    loop {
        match select(LED_COMMANDS.receive(), LED_CONFIG_READY.wait()).await {
            Either::Second((color, brightness)) => {
                state.apply_config(color, brightness);
                let _ = ring.write_all(state.render_pixels::<LED_COUNT>()).await;
            }
            Either::First(LedCommand::SetUser { color, brightness }) => {
                state.set_user(color, brightness);
                let _ = ring.write_all(state.render_pixels::<LED_COUNT>()).await;
            }
            Either::First(LedCommand::SetOverride(rgb)) => {
                state.set_override(rgb);
                let _ = ring.write_all(state.render_pixels::<LED_COUNT>()).await;
            }
            Either::First(LedCommand::RestoreUser) => {
                state.restore_user();
                let _ = ring.write_all(state.render_pixels::<LED_COUNT>()).await;
            }
            Either::First(LedCommand::ReleaseForTx) => {
                let wanted = { *RMT_BORROW_STATE.lock().await == RmtBorrowState::Requested };
                if !wanted {
                    continue;
                }
                let already_off = state.effective_rgb() == (Rgb { r: 0, g: 0, b: 0 });
                if !already_off {
                    let _ = ring
                        .set_rgb(Rgb { r: 0, g: 0, b: 0 }, LedBrightness::Pct0)
                        .await;
                }
                let released = {
                    let mut st = RMT_BORROW_STATE.lock().await;
                    if st.try_grant() {
                        if let Some(ch0) = ring.release_channel() {
                            LED_RMT_RELEASED.signal(SendCh0(ch0));
                            true
                        } else {
                            st.release();
                            false
                        }
                    } else {
                        false
                    }
                };
                if released {
                    let SendCh0(ch0) = LED_RMT_RETURN.wait().await;
                    ring.reattach(ch0);
                }
                if !already_off {
                    let _ = ring.write_all(state.render_pixels::<LED_COUNT>()).await;
                }
            }
        }
    }
}
