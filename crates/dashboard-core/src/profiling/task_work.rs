//! Elapsed application poll time. Suspended futures contribute no work.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::task_work::WorkWindow;
//!
//! let mut work = WorkWindow::new();
//! work.record(0, 100_000);
//! work.record(900_000, 1_000_000);
//! assert_eq!(
//!     work.percent_tenths(1_000_000),
//!     Some(200),
//!     "20% across two polls"
//! );
//! ```

use core::pin::Pin;
use core::task::{Context, Poll};

use crate::diagnostic_values::fresh;

/// Single-core accumulator of disjoint poll wall times, with >=1-second windows.
///
/// # Examples
///
/// ```
/// use dashboard_core::task_work::WorkWindow;
///
/// let mut work = WorkWindow::default();
/// work.record(0, 1_000_000);
/// assert_eq!(work.percent_tenths(1_000_000), Some(1000), "fully occupied");
/// work.record(999_999, 1_000_001);
/// assert_eq!(work.percent_tenths(1_000_001), None, "overlap");
/// ```
#[derive(Clone, Copy, Default, Debug)]
pub struct WorkWindow {
    /// Start of current accumulation window; absent before first valid poll.
    start_us: Option<u64>,
    /// End of the preceding accepted poll in monotonic microseconds.
    last_end_us: u64,
    /// Checked sum of poll durations in the current window, excluding suspension.
    work_us: u64,
    /// Last completed window's timestamp and work tenths-percent, if valid.
    latest: Option<(u64, u16)>,
}
impl WorkWindow {
    /// Returns an empty accumulator with no fresh work observation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::task_work::WorkWindow;
    ///
    /// let work = WorkWindow::new();
    /// assert_eq!(work.percent_tenths(0), None, "no poll yet");
    /// ```
    #[inline]
    #[must_use = "use one window for each independently polled core"]
    pub const fn new() -> Self {
        Self {
            start_us: None,
            last_end_us: 0,
            work_us: 0,
            latest: None,
        }
    }

    /// One owner per core records disjoint polls. Invalid timing clears validity.
    /// Adds the poll interval `start_us`..`end_us` in monotonic microseconds.
    /// Reversal/overlap or sum overflow resets all history. At >=1 second, publishes
    /// integer tenths-percent and starts a new window at end; scale overflow makes
    /// that result unavailable. Idle gaps contribute elapsed time but no work.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::task_work::WorkWindow;
    ///
    /// let mut work = WorkWindow::new();
    /// work.record(0, 0);
    /// work.record(1_000_000, 1_000_000);
    /// assert_eq!(work.percent_tenths(1_000_000), Some(0), "idle");
    /// work.record(2_000_000, 1_000_000);
    /// assert_eq!(work.percent_tenths(2_000_000), None, "inverted poll");
    /// ```
    #[inline]
    pub fn record(
        &mut self,
        start_us: u64,
        end_us: u64,
    ) {
        if end_us < start_us || (self.start_us.is_some() && start_us < self.last_end_us) {
            *self = Self::new();
            return;
        }
        let origin = *self.start_us.get_or_insert(start_us);
        let Some(work) = self.work_us.checked_add(end_us.abs_diff(start_us)) else {
            *self = Self::new();
            return;
        };
        self.last_end_us = end_us;
        self.work_us = work;
        // The accepted start follows the previous end and the window origin.
        let elapsed = end_us.abs_diff(origin);
        if elapsed >= 1_000_000 {
            // Disjoint polls imply work <= elapsed. Reject overflow before
            // dividing so a broken measurement cannot publish a valid zero.
            self.latest = work
                .checked_mul(1000)
                .and_then(|scaled| u16::try_from(scaled.strict_div(elapsed)).ok())
                .map(|tenths| (end_us, tenths));
            self.start_us = Some(end_us);
            self.work_us = 0;
        }
    }

    /// Tenths of a percent. Old or future-dated observations remain unavailable.
    /// Returns the last completed fraction at monotonic `now_us`, within the
    /// shared two-second freshness limit, or `None` before/after validity.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::task_work::WorkWindow;
    ///
    /// let mut work = WorkWindow::new();
    /// work.record(0, 1_000_000);
    /// assert_eq!(work.percent_tenths(999_999), None, "future timestamp");
    /// assert_eq!(
    ///     work.percent_tenths(3_000_000),
    ///     Some(1000),
    ///     "inclusive expiry"
    /// );
    /// assert_eq!(work.percent_tenths(3_000_001), None, "past expiry");
    /// ```
    #[inline]
    #[must_use = "an expired window has no displayable work fraction"]
    pub fn percent_tenths(
        &self,
        now_us: u64,
    ) -> Option<u16> {
        let (at, value) = self.latest?;
        fresh(at, now_us).then_some(value)
    }
}

/// Wrap a top-level task once; nested wrappers would double count its work.
/// Interrupts during a poll are included; scheduler/IRQ work outside polls is not.
///
/// Returns a future yielding `future`'s unchanged output. `now` supplies monotonic
/// microseconds before/after each poll and `record` receives that pair even for
/// a ready result. Dropping the wrapper drops the inner future; its cancellation
/// guarantees are unchanged. Panics in polling/callbacks are not intercepted.
///
/// # Panics
///
/// Polling propagates panics from the inner future, clock or recorder. A panicking poll
/// does not complete an interval. Poll only until [`Poll::Ready`].
///
/// # Examples
///
/// ```
/// use core::cell::Cell;
/// use core::future::{Future as _, ready};
/// use core::pin::pin;
/// use core::task::{Context, Poll, Waker};
///
/// use dashboard_core::task_work::measure;
///
/// let times = Cell::new(None);
/// let mut task = pin!(measure(
///     ready(7_u8),
///     || 5,
///     |start, end| times.set(Some((start, end)))
/// ));
/// let mut context = Context::from_waker(Waker::noop());
/// assert_eq!(
///     task.as_mut().poll(&mut context),
///     Poll::Ready(7),
///     "forward result"
/// );
/// assert_eq!(times.get(), Some((5, 5)), "ready poll also recorded");
/// ```
#[inline]
pub fn measure<F, Clock, Record>(
    future: F,
    now: Clock,
    record: Record,
) -> impl Future<Output = F::Output>
where
    F: Future,
    Clock: FnMut() -> u64,
    Record: FnMut(u64, u64),
{
    Measured { future, now, record }
}

pin_project_lite::pin_project! {
    // A concrete wrapper stores the inner future once. Nested async functions
    // can retain separate pre/post-first-poll copies of large radio futures.
    /// One pinned inner task with clock/recorder callbacks; avoids copying large
    /// task state into separate pre/post-await storage in another async wrapper.
    /// `future` is structurally pinned. `now` supplies monotonic microseconds;
    /// `record` consumes start/end times after every normally returning poll.
    /// The pinned-field macro accepts only its pin marker on fields, so their
    /// contracts reside here rather than on rejected field doc attributes.
    struct Measured<F, N, R> {
        // Task future, structurally pinned through the generated projection.
        #[pin]
        future: F,
        // Monotonic microsecond clock callback invoked around each inner poll.
        now: N,
        // Callback accepting start/end observations after each completed poll.
        record: R,
    }
}
impl<F, N, R> Future for Measured<F, N, R>
where
    F: Future,
    N: FnMut() -> u64,
    R: FnMut(u64, u64),
{
    /// Unchanged completion value of the wrapped task.
    type Output = F::Output;

    /// Polls the pinned inner task with `cx`, records its elapsed interval and
    /// returns the same pending/ready result; callback execution is outside timing.
    ///
    /// [`suspension_is_excluded_and_drop_does_not_poll_again`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/profiling/task_work.rs)
    /// records a pending poll from 10 to 11 and drops it before the second poll.
    fn poll(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Self::Output> {
        let this = self.project();
        let start = (this.now)();
        let result = this.future.poll(cx);
        (this.record)(start, (this.now)());
        result
    }
}

#[cfg(test)]
mod tests {
    //! Real pending, ready, cancellation and reset paths.
    use core::cell::Cell;
    use core::future::{Future as _, Pending, pending, poll_fn};
    use core::pin::pin;
    use core::task::{Context, Poll, Waker};

    use super::{WorkWindow, measure};

    /// An actual pending future can be cancelled after one timed poll.
    ///
    /// # Panics
    /// Fails on an extra call, an omitted observation or counting a suspended gap.
    #[test]
    fn suspension_is_excluded_and_drop_does_not_poll_again() {
        let clock = Cell::new(10_u64);
        let sample = Cell::new(None);
        let now = || {
            let time = clock.get();
            clock.set(time.strict_add(1));
            time
        };
        let report = |start, end| sample.set(Some((start, end)));
        let mut context = Context::from_waker(Waker::noop());
        {
            let mut task = pin!(measure::<Pending<()>, _, _>(pending(), now, report));
            assert_eq!(task.as_mut().poll(&mut context), Poll::Pending);
        }
        assert_eq!(sample.get(), Some((10, 11)));
        assert_eq!(clock.get(), 12);
        let ready = Cell::new(false);
        let inner = poll_fn(|_cx| if ready.get() { Poll::Ready(42_u8) } else { Poll::Pending });
        let mut task = pin!(measure(inner, now, report));
        assert_eq!(task.as_mut().poll(&mut context), Poll::Pending);
        assert_eq!(sample.get(), Some((12, 13)));
        clock.set(1_000_000);
        ready.set(true);
        assert_eq!(task.as_mut().poll(&mut context), Poll::Ready(42));
        assert_eq!(sample.get(), Some((1_000_000, 1_000_001)));
    }

    /// Scale overflow poisons the completed interval and preserves the next origin.
    ///
    /// # Panics
    /// Fails if overflow or overlap is presented as idle, or interferes with recovery.
    #[test]
    fn work_restarts_after_overflow_and_overlap() {
        let mut work = WorkWindow::new();
        let limit = u64::MAX.strict_div(1000);
        work.record(0, limit);
        assert_eq!(work.percent_tenths(limit), Some(1000));
        let end = limit.strict_mul(2).strict_add(1);
        work.record(limit, end);
        assert_eq!(work.percent_tenths(end), None);
        let next = end.strict_add(1_000_000);
        work.record(next, next);
        assert_eq!(work.percent_tenths(next), Some(0));
        work.record(end, next);
        assert_eq!(work.percent_tenths(next), None);
        work.record(0, 1_000_000);
        assert_eq!(work.percent_tenths(1_000_000), Some(1000));
    }
}
