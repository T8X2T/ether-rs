//! Pure, host-testable reference-counted state machine for the `VCC3V3` peripheral rail (`GPIO15` / `U2`).
//!
//! On the LilyGO T-Embed CC1101 V1.0 schematic:
//! - `U12 (ME6217 -> VDD3V3)` is always powered from `VSYS` (ESP32-S3, ST7789, SD, PN532, CC1101, Encoder).
//! - `U2 (ME6217 -> VCC3V3)` is gated by `PWR_EN = GPIO15` and powers the WS2812B LED ring,
//!   IR TX/RX (`R29`), and MAX98357A speaker (`SPK_VDD`).

/// Independent hardware subsystems that consume power from the `U2 (VCC3V3)` peripheral rail.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum RailConsumer {
    Led = 0,
    Ir = 1,
    Audio = 2,
}

impl RailConsumer {
    #[inline]
    pub const fn bit(self) -> u8 {
        1u8 << (self as u8)
    }
}

/// Settlement delay (milliseconds) after `GPIO15` transitions `LOW -> HIGH` so `U2 (ME6217)`
/// reaches nominal 3.3 V before LED/IR/Audio transmission begins.
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const RAIL_STABILIZE_MS: u64 = 10;

/// Hardware action required after a state transition on [`PeripheralRailState`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RailTransition {
    /// Physical `GPIO15` state does not need to change.
    Unchanged,
    /// Rail transitioned from idle (0 consumers) to active (>= 1 consumer): drive `GPIO15` HIGH
    /// and wait [`RAIL_STABILIZE_MS`] for `U2` stabilization.
    PowerOn,
    /// Rail transitioned from active to idle (0 consumers): safe to drive `GPIO15` LOW when
    /// runtime peripheral rail gating is enabled.
    PowerOff,
}

/// Bitmask-based reference counter tracking active consumers on the `VCC3V3` peripheral rail.
///
/// Operations are idempotent per consumer: acquiring an already-active consumer or releasing
/// an already-idle consumer returns [`RailTransition::Unchanged`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PeripheralRailState {
    active_mask: u8,
}

#[allow(dead_code)]
impl PeripheralRailState {
    /// Creates an idle rail state with zero active consumers.
    pub const fn new() -> Self {
        Self { active_mask: 0 }
    }

    /// Returns `true` when at least one consumer holds the peripheral rail active.
    #[inline]
    pub const fn is_enabled(&self) -> bool {
        self.active_mask != 0
    }

    /// Returns `true` if `consumer` currently holds a reference on the rail.
    #[inline]
    pub const fn is_consumer_active(&self, consumer: RailConsumer) -> bool {
        (self.active_mask & consumer.bit()) != 0
    }

    /// Returns the number of distinct active consumers (`0..=3`).
    #[inline]
    pub const fn active_count(&self) -> u8 {
        self.active_mask.count_ones() as u8
    }

    /// Acquires the peripheral rail for `consumer` (idempotent).
    ///
    /// Returns [`RailTransition::PowerOn`] only on the `0 -> non-zero` transition.
    pub fn acquire(&mut self, consumer: RailConsumer) -> RailTransition {
        let was_enabled = self.active_mask != 0;
        self.active_mask |= consumer.bit();
        if !was_enabled && self.active_mask != 0 {
            RailTransition::PowerOn
        } else {
            RailTransition::Unchanged
        }
    }

    /// Releases the peripheral rail for `consumer` (idempotent).
    ///
    /// Returns [`RailTransition::PowerOff`] only on the `non-zero -> 0` transition.
    pub fn release(&mut self, consumer: RailConsumer) -> RailTransition {
        let was_enabled = self.active_mask != 0;
        self.active_mask &= !consumer.bit();
        if was_enabled && self.active_mask == 0 {
            RailTransition::PowerOff
        } else {
            RailTransition::Unchanged
        }
    }

    /// Clears all active consumers (e.g., on shutdown/deep-sleep entry).
    pub fn force_off(&mut self) -> RailTransition {
        let was_enabled = self.active_mask != 0;
        self.active_mask = 0;
        if was_enabled {
            RailTransition::PowerOff
        } else {
            RailTransition::Unchanged
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_state_is_idle() {
        let rail = PeripheralRailState::new();
        assert!(!rail.is_enabled());
        assert_eq!(rail.active_count(), 0);
        assert!(!rail.is_consumer_active(RailConsumer::Led));
        assert!(!rail.is_consumer_active(RailConsumer::Ir));
        assert!(!rail.is_consumer_active(RailConsumer::Audio));
    }

    #[test]
    fn idempotent_acquire_and_release() {
        let mut rail = PeripheralRailState::new();
        // First acquire powers rail on
        assert_eq!(rail.acquire(RailConsumer::Ir), RailTransition::PowerOn);
        assert!(rail.is_enabled());
        assert_eq!(rail.active_count(), 1);
        assert!(rail.is_consumer_active(RailConsumer::Ir));

        // Repeated acquire of same consumer is idempotent
        assert_eq!(rail.acquire(RailConsumer::Ir), RailTransition::Unchanged);
        assert_eq!(rail.active_count(), 1);

        // Release transitions back to idle
        assert_eq!(rail.release(RailConsumer::Ir), RailTransition::PowerOff);
        assert!(!rail.is_enabled());
        assert_eq!(rail.active_count(), 0);

        // Repeated release is idempotent
        assert_eq!(rail.release(RailConsumer::Ir), RailTransition::Unchanged);
        assert_eq!(rail.release(RailConsumer::Audio), RailTransition::Unchanged);
    }

    #[test]
    fn multi_consumer_ref_counting_and_zero_consumer_shutoff() {
        let mut rail = PeripheralRailState::new();
        assert_eq!(rail.acquire(RailConsumer::Led), RailTransition::PowerOn);
        assert_eq!(rail.acquire(RailConsumer::Ir), RailTransition::Unchanged);
        assert_eq!(rail.acquire(RailConsumer::Audio), RailTransition::Unchanged);
        assert_eq!(rail.active_count(), 3);

        // Releasing Led and Audio keeps rail on while Ir is active
        assert_eq!(rail.release(RailConsumer::Led), RailTransition::Unchanged);
        assert_eq!(rail.active_count(), 2);
        assert!(rail.is_enabled());

        assert_eq!(rail.release(RailConsumer::Audio), RailTransition::Unchanged);
        assert_eq!(rail.active_count(), 1);
        assert!(rail.is_enabled());
        assert!(rail.is_consumer_active(RailConsumer::Ir));

        // Releasing final consumer triggers PowerOff
        assert_eq!(rail.release(RailConsumer::Ir), RailTransition::PowerOff);
        assert!(!rail.is_enabled());
        assert_eq!(rail.active_count(), 0);
    }

    #[test]
    fn force_off_clears_all_consumers() {
        let mut rail = PeripheralRailState::new();
        assert_eq!(rail.force_off(), RailTransition::Unchanged);

        assert_eq!(rail.acquire(RailConsumer::Led), RailTransition::PowerOn);
        assert_eq!(rail.acquire(RailConsumer::Audio), RailTransition::Unchanged);
        assert_eq!(rail.force_off(), RailTransition::PowerOff);
        assert!(!rail.is_enabled());
        assert_eq!(rail.active_count(), 0);
        assert_eq!(rail.force_off(), RailTransition::Unchanged);
    }
}
