//! Pure, host-testable bus/RPC/backoff and RMT-borrow state machine transitions.

/// Bounded backoff (ms) applied after consecutive SPI2/SD RPC timeouts so a
/// stalled or removed card cannot cause tight retry livelock on the executor.
pub const fn bus_timeout_backoff_ms(consecutive_timeouts: u8) -> u64 {
    match consecutive_timeouts {
        0 => 0,
        1 => 10,
        2 => 25,
        3 => 50,
        _ => 100,
    }
}

/// Bounded backoff (in 2-second WDT ticks) applied after repeated I2C0 bus
/// recovery cycles (`2s -> 4s -> 8s -> 16s -> 30s` cap) while still keeping
/// `wdt0` fed every 2 seconds.
pub const fn i2c_recovery_backoff_ticks(consecutive_recoveries: u8) -> u8 {
    match consecutive_recoveries {
        0 => 0,
        1 => 1,
        2 => 2,
        3 => 4,
        4 => 8,
        _ => 15,
    }
}

/// Matches a tagged RPC response against the caller's expected monotonic `req_id`.
/// Returns `None` for late/stale responses from earlier timed-out requests.
#[inline]
pub fn match_rpc_response<T>(expected_req_id: u32, incoming_req_id: u32, payload: T) -> Option<T> {
    if incoming_req_id == expected_req_id {
        Some(payload)
    } else {
        None
    }
}

/// Gate predicate for SD RPC callers:
/// - All SD RPC is blocked while `quiescing == true` (entering deep sleep / shutdown).
/// - WebUI SD RPC is also blocked while `msc_active == true` (USB MSC owns SD access).
#[inline]
pub const fn sd_rpc_allowed(quiescing: bool, msc_active: bool, is_webui: bool) -> bool {
    !quiescing && !(is_webui && msc_active)
}

/// Shared state machine for race-free borrowing of RMT `CH0` from `rgb_led_task`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RmtBorrowState {
    Idle,
    Requested,
    Granted,
}

impl RmtBorrowState {
    /// Borrower publishes a new borrow request.
    pub fn begin_request(&mut self) {
        *self = Self::Requested;
    }

    /// `rgb_led_task` grants CH0 iff a request is currently active.
    pub fn try_grant(&mut self) -> bool {
        if *self == Self::Requested {
            *self = Self::Granted;
            true
        } else {
            false
        }
    }

    /// Borrower times out or aborts: resets to `Idle` and returns whether CH0 had
    /// already been granted (so the caller knows to wait briefly and return it).
    pub fn cancel_or_timeout(&mut self) -> bool {
        let was_granted = *self == Self::Granted;
        *self = Self::Idle;
        was_granted
    }

    /// Borrower returns CH0 to `rgb_led_task`.
    pub fn release(&mut self) {
        *self = Self::Idle;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monotonic_rpc_req_id_rejects_stale_and_mismatched_responses() {
        let mut seq = 1u32;
        let expected = seq;
        seq = seq.wrapping_add(1);
        assert_eq!(seq, 2);

        // Stale response from an older request is ignored
        assert_eq!(match_rpc_response(expected, 0, "stale"), None);
        // Future/mismatched response is ignored
        assert_eq!(match_rpc_response(expected, 99, "wrong"), None);
        // Exact req_id match succeeds
        assert_eq!(match_rpc_response(expected, expected, "ok"), Some("ok"));
    }

    #[test]
    fn bounded_bus_timeout_and_i2c_recovery_backoff_caps() {
        assert_eq!(bus_timeout_backoff_ms(0), 0);
        assert_eq!(bus_timeout_backoff_ms(1), 10);
        assert_eq!(bus_timeout_backoff_ms(2), 25);
        assert_eq!(bus_timeout_backoff_ms(3), 50);
        assert_eq!(bus_timeout_backoff_ms(4), 100);
        assert_eq!(bus_timeout_backoff_ms(255), 100);

        assert_eq!(i2c_recovery_backoff_ticks(0), 0);
        assert_eq!(i2c_recovery_backoff_ticks(1), 1);
        assert_eq!(i2c_recovery_backoff_ticks(2), 2);
        assert_eq!(i2c_recovery_backoff_ticks(3), 4);
        assert_eq!(i2c_recovery_backoff_ticks(4), 8);
        assert_eq!(i2c_recovery_backoff_ticks(5), 15);
        assert_eq!(i2c_recovery_backoff_ticks(255), 15);
    }

    #[test]
    fn sd_rpc_quiescing_and_msc_gate_rules() {
        // Normal operation: both MSC and WebUI allowed
        assert!(sd_rpc_allowed(false, false, false));
        assert!(sd_rpc_allowed(false, false, true));

        // MSC active: MSC RPC allowed, WebUI RPC blocked
        assert!(sd_rpc_allowed(false, true, false));
        assert!(!sd_rpc_allowed(false, true, true));

        // Quiescing: all SD RPC blocked
        assert!(!sd_rpc_allowed(true, false, false));
        assert!(!sd_rpc_allowed(true, false, true));
        assert!(!sd_rpc_allowed(true, true, false));
        assert!(!sd_rpc_allowed(true, true, true));
    }

    #[test]
    fn rmt_borrow_state_transitions_and_timeout_recovery() {
        let mut st = RmtBorrowState::Idle;

        // Grant while Idle is rejected
        assert!(!st.try_grant());
        assert_eq!(st, RmtBorrowState::Idle);

        // Normal borrow -> grant -> release cycle
        st.begin_request();
        assert_eq!(st, RmtBorrowState::Requested);
        assert!(st.try_grant());
        assert_eq!(st, RmtBorrowState::Granted);
        st.release();
        assert_eq!(st, RmtBorrowState::Idle);

        // Timeout before grant: returns false, resets to Idle
        st.begin_request();
        assert!(!st.cancel_or_timeout());
        assert_eq!(st, RmtBorrowState::Idle);

        // Timeout AFTER grant: returns true so caller returns CH0, resets to Idle
        st.begin_request();
        assert!(st.try_grant());
        assert!(st.cancel_or_timeout());
        assert_eq!(st, RmtBorrowState::Idle);
    }
}
