//! Monotonic software observations from publication through frame submission.
//!
//! The render owner consumes each batch once. Only successful frame
//! completion yields latency evidence. Physical edge timing and panel
//! scanout are outside this interval.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_core::input_trace::{InputTracker, Observation};
//! let mut tracker = InputTracker::new();
//! let observation = Observation {
//!     observed_us: 2,
//!     accepted_us: 52,
//!     events: 1,
//! };
//! assert!(tracker.consume(observation, 55), "valid chronology");
//! let trace = tracker.submitted();
//! assert_eq!(
//!     trace.map(|batch| batch.observed_us),
//!     Some(2),
//!     "retain the first observation"
//! );
//! assert_eq!(tracker.submitted(), None, "one frame only");
//! ```
/// Ordered software input observations; physical edge/debounce latency is not directly measured.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::input_trace::Observation;
/// let observed = Observation::new(0, 50);
/// assert_eq!(
///     observed.map(|span| span.events),
///     Some(1),
///     "one debounced event"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Observation {
    /// Earliest software observation time in monotonic microseconds.
    pub observed_us: u64,
    /// Latest acceptance/debounce time in monotonic microseconds, at least `observed_us`.
    pub accepted_us: u64,
    /// Nonzero number of coalesced observations, not necessarily detent magnitude.
    pub events: u32,
}
impl Observation {
    /// Returns one immediately accepted event at monotonic `now_us` microseconds.
    ///
    /// An instant observation at 50 microseconds can be combined with a delayed reset.
    /// See [`deferred_consumption_and_pending_ownership`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/input_trace.rs).
    pub(crate) const fn instant(now_us: u64) -> Self {
        Self {
            observed_us: now_us,
            accepted_us: now_us,
            events: 1,
        }
    }

    /// Appends valid `observation` to optional `target` using chronological merge.
    /// Returns true on assignment/merge; malformed/order/overflow rejection leaves target unchanged.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_trace::Observation;
    /// let mut batch = None;
    /// let sample = Observation {
    ///     observed_us: 0,
    ///     accepted_us: 10,
    ///     events: 1,
    /// };
    /// assert!(Observation::append(&mut batch, sample), "first publication");
    /// let invalid = Observation {
    ///     events: 0,
    ///     ..sample
    /// };
    /// assert!(
    ///     !Observation::append(&mut batch, invalid),
    ///     "reject zero observations"
    /// );
    /// assert_eq!(batch, Some(sample), "keep the previous batch");
    /// ```
    #[inline]
    pub fn append(
        target: &mut Option<Self>,
        observation: Self,
    ) -> bool {
        if observation.events == 0 || observation.observed_us > observation.accepted_us {
            return false;
        }
        if let Some(old) = target.as_mut() {
            return old.merge(observation);
        }
        *target = Some(observation);
        true
    }

    /// Returns one event with software `observed_us` and acceptance `accepted_us`
    /// in monotonic microseconds, or None if observation follows acceptance.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_trace::Observation;
    /// assert_eq!(
    ///     Observation::new(3, 2),
    ///     None,
    ///     "acceptance cannot precede observation"
    /// );
    /// assert_eq!(
    ///     Observation::new(0, 0).map(|event| event.events),
    ///     Some(1),
    ///     "time zero is valid"
    /// );
    /// ```
    #[must_use = "reject reversed source timestamps"]
    #[inline]
    pub const fn new(
        observed_us: u64,
        accepted_us: u64,
    ) -> Option<Self> {
        if observed_us > accepted_us {
            return None;
        }
        Some(Self {
            observed_us,
            accepted_us,
            events: 1,
        })
    }

    /// Merges `newer` with nondecreasing acceptance time, keeping the earliest
    /// observation and checked event sum. Returns false without mutation for invalid
    /// metadata, reversed acceptance or count overflow; observation times may overlap.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_trace::Observation;
    /// let mut batch = Observation {
    ///     observed_us: 10,
    ///     accepted_us: 20,
    ///     events: 1,
    /// };
    /// let overlap = Observation {
    ///     observed_us: 5,
    ///     accepted_us: 30,
    ///     events: 2,
    /// };
    /// assert!(
    ///     batch.merge(overlap),
    ///     "overlapping source intervals are allowed"
    /// );
    /// assert_eq!(batch.observed_us, 5, "keep earliest observation");
    /// assert_eq!(batch.events, 3, "sum events");
    /// ```
    #[inline]
    pub fn merge(
        &mut self,
        newer: Self,
    ) -> bool {
        if self.events == 0
            || self.observed_us > self.accepted_us
            || newer.events == 0
            || newer.observed_us > newer.accepted_us
            || newer.accepted_us < self.accepted_us
        {
            return false;
        }
        let Some(events) = self.events.checked_add(newer.events) else {
            return false;
        };
        self.observed_us = self.observed_us.min(newer.observed_us);
        self.accepted_us = newer.accepted_us;
        self.events = events;
        true
    }
}

/// Render-consumed input batch, attachable once to a frame and meaningful only after valid completion.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::input_trace::InputTrace;
/// let trace = InputTrace {
///     first_id: 1,
///     last_id: 2,
///     observed_us: 3,
///     accepted_us: 4,
///     consumed_us: 5,
///     events: 2,
/// };
/// assert!(
///     trace.valid_before(5),
///     "two events cover both consumption identities"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputTrace {
    /// First nonzero consumption identity in this coalesced batch.
    pub first_id: u64,
    /// Latest consumption identity, at least `first_id`; never wrapped.
    pub last_id: u64,
    /// Earliest software observation in monotonic microseconds.
    pub observed_us: u64,
    /// Latest source acceptance in monotonic microseconds.
    pub accepted_us: u64,
    /// Latest original render-owner consumption in monotonic microseconds.
    pub consumed_us: u64,
    /// Checked total source observations; can exceed the count of consumption identities.
    pub events: u32,
}
impl InputTrace {
    /// Returns whether nonzero identities and the event count are coherent
    /// and observation, acceptance, consumption and `render_us` occur in order.
    /// These software times in microseconds do not establish physical causality.
    ///
    /// Each successful application allocates one consecutive identity and contributes
    /// at least one source event. Reject a batch whose count cannot span those IDs.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_trace::InputTrace;
    /// let trace = InputTrace {
    ///     first_id: 1,
    ///     last_id: 2,
    ///     observed_us: 3,
    ///     accepted_us: 4,
    ///     consumed_us: 5,
    ///     events: 2,
    /// };
    /// assert!(!trace.valid_before(4), "render precedes consumption");
    /// let undercount = InputTrace { events: 1, ..trace };
    /// assert!(
    ///     !undercount.valid_before(5),
    ///     "one event cannot issue two identities"
    /// );
    /// ```
    #[must_use = "check the trace before attaching a completed frame"]
    #[inline]
    pub const fn valid_before(
        self,
        render_us: u64,
    ) -> bool {
        self.first_id != 0
            && self.first_id <= self.last_id
            && self.last_id.strict_sub(self.first_id) < u64::from(self.events)
            && self.observed_us <= self.accepted_us
            && self.accepted_us <= self.consumed_us
            && self.consumed_us <= render_us
    }
}

/// Saturating diagnostic counts; excluded inputs never become completed-frame latency samples.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::input_trace::InputCounters;
/// assert_eq!(
///     InputCounters::ZERO.invalid,
///     0,
///     "no rejected applications yet"
/// );
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InputCounters {
    /// Source events deliberately ignored by control policy.
    pub ignored_events: u64,
    /// Consumed events whose resolved scene caused no panel damage.
    pub no_damage_events: u64,
    /// Consumed events hidden by the resolved overlay policy.
    pub obscured_events: u64,
    /// Rejected trace applications due to metadata, chronology or counter exhaustion.
    pub invalid: u64,
    /// Explicit maintenance gaps; these do not clear pending trace automatically.
    pub maintenance_gaps: u64,
    /// Encoder publisher drop count supplied by external diagnostic aggregation.
    pub encoder_dropped: u64,
    /// Encoder maintenance/page-discard count supplied by external aggregation.
    pub encoder_discarded: u64,
}
impl InputCounters {
    /// Const all-zero counters, including externally populated encoder counts.
    pub const ZERO: Self = Self {
        ignored_events: 0,
        no_damage_events: 0,
        obscured_events: 0,
        invalid: 0,
        maintenance_gaps: 0,
        encoder_dropped: 0,
        encoder_discarded: 0,
    };
}
/// Render-owner trace accumulator; issuance is checked and pending metadata transfers only once.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::input_trace::{InputTracker, Observation};
/// let mut tracker = InputTracker::new();
/// let observation = Observation {
///     observed_us: 2,
///     accepted_us: 52,
///     events: 1,
/// };
/// assert!(tracker.consume(observation, 55), "accept one effect");
/// assert_eq!(
///     tracker.pending().map(|trace| trace.first_id),
///     Some(1),
///     "first issued identity"
/// );
/// ```
#[derive(Debug)]
pub struct InputTracker {
    /// Last issued nonzero consumption identity; MAX prevents further admission.
    sequence: u64,
    /// Last accepted application time in monotonic microseconds, including deferred effects.
    last_us: u64,
    /// Coalesced effects awaiting submission, damage exclusion or obscuration exclusion.
    pending: Option<InputTrace>,
    /// Saturating local diagnostic counters.
    counters: InputCounters,
}
impl Default for InputTracker {
    /// Returns an empty tracker with zero identity/time/counters, as new.
    ///
    /// Two valid applications on a fresh tracker receive IDs one and two.
    /// See [`deferred_consumption_and_pending_ownership`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/input_trace.rs).
    #[inline]
    fn default() -> Self { Self::new() }
}
impl InputTracker {
    /// Returns empty trace state; the first valid application receives identity one.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_trace::InputTracker;
    /// let tracker = InputTracker::new();
    /// assert_eq!(tracker.pending(), None, "no consumed effects yet");
    /// ```
    #[must_use = "retain the tracker across frames"]
    #[inline]
    pub const fn new() -> Self {
        Self {
            sequence: 0,
            last_us: 0,
            pending: None,
            counters: InputCounters::ZERO,
        }
    }

    /// Applies `observation` consumed immediately at monotonic `now_us` microseconds.
    /// Returns admission status; invalid metadata/time/count leaves pending state unchanged
    /// and increments invalid, as apply with equal consumption/application times.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_trace::{InputTracker, Observation};
    /// let mut tracker = InputTracker::new();
    /// let observation = Observation {
    ///     observed_us: 2,
    ///     accepted_us: 52,
    ///     events: 1,
    /// };
    /// assert!(!tracker.consume(observation, 51), "too early");
    /// assert!(tracker.consume(observation, 52), "accepted on time");
    /// assert_eq!(tracker.counters().invalid, 1, "count the rejection once");
    /// ```
    #[inline]
    pub fn consume(
        &mut self,
        observation: Observation,
        now_us: u64,
    ) -> bool {
        self.apply(observation, now_us, now_us)
    }

    /// Deferred effects keep the original consumption time. Apply them only
    /// when the acknowledged change enters the UI.
    ///
    /// `observation` supplies source times/count; `consumed_us` is original consumption
    /// and `now_us` effect application, both monotonic microseconds. Returns true after
    /// checked coalescing/identity issuance; chronology or overflow rejection only increments invalid.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_trace::{InputTracker, Observation};
    /// let mut tracker = InputTracker::new();
    /// let observation = Observation {
    ///     observed_us: 2,
    ///     accepted_us: 52,
    ///     events: 1,
    /// };
    /// assert!(tracker.apply(observation, 55, 80), "acknowledged at 80 us");
    /// assert_eq!(
    ///     tracker.pending().map(|trace| trace.consumed_us),
    ///     Some(55),
    ///     "keep original consumption"
    /// );
    /// ```
    #[inline]
    pub fn apply(
        &mut self,
        observation: Observation,
        consumed_us: u64,
        now_us: u64,
    ) -> bool {
        let result = (|| {
            if observation.events == 0
                || observation.observed_us > observation.accepted_us
                || observation.accepted_us > consumed_us
                || consumed_us > now_us
                || now_us < self.last_us
            {
                return None;
            }
            let sequence = self.sequence.checked_add(1)?;
            let mut pending = InputTrace {
                first_id: sequence,
                last_id: sequence,
                observed_us: observation.observed_us,
                accepted_us: observation.accepted_us,
                consumed_us,
                events: observation.events,
            };
            if let Some(old) = self.pending {
                pending.first_id = old.first_id;
                pending.observed_us = pending.observed_us.min(old.observed_us);
                pending.accepted_us = pending.accepted_us.max(old.accepted_us);
                pending.consumed_us = pending.consumed_us.max(old.consumed_us);
                pending.events = pending.events.checked_add(old.events)?;
            }
            Some(pending)
        })();
        if let Some(pending) = result {
            self.sequence = pending.last_id;
            self.last_us = now_us;
            self.pending = Some(pending);
            true
        } else {
            self.counters.invalid = self.counters.invalid.saturating_add(1);
            false
        }
    }

    /// Returns a copy of the pending batch without consuming its one-submission ownership.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_trace::{InputTracker, Observation};
    /// let mut tracker = InputTracker::new();
    /// let observation = Observation {
    ///     observed_us: 2,
    ///     accepted_us: 52,
    ///     events: 1,
    /// };
    /// assert_eq!(tracker.pending(), None, "empty tracker");
    /// assert!(tracker.consume(observation, 55), "admit observation");
    /// assert_eq!(
    ///     tracker.pending(),
    ///     tracker.submitted(),
    ///     "inspection does not take ownership"
    /// );
    /// ```
    #[must_use = "inspect the pending batch without consuming it"]
    #[inline]
    pub const fn pending(&self) -> Option<InputTrace> { self.pending }

    /// Returns and removes the pending batch for one submitted frame, or None.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_trace::{InputTracker, Observation};
    /// let mut tracker = InputTracker::new();
    /// let observation = Observation {
    ///     observed_us: 2,
    ///     accepted_us: 52,
    ///     events: 1,
    /// };
    /// assert!(tracker.consume(observation, 55), "admit observation");
    /// assert_eq!(
    ///     tracker.submitted().map(|trace| trace.events),
    ///     Some(1),
    ///     "attach one event"
    /// );
    /// assert_eq!(tracker.submitted(), None, "no replay");
    /// ```
    #[inline]
    pub const fn submitted(&mut self) -> Option<InputTrace> { self.pending.take() }

    /// Removes pending input and counts its events as no-damage; does not publish a latency sample.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_trace::{InputTracker, Observation};
    /// let mut tracker = InputTracker::new();
    /// let observation = Observation {
    ///     observed_us: 2,
    ///     accepted_us: 52,
    ///     events: 1,
    /// };
    /// assert!(tracker.consume(observation, 55), "admit observation");
    /// let excluded = {
    ///     tracker.no_damage();
    ///     tracker.counters().no_damage_events
    /// };
    /// assert_eq!(excluded, 1, "no visible change");
    /// assert_eq!(
    ///     tracker.submitted(),
    ///     None,
    ///     "do not measure an unrelated frame"
    /// );
    /// ```
    #[inline]
    pub const fn no_damage(&mut self) {
        if let Some(trace) = self.pending.take() {
            self.counters.no_damage_events = self.counters.no_damage_events.saturating_add(u64::from(trace.events));
        }
    }

    /// A visible critical overlay can hide an action's changed pixels.
    /// Callers must use the resolved page/feedback policy, not alarm presence.
    ///
    /// Conservatively exclude the entire batch on these frames, even
    /// when unrelated pixels change. Never infer causality from global damage.
    /// `obscured` true removes/counts the pending batch; false leaves it unchanged.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_trace::{InputTracker, Observation};
    /// let mut tracker = InputTracker::new();
    /// let observation = Observation {
    ///     observed_us: 2,
    ///     accepted_us: 52,
    ///     events: 1,
    /// };
    /// assert!(tracker.consume(observation, 55), "admit observation");
    /// let excluded = {
    ///     tracker.exclude_obscured(true);
    ///     tracker.counters().obscured_events
    /// };
    /// assert_eq!(excluded, 1, "overlay hid the effect");
    /// assert_eq!(tracker.pending(), None, "retire the obscured event");
    /// ```
    #[inline]
    pub const fn exclude_obscured(
        &mut self,
        obscured: bool,
    ) {
        if obscured && let Some(trace) = self.pending.take() {
            self.counters.obscured_events = self.counters.obscured_events.saturating_add(u64::from(trace.events));
        }
    }

    /// Saturating-adds `events` to deliberate ignores without changing pending trace.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_trace::InputTracker;
    /// let mut tracker = InputTracker::new();
    /// let ignored = {
    ///     tracker.ignore(4);
    ///     tracker.counters().ignored_events
    /// };
    /// assert_eq!(ignored, 4, "policy consumed no action");
    /// ```
    #[inline]
    pub const fn ignore(
        &mut self,
        events: u32,
    ) {
        self.counters.ignored_events = self.counters.ignored_events.saturating_add(u64::from(events));
    }

    /// Counts one maintenance gap without clearing pending effects or reusing identities.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_trace::{InputTracker, Observation};
    /// let mut tracker = InputTracker::new();
    /// let observation = Observation {
    ///     observed_us: 2,
    ///     accepted_us: 52,
    ///     events: 1,
    /// };
    /// assert!(tracker.consume(observation, 55), "admit observation");
    /// let gaps = {
    ///     tracker.maintenance_gap();
    ///     tracker.counters().maintenance_gaps
    /// };
    /// assert_eq!(gaps, 1, "count the interruption");
    /// assert!(tracker.pending().is_some(), "keep pending effects");
    /// ```
    #[inline]
    pub const fn maintenance_gap(&mut self) {
        self.counters.maintenance_gaps = self.counters.maintenance_gaps.saturating_add(1);
    }

    /// Returns local diagnostic counters; encoder fields remain zero until externally combined.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_trace::InputTracker;
    /// let mut tracker = InputTracker::new();
    /// tracker.ignore(2);
    /// let counts = tracker.counters();
    /// assert_eq!(counts.ignored_events, 2, "ignored observations");
    /// assert_eq!(counts.invalid, 0, "policy is separate from chronology");
    /// ```
    #[must_use = "include losses in the diagnostic report"]
    #[inline]
    pub const fn counters(&self) -> InputCounters { self.counters }
}

/// Pending input observations have one consumer and one sequence issuer.
impl !Copy for InputTracker {}

#[cfg(test)]
/// Checked identity and coalesced-count exhaustion regressions.
mod tests {
    use super::*;

    /// Coalescing assigns at least one source event to each consecutive consumption ID.
    ///
    /// # Panics
    ///
    /// Panics on a count that cannot cover the full ID range or a rejected exact fit.
    #[test]
    fn events_cover_the_consumed_id_span() {
        let pair = InputTrace {
            first_id: 1,
            last_id: 2,
            observed_us: 0,
            accepted_us: 0,
            consumed_us: 0,
            events: 1,
        };
        assert!(!pair.valid_before(0), "one event cannot issue two identities");
        assert!(
            InputTrace { events: 2, ..pair }.valid_before(0),
            "one event per consumption"
        );
        let last = InputTrace {
            first_id: u64::MAX,
            last_id: u64::MAX,
            ..pair
        };
        assert!(last.valid_before(0), "last identity remains usable");
        let span = u64::from(u32::MAX);
        let full = InputTrace {
            first_id: u64::MAX.strict_sub(span).strict_add(1),
            events: u32::MAX,
            ..last
        };
        assert!(full.valid_before(0), "maximum event count can cover its exact span");
        assert!(
            !InputTrace {
                first_id: full.first_id.strict_sub(1),
                ..full
            }
            .valid_before(0),
            "one identity too many"
        );
        assert!(
            !InputTrace { first_id: 1, ..full }.valid_before(0),
            "wide ranges cannot be narrowed silently"
        );
    }
    #[test]
    /// Verifies that exhausted identities and event sums reject admission without wrapping or losing prior state.
    ///
    /// # Panics
    ///
    /// Panics if exhaustion advances an ID, changes the batch or misses an invalid count.
    fn exhausted_identity_and_batch_count_cannot_wrap() {
        let mut tracker = InputTracker::new();
        tracker.sequence = u64::MAX;
        assert!(!tracker.consume(Observation::instant(0), 0));
        assert!(tracker.pending().is_none());
        let mut observation = Observation {
            observed_us: 0,
            accepted_us: 1,
            events: u32::MAX,
        };
        let newer = Observation {
            observed_us: 1,
            accepted_us: 2,
            events: 1,
        };
        let original = observation;
        assert!(!observation.merge(newer));
        assert_eq!(observation, original, "overflow cannot update the timestamp");
        assert_eq!(tracker.counters().invalid, 1);
        assert_eq!(tracker.sequence, u64::MAX);
        let mut full = InputTracker::new();
        assert!(full.consume(observation, 1));
        let before = full.pending();
        assert!(!full.consume(newer, 2));
        assert_eq!(full.pending(), before, "rejected addition retains the original trace");
        assert_eq!(full.sequence, 1, "failure cannot consume an identity");
        assert_eq!(full.counters().invalid, 1);
        assert_eq!(observation.events, u32::MAX);
    }

    /// A reset acknowledgment may refer to an earlier consumption without moving the latest clock backwards.
    ///
    /// # Panics
    ///
    /// Panics if application order, single submission or excluded-event accounting changes.
    #[test]
    fn deferred_consumption_and_pending_ownership() {
        let mut tracker = InputTracker::default();
        assert!(tracker.consume(Observation::instant(50), 60));
        let reset = Observation {
            observed_us: 0,
            accepted_us: 1,
            events: 3,
        };
        assert!(tracker.apply(reset, 5, 70));
        let pending = tracker.pending();
        assert_eq!(
            pending,
            Some(InputTrace {
                first_id: 1,
                last_id: 2,
                observed_us: 0,
                accepted_us: 50,
                consumed_us: 60,
                events: 4
            })
        );
        assert!(!tracker.apply(reset, 5, 69));
        assert_eq!(tracker.counters().invalid, 1);
        tracker.maintenance_gap();
        tracker.exclude_obscured(false);
        assert_eq!(tracker.submitted(), pending);
        assert_eq!(tracker.submitted(), None);
        assert!(tracker.consume(reset, 71));
        tracker.exclude_obscured(true);
        assert_eq!(tracker.counters().obscured_events, 3);
        assert!(tracker.consume(reset, 72));
        tracker.no_damage();
        assert_eq!(tracker.counters().no_damage_events, 3);
        assert_eq!(tracker.submitted(), None);
    }
}
