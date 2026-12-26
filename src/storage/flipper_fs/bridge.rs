#[cfg(target_arch = "xtensa")]
use crate::hal::board::SharedSpiDevice;
#[cfg(target_arch = "xtensa")]
use core::sync::atomic::{AtomicU32, Ordering};
#[cfg(target_arch = "xtensa")]
use embassy_time::{Delay, Duration, Instant};
#[cfg(target_arch = "xtensa")]
use embedded_hal::{
    delay::DelayNs,
    spi::{Error as BlockingSpiError, ErrorKind, ErrorType, Operation, SpiDevice as BlockingSpiDevice},
};
#[cfg(target_arch = "xtensa")]
use embedded_hal_async::spi::SpiDevice as AsyncSpiDevice;
#[cfg(target_arch = "xtensa")]
use embedded_sdmmc::{Error as SdmmcError, SdCardError, TimeSource, Timestamp};

#[cfg(target_arch = "xtensa")]
pub type SdSpiError = <SharedSpiDevice as embedded_hal_async::spi::ErrorType>::Error;
#[cfg(target_arch = "xtensa")]
pub type StorageError = SdmmcError<SdCardError>;

/// Returns `true` when `deadline_ms != 0` and `now_ms` has reached or passed `deadline_ms`
/// (using modular 32-bit arithmetic so 49-day millisecond wraparound is handled cleanly).
pub const fn sd_step_budget_expired(now_ms: u32, deadline_ms: u32) -> bool {
    deadline_ms != 0 && now_ms.wrapping_sub(deadline_ms) < 0x8000_0000
}

#[cfg(target_arch = "xtensa")]
static SD_STEP_DEADLINE_MS: AtomicU32 = AtomicU32::new(0);

#[cfg(target_arch = "xtensa")]
const SD_BRIDGE_TX_TIMEOUT_MS: u64 = 50;

/// RAII guard that enforces a hard wall-clock budget for a single synchronous
/// `embedded-sdmmc` step so a removed or stalled SD card cannot monopolize the
/// Thread-Mode executor or push `wdt0` toward reset.
#[cfg(target_arch = "xtensa")]
pub struct SdStepBudgetGuard;

#[cfg(target_arch = "xtensa")]
impl Drop for SdStepBudgetGuard {
    fn drop(&mut self) {
        SD_STEP_DEADLINE_MS.store(0, Ordering::Release);
    }
}

#[cfg(target_arch = "xtensa")]
pub fn begin_sd_step_budget(budget_ms: u32) -> SdStepBudgetGuard {
    let now_ms = Instant::now().as_millis() as u32;
    let mut deadline = now_ms.wrapping_add(budget_ms.max(1));
    if deadline == 0 {
        deadline = 1;
    }
    SD_STEP_DEADLINE_MS.store(deadline, Ordering::Release);
    SdStepBudgetGuard
}

#[cfg(target_arch = "xtensa")]
#[inline]
fn is_sd_step_expired() -> bool {
    let deadline = SD_STEP_DEADLINE_MS.load(Ordering::Acquire);
    sd_step_budget_expired(Instant::now().as_millis() as u32, deadline)
}

#[cfg(target_arch = "xtensa")]
#[derive(Clone, Copy, Debug)]
pub enum AsyncSpiBridgeError {
    Spi(SdSpiError),
    Timeout,
}

#[cfg(target_arch = "xtensa")]
impl BlockingSpiError for AsyncSpiBridgeError {
    fn kind(&self) -> ErrorKind {
        match self {
            Self::Spi(err) => BlockingSpiError::kind(err),
            Self::Timeout => ErrorKind::Other,
        }
    }
}

#[cfg(target_arch = "xtensa")]
pub struct AsyncSpiBridge(pub SharedSpiDevice);

#[cfg(target_arch = "xtensa")]
impl ErrorType for AsyncSpiBridge {
    type Error = AsyncSpiBridgeError;
}

/// Polls `fut` to completion with a noop waker until `timeout` elapses, checking
/// `Instant::now()` directly so no `embassy_time::Timer` / executor waker is ever registered.
#[cfg(target_arch = "xtensa")]
fn block_on_with_deadline<F: core::future::Future>(
    fut: F,
    timeout: Duration,
) -> Result<F::Output, ()> {
    let deadline = Instant::now() + timeout;
    let mut fut = core::pin::pin!(fut);
    let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
    loop {
        match fut.as_mut().poll(&mut cx) {
            core::task::Poll::Ready(out) => return Ok(out),
            core::task::Poll::Pending => {
                if Instant::now() >= deadline {
                    return Err(());
                }
                core::hint::spin_loop();
            }
        }
    }
}

#[cfg(target_arch = "xtensa")]
impl BlockingSpiDevice for AsyncSpiBridge {
    fn transaction(&mut self, operations: &mut [Operation<'_, u8>]) -> Result<(), Self::Error> {
        if is_sd_step_expired() {
            return Err(AsyncSpiBridgeError::Timeout);
        }
        match block_on_with_deadline(
            self.0.transaction(operations),
            Duration::from_millis(SD_BRIDGE_TX_TIMEOUT_MS),
        ) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(AsyncSpiBridgeError::Spi(e)),
            Err(()) => Err(AsyncSpiBridgeError::Timeout),
        }
    }
}

/// Delay wrapper for `embedded-sdmmc` that short-circuits immediately once the
/// active `SdStepBudgetGuard` expires and caps individual blocking delays.
#[cfg(target_arch = "xtensa")]
pub struct BoundedSdDelay;

#[cfg(target_arch = "xtensa")]
impl DelayNs for BoundedSdDelay {
    fn delay_ns(&mut self, ns: u32) {
        if is_sd_step_expired() {
            return;
        }
        Delay.delay_ns(ns.min(20_000_000));
    }

    fn delay_us(&mut self, us: u32) {
        if is_sd_step_expired() {
            return;
        }
        Delay.delay_us(us.min(20_000));
    }

    fn delay_ms(&mut self, ms: u32) {
        let mut remaining = ms.min(200);
        while remaining > 0 {
            if is_sd_step_expired() {
                return;
            }
            let slice = remaining.min(10);
            Delay.delay_ms(slice);
            remaining -= slice;
        }
    }
}

#[cfg(target_arch = "xtensa")]
pub struct DummyTimeSource;

#[cfg(target_arch = "xtensa")]
impl TimeSource for DummyTimeSource {
    fn get_timestamp(&self) -> Timestamp {
        Timestamp {
            year_since_1970: 56,
            zero_indexed_month: 0,
            zero_indexed_day: 0,
            hours: 0,
            minutes: 0,
            seconds: 0,
        }
    }
}

