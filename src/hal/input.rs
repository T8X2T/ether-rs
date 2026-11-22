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
    EncoderStep(i8),
    SelectShort,
    SelectLong,
    BackShort,
    SleepCountdown(u8),
    DeepSleepRequested,
}

pub struct QuadratureDecoder {
    old_state: u8,
    pos_internal: i32,
    last_detent_ms: u64,
}

impl QuadratureDecoder {
    pub const fn new(a_high: bool, b_high: bool) -> Self {
        let state = (a_high as u8) | ((b_high as u8) << 1);
        Self {
            old_state: state,
            pos_internal: 0,
            last_detent_ms: 0,
        }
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

        let idx = ((self.old_state << 2) | new_state) as usize;
        self.pos_internal += KNOB_DIR[idx] as i32;
        self.old_state = new_state;

        // TWO03: emit 1 logical step at latch states 0 or 3
        if new_state == 0 || new_state == 3 {
            let raw_steps = self.pos_internal >> 1;
            if raw_steps != 0 {
                self.pos_internal = 0;
                let dt = now_ms.saturating_sub(self.last_detent_ms);
                self.last_detent_ms = now_ms;

                let mult: i8 = if dt < 20 {
                    3
                } else if dt < 45 {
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
        // CW detent: 00 -> 01 (state 1) -> 11 (state 3) yields +1
        assert_eq!(dec.update(true, false, 100), 0);
        assert_eq!(dec.update(true, true, 160), 1);

        // Next half-cycle: 11 -> 10 (state 2) -> 00 (state 0) yields +1
        assert_eq!(dec.update(false, true, 220), 0);
        assert_eq!(dec.update(false, false, 280), 1);

        // CCW detent: 00 -> 10 (state 2) -> 11 (state 3) yields -1
        assert_eq!(dec.update(false, true, 350), 0);
        assert_eq!(dec.update(true, true, 420), -1);
    }

    #[test]
    fn quadrature_acceleration_and_bounce_rejection() {
        let mut dec = QuadratureDecoder::new(false, false);
        // Bounce on A only without reaching latch state
        assert_eq!(dec.update(true, false, 100), 0);
        assert_eq!(dec.update(false, false, 105), 0);

        // Normal step at t=200
        assert_eq!(dec.update(false, true, 190), 0);
        assert_eq!(dec.update(true, true, 200), -1);

        // Fast step 15ms later -> 3x acceleration
        assert_eq!(dec.update(true, false, 210), 0);
        assert_eq!(dec.update(false, false, 215), -3);
    }
}
