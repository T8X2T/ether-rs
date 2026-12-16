/// Quadrature transition table for `TWO03` latch mode (1 step per physical detent).
/// Index is `(old_state << 2) | new_state` where state is `(B << 1) | A`.
const KNOB_DIR: [i8; 16] = [
    0, -1, 1, 0, // old = 0
    1, 0, 0, -1, // old = 1
    -1, 0, 0, 1, // old = 2
    0, 1, -1, 0, // old = 3
];

#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputEvent {
    Up,
    Down,
    #[allow(dead_code)]
    Left,
    #[allow(dead_code)]
    Right,
    Repeat {
        direction: NavigationDirection,
        count: u8,
    },
    Select,
    SelectLong,
    Back,
    SleepCountdown(u8),
    DeepSleepRequested,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavigationDirection {
    Up,
    Down,
    Left,
    Right,
}

pub trait BoardInput {
    fn navigation_event(&mut self, a_high: bool, b_high: bool, now_ms: u64) -> Option<InputEvent>;

    fn selection_locked(&self, now_ms: u64) -> bool;
}

pub struct RotaryBoardInput {
    decoder: QuadratureDecoder,
}

impl RotaryBoardInput {
    pub const fn new(a_high: bool, b_high: bool) -> Self {
        Self {
            decoder: QuadratureDecoder::new(a_high, b_high),
        }
    }
}

impl BoardInput for RotaryBoardInput {
    fn navigation_event(&mut self, a_high: bool, b_high: bool, now_ms: u64) -> Option<InputEvent> {
        let step = self.decoder.update(a_high, b_high, now_ms);
        if step == 0 {
            return None;
        }
        let (direction, event) = if step > 0 {
            (NavigationDirection::Down, InputEvent::Down)
        } else {
            (NavigationDirection::Up, InputEvent::Up)
        };
        let count = step.unsigned_abs();
        if count == 1 {
            Some(event)
        } else {
            Some(InputEvent::Repeat { direction, count })
        }
    }

    fn selection_locked(&self, now_ms: u64) -> bool {
        self.decoder.is_sel_locked(now_ms)
    }
}

pub struct RapidPressTracker {
    count: u8,
    last_press_ms: u64,
    threshold: u8,
    window_ms: u64,
}

#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
impl RapidPressTracker {
    pub const fn new(threshold: u8, window_ms: u64) -> Self {
        Self {
            count: 0,
            last_press_ms: 0,
            threshold,
            window_ms,
        }
    }

    /// Records a press at `now_ms`. Returns `true` when `threshold` or more
    /// consecutive presses occur within `window_ms` of each other.
    pub fn record_press(&mut self, now_ms: u64) -> bool {
        if self.count > 0 && now_ms.saturating_sub(self.last_press_ms) <= self.window_ms {
            self.count = self.count.saturating_add(1);
        } else {
            self.count = 1;
        }
        self.last_press_ms = now_ms;
        self.count >= self.threshold
    }

    pub fn reset(&mut self) {
        self.count = 0;
    }

    pub const fn count(&self) -> u8 {
        self.count
    }
}

pub struct QuadratureDecoder {
    old_state: u8,
    pos_internal: i32,
    last_edge_ms: u64,
    last_detent_ms: u64,
    has_rotated: bool,
}

impl QuadratureDecoder {
    pub const fn new(a_high: bool, b_high: bool) -> Self {
        let state = (a_high as u8) | ((b_high as u8) << 1);
        Self {
            old_state: state,
            pos_internal: 0,
            last_edge_ms: 0,
            last_detent_ms: 0,
            has_rotated: false,
        }
    }

    /// Returns `true` during the 150 ms accidental-click lockout window after any encoder detent.
    #[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
    pub const fn is_sel_locked(&self, now_ms: u64) -> bool {
        self.has_rotated && now_ms.saturating_sub(self.last_detent_ms) < 150
    }

    /// Feeds raw `(a_high, b_high)` levels and current timestamp in ms.
    /// Returns accelerated step delta (`±1`, `±2`, `±3`) on detent completion.
    pub fn update(&mut self, a_high: bool, b_high: bool, now_ms: u64) -> i8 {
        let sig1 = a_high as u8;
        let sig2 = b_high as u8;
        let new_state = sig1 | (sig2 << 1);

        if new_state == self.old_state {
            return 0;
        }

        // Flush stale partial transitions (>= 30 ms idle) matching Bruce encoder.cpp.
        if self.pos_internal != 0 && now_ms.saturating_sub(self.last_edge_ms) >= 30 {
            self.pos_internal = 0;
        }
        self.last_edge_ms = now_ms;

        let idx = ((self.old_state << 2) | new_state) as usize;
        self.pos_internal += KNOB_DIR[idx] as i32;
        self.old_state = new_state;

        // TWO03: emit 1 logical step at latch states 0 or 3; truncate toward zero so a stale ±1 partial edge cannot emit a phantom detent.
        if new_state == 0 || new_state == 3 {
            let raw_steps = self.pos_internal / 2;
            self.pos_internal = 0;
            if raw_steps != 0 {
                let was_rotated = self.has_rotated;
                let dt = now_ms.saturating_sub(self.last_detent_ms);
                self.last_detent_ms = now_ms;
                self.has_rotated = true;

                let mult: i8 = if !was_rotated {
                    1
                } else if dt < 18 {
                    3
                } else if dt < 35 {
                    2
                } else {
                    1
                };
                // Invert hardware phase polarity so CW -> +step (down/right), CCW -> -step (up/left)
                return if raw_steps > 0 { -mult } else { mult };
            }
        }
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quadrature_cw_and_ccw_detents() {
        let mut dec = QuadratureDecoder::new(false, false);
        assert!(!dec.is_sel_locked(10));

        // CW detent: 00 -> 01 (state 1) -> 11 (state 3) yields +1
        assert_eq!(dec.update(true, false, 100), 0);
        assert_eq!(dec.update(true, true, 110), 1);
        assert!(dec.is_sel_locked(200));
        assert!(!dec.is_sel_locked(260));

        // Next half-cycle: 11 -> 10 (state 2) -> 00 (state 0) yields +1
        assert_eq!(dec.update(false, true, 220), 0);
        assert_eq!(dec.update(false, false, 230), 1);

        // CCW detent: 00 -> 10 (state 2) -> 11 (state 3) yields -1
        assert_eq!(dec.update(false, true, 350), 0);
        assert_eq!(dec.update(true, true, 360), -1);
    }

    #[test]
    fn quadrature_acceleration_and_bounce_rejection() {
        let mut dec = QuadratureDecoder::new(false, false);
        // Bounce on A only without reaching latch state
        assert_eq!(dec.update(true, false, 100), 0);
        assert_eq!(dec.update(false, false, 105), 0);

        // Stale partial edge (> 30ms before next edge) flushes cleanly without phantom step
        assert_eq!(dec.update(true, false, 150), 0);
        assert_eq!(dec.update(true, true, 190), 0);

        // Normal step starting from latch state 3 -> 0 at t=300
        assert_eq!(dec.update(true, false, 290), 0);
        assert_eq!(dec.update(false, false, 300), -1);

        // Fast step 25ms later -> 2x acceleration; 12ms later -> 3x acceleration
        assert_eq!(dec.update(false, true, 320), 0);
        assert_eq!(dec.update(true, true, 325), -2);
        assert_eq!(dec.update(true, false, 332), 0);
        assert_eq!(dec.update(false, false, 337), -3);
    }

    #[test]
    fn rotary_adapter_emits_logical_navigation_and_repeat_events() {
        let mut input = RotaryBoardInput::new(false, false);
        assert_eq!(input.navigation_event(true, false, 100), None);
        assert_eq!(
            input.navigation_event(true, true, 110),
            Some(InputEvent::Down)
        );
        assert_eq!(input.navigation_event(false, true, 120), None);
        assert_eq!(
            input.navigation_event(false, false, 130),
            Some(InputEvent::Repeat {
                direction: NavigationDirection::Down,
                count: 2,
            })
        );
    }

    #[test]
    fn rapid_press_tracker_triggers_on_5x_within_600ms() {
        let mut tracker = RapidPressTracker::new(5, 600);
        assert!(!tracker.record_press(1000));
        assert!(!tracker.record_press(1250));
        assert!(!tracker.record_press(1500));
        assert!(!tracker.record_press(1750));
        assert!(tracker.record_press(2000));
        assert!(tracker.record_press(2200)); // 6th press also triggers (>= 5)

        // Gap > 600ms resets the sequence
        tracker.reset();
        assert!(!tracker.record_press(3000));
        assert!(!tracker.record_press(3300));
        assert!(!tracker.record_press(4000)); // 700ms gap -> count resets to 1
        assert!(!tracker.record_press(4200)); // 2
        assert!(!tracker.record_press(4400)); // 3
        assert!(!tracker.record_press(4600)); // 4
        assert!(tracker.record_press(4800)); // 5
    }
}
