//! Shared maintenance request wakes and the absolute supervisor cadence.
//!
//! A wake prompts a fresh health check. Only the supervisor can consume the
//! pending ticket, decide whether to feed or latch a terminal failure.

use embassy_futures::select::select;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_time::{Duration, Instant, Timer};

/// Interval between ordinary health checks and probe LED updates.
const PERIOD: Duration = Duration::from_millis(50);

/// Return whether the ordinary check is due at `now`. Advance the absolute
/// `deadline` once if due, skipping missed periods after a stall.
///
/// Early maintenance wakes leave the deadline fixed. Neither path feeds a watchdog.
///
/// # Examples
///
/// ```
/// use dashboard_pico2::supervision::periodic;
/// use embassy_time::Instant;
/// let mut deadline = Instant::MIN;
/// assert!(
///     periodic(Instant::MIN, &mut deadline),
///     "initial health check"
/// );
/// assert!(
///     !periodic(Instant::from_millis(1), &mut deadline),
///     "early request"
/// );
/// assert_eq!(deadline, Instant::from_millis(50), "no drift");
/// ```
#[inline]
#[must_use = "only periodic observations may issue ordinary watchdog feeds"]
pub fn periodic(
    now: Instant,
    deadline: &mut Instant,
) -> bool {
    if now < *deadline {
        return false;
    }
    let next = deadline.saturating_add(PERIOD);
    *deadline = if next > now { next } else { now.saturating_add(PERIOD) };
    true
}

/// Wait for the absolute health `deadline` or readiness of the sole-client
/// `requests` mailbox. A `failed` supervisor ignores further requests.
///
/// Cancellation leaves queued tickets untouched. Callers must recheck all
/// health conditions before receiving, even if both futures are ready.
///
/// # Examples
///
/// ```no_run
/// use dashboard_pico2::supervision::wait;
/// use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
/// use embassy_sync::channel::Channel;
/// use embassy_time::Instant;
/// # embassy_futures::block_on(async {
/// let requests = Channel::<CriticalSectionRawMutex, u8, 1>::new();
/// requests.send(1).await;
/// wait(&requests, Instant::MAX, false).await;
/// assert_eq!(
///     requests.try_receive(),
///     Ok(1),
///     "health check precedes dequeue"
/// );
/// # });
/// ```
#[inline]
pub async fn wait<T>(
    requests: &Channel<CriticalSectionRawMutex, T, 1>,
    deadline: Instant,
    failed: bool,
) where
    T: Send,
{
    let timer = Timer::at(deadline);
    if failed {
        timer.await;
    } else {
        // Either outcome leads to the same checks, including a fresh clock sample.
        let _wake = select(requests.ready_to_receive(), timer).await;
    }
}
