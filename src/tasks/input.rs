//! Priority-2 input task: rotary quadrature encoder, 5x rapid press reset, and 3s deep sleep.

use crate::{
    sys::{
        bus::{INPUT_EVENTS, INPUT_STOP, INPUT_STOPPED},
        power_ctl::{enter_deep_sleep_rtc, power_cut_immediate},
    },
    hal::{
        board::EncoderInputs,
        input::{InputEvent, QuadratureDecoder, RapidPressTracker},
    },
};
use embassy_futures::select::{Either3, Either5, Either6, select3, select5, select6};
use embassy_time::{Duration, Instant, Timer};
use esp_hal::{peripherals::LPWR, system::software_reset};

#[embassy_executor::task]
pub async fn input_task(mut enc: EncoderInputs) {
    let mut decoder = QuadratureDecoder::new(enc.ina.is_high(), enc.inb.is_high());
    let mut reset_tracker = RapidPressTracker::new(5, 600);
    let mut sel_down_ms: Option<u64> = None;
    let mut sel_long_sent = false;
    let mut sel_suppressed = false;

    loop {
        if enc.back.is_low() {
            // Hang-proof active 3-second hold race: runs on Priority2 without Thread-Mode cooperation.
            let hold_start = Instant::now();
            let mut last_cd: u8 = 0;
            let held_3s = loop {
                let elapsed = hold_start.elapsed();
                if elapsed >= Duration::from_secs(3) {
                    break true;
                }
                if elapsed >= Duration::from_millis(500) {
                    let sec = (((elapsed.as_millis() - 500) / 1000) + 1).min(3) as u8;
                    if sec != last_cd {
                        last_cd = sec;
                        let _ = INPUT_EVENTS.try_send(InputEvent::SleepCountdown(sec));
                    }
                }
                let remaining = Duration::from_secs(3) - elapsed;
                let tick = remaining.min(Duration::from_millis(100));
                match select3(enc.back.wait_for_high(), Timer::after(tick), INPUT_STOP.wait()).await
                {
                    Either3::First(()) => break false,
                    Either3::Second(()) => {}
                    Either3::Third(()) => {
                        drop(enc);
                        INPUT_STOPPED.signal(());
                        return;
                    }
                }
            };

            if held_3s {
                // Immediately shut off backlight and board power latch right at 3.0 s.
                power_cut_immediate();
                // Wait for finger release + debounce so USB-powered boards do not EXT0 wake-loop.
                if enc.back.is_low() {
                    enc.back.wait_for_high().await;
                }
                Timer::after(Duration::from_millis(50)).await;
                drop(enc);
                // SAFETY: Terminal deep sleep from Priority2; LPWR is exclusively used for sleep.
                enter_deep_sleep_rtc(unsafe { LPWR::steal() });
            } else {
                let held_ms = hold_start.elapsed().as_millis();
                if last_cd != 0 {
                    let _ = INPUT_EVENTS.try_send(InputEvent::SleepCountdown(0));
                }
                if (12..500).contains(&held_ms) {
                    if reset_tracker.record_press(Instant::now().as_millis()) {
                        software_reset();
                    }
                    let _ = INPUT_EVENTS.try_send(InputEvent::BackShort);
                } else {
                    reset_tracker.reset();
                }
            }
            continue;
        }

        if enc.key.is_high() {
            let ev = select5(
                enc.ina.wait_for_any_edge(),
                enc.inb.wait_for_any_edge(),
                enc.key.wait_for_any_edge(),
                enc.back.wait_for_any_edge(),
                INPUT_STOP.wait(),
            )
            .await;
            if matches!(ev, Either5::Fifth(())) {
                drop(enc);
                INPUT_STOPPED.signal(());
                return;
            }

            let now_ms = Instant::now().as_millis();
            let step = decoder.update(enc.ina.is_high(), enc.inb.is_high(), now_ms);
            if step != 0 {
                let _ = INPUT_EVENTS.try_send(InputEvent::EncoderStep(step));
            }
            if enc.key.is_low() && sel_down_ms.is_none() {
                sel_suppressed = decoder.is_sel_locked(now_ms);
                sel_down_ms = Some(now_ms);
                sel_long_sent = false;
            }
        } else {
            let ev = select6(
                enc.ina.wait_for_any_edge(),
                enc.inb.wait_for_any_edge(),
                enc.key.wait_for_any_edge(),
                enc.back.wait_for_any_edge(),
                Timer::after(Duration::from_millis(20)),
                INPUT_STOP.wait(),
            )
            .await;
            if matches!(ev, Either6::Sixth(())) {
                drop(enc);
                INPUT_STOPPED.signal(());
                return;
            }

            let now_ms = Instant::now().as_millis();
            let step = decoder.update(enc.ina.is_high(), enc.inb.is_high(), now_ms);
            if step != 0 {
                let _ = INPUT_EVENTS.try_send(InputEvent::EncoderStep(step));
            }

            if enc.key.is_low() {
                let down = *sel_down_ms.get_or_insert(now_ms);
                if !sel_suppressed
                    && !sel_long_sent
                    && now_ms.saturating_sub(down) >= 600
                {
                    sel_long_sent = true;
                    let _ = INPUT_EVENTS.try_send(InputEvent::SelectLong);
                }
            } else if let Some(down) = sel_down_ms.take() {
                if !sel_suppressed && !sel_long_sent && now_ms.saturating_sub(down) >= 12 {
                    let _ = INPUT_EVENTS.try_send(InputEvent::SelectShort);
                }
                sel_long_sent = false;
                sel_suppressed = false;
            }
        }
    }
}
