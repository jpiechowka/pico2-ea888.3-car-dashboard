//! Fixed canonical buckets shared by every widget of a channel.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::history::History;
//! let mut history = History::new(10);
//! history.observe(8.0, 0);
//! history.observe(10.0, 334);
//! let mut points = history.view().iter();
//! assert_eq!(points.next(), Some((0, Some(8.0))), "first sample");
//! assert_eq!(points.next(), Some((167, None)), "unobserved interval");
//! assert_eq!(points.next(), Some((334, Some(10.0))), "latest sample");
//! ```
use super::extrema::valid_sample;

/// Fixed chronological graph capacity, independent of configured history duration.
pub const BUCKETS: usize = usize::from(CAPACITY);
/// Storage capacity, bounded by the 64 validity bits.
const CAPACITY: u8 = 60;
/// Same capacity widened for millisecond arithmetic and absolute ordinals.
const ORDINALS: u64 = u64::from(CAPACITY);

/// Copyable snapshot storage; validity bits distinguish absent points from zero.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct HistoryData {
    /// Canonical values in ordinal-modulo-60 storage order; invalid entries ignored.
    values: [f32; BUCKETS],
    /// Initialized point bits for circular slots 0..59; upper four bits remain zero.
    valid: u64,
    /// Newest absolute bucket ordinal on the monotonic uptime axis.
    newest: u64,
    /// Total visible duration in seconds, restricted to 10..=900.
    seconds: u16,
}
impl HistoryData {
    /// Empty 120-second history anchored at ordinal zero.
    pub(crate) const EMPTY: Self = Self {
        values: [0.0; BUCKETS],
        valid: 0,
        newest: 0,
        seconds: 120,
    };

    /// Returns a chronological immutable view borrowing this snapshot storage.
    ///
    /// A replay merge reads the original and merged graph views in identical chronological order.
    /// See [`scalar_snapshot_replay_merge_preserves_non_extrema_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/snapshot_storage.rs).
    pub(crate) const fn view(&self) -> HistoryView<'_> { HistoryView { data: self } }
}

/// Immutable chronological view. Empty buckets have explicit absence; bounds
/// scan only valid points. Early uptime has no invented negative timestamps.
///
/// # Examples
///
/// ```
/// use dashboard_core::history::{History, HistoryView};
/// let mut history = History::new(10);
/// history.observe(5.0, 166);
/// let view = history.view();
/// assert_eq!(
///     HistoryView::point(view, 59),
///     Some((0, Some(5.0))),
///     "first bucket starts at zero"
/// );
/// assert_eq!(HistoryView::point(view, 58), None, "no negative uptime");
/// ```
#[derive(Clone, Copy, Debug)]
pub struct HistoryView<'data> {
    /// Immutable circular data; this view does not own a sampling clock.
    data: &'data HistoryData,
}
impl<'data> HistoryView<'data> {
    /// Returns configured total visible duration in seconds.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::history::{History, HistoryView};
    /// let history = History::new(137);
    /// assert_eq!(
    ///     HistoryView::duration_seconds(history.view()),
    ///     137,
    ///     "custom duration"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use the configured duration when labelling the graph"]
    pub const fn duration_seconds(self) -> u16 { self.data.seconds }

    /// Returns newest absolute bucket ordinal; zero can precede the first sample.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::history::{History, HistoryView};
    /// let mut history = History::new(10);
    /// history.observe(1.0, 10_000);
    /// assert_eq!(
    ///     HistoryView::newest_ordinal(history.view()),
    ///     60,
    ///     "absolute ordinal after one turn"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use the ordinal to locate the latest bucket"]
    pub const fn newest_ordinal(self) -> u64 { self.data.newest }

    /// Returns validity bits in circular storage order, not screen-slot order.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::history::{History, HistoryView};
    /// let mut history = History::new(10);
    /// history.observe(0.0, 167);
    /// assert_eq!(
    ///     HistoryView::validity(history.view()),
    ///     0b10,
    ///     "zero is present in bucket one"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use the presence mask to distinguish gaps from zero"]
    pub const fn validity(self) -> u64 { self.data.valid }

    /// Returns present point count, excluding explicit gaps and pre-uptime slots.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::history::{History, HistoryView};
    /// let mut history = History::new(10);
    /// history.observe(4.0, 0);
    /// history.observe(9.0, 1);
    /// assert_eq!(
    ///     HistoryView::count(history.view()),
    ///     1,
    ///     "same bucket counts once"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use the number of initialized graph buckets"]
    pub const fn count(self) -> usize {
        // The population of the low 60 bits fits even a 16-bit index.
        match usize::try_from(self.data.valid.count_ones()) {
            Ok(count) => count,
            Err(_) => BUCKETS,
        }
    }

    /// Returns canonical minimum/maximum over present points, or `None` if empty.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::history::{History, HistoryView};
    /// let mut history = History::new(10);
    /// assert_eq!(HistoryView::bounds(history.view()), None, "empty graph");
    /// history.observe(-5.0, 0);
    /// history.observe(-2.0, 334);
    /// assert_eq!(
    ///     HistoryView::bounds(history.view()),
    ///     Some((-5.0, -2.0)),
    ///     "gaps do not introduce zero"
    /// );
    /// ```
    #[inline]
    #[must_use = "Handle missing bounds on an empty graph"]
    pub fn bounds(self) -> Option<(f32, f32)> {
        self.values().flatten().fold(None, |bounds, value| {
            Some(bounds.map_or((value, value), |(lo, hi): (f32, f32)| (lo.min(value), hi.max(value))))
        })
    }

    /// Returns exactly sixty plot values from oldest to newest, including gaps
    /// and blank slots before uptime zero. No timestamp conversion is needed.
    pub(crate) fn values(self) -> impl Iterator<Item = Option<f32>> + 'data {
        // The remainder is at most 59 on every target. The split immediately
        // after newest puts the oldest data first and never passes the array end.
        let split = usize::try_from(self.data.newest.rem_euclid(ORDINALS))
            .unwrap_or(0)
            .strict_add(1);
        let (recent, earlier) = self.data.values.split_at(split);
        let older_bits = if self.data.newest < ORDINALS {
            0 // The tail belongs to negative uptime before the first turn.
        } else {
            self.data.valid >> split
        };
        let present = older_bits | (self.data.valid << earlier.len());
        earlier
            .iter()
            .chain(recent)
            .enumerate()
            .map(move |(index, &value)| (present & (1_u64 << index) != 0).then_some(value))
    }

    /// Exactly sixty screen slots, oldest to newest. Before time zero is blank.
    ///
    /// Returns `(bucket_start_ms, optional_value)` at screen `index`, or `None`
    /// for index >=60 or before uptime zero. Inner `None` is an explicit gap;
    /// timestamps are the first integer millisecond belonging to each bucket.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::history::{History, HistoryView};
    /// let mut history = History::new(10);
    /// history.observe(-1.0, 167);
    /// let view = history.view();
    /// assert_eq!(
    ///     HistoryView::point(view, 59),
    ///     Some((167, Some(-1.0))),
    ///     "newest screen slot"
    /// );
    /// assert_eq!(
    ///     HistoryView::point(view, 58),
    ///     Some((0, None)),
    ///     "no earlier reading"
    /// );
    /// assert_eq!(HistoryView::point(view, 60), None, "outside the graph");
    /// ```
    #[inline]
    #[must_use = "Distinguish a missing slot from a gap and a valid value"]
    pub fn point(
        self,
        index: usize,
    ) -> Option<(u64, Option<f32>)> {
        let age = ORDINALS.strict_sub(1).checked_sub(u64::try_from(index).ok()?)?;
        let ordinal = self.data.newest.checked_sub(age)?;
        let slot = usize::try_from(ordinal.rem_euclid(ORDINALS)).ok()?;
        let value = if self.data.valid & (1_u64 << slot) == 0 {
            None
        } else {
            Some(*self.data.values.get(slot)?)
        };
        // Whole periods plus the rounded-up fractional period cannot exceed
        // the time that produced this ordinal, including at the maximum clock.
        let duration = u64::from(self.data.seconds).strict_mul(1000);
        let whole = ordinal.strict_div(ORDINALS).strict_mul(duration);
        let fraction = ordinal.rem_euclid(ORDINALS).strict_mul(duration).div_ceil(ORDINALS);
        let time = whole.strict_add(fraction);
        Some((time, value))
    }

    /// Returns oldest-to-newest timestamp/value pairs, skipping pre-uptime slots
    /// but retaining absent-value gaps; at most sixty entries.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::history::{History, HistoryView};
    /// let mut history = History::new(10);
    /// history.observe(1.0, 0);
    /// history.observe(3.0, 334);
    /// let points = HistoryView::iter(history.view());
    /// assert!(
    ///     points.eq([(0, Some(1.0)), (167, None), (334, Some(3.0))]),
    ///     "gaps stay in time order"
    /// );
    /// ```
    #[inline]
    #[must_use = "Iterate the graph in chronological order"]
    pub fn iter(self) -> impl Iterator<Item = (u64, Option<f32>)> + 'data {
        (0..BUCKETS).filter_map(move |index| self.point(index))
    }
}

/// Single-owner canonical bucket accumulator; late events may update retained
/// buckets without reversing the presentation clock. Caller owns sample ordering.
///
/// # Examples
///
/// ```
/// use dashboard_core::history::History;
/// let mut history = History::new(10);
/// history.observe(1.0, 0);
/// history.observe(2.0, 10_000);
/// assert_eq!(
///     history.view().bounds(),
///     Some((2.0, 2.0)),
///     "evicted after sixty buckets"
/// );
/// ```
#[derive(Debug)]
pub struct History {
    /// Copyable graph contents and configured duration.
    data: HistoryData,
    /// Last presentation/forward-event time in milliseconds, absent initially.
    last_ms: Option<u64>,
    /// Most recently admitted sample timestamp for exact-duplicate suppression.
    observed_ms: Option<u64>,
    /// Checked graph revision; `None` permanently disables identity-based caching.
    revision: Option<u32>,
}
impl History {
    /// Returns an empty history covering `seconds` with revision zero.
    ///
    /// # Panics
    ///
    /// Panics unless the duration is 10 through 900 seconds, inclusive.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::history::History;
    /// let history = History::new(900);
    /// assert_eq!(history.view().duration_seconds(), 900, "longest duration");
    /// assert_eq!(history.view().count(), 0, "no implicit sample");
    /// ```
    #[inline]
    #[must_use = "Use the empty history for the selected duration"]
    pub const fn new(seconds: u16) -> Self {
        assert!(
            seconds >= 10 && seconds <= 900,
            "history duration must be 10 to 900 seconds"
        );
        let mut data = HistoryData::EMPTY;
        data.seconds = seconds;
        Self {
            data,
            last_ms: None,
            observed_ms: None,
            revision: Some(0),
        }
    }

    /// Returns a chronological immutable view of current buckets and gaps.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::history::History;
    /// let mut history = History::new(10);
    /// history.observe(0.0, 0);
    /// assert_eq!(
    ///     history.view().point(59),
    ///     Some((0, Some(0.0))),
    ///     "time and value zero survive"
    /// );
    /// ```
    #[inline]
    #[must_use = "Inspect the chronological graph"]
    pub const fn view(&self) -> HistoryView<'_> { self.data.view() }

    /// Returns a coherent copy for publication without sampling-owner state.
    ///
    /// A replay merge preserves the complete current sequence of graph points.
    /// See [`scalar_snapshot_replay_merge_preserves_non_extrema_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/snapshot_storage.rs).
    pub(crate) const fn data(&self) -> HistoryData { self.data }

    /// Returns the current cache revision, or sticky `None` after counter exhaustion.
    ///
    /// The final revision still supplies a proof before a second clear exhausts it.
    /// See [`exhausted_revision_publishes_without_sample_and_never_freezes_either_buffer`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    pub(crate) const fn revision(&self) -> Option<u32> { self.revision }

    #[cfg(test)]
    /// Forces `revision` for exhaustion fixtures; bypasses normal monotonic issuance.
    ///
    /// Forcing the oil revision one below its maximum leaves exactly one tracked clear.
    /// See [`exhausted_revision_publishes_without_sample_and_never_freezes_either_buffer`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    pub(crate) const fn force_revision(
        &mut self,
        revision: u32,
    ) {
        self.revision = Some(revision);
    }

    /// Advances the cache revision, retaining permanent absence after overflow.
    ///
    /// A clear after the highest revision permanently disables identity reuse.
    /// See [`exhausted_revision_publishes_without_sample_and_never_freezes_either_buffer`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    fn changed(&mut self) { self.revision = self.revision.and_then(|revision| revision.checked_add(1)); }

    /// Clears all point validity and duplicate history, advancing revision even
    /// when already empty; retains duration and presentation clock/ordinal.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::history::History;
    /// let mut history = History::new(10);
    /// history.observe(2.0, 500);
    /// history.clear();
    /// assert_eq!(history.view().count(), 0, "no valid points");
    /// assert_eq!(history.view().newest_ordinal(), 3, "clock retained");
    /// ```
    #[inline]
    pub fn clear(&mut self) {
        self.data.valid = 0;
        self.observed_ms = None;
        self.changed();
    }

    /// Set `seconds`, clearing and reanchoring graph time only when the duration changes.
    ///
    /// Independent extrema and averages are untouched. Exhausted cache identity stays absent.
    ///
    /// # Panics
    ///
    /// Panics before mutation unless the duration is 10 through 900 seconds, inclusive.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::history::History;
    /// let mut history = History::new(10);
    /// history.observe(9.0, 500);
    /// history.set_duration(10);
    /// assert_eq!(
    ///     history.view().count(),
    ///     1,
    ///     "unchanged duration keeps samples"
    /// );
    /// history.set_duration(120);
    /// assert_eq!(history.view().count(), 0, "new scale starts empty");
    /// ```
    #[inline]
    pub fn set_duration(
        &mut self,
        seconds: u16,
    ) {
        assert!(
            (10..=900).contains(&seconds),
            "history duration must be 10 to 900 seconds"
        );
        if self.data.seconds != seconds {
            self.clear();
            self.data.seconds = seconds;
            self.last_ms = None;
            self.data.newest = 0;
        }
    }

    /// Return the number of elapsed buckets, capped at sixty even after a day.
    ///
    /// Advance to monotonic `now_ms`, invalidating newly elapsed buckets. A
    /// backward clock clears history and reanchors it. No missing sample is filled.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::history::History;
    /// let mut history = History::new(10);
    /// history.observe(2.0, 0);
    /// assert_eq!(history.advance(u64::MAX), 60, "bounded catch-up");
    /// assert_eq!(history.view().count(), 0, "old sample expired");
    /// assert_eq!(history.advance(0), 0, "backward clock reanchors");
    /// ```
    #[inline]
    pub fn advance(
        &mut self,
        now_ms: u64,
    ) -> usize {
        let ordinal = self.ordinal(now_ms);
        let backwards = self.last_ms.is_some_and(|last| now_ms < last);
        let elapsed = ordinal.saturating_sub(self.data.newest);
        let visited = usize::try_from(elapsed.min(ORDINALS)).unwrap_or(BUCKETS);
        if backwards {
            self.clear();
        } else if elapsed >= ORDINALS {
            self.data.valid = 0;
        } else {
            for offset in 1..=elapsed {
                let slot = self.data.newest.strict_add(offset).rem_euclid(ORDINALS);
                self.data.valid &= !(1 << slot);
            }
        }
        if ordinal != self.data.newest {
            self.changed();
        }
        self.data.newest = ordinal;
        self.last_ms = Some(now_ms);
        visited
    }

    /// Returns the bucket ordinal containing `at_ms` milliseconds, using quotient
    /// decomposition to avoid overflowing a direct timestamp-times-sixty product.
    ///
    /// At the largest timestamp, all retained starts still agree with a wider integer calculation.
    /// See [`all_duration_presets_custom_and_u64_boundaries_match_wide_integer_oracle`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/sensor_history.rs).
    const fn ordinal(
        &self,
        at_ms: u64,
    ) -> u64 {
        let duration = u64::from(self.data.seconds).strict_mul(1000);
        let whole = at_ms.strict_div(duration).strict_mul(ORDINALS);
        let fraction = at_ms.rem_euclid(duration).strict_mul(ORDINALS).strict_div(duration);
        whole.strict_add(fraction)
    }

    /// Returns the retained bucket for event time `at_ms` milliseconds, advancing
    /// only for current/future events. Returns `None` for an older event outside
    /// the sixty-bucket window; late events never move the clock backward.
    ///
    /// A late observation at 501 ms updates the 500 ms bucket without reversing the 1000 ms window.
    /// See [`delayed_history_events_preserve_window_and_fault_gap_until_real_clock_reversal`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/history_timing.rs).
    fn event_ordinal(
        &mut self,
        at_ms: u64,
    ) -> Option<u64> {
        if self.last_ms.is_none_or(|last| at_ms >= last) {
            let visited = self.advance(at_ms);
            debug_assert!(visited <= BUCKETS, "time jumps must stay bounded");
            return Some(self.data.newest);
        }
        let ordinal = self.ordinal(at_ms);
        self.data
            .newest
            .checked_sub(ordinal)
            .filter(|age| *age < ORDINALS)
            .map(|_| ordinal)
    }

    /// Store canonical `value` in the retained bucket for `received_ms` milliseconds.
    ///
    /// Replace the previous value in that bucket. A nonfinite value or magnitude
    /// above one million creates a gap, even at a duplicate timestamp. A valid
    /// duplicate of the last accepted timestamp cannot refill a faulted bucket.
    /// The caller orders samples. Events older than the window are ignored.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::history::History;
    /// let mut history = History::new(10);
    /// history.observe(1.0, 0);
    /// history.observe(-0.0, 1);
    /// let last = history.view().point(59).and_then(|point| point.1);
    /// assert_eq!(
    ///     last.map(f32::to_bits),
    ///     Some((-0.0_f32).to_bits()),
    ///     "last observation preserves its sign"
    /// );
    /// ```
    #[inline]
    pub fn observe(
        &mut self,
        value: f32,
        received_ms: u64,
    ) {
        if !valid_sample(value) {
            self.invalidate(received_ms);
            return;
        }
        // A duplicate never repopulates a faulted bucket.
        if self.observed_ms == Some(received_ms) {
            return;
        }
        let Some(ordinal) = self.event_ordinal(received_ms) else {
            return;
        };
        // A remainder below 60 fits every supported index width and the fixed array.
        let Ok(slot) = usize::try_from(ordinal.rem_euclid(ORDINALS)) else {
            return;
        };
        let Some(stored) = self.data.values.get_mut(slot) else {
            return;
        };
        self.observed_ms = Some(received_ms);
        let bit = 1_u64 << slot;
        if self.data.valid & bit == 0 || stored.to_bits() != value.to_bits() {
            *stored = value;
            self.data.valid |= bit;
            self.changed();
        }
    }

    /// A sub-bucket fault deliberately sacrifices at most one preceding point
    /// so recovery in this bucket cannot draw a continuous line across an outage.
    ///
    /// Marks the event bucket at `now_ms` milliseconds and its retained predecessor
    /// absent. Too-old events do nothing; future events first advance the window.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::history::History;
    /// let mut history = History::new(10);
    /// history.observe(1.0, 0);
    /// history.observe(2.0, 167);
    /// history.invalidate(168);
    /// history.observe(2.0, 167);
    /// assert_eq!(
    ///     history.view().count(),
    ///     0,
    ///     "fault and predecessor stay empty after replay"
    /// );
    /// history.observe(3.0, 169);
    /// assert_eq!(
    ///     history.view().count(),
    ///     1,
    ///     "newer sample recovers only its bucket"
    /// );
    /// ```
    #[inline]
    pub fn invalidate(
        &mut self,
        now_ms: u64,
    ) {
        let Some(ordinal) = self.event_ordinal(now_ms) else {
            return;
        };
        let slot = ordinal.rem_euclid(ORDINALS);
        let mut mask = 1 << slot;
        if let Some(previous) = ordinal.checked_sub(1)
            && self.data.newest.strict_sub(previous) < ORDINALS
        {
            mask |= 1_u64 << previous.rem_euclid(ORDINALS);
        }
        if self.data.valid & mask != 0 {
            self.data.valid &= !mask;
            self.changed();
        }
    }
}

#[cfg(test)]
/// The value-only iterator must retain the timestamped API's exact slot order.
mod tests {
    extern crate alloc;
    use self::alloc::format;
    use self::alloc::string::String as Message;
    use super::{BUCKETS, History, HistoryView};
    use crate::ble::session::fixture_checks::{check, check_eq};

    /// Compares the sixty chronological slots in `view` with public point lookups.
    ///
    /// # Errors
    /// Returns the first changed slot, zero sign, missing point, or bound.
    fn compare_slots(view: HistoryView<'_>) -> Result<(), Message> {
        let mut values = view.values();
        let mut expected = None;
        for index in 0..BUCKETS {
            let sample = view.point(index).and_then(|point| point.1);
            check_eq!(
                values.next().map(|value| value.map(f32::to_bits)),
                Some(sample.map(f32::to_bits)),
                "slot {index}"
            );
            if let Some(value) = sample {
                expected = Some(expected.map_or((value, value), |(low, high): (f32, f32)| {
                    (low.min(value), high.max(value))
                }));
            }
        }
        check!(values.next().is_none());
        let bits = |(min, max): (f32, f32)| (min.to_bits(), max.to_bits());
        check_eq!(view.bounds().map(bits), expected.map(bits));
        Ok(())
    }

    /// Sweep every starting slot twice, with a sparse first turn and explicit
    /// outages. Then exercise a late event, long jump, time reversal and reset.
    ///
    /// # Errors
    /// Returns a slot, sign, gap or bounds difference at the first mismatch.
    #[test]
    fn plot_slots_preserve_leading_blanks_fault_gaps_signed_zero_and_wrap() -> Result<(), Message> {
        for duration in [10_u16, 137, 900] {
            let mut history = History::new(duration);
            compare_slots(history.view())?;
            for ordinal in 0_u64..=121 {
                let now = ordinal.strict_mul(u64::from(duration)).strict_mul(1000).div_ceil(60);
                if ordinal.is_multiple_of(9) {
                    history.invalidate(now);
                } else {
                    let value = match ordinal.rem_euclid(5) {
                        0 => -0.,
                        1 => 0.,
                        2 => f32::NAN,
                        3 => -18.,
                        _ => 41.,
                    };
                    history.observe(value, now);
                }
                compare_slots(history.view())?;
            }
            history.observe(-1000., u64::from(duration).strict_mul(2000));
            compare_slots(history.view())?;
            history.observe(-0., u64::MAX);
            compare_slots(history.view())?;
            check_eq!(history.advance(0), 0);
            history.observe(0., 0);
            compare_slots(history.view())?;
            history.clear();
            compare_slots(history.view())?;
        }
        Ok(())
    }
}
