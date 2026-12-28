//! Completion-based cadence without replaying missed polling ticks.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::ble::poll::{Cadence, Error, Scheduler};
//! let cadence = Cadence { period_ms: 100, deadline_ms: 50 };
//! let result = Scheduler::new(1, [cadence], 5, 10).and_then(|mut schedule| {
//!     let ticket = schedule.next(10)?.ok_or(Error::Token)?;
//!     schedule.complete(ticket, 30, true)?;
//!     Ok((schedule.next(129)?, schedule.next(130)?))
//! });
//! assert!(matches!(result, Ok((None, Some(next))) if next.index() == 0), "due 100 ms after completion");
//! ```

/// Maximum independently scheduled channels; bounds each admission scan.
pub const MAX_CHANNELS: usize = 8;
/// Completion-relative per-channel timing in monotonic milliseconds.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::poll::{Cadence, Error, Scheduler};
/// let invalid = Cadence {
///     period_ms: 10,
///     deadline_ms: 0,
/// };
/// assert!(
///     matches!(
///         Scheduler::new(1, [invalid], 0, 0),
///         Err(Error::Configuration)
///     ),
///     "zero deadline"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cadence {
    /// Positive delay from actual completion to this channel's next due time.
    pub period_ms: u64,
    /// Positive transaction timeout, no greater than [`super::session::MAX_DEADLINE_MS`].
    pub deadline_ms: u64,
}
/// Admission/scheduling failures; most temporal failures permanently stop this scheduler.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::poll::{Cadence, Error, Scheduler};
/// let cadence = Cadence {
///     period_ms: 100,
///     deadline_ms: 50,
/// };
/// let result = Scheduler::new(1, [cadence], 5, 10)
///     .map(|mut schedule| (schedule.tick(9), schedule.next(11)));
/// assert_eq!(
///     result,
///     Ok((Err(Error::Clock), Err(Error::Stopped))),
///     "clock reversal requires a new epoch"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Invalid channel count, zero period/deadline/epoch or excessive deadline.
    Configuration,
    /// Monotonic observer time moved backwards; scheduler is stopped.
    Clock,
    /// Active transaction reached or passed its absolute deadline; scheduler is stopped.
    Timeout,
    /// Completion ticket does not exactly match the active epoch/generation/channel/timing.
    Token,
    /// Checked identity, time or latency arithmetic overflowed; active scheduler is stopped.
    Exhausted,
    /// Scheduler was explicitly stopped or failed earlier.
    Stopped,
}
/// Immutable single-flight admission token, bound to a fresh session epoch and exact timing.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::poll::{Cadence, Scheduler, Ticket};
/// let cadence = Cadence {
///     period_ms: 100,
///     deadline_ms: 50,
/// };
/// let active = Scheduler::new(1, [cadence], 5, 10).and_then(|mut schedule| schedule.next(10));
/// assert_eq!(
///     active.map(|admission| admission.map(Ticket::deadline_ms)),
///     Ok(Some(60)),
///     "deadline includes time spent writing"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket {
    /// Nonzero session epoch; prevents old owners completing newly created schedules.
    epoch: u64,
    /// Zero-based channel index within the scheduler's fixed array.
    index: usize,
    /// Checked monotonically increasing transaction identity within this epoch.
    generation: u64,
    /// Admission time in boot-relative milliseconds.
    started_ms: u64,
    /// Exclusive completion deadline in boot-relative milliseconds.
    deadline_ms: u64,
}
impl Ticket {
    /// Returns `self`'s zero-based channel index.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::poll::{Cadence, Error, Scheduler, Ticket};
    /// let cadence = Cadence {
    ///     period_ms: 100,
    ///     deadline_ms: 50,
    /// };
    /// let result = Scheduler::new(1, [cadence], 5, 10).and_then(|mut schedule| {
    ///     let ticket = schedule.next(10)?.ok_or(Error::Token)?;
    ///     Ok(Ticket::index(ticket))
    /// });
    /// assert_eq!(result, Ok(0), "first due channel");
    /// ```
    #[inline]
    #[must_use = "The channel index selects which request to start."]
    pub const fn index(self) -> usize { self.index }

    /// Returns `self`'s actual admission time in boot-relative milliseconds.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::poll::{Cadence, Error, Scheduler, Ticket};
    /// let cadence = Cadence {
    ///     period_ms: 100,
    ///     deadline_ms: 50,
    /// };
    /// let result = Scheduler::new(1, [cadence], 5, 10).and_then(|mut schedule| {
    ///     let ticket = schedule.next(42)?.ok_or(Error::Token)?;
    ///     Ok(Ticket::started_ms(ticket))
    /// });
    /// assert_eq!(result, Ok(42), "actual admission, even after a stall");
    /// ```
    #[inline]
    #[must_use = "Admission time anchors the measured latency."]
    pub const fn started_ms(self) -> u64 { self.started_ms }

    /// Returns `self`'s exclusive absolute completion deadline in boot-relative milliseconds.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::poll::{Cadence, Error, Scheduler, Ticket};
    /// let cadence = Cadence {
    ///     period_ms: 100,
    ///     deadline_ms: 50,
    /// };
    /// let result = Scheduler::new(1, [cadence], 5, 10).and_then(|mut schedule| {
    ///     let ticket = schedule.next(10)?.ok_or(Error::Token)?;
    ///     let deadline = Ticket::deadline_ms(ticket);
    ///     Ok((deadline, schedule.tick(deadline)))
    /// });
    /// assert_eq!(
    ///     result,
    ///     Ok((60, Err(Error::Timeout))),
    ///     "equality expires the ticket"
    /// );
    /// ```
    #[inline]
    #[must_use = "Completion must precede the absolute deadline."]
    pub const fn deadline_ms(self) -> u64 { self.deadline_ms }
}
/// Aggregate latency of all accepted completions, including unsuccessful replies.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::poll::{Cadence, Error, Latency, Scheduler};
/// let cadence = Cadence {
///     period_ms: 100,
///     deadline_ms: 50,
/// };
/// let result = Scheduler::new(1, [cadence], 5, 10).and_then(|mut schedule| {
///     let ticket = schedule.next(10)?.ok_or(Error::Token)?;
///     schedule.complete(ticket, 17, false)?;
///     Ok(schedule.latency())
/// });
/// assert_eq!(
///     result,
///     Ok(Latency {
///         count: 1,
///         total_ms: 7,
///         max_ms: 7
///     }),
///     "unsuccessful replies also occupy time"
/// );
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Latency {
    /// Number of accepted completions; overflow stops the scheduler instead of wrapping.
    pub count: u64,
    /// Sum of admission-to-completion durations in milliseconds, checked for overflow.
    pub total_ms: u64,
    /// Maximum accepted admission-to-completion duration in milliseconds.
    pub max_ms: u64,
}

/// Fixed-capacity round-robin due-channel scheduler with at most one active transaction.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::poll::{Cadence, Error, Scheduler};
/// let cadence = Cadence {
///     period_ms: 100,
///     deadline_ms: 50,
/// };
/// let result = Scheduler::new(1, [cadence], 5, 10).and_then(|mut schedule| {
///     let ticket = schedule.next(10)?.ok_or(Error::Token)?;
///     let busy = schedule.next(11)?;
///     schedule.complete(ticket, 20, true)?;
///     Ok((busy, schedule.last_success_ms(0)))
/// });
/// assert_eq!(
///     result,
///     Ok((None, Some(20))),
///     "one active ticket until completion"
/// );
/// ```
#[derive(Debug)]
pub struct Scheduler<const N: usize> {
    /// Nonzero session identity shared by all tickets this instance issues.
    epoch: u64,
    /// Validated period/deadline pairs for 1..=8 channels.
    cadences: [Cadence; N],
    /// Next absolute due time per channel in milliseconds, rebased on actual completion.
    due_ms: [u64; N],
    /// Last successful actual receipt time per channel; failures do not advance it.
    successes: [Option<u64>; N],
    /// Required global quiet interval after every accepted completion, in milliseconds.
    gap_ms: u64,
    /// Earliest next admission time after the intertransaction gap, in milliseconds.
    ready_ms: u64,
    /// Latest observed monotonic milliseconds for reversal detection.
    last_ms: u64,
    /// Last allocated transaction generation; checked increments never wrap.
    generation: u64,
    /// Next channel from which the bounded round-robin due scan begins.
    cursor: usize,
    /// Outstanding transaction ticket, absent when idle or stopped.
    active: Option<Ticket>,
    /// Terminal latch requiring creation under a fresh session epoch before reuse.
    stopped: bool,
    /// Checked aggregate accepted completion latency.
    latency: Latency,
}
impl<const N: usize> Scheduler<N> {
    /// Returns a scheduler for nonzero `epoch` and validated `cadences`, with all channels
    /// initially due at boot-relative `now_ms`. `gap_ms` is the post-completion global gap.
    /// Time arithmetic involving the unrestricted gap is checked when a completion occurs.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Configuration`] for zero epoch, a channel count outside
    /// 1..=8, zero period, or a deadline outside 1..=5000 ms.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::poll::{Cadence, Error, Scheduler};
    /// let channel = Cadence { period_ms: 20, deadline_ms: 5 };
    /// assert!(matches!(Scheduler::new(0, [channel], 0, 1), Err(Error::Configuration)), "zero epoch");
    /// let first = Scheduler::new(2, [channel], 0, 1).and_then(|mut schedule| schedule.next(1));
    /// assert!(matches!(first, Ok(Some(ticket)) if ticket.deadline_ms() == 6), "channel due immediately");
    /// ```
    #[inline]
    pub fn new(
        epoch: u64,
        cadences: [Cadence; N],
        gap_ms: u64,
        now_ms: u64,
    ) -> Result<Self, Error> {
        validate(&cadences)?;
        if epoch == 0 {
            return Err(Error::Configuration);
        }
        Ok(Self {
            epoch,
            cadences,
            due_ms: [now_ms; N],
            successes: [None; N],
            gap_ms,
            ready_ms: now_ms,
            last_ms: now_ms,
            generation: 0,
            cursor: 0,
            active: None,
            stopped: false,
            latency: Latency::default(),
        })
    }

    /// At most N slots are inspected and one transaction is admitted per call.
    /// Advances `self` at boot-relative `now_ms`, returning the next due ticket, or
    /// `Ok(None)` while active, inside the global gap, or with no due channel.
    /// Missed periods never create catch-up bursts.
    ///
    /// # Errors
    ///
    /// Propagates [`Self::tick`] failures. Identity or deadline overflow stops
    /// scheduling with [`Error::Exhausted`]. An invalid internal channel stops it
    /// with [`Error::Configuration`].
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::poll::{Cadence, Error, Scheduler};
    /// let cadence = Cadence {
    ///     period_ms: 100,
    ///     deadline_ms: 50,
    /// };
    /// let result = Scheduler::new(1, [cadence], 5, 10).and_then(|mut schedule| {
    ///     let ticket = schedule.next(10)?.ok_or(Error::Token)?;
    ///     let busy = Scheduler::next(&mut schedule, 20)?;
    ///     Ok((ticket.index(), busy, Scheduler::next(&mut schedule, 60)))
    /// });
    /// assert_eq!(
    ///     result,
    ///     Ok((0, None, Err(Error::Timeout))),
    ///     "no replay at the deadline"
    /// );
    /// ```
    #[inline]
    pub fn next(
        &mut self,
        now_ms: u64,
    ) -> Result<Option<Ticket>, Error> {
        self.tick(now_ms)?;
        if self.active.is_some() || now_ms < self.ready_ms {
            return Ok(None);
        }
        // Visit the suffix and then the prefix exactly once, even after a long stall.
        for index in (self.cursor..N).chain(0..self.cursor) {
            let Some((&due, cadence)) = self.due_ms.get(index).zip(self.cadences.get(index)) else {
                return self.fail(Error::Configuration);
            };
            if now_ms < due {
                continue;
            }
            let Some(following) = index.checked_add(1) else {
                return self.fail(Error::Exhausted);
            };
            let Some(generation) = self.generation.checked_add(1) else {
                return self.fail(Error::Exhausted);
            };
            let Some(deadline_ms) = now_ms.checked_add(cadence.deadline_ms) else {
                return self.fail(Error::Exhausted);
            };
            self.generation = generation;
            let ticket = Ticket {
                epoch: self.epoch,
                index,
                generation,
                started_ms: now_ms,
                deadline_ms,
            };
            self.active = Some(ticket);
            self.cursor = if following == N { 0 } else { following };
            return Ok(Some(ticket));
        }
        Ok(None)
    }

    /// Record the actual prompt completion, not a later publication/display time.
    /// Failure changes scheduling but never the last successful receipt stamp.
    /// Completes exact `ticket` in `self` at boot-relative `completed_ms`; `successful`
    /// controls only the last-success stamp. Returns unit after rebasing due/gap times,
    /// aggregating latency and clearing active work.
    ///
    /// # Errors
    ///
    /// A mismatched or retired ticket returns [`Error::Token`] without moving the clock.
    /// Deadline expiry (including equality), time reversal, arithmetic overflow or an
    /// invalid internal channel stop scheduling with [`Error::Timeout`], [`Error::Clock`],
    /// [`Error::Exhausted`] or [`Error::Configuration`] before publishing a completion.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::poll::{Cadence, Error, Scheduler};
    /// let cadence = Cadence {
    ///     period_ms: 100,
    ///     deadline_ms: 50,
    /// };
    /// let result = Scheduler::new(1, [cadence], 5, 10).and_then(|mut schedule| {
    ///     let ticket = schedule.next(10)?.ok_or(Error::Token)?;
    ///     schedule.complete(ticket, 25, true)?;
    ///     let duplicate = Scheduler::complete(&mut schedule, ticket, 26, true);
    ///     Ok((duplicate, schedule.last_success_ms(0)))
    /// });
    /// assert_eq!(
    ///     result,
    ///     Ok((Err(Error::Token), Some(25))),
    ///     "keep the first timestamp"
    /// );
    /// ```
    #[inline]
    pub fn complete(
        &mut self,
        ticket: Ticket,
        completed_ms: u64,
        successful: bool,
    ) -> Result<(), Error> {
        if self.active != Some(ticket) {
            return Err(Error::Token);
        }
        self.tick(completed_ms)?;
        let Some(elapsed) = completed_ms.checked_sub(ticket.started_ms) else {
            return self.fail(Error::Clock);
        };
        let Some(cadence) = self.cadences.get(ticket.index) else {
            return self.fail(Error::Configuration);
        };
        let Some(due_ms) = completed_ms.checked_add(cadence.period_ms) else {
            return self.fail(Error::Exhausted);
        };
        let Some(ready_ms) = completed_ms.checked_add(self.gap_ms) else {
            return self.fail(Error::Exhausted);
        };
        let Some(count) = self.latency.count.checked_add(1) else {
            return self.fail(Error::Exhausted);
        };
        let Some(total_ms) = self.latency.total_ms.checked_add(elapsed) else {
            return self.fail(Error::Exhausted);
        };
        let Some((due, last_success)) = self
            .due_ms
            .get_mut(ticket.index)
            .zip(self.successes.get_mut(ticket.index))
        else {
            return self.fail(Error::Configuration);
        };
        *due = due_ms;
        self.ready_ms = ready_ms;
        self.latency = Latency {
            count,
            total_ms,
            max_ms: self.latency.max_ms.max(elapsed),
        };
        if successful {
            *last_success = Some(completed_ms);
        }
        self.active = None;
        Ok(())
    }

    /// Observes boot-relative `now_ms` in `self`, returning unit while live and before
    /// an active deadline. Idle elapsed time creates no tickets.
    ///
    /// # Errors
    ///
    /// Time reversal or reaching the deadline stops and clears active work with
    /// [`Error::Clock`] or [`Error::Timeout`]. Further calls return [`Error::Stopped`].
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::poll::{Cadence, Error, Scheduler};
    /// let cadence = Cadence {
    ///     period_ms: 100,
    ///     deadline_ms: 50,
    /// };
    /// let result = Scheduler::new(1, [cadence], 5, 10).and_then(|mut schedule| {
    ///     let active = schedule.next(10)?;
    ///     Scheduler::tick(&mut schedule, 59)?;
    ///     Ok((active.is_some(), Scheduler::tick(&mut schedule, 60)))
    /// });
    /// assert_eq!(
    ///     result,
    ///     Ok((true, Err(Error::Timeout))),
    ///     "exclusive deadline"
    /// );
    /// ```
    #[inline]
    pub fn tick(
        &mut self,
        now_ms: u64,
    ) -> Result<(), Error> {
        if self.stopped {
            return Err(Error::Stopped);
        }
        if now_ms < self.last_ms {
            return self.fail(Error::Clock);
        }
        self.last_ms = now_ms;
        if self.active.is_some_and(|ticket| now_ms >= ticket.deadline_ms) {
            return self.fail(Error::Timeout);
        }
        Ok(())
    }

    /// Returns `self`'s last successful completion time for channel `index`, in
    /// boot-relative milliseconds; absent/out-of-range indices return `None`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::poll::{Cadence, Error, Scheduler};
    /// let cadence = Cadence {
    ///     period_ms: 100,
    ///     deadline_ms: 50,
    /// };
    /// let result = Scheduler::new(1, [cadence], 5, 10).and_then(|mut schedule| {
    ///     let ticket = schedule.next(10)?.ok_or(Error::Token)?;
    ///     schedule.complete(ticket, 12, true)?;
    ///     Ok((
    ///         schedule.last_success_ms(0),
    ///         Scheduler::last_success_ms(&schedule, 1),
    ///     ))
    /// });
    /// assert_eq!(
    ///     result,
    ///     Ok((Some(12), None)),
    ///     "only the configured channel has a receipt"
    /// );
    /// ```
    #[inline]
    #[must_use = "Missing receipt times must remain distinct from zero."]
    pub fn last_success_ms(
        &self,
        index: usize,
    ) -> Option<u64> {
        self.successes.get(index).copied().flatten()
    }

    /// Returns `self`'s aggregate latency snapshot, including unsuccessful accepted completions.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::poll::{Cadence, Error, Scheduler};
    /// let cadence = Cadence {
    ///     period_ms: 100,
    ///     deadline_ms: 50,
    /// };
    /// let result = Scheduler::new(1, [cadence], 5, 10).and_then(|mut schedule| {
    ///     let ticket = schedule.next(10)?.ok_or(Error::Token)?;
    ///     schedule.complete(ticket, 23, false)?;
    ///     Ok(Scheduler::latency(&schedule).total_ms)
    /// });
    /// assert_eq!(result, Ok(13), "failure still contributed latency");
    /// ```
    #[inline]
    #[must_use = "This snapshot reports accepted completion times."]
    pub const fn latency(&self) -> Latency { self.latency }

    /// Stop on disconnect or flash park. Recreate only for a fresh Session epoch.
    /// Clears `self`'s active ticket and permanently stops admission, returning unit;
    /// previously collected success/latency evidence is retained for diagnostics.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::poll::{Cadence, Error, Scheduler};
    /// let cadence = Cadence {
    ///     period_ms: 100,
    ///     deadline_ms: 50,
    /// };
    /// let result = Scheduler::new(1, [cadence], 5, 10).and_then(|mut schedule| {
    ///     let ticket = schedule.next(10)?.ok_or(Error::Token)?;
    ///     Scheduler::stop(&mut schedule);
    ///     Ok((schedule.complete(ticket, 11, true), schedule.next(15)))
    /// });
    /// assert_eq!(
    ///     result,
    ///     Ok((Err(Error::Token), Err(Error::Stopped))),
    ///     "no more work in this epoch"
    /// );
    /// ```
    #[inline]
    pub const fn stop(&mut self) {
        self.active = None;
        self.stopped = true;
    }

    /// Stops `self` and returns the supplied `error` for any required output type, retaining
    /// prior diagnostic history but discarding active work.
    ///
    /// # Errors
    ///
    /// Always returns `error`. For example, reaching the exclusive deadline prevents
    /// further admission in [`late_completion_clock_regression_and_stop_do_not_publish`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ble/poll.rs).
    const fn fail<T>(
        &mut self,
        error: Error,
    ) -> Result<T, Error> {
        self.stop();
        Err(error)
    }
}

/// Estimated serialized link occupancy. Above 1000 means the selected periods
/// cannot all be met at this observed round-trip cost; this is not ECU timing.
///
/// Returns the sum of per-channel rounded-up permille costs for validated `cadences`,
/// observed `round_trip_ms` and post-completion `gap_ms`.
///
/// # Errors
///
/// An invalid channel count, period or deadline returns [`Error::Configuration`].
/// Overflow of the combined interval, scaled cost or sum returns [`Error::Exhausted`].
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::poll::{Cadence, Error, utilization_permille};
/// let channels = [Cadence {
///     period_ms: 100,
///     deadline_ms: 500,
/// }; 8];
/// assert_eq!(
///     utilization_permille(&channels, 40, 5),
///     Ok(3600),
///     "combined demand exceeds link capacity"
/// );
/// assert_eq!(
///     utilization_permille(&channels, u64::MAX, 1),
///     Err(Error::Exhausted),
///     "interval overflow"
/// );
/// ```
#[inline]
pub fn utilization_permille(
    cadences: &[Cadence],
    round_trip_ms: u64,
    gap_ms: u64,
) -> Result<u64, Error> {
    validate(cadences)?;
    let cost = round_trip_ms
        .checked_add(gap_ms)
        .and_then(|ms| ms.checked_mul(1000))
        .ok_or(Error::Exhausted)?;
    cadences.iter().try_fold(0_u64, |total, cadence| {
        total
            .checked_add(cost.div_ceil(cadence.period_ms))
            .ok_or(Error::Exhausted)
    })
}

/// Returns unit if `cadences` has 1..=8 channels, positive periods/deadlines and deadlines
/// no greater than [`super::session::MAX_DEADLINE_MS`]. No mutation occurs.
///
/// # Errors
///
/// Returns [`Error::Configuration`] for any violation, including the zero period in
/// [`latency_budget_exposes_unsustainable_fast_channel_load`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ble/poll.rs).
fn validate(cadences: &[Cadence]) -> Result<(), Error> {
    if cadences.is_empty()
        || cadences.len() > MAX_CHANNELS
        || cadences.iter().any(|cadence| {
            cadence.period_ms == 0 || cadence.deadline_ms == 0 || cadence.deadline_ms > super::session::MAX_DEADLINE_MS
        })
    {
        return Err(Error::Configuration);
    }
    Ok(())
}

#[cfg(test)]
/// Cadence, fairness, identity and temporal-failure regressions.
mod tests {
    extern crate alloc;

    use self::alloc::format;
    use self::alloc::string::String;
    use super::*;
    use crate::ble::session::fixture_checks::{Checked as _, check_eq};
    use crate::ble::session::fixture_rejections::Rejected as _;

    /// Returns unit after checking completion-relative scheduling, no stall catch-up and
    /// unsuccessful-completion latency without success-stamp advancement.
    ///
    /// # Errors
    ///
    /// Return the first unexpected scheduler decision or missing ticket.
    #[test]
    fn completion_time_drives_cadence_and_stalls_do_not_replay_ticks() -> Result<(), String> {
        let mut scheduler = Scheduler::new(
            1,
            [Cadence {
                period_ms: 100,
                deadline_ms: 50,
            }],
            5,
            0,
        )
        .checked()?;
        let ticket = scheduler.next(0).checked()?.checked()?;
        check_eq!(scheduler.next(10), Ok(None));
        scheduler.complete(ticket, 40, true).checked()?;
        check_eq!(scheduler.last_success_ms(0), Some(40));
        check_eq!(scheduler.next(139), Ok(None));
        let next = scheduler.next(10_000).checked()?.checked()?;
        check_eq!(next.started_ms(), 10_000);
        scheduler.complete(next, 10_020, false).checked()?;
        check_eq!(scheduler.last_success_ms(0), Some(40));
        check_eq!(scheduler.next(10_021), Ok(None));
        check_eq!(
            scheduler.latency(),
            Latency {
                count: 2,
                total_ms: 60,
                max_ms: 40
            }
        );
        Ok(())
    }

    /// Returns unit after checking due slow channels receive round-robin turns despite
    /// an always-due fast channel.
    ///
    /// # Errors
    ///
    /// Return the first unexpected scheduler decision or missing ticket.
    #[test]
    fn fair_due_channels_include_slow_values_under_fast_channel_load() -> Result<(), String> {
        let mut scheduler = Scheduler::new(
            1,
            [
                Cadence {
                    period_ms: 1,
                    deadline_ms: 100,
                },
                Cadence {
                    period_ms: 1000,
                    deadline_ms: 100,
                },
                Cadence {
                    period_ms: 1000,
                    deadline_ms: 100,
                },
            ],
            0,
            0,
        )
        .checked()?;
        for (now, index, finish) in [(0, 0, 40), (50, 1, 90), (100, 2, 140), (150, 0, 190)] {
            let ticket = scheduler.next(now).checked()?.checked()?;
            check_eq!(ticket.index(), index);
            scheduler.complete(ticket, finish, true).checked()?;
        }
        Ok(())
    }

    /// Returns unit after checking deadline equality, time reversal and explicit stop
    /// reject completion without publishing success.
    ///
    /// # Errors
    ///
    /// Return the first unexpected scheduler decision or missing ticket.
    #[test]
    fn late_completion_clock_regression_and_stop_do_not_publish() -> Result<(), String> {
        for (completion, expected) in [(60, Error::Timeout), (9, Error::Clock), (20, Error::Token)] {
            let mut scheduler = Scheduler::new(
                1,
                [Cadence {
                    period_ms: 100,
                    deadline_ms: 50,
                }],
                0,
                10,
            )
            .checked()?;
            let ticket = scheduler.next(10).checked()?.checked()?;
            if expected == Error::Token {
                scheduler.stop();
            }
            check_eq!(scheduler.complete(ticket, completion, true), Err(expected));
            check_eq!(scheduler.last_success_ms(0), None);
            check_eq!(scheduler.next(100), Err(Error::Stopped));
        }
        Ok(())
    }

    /// Returns unit after checking modeled occupancy, empty/zero-period rejection and
    /// arithmetic overflow.
    ///
    /// # Errors
    ///
    /// Return the first unexpected scheduler decision or missing ticket.
    #[test]
    fn latency_budget_exposes_unsustainable_fast_channel_load() -> Result<(), String> {
        let channels = [Cadence {
            period_ms: 100,
            deadline_ms: 500,
        }; 8];
        check_eq!(utilization_permille(&channels, 40, 5), Ok(3600));
        check_eq!(utilization_permille(&channels, 10, 0), Ok(800));
        check_eq!(Scheduler::<0>::new(1, [], 0, 0).rejected()?, Error::Configuration);
        check_eq!(
            Scheduler::new(
                1,
                [Cadence {
                    period_ms: 0,
                    deadline_ms: 1
                }],
                0,
                0
            )
            .rejected()?,
            Error::Configuration
        );
        check_eq!(utilization_permille(&channels, u64::MAX, 1), Err(Error::Exhausted));
        check_eq!(utilization_permille(&channels, u64::MAX, 0), Err(Error::Exhausted));
        Ok(())
    }

    /// Returns unit after checking an old owner's ticket cannot complete a fresh-epoch
    /// scheduler even with equal channel/timing.
    ///
    /// # Errors
    ///
    /// Return the first unexpected scheduler decision or missing ticket.
    #[test]
    fn recreated_owner_must_reject_previous_epoch_ticket() -> Result<(), String> {
        let cadences = [Cadence {
            period_ms: 100,
            deadline_ms: 50,
        }];
        let mut first = Scheduler::new(1, cadences, 0, 0).checked()?;
        let old = first.next(0).checked()?.checked()?;
        first.stop();
        let mut second = Scheduler::new(2, cadences, 0, 0).checked()?;
        let current = second.next(0).checked()?.checked()?;
        check_eq!(
            current,
            Ticket { epoch: 2, ..old },
            "only the owner epoch should differ"
        );
        check_eq!(second.complete(old, 10, true), Err(Error::Token));
        check_eq!(
            second.last_success_ms(0),
            None,
            "stale completion cannot publish success"
        );
        check_eq!(
            second.complete(current, 10, true),
            Ok(()),
            "current ticket stays active"
        );
        check_eq!(second.last_success_ms(0), Some(10), "record the valid completion time");
        Ok(())
    }

    /// Exercise all eight slots, an exact gap boundary and a wrap to an earlier due slot.
    ///
    /// # Errors
    ///
    /// Return the first unexpected channel, admission, completion or receipt time.
    #[test]
    fn bounded_scan_wraps_to_the_only_due_channel_after_the_gap() -> Result<(), String> {
        let slow = Cadence {
            period_ms: 100,
            deadline_ms: 5_000,
        };
        let fast = Cadence { period_ms: 1, ..slow };
        let mut scheduler = Scheduler::new(1, [slow, fast, slow, slow, slow, slow, slow, slow], 5, 0).checked()?;
        for (now, index) in [
            (0, 0),
            (5, 1),
            (10, 2),
            (15, 3),
            (20, 4),
            (25, 5),
            (30, 6),
            (35, 7),
            (40, 1),
            (45, 1),
        ] {
            let ticket = scheduler.next(now).checked()?.checked()?;
            check_eq!(ticket.index(), index);
            check_eq!(ticket.deadline_ms(), now.checked_add(5_000).checked()?);
            scheduler.complete(ticket, now, true).checked()?;
            check_eq!(scheduler.next(now.checked_add(4).checked()?), Ok(None));
        }
        check_eq!(scheduler.last_success_ms(0), Some(0));
        check_eq!(scheduler.last_success_ms(1), Some(45));
        check_eq!(scheduler.last_success_ms(8), None);
        check_eq!(scheduler.latency().count, 10);
        check_eq!(scheduler.latency().total_ms, 0);
        check_eq!(Scheduler::new(1, [slow; 9], 0, 0).rejected()?, Error::Configuration);
        check_eq!(
            Scheduler::new(
                1,
                [Cadence {
                    deadline_ms: 5_001,
                    ..slow
                }],
                0,
                0
            )
            .rejected()?,
            Error::Configuration
        );
        Ok(())
    }

    /// Reject exhausted time or generation without issuing work or publishing partial state.
    ///
    /// # Errors
    ///
    /// Return the first missing terminal rejection or unexpected change to timing evidence.
    #[test]
    fn arithmetic_exhaustion_preserves_prior_evidence() -> Result<(), String> {
        let cadence = Cadence {
            period_ms: 1,
            deadline_ms: 5,
        };
        let mut late = Scheduler::new(1, [cadence], 0, u64::MAX).checked()?;
        check_eq!(late.next(u64::MAX), Err(Error::Exhausted));
        check_eq!(late.next(u64::MAX), Err(Error::Stopped));
        let mut generations = Scheduler::new(2, [cadence], 0, 0).checked()?;
        generations.generation = u64::MAX;
        check_eq!(generations.next(0), Err(Error::Exhausted));
        check_eq!(generations.next(0), Err(Error::Stopped));
        for (period_ms, gap_ms, count, total_ms) in [
            (u64::MAX, 0, 0, 0),
            (1, u64::MAX, 0, 0),
            (1, 0, u64::MAX, 0),
            (1, 0, 1, u64::MAX),
        ] {
            let mut scheduler = Scheduler::new(3, [Cadence { period_ms, ..cadence }], gap_ms, 0).checked()?;
            let evidence = Latency {
                count,
                total_ms,
                max_ms: 0,
            };
            scheduler.latency = evidence;
            let ticket = scheduler.next(0).checked()?.checked()?;
            check_eq!(scheduler.complete(ticket, 1, true), Err(Error::Exhausted));
            check_eq!(scheduler.latency(), evidence);
            check_eq!(scheduler.last_success_ms(0), None);
            check_eq!(scheduler.due_ms, [0]);
            check_eq!(scheduler.ready_ms, 0);
            check_eq!(scheduler.complete(ticket, 1, true), Err(Error::Token));
            check_eq!(scheduler.next(1), Err(Error::Stopped));
        }
        Ok(())
    }

    /// Ignore stale generation and channel identity even with a far-future completion stamp.
    ///
    /// # Errors
    ///
    /// Return a changed clock, extra sample or retired current ticket after a stale completion.
    #[test]
    fn stale_completion_cannot_advance_clock_or_displace_live_work() -> Result<(), String> {
        let mut scheduler = Scheduler::new(
            1,
            [Cadence {
                period_ms: 2,
                deadline_ms: 20,
            }],
            0,
            0,
        )
        .checked()?;
        let first = scheduler.next(0).checked()?.checked()?;
        scheduler.complete(first, 1, true).checked()?;
        let current = scheduler.next(3).checked()?.checked()?;
        for invalid in [
            first,
            Ticket {
                generation: first.generation,
                ..current
            },
            Ticket {
                index: usize::MAX,
                ..current
            },
        ] {
            check_eq!(scheduler.complete(invalid, u64::MAX, true), Err(Error::Token));
            check_eq!(scheduler.last_success_ms(0), Some(1));
            check_eq!(scheduler.latency().count, 1);
            check_eq!(scheduler.next(4), Ok(None));
        }
        scheduler.complete(current, 5, false).checked()?;
        check_eq!(scheduler.last_success_ms(0), Some(1));
        check_eq!(
            scheduler.latency(),
            Latency {
                count: 2,
                total_ms: 3,
                max_ms: 2
            }
        );
        check_eq!(scheduler.next(6), Ok(None));
        check_eq!(scheduler.next(7).checked()?.checked()?.started_ms(), 7);
        Ok(())
    }
}
