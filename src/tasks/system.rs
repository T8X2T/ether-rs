//! System background tasks: PMIC/fuel gauge monitor and WS2812B RGB LED ring controller.

use crate::{
    sys::bus::{
        BATTERY_TELEMETRY, LED_COMMANDS, LED_CONFIG_READY, LED_RMT_RELEASED, LED_RMT_RETURN,
        LedCommand, POWER_COMMANDS, PowerCommand, RMT_BORROW_STATE, RmtBorrowState, SendCh0,
        TELEMETRY_SNAPSHOT,
    },
    hal::{
        board::{PowerGaugeDevices, recover_i2c0_runtime},
        led::{LedBrightness, LedColor, Rgb, Ws2812Ring},
        power::BatteryMonitor,
    },
};
use embassy_futures::select::{Either, select};
use embassy_time::{Duration, Timer};
use esp_hal::{
    Async,
    peripherals::{GPIO14, TIMG0},
    rmt::ChannelCreator,
    timer::timg::Wdt,
};
use esp_println::println;

#[embassy_executor::task]
pub async fn power_gauge_task(devs: PowerGaugeDevices, mut wdt: Wdt<TIMG0<'static>>) {
    wdt.feed();
    let mut mon = BatteryMonitor::new(devs);
    let _ = mon.init().await;
    Timer::after(Duration::from_millis(50)).await;
    if let Ok(init) = mon.read_telemetry().await {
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

    loop {
        wdt.feed();
        match select(
            Timer::after(Duration::from_secs(2)),
            POWER_COMMANDS.receive(),
        )
        .await
        {
            Either::First(()) => match mon.read_telemetry().await {
                Ok(telem) => {
                    consecutive_i2c_errs = 0;
                    {
                        let mut snap = TELEMETRY_SNAPSHOT.lock().await;
                        snap.voltage_mv = telem.voltage_mv;
                        snap.current_ma = telem.current_ma;
                        snap.soc_pct = telem.soc_pct;
                        snap.charge_state = telem.charge_state;
                    }
                    let _ = BATTERY_TELEMETRY.try_send(telem);
                }
                Err(()) => {
                    consecutive_i2c_errs = consecutive_i2c_errs.saturating_add(1);
                    if consecutive_i2c_errs >= 3 {
                        recover_i2c0_runtime(mon.i2c_bus()).await;
                        let _ = mon.init().await;
                        consecutive_i2c_errs = 0;
                    }
                }
            },
            Either::Second(PowerCommand::SetOtg(enable)) => {
                if mon.set_otg_boost(enable).await.is_err() {
                    consecutive_i2c_errs = consecutive_i2c_errs.saturating_add(1);
                    if consecutive_i2c_errs >= 3 {
                        recover_i2c0_runtime(mon.i2c_bus()).await;
                        let _ = mon.init().await;
                        consecutive_i2c_errs = 0;
                    }
                } else {
                    consecutive_i2c_errs = 0;
                }
            }
        }
    }
}

#[embassy_executor::task]
pub async fn rgb_led_task(pin: GPIO14<'static>, tx_creator: ChannelCreator<Async, 0>) {
    let mut ring = Ws2812Ring::new(pin, tx_creator);
    let mut user_color = LedColor::Teal;
    let mut user_brightness = LedBrightness::Pct25;
    let mut override_rgb: Option<Rgb> = None;

    Timer::after(Duration::from_millis(10)).await;
    // Keep WS2812B ring dark at boot until /ether/CONFIG.CFG is loaded (avoids default Teal flash).
    let _ = ring
        .set_rgb(Rgb { r: 0, g: 0, b: 0 }, LedBrightness::Pct0)
        .await;

    if let Ok((color, brightness)) =
        embassy_time::with_timeout(Duration::from_millis(1200), LED_CONFIG_READY.wait()).await
    {
        user_color = color;
        user_brightness = brightness;
    }

    if ring.set_color(user_color, user_brightness).await {
        println!("[led] init ok (8x WS2812B on GPIO14)");
    }

    loop {
        match LED_COMMANDS.receive().await {
            LedCommand::SetUser { color, brightness } => {
                user_color = color;
                user_brightness = brightness;
                override_rgb = None;
                let _ = ring.set_color(user_color, user_brightness).await;
            }
            LedCommand::SetOverride(rgb) => {
                override_rgb = Some(rgb);
                let _ = ring.set_rgb(rgb, user_brightness).await;
            }
            LedCommand::RestoreUser => {
                override_rgb = None;
                let _ = ring.set_color(user_color, user_brightness).await;
            }
            LedCommand::ReleaseForTx => {
                let wanted = { *RMT_BORROW_STATE.lock().await == RmtBorrowState::Requested };
                if !wanted {
                    continue;
                }
                let _ = ring
                    .set_rgb(LedColor::Red.base_color(), user_brightness)
                    .await;
                let released = {
                    let mut st = RMT_BORROW_STATE.lock().await;
                    if *st == RmtBorrowState::Requested {
                        if let Some(ch0) = ring.release_channel() {
                            *st = RmtBorrowState::Granted;
                            LED_RMT_RELEASED.signal(SendCh0(ch0));
                            true
                        } else {
                            *st = RmtBorrowState::Idle;
                            false
                        }
                    } else {
                        false
                    }
                };
                if released {
                    match embassy_time::with_timeout(
                        Duration::from_secs(10),
                        LED_RMT_RETURN.wait(),
                    )
                    .await
                    {
                        Ok(SendCh0(ch0)) => ring.reattach(ch0),
                        Err(_) => {
                            let mut st = RMT_BORROW_STATE.lock().await;
                            *st = RmtBorrowState::Idle;
                            // SAFETY: Return timed out after 10 s; reclaim CH0 for LED ownership.
                            ring.reattach(unsafe { ChannelCreator::<Async, 0>::steal() });
                        }
                    }
                }
                if let Some(ov) = override_rgb {
                    let _ = ring.set_rgb(ov, user_brightness).await;
                } else {
                    let _ = ring.set_color(user_color, user_brightness).await;
                }
            }
        }
    }
}
