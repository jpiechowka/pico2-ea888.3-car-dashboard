//! Common monotonic clock and deadline race for INFO and collection.
use dashboard_core::discovery::FailureReason;
use embassy_futures::select::{Either, select};

/// Monotonic time seam shared by real firmware and deterministic flow regressions.
pub(crate) trait Clock: Sync {
    /// Returns boot-relative monotonic milliseconds; backwards values fault the session.
    fn now_ms(&self) -> u64;
    /// Waits until absolute `deadline_ms`; returns no earlier than that monotonic time.
    async fn until(
        &self,
        deadline_ms: u64,
    );
}

/// Races `future` with absolute `deadline_ms` using `clock`; returns Timeout if the timer wins.
///
/// Timer is polled first, including equality. A completed future's value is never discarded
/// by a later clock sample: callers retain its effects and check their Session deadline
/// before advancing authority. Owned losing futures drop before return. If `future` is
/// a pinned borrow, its caller must end the retained owner's scope before cleanup or
/// another operation; dropping this borrow alone does not cancel the owner's work.
///
/// # Errors
/// Returns `FailureReason::Timeout` if time has reached the deadline or the timer wins.
pub(crate) async fn before<T>(
    clock: &impl Clock,
    deadline_ms: u64,
    future: impl Future<Output = T>,
) -> Result<T, FailureReason> {
    if clock.now_ms() >= deadline_ms {
        return Err(FailureReason::Timeout);
    }
    match select(clock.until(deadline_ms), future).await {
        Either::First(()) => Err(FailureReason::Timeout),
        Either::Second(value) => Ok(value),
    }
}
