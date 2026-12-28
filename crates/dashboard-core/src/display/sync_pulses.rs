//! Bounded software observations of the panel's TE signal. These timestamps
//! include interrupt/executor latency and do not count missed physical edges.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::display::te::TeObservations;
//!
//! let mut edges = TeObservations::new();
//! assert!(edges.record(10), "first edge");
//! assert!(edges.record(30), "second edge");
//! assert_eq!(edges.latest_interval_us(), Some(20), "elapsed microseconds");
//! edges.mark_gap();
//! assert_eq!(
//!     edges.latest_interval_us(),
//!     None,
//!     "suspend interval reporting"
//! );
//! ```

use core::fmt::{self, Debug, Formatter};

/// Number of most recent accepted observations retained without allocation.
pub const TE_CAPACITY: usize = 64;

/// Single-owner ring; maintenance gaps invalidate intervals but retain timestamps.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::te::TeObservations;
///
/// let mut edges = TeObservations::new();
/// assert!(edges.record(10), "first edge");
/// assert!(edges.record(30), "second edge");
/// edges.mark_gap();
/// assert_eq!(edges.latest(), Some(30), "history survives maintenance");
/// ```
pub struct TeObservations {
    /// Monotonic microsecond observations in circular storage order.
    timestamps: [u64; TE_CAPACITY],
    /// Next write slot, wrapping modulo capacity.
    next: usize,
    /// Initialized slots, zero through capacity.
    len: usize,
    /// Saturating count of accepted observations replacing the oldest entry.
    overwritten: u64,
    /// Saturating count of nonincreasing timestamps rejected after gap filtering.
    rejected: u32,
    /// Saturating count of explicit observation gaps.
    gaps: u32,
    /// Saturating count of first post-gap observations discarded as potentially stale.
    discarded_after_gap: u32,
    /// Whether the next result must be discarded without recording its timestamp.
    skip_next: bool,
    /// Accepted post-gap observations, saturating at two for interval availability.
    consecutive: u8,
}

impl Default for TeObservations {
    /// Returns an empty ring with no gap or rejection counters, as checked by
    /// [`repeated_gaps_keep_raw_history_and_require_two_new_edges`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/display/sync_pulses.rs).
    #[inline]
    fn default() -> Self { Self::new() }
}

impl TeObservations {
    /// Returns an empty ring; the second accepted observation enables an interval.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::te::TeObservations;
    ///
    /// let edges = TeObservations::new();
    /// assert!(edges.is_empty(), "no initial edge");
    /// ```
    #[inline]
    #[must_use = "the returned value owns the observation state"]
    pub const fn new() -> Self {
        Self {
            timestamps: [0; TE_CAPACITY],
            next: 0,
            len: 0,
            overwritten: 0,
            rejected: 0,
            gaps: 0,
            discarded_after_gap: 0,
            skip_next: false,
            consecutive: 0,
        }
    }

    /// Records software edge time `observed_us` in monotonic microseconds.
    /// Returns true on acceptance, overwriting the oldest slot if full; false
    /// for the first result after a gap or a timestamp <= the last retained one.
    /// Counters saturate, and rejected timestamps do not advance interval history.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::te::TeObservations;
    ///
    /// let mut edges = TeObservations::new();
    /// assert!(edges.record(10), "accept first edge");
    /// assert!(!edges.record(10), "reject a duplicate wake time");
    /// ```
    #[inline]
    pub fn record(
        &mut self,
        observed_us: u64,
    ) -> bool {
        if self.skip_next {
            self.skip_next = false;
            self.discarded_after_gap = self.discarded_after_gap.saturating_add(1);
            return false;
        }
        if self.latest().is_some_and(|last| observed_us <= last) {
            self.rejected = self.rejected.saturating_add(1);
            return false;
        }
        let Some(slot) = self.timestamps.get_mut(self.next) else {
            self.rejected = self.rejected.saturating_add(1);
            return false;
        };
        *slot = observed_us;
        self.consecutive = self.consecutive.saturating_add(1).min(2);
        self.next = if self.next == TE_CAPACITY - 1 {
            0
        } else {
            self.next.saturating_add(1)
        };
        if self.len == TE_CAPACITY {
            self.overwritten = self.overwritten.saturating_add(1);
        } else {
            self.len = self.len.saturating_add(1);
        }
        true
    }

    /// IRQs may have accumulated an old edge during XIP-off maintenance.
    ///
    /// Keep the persistent edge future alive, discard its first result afterwards,
    /// and never form a period using observations on opposite sides of a gap.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::te::TeObservations;
    ///
    /// let mut edges = TeObservations::new();
    /// assert!(edges.record(10), "first edge");
    /// assert!(edges.record(30), "second edge");
    /// edges.mark_gap();
    /// assert!(!edges.record(50), "pending edge may be stale");
    /// assert_eq!(edges.latest(), Some(30), "keep previous accepted edge");
    /// ```
    #[inline]
    pub const fn mark_gap(&mut self) {
        self.gaps = self.gaps.saturating_add(1);
        self.skip_next = true;
        self.consecutive = 0;
    }

    /// Returns the saturating lifetime count of explicitly marked gaps.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::te::TeObservations;
    ///
    /// let mut edges = TeObservations::new();
    /// edges.mark_gap();
    /// edges.mark_gap();
    /// assert_eq!(edges.gaps(), 2, "count each pause");
    /// ```
    #[inline]
    #[must_use = "reading the gap counter does not reset it"]
    pub const fn gaps(&self) -> u32 { self.gaps }

    /// Returns how many first post-gap results were deliberately discarded.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::te::TeObservations;
    ///
    /// let mut edges = TeObservations::new();
    /// edges.mark_gap();
    /// assert!(!edges.record(12), "discard one pending wake");
    /// assert_eq!(edges.discarded_after_gap(), 1, "one discard");
    /// ```
    #[inline]
    #[must_use = "reading the discard count does not reset it"]
    pub const fn discarded_after_gap(&self) -> u32 { self.discarded_after_gap }

    /// Returns retained observation count, at most 64.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::te::TeObservations;
    ///
    /// let mut edges = TeObservations::new();
    /// assert!(edges.record(10), "first edge");
    /// assert!(edges.record(30), "second edge");
    /// assert_eq!(edges.len(), 2, "retained observations");
    /// ```
    #[inline]
    #[must_use = "reading the history length does not consume any edges"]
    pub const fn len(&self) -> usize { self.len }

    /// Returns true before any timestamp has been accepted.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::te::TeObservations;
    ///
    /// let mut edges = TeObservations::new();
    /// assert!(edges.record(0), "zero is a valid timestamp");
    /// assert!(!edges.is_empty(), "retain the first edge");
    /// ```
    #[inline]
    #[must_use = "this query only checks whether an edge has been retained"]
    pub const fn is_empty(&self) -> bool { self.len == 0 }

    /// Returns overwritten ring entries, not missed physical TE edges.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::te::TeObservations;
    ///
    /// let mut edges = TeObservations::new();
    /// for time in 0..=64 {
    ///     assert!(edges.record(time), "monotonic sequence");
    /// }
    /// assert_eq!(edges.overwritten(), 1, "65th edge replaces the first");
    /// ```
    #[inline]
    #[must_use = "reading the overwrite count does not reset it"]
    pub const fn overwritten(&self) -> u64 { self.overwritten }

    /// Returns the saturating count of nonincreasing timestamps rejected.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::te::TeObservations;
    ///
    /// let mut edges = TeObservations::new();
    /// assert!(edges.record(10), "first edge");
    /// assert!(!edges.record(9), "reversed time");
    /// assert_eq!(edges.rejected(), 1, "one rejection");
    /// ```
    #[inline]
    #[must_use = "reading the rejection count does not reset it"]
    pub const fn rejected(&self) -> u32 { self.rejected }

    /// Returns microsecond timestamp at oldest-relative `index`, or `None` when
    /// out of range; retained entries can span explicitly marked gaps.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::te::TeObservations;
    ///
    /// let mut edges = TeObservations::new();
    /// assert!(edges.record(10), "first edge");
    /// assert!(edges.record(30), "second edge");
    /// assert_eq!(edges.get(0), Some(10), "read oldest first");
    /// assert_eq!(edges.get(2), None, "no third edge");
    /// ```
    #[inline]
    #[must_use = "reading a timestamp does not remove it"]
    pub fn get(
        &self,
        index: usize,
    ) -> Option<u64> {
        if index >= self.len {
            return None;
        }
        let slot = if self.len == TE_CAPACITY {
            self.next.checked_add(index)?.checked_rem(TE_CAPACITY)?
        } else {
            index
        };
        self.timestamps.get(slot).copied()
    }

    /// Returns the newest retained microsecond timestamp, even during a gap,
    /// or `None` if no observation was ever accepted.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::te::TeObservations;
    ///
    /// let mut edges = TeObservations::new();
    /// assert_eq!(edges.latest(), None, "no timestamp yet");
    /// assert!(edges.record(0), "first observation");
    /// assert_eq!(edges.latest(), Some(0), "measured zero");
    /// ```
    #[inline]
    #[must_use = "the timestamp is returned without removing the observation"]
    pub fn latest(&self) -> Option<u64> { self.get(self.len.checked_sub(1)?) }

    /// Returns the latest positive observed interval in microseconds, or `None`
    /// until two accepted post-gap observations exist. This is not physical FPS.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::te::TeObservations;
    ///
    /// let mut edges = TeObservations::new();
    /// assert!(edges.record(9), "first edge");
    /// assert_eq!(edges.latest_interval_us(), None, "no interval yet");
    /// assert!(edges.record(21), "next edge");
    /// assert_eq!(edges.latest_interval_us(), Some(12), "elapsed microseconds");
    /// ```
    #[inline]
    #[must_use = "the period is unavailable until two fresh edges are accepted"]
    pub fn latest_interval_us(&self) -> Option<u64> {
        if self.consecutive < 2 {
            return None;
        }
        let previous = self.get(self.len.checked_sub(2)?)?;
        self.latest()?.checked_sub(previous)
    }

    /// Returns age of the retained latest timestamp at `now_us` in microseconds;
    /// `None` denotes no observation or clock reversal. Gaps do not erase this age.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::te::TeObservations;
    ///
    /// let mut edges = TeObservations::new();
    /// assert!(edges.record(9), "first edge");
    /// assert_eq!(edges.age_us(8), None, "reversed time");
    /// assert_eq!(edges.age_us(16), Some(7), "seven microseconds since wake");
    /// ```
    #[inline]
    #[must_use = "the age is unavailable on clock reversal"]
    pub fn age_us(
        &self,
        now_us: u64,
    ) -> Option<u64> {
        now_us.checked_sub(self.latest()?)
    }
}

impl Debug for TeObservations {
    /// Report retained edge count and losses without copying the timestamp ring.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    ///
    /// Consecutive maintenance requests count as separate gaps in
    /// [`repeated_gaps_keep_raw_history_and_require_two_new_edges`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/display/sync_pulses.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("TeObservations")
            .field("len", &self.len)
            .field("overwritten", &self.overwritten)
            .field("rejected", &self.rejected)
            .field("gaps", &self.gaps)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    //! Observer boundaries without panel or interrupt side effects.
    use super::{TE_CAPACITY, TeObservations};

    /// Keep a full ring through repeated maintenance while suppressing cross-gap intervals.
    ///
    /// # Panics
    /// Fails when a discarded or regressed edge affects stored timestamps or sample counts.
    #[test]
    fn repeated_gaps_keep_raw_history_and_require_two_new_edges() {
        let mut edges = TeObservations::default();
        assert_eq!((edges.gaps(), edges.rejected(), edges.discarded_after_gap()), (0, 0, 0));
        for time in 0..64 {
            assert!(edges.record(time), "monotonic wake time");
        }
        assert_eq!(edges.len(), TE_CAPACITY);
        edges.mark_gap();
        edges.mark_gap();
        assert_eq!(edges.latest_interval_us(), None);
        assert!(!edges.record(0), "discard one pending wake");
        assert_eq!(edges.discarded_after_gap(), 1);
        assert_eq!(edges.latest(), Some(63));
        assert_eq!(edges.age_us(62), None);
        assert_eq!(edges.rejected(), 0);
        assert!(edges.record(100), "first fresh observation");
        assert!(!edges.record(100), "duplicate observation");
        assert_eq!(edges.latest_interval_us(), None);
        assert!(edges.record(u64::MAX), "last possible observation");
        assert_eq!(edges.latest_interval_us(), Some(u64::MAX - 100));
        assert_eq!(edges.get(usize::MAX), None);
        assert_eq!(edges.get(0), Some(2));
        assert_eq!(edges.overwritten(), 2);
        assert!(
            heapless::format!(128; "{edges:?}").is_ok_and(|text| text.contains("gaps: 2")),
            "both requests are diagnostic evidence"
        );
    }
}
