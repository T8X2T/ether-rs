//! Priority-2 input task: rotary quadrature encoder, 5x+ rapid press reset, and 3s deep sleep.

#[cfg(feature = "board-t-embed-cc1101")]
use crate::hal::input::PcntDetentTracker;
#[cfg(not(feature = "board-t-embed-cc1101"))]
use crate::hal::input::{BoardInput, RotaryBoardInput};
use crate::{
    hal::{
        board::EncoderInputs,
        input::{InputEvent, RapidPressTracker},
    },
    sys::{
        bus::{INPUT_EVENTS, INPUT_STOP, INPUT_STOPPED},
        power_ctl::{enter_deep_sleep_rtc, power_cut_immediate},
    },
};
#[cfg(feature = "board-t-embed-cc1101")]
use embassy_futures::select::{Either, Either3, Either4, select, select3, select4};
#[cfg(not(feature = "board-t-embed-cc1101"))]
use embassy_futures::select::{
    Either, Either3, Either5, Either6, select, select3, select5, select6,
};
use embassy_time::{Duration, Instant, Timer};
use esp_hal::{peripherals::LPWR, system::software_reset};
use esp_println::println;

#[embassy_executor::task]
pub async fn input_task(mut enc: EncoderInputs) {
    // Allow GPIO pull-ups and any held BOOT/encoder key on power-on to settle.
    if matches!(
        select(Timer::after(Duration::from_millis(50)), INPUT_STOP.wait()).await,
        Either::Second(())
    ) {
        INPUT_STOPPED.signal(());
        return;
    }
    if enc.key.is_low() {
        if matches!(
            select(enc.key.wait_for_high(), INPUT_STOP.wait()).await,
            Either::Second(())
        ) {
            INPUT_STOPPED.signal(());
            return;
        }
        let _ = select(Timer::after(Duration::from_millis(20)), INPUT_STOP.wait()).await;
    }

    #[cfg(feature = "board-t-embed-cc1101")]
    let mut pcnt_tracker = PcntDetentTracker::new(enc.pcnt_unit.value());
    #[cfg(not(feature = "board-t-embed-cc1101"))]
    let mut board_input = RotaryBoardInput::new(enc.ina.is_high(), enc.inb.is_high());
    let mut reset_tracker = RapidPressTracker::new(5, 1200);
    let mut sel_down_ms: Option<u64> = None;
    let mut sel_long_sent = false;
    let mut sel_suppressed = false;

    loop {
        if enc.back.is_low() {
            // 10 ms press debounce: confirm real press before counting.
            match select(Timer::after(Duration::from_millis(10)), INPUT_STOP.wait()).await {
                Either::First(()) => {
                    if !enc.back.is_low() {
                        continue;
                    }
                }
                Either::Second(()) => {
                    INPUT_STOPPED.signal(());
                    return;
                }
            }

            let hold_start = Instant::now();

            // Count immediately on press so 5 or more rapid presses always trigger hard reset.
            let triggered = reset_tracker.record_press(hold_start.as_millis());
            println!("[INPUT] back down: streak={}/5", reset_tracker.count());
            if triggered {
                println!("[RESET] 5x+ Back triggered -> software_reset()");
                software_reset();
            }

            // Hang-proof active 3-second hold race: runs on Priority2 without Thread-Mode cooperation.
            let mut last_cd: u8 = 0;
            let mut release_at: Option<Instant> = None;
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
                match select3(
                    enc.back.wait_for_high(),
                    Timer::after(tick),
                    INPUT_STOP.wait(),
                )
                .await
                {
                    Either3::First(()) => {
                        let candidate_release = Instant::now();
                        match select(Timer::after(Duration::from_millis(8)), INPUT_STOP.wait())
                            .await
                        {
                            Either::First(()) => {
                                if enc.back.is_low() {
                                    continue;
                                }
                                release_at = Some(candidate_release);
                                break false;
                            }
                            Either::Second(()) => {
                                INPUT_STOPPED.signal(());
                                return;
                            }
                        }
                    }
                    Either3::Second(()) => {}
                    Either3::Third(()) => {
                        INPUT_STOPPED.signal(());
                        return;
                    }
                }
            };

            if held_3s {
                // Request full graceful Deep Sleep (PN532 PowerDown, CC1101 SPWD, SD quiesce,
                // ST7789 DISPOFF/SLPIN, AW9364 >= 3.5 ms LOW, and RTC pad hold on IO15/IO21).
                // Wait up to 3.5 s for `ui_task` to acknowledge via `INPUT_STOP`; if Thread-Mode
                // or Core 1 is ever hung, fall back to immediate hang-proof power cut + sleep.
                let _ = INPUT_EVENTS.try_send(InputEvent::DeepSleepRequested);
                match select(INPUT_STOP.wait(), Timer::after(Duration::from_millis(3500))).await {
                    Either::First(()) => {
                        let _ = enc;
                        INPUT_STOPPED.signal(());
                        return;
                    }
                    Either::Second(()) => {
                        power_cut_immediate();
                        if enc.back.is_low() {
                            enc.back.wait_for_high().await;
                        }
                        Timer::after(Duration::from_millis(50)).await;
                        let _ = enc;
                        // SAFETY: Emergency terminal deep sleep from Priority2 when UI is hung.
                        enter_deep_sleep_rtc(unsafe { LPWR::steal() });
                    }
                }
            } else {
                let held_ms = release_at
                    .unwrap_or_else(Instant::now)
                    .duration_since(hold_start)
                    .as_millis();
                if last_cd != 0 {
                    let _ = INPUT_EVENTS.try_send(InputEvent::SleepCountdown(0));
                }
                if held_ms >= 1500 {
                    reset_tracker.reset();
                } else {
                    let _ = INPUT_EVENTS.try_send(InputEvent::Back);
                }
            }
            #[cfg(feature = "board-t-embed-cc1101")]
            {
                // Discard any accidental encoder movement while Back was held.
                let _ = pcnt_tracker.update(
                    enc.pcnt_unit.value(),
                    Instant::now().as_millis(),
                    true,
                );
            }
            continue;
        }

        #[cfg(feature = "board-t-embed-cc1101")]
        {
            // Hardware PCNT counts quadrature edges in silicon with a 10 us glitch filter;
            // poll the hardware counter at a lightweight 10 ms cadence while awaiting buttons.
            let ev = select4(
                enc.key.wait_for_any_edge(),
                enc.back.wait_for_low(),
                Timer::after(Duration::from_millis(10)),
                INPUT_STOP.wait(),
            )
            .await;
            if matches!(ev, Either4::Fourth(())) {
                INPUT_STOPPED.signal(());
                return;
            }

            let now_ms = Instant::now().as_millis();
            let key_low = enc.key.is_low();
            if let Some(event) = pcnt_tracker.update(enc.pcnt_unit.value(), now_ms, key_low) {
                let _ = INPUT_EVENTS.try_send(event);
            }

            if key_low {
                if sel_down_ms.is_none() {
                    sel_suppressed = pcnt_tracker.is_sel_locked(now_ms);
                    sel_down_ms = Some(now_ms);
                    sel_long_sent = false;
                } else if let Some(down) = sel_down_ms
                    && !sel_suppressed
                    && !sel_long_sent
                    && now_ms.saturating_sub(down) >= 600
                    && INPUT_EVENTS.try_send(InputEvent::SelectLong).is_ok()
                {
                    sel_long_sent = true;
                }
            } else if let Some(down) = sel_down_ms {
                let sent_or_ignored = sel_suppressed
                    || sel_long_sent
                    || now_ms.saturating_sub(down) < 12
                    || INPUT_EVENTS.try_send(InputEvent::Select).is_ok();
                if sent_or_ignored {
                    sel_down_ms = None;
                    sel_long_sent = false;
                    sel_suppressed = false;
                }
            }
        }

        #[cfg(not(feature = "board-t-embed-cc1101"))]
        if enc.key.is_high() {
            let ev = select5(
                enc.ina.wait_for_any_edge(),
                enc.inb.wait_for_any_edge(),
                enc.key.wait_for_any_edge(),
                enc.back.wait_for_low(),
                INPUT_STOP.wait(),
            )
            .await;
            if matches!(ev, Either5::Fifth(())) {
                INPUT_STOPPED.signal(());
                return;
            }

            let now_ms = Instant::now().as_millis();
            if let Some(event) =
                board_input.navigation_event(enc.ina.is_high(), enc.inb.is_high(), now_ms)
            {
                let _ = INPUT_EVENTS.try_send(event);
            }
            if enc.key.is_low() && sel_down_ms.is_none() {
                sel_suppressed = board_input.selection_locked(now_ms);
                sel_down_ms = Some(now_ms);
                sel_long_sent = false;
            }
        } else {
            let ev = select6(
                enc.ina.wait_for_any_edge(),
                enc.inb.wait_for_any_edge(),
                enc.key.wait_for_any_edge(),
                enc.back.wait_for_low(),
                Timer::after(Duration::from_millis(20)),
                INPUT_STOP.wait(),
            )
            .await;
            if matches!(ev, Either6::Sixth(())) {
                INPUT_STOPPED.signal(());
                return;
            }

            let now_ms = Instant::now().as_millis();
            if let Some(event) =
                board_input.navigation_event(enc.ina.is_high(), enc.inb.is_high(), now_ms)
            {
                let _ = INPUT_EVENTS.try_send(event);
            }

            if enc.key.is_low() {
                let down = *sel_down_ms.get_or_insert(now_ms);
                if !sel_suppressed
                    && !sel_long_sent
                    && now_ms.saturating_sub(down) >= 600
                    && INPUT_EVENTS.try_send(InputEvent::SelectLong).is_ok()
                {
                    sel_long_sent = true;
                }
            } else if let Some(down) = sel_down_ms {
                let sent_or_ignored = sel_suppressed
                    || sel_long_sent
                    || now_ms.saturating_sub(down) < 12
                    || INPUT_EVENTS.try_send(InputEvent::Select).is_ok();
                if sent_or_ignored {
                    sel_down_ms = None;
                    sel_long_sent = false;
                    sel_suppressed = false;
                }
            }
        }
    }
}
