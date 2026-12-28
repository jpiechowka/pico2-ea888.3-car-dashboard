//! Fixed-memory integer distributions. Quantiles are explicit inclusive bounds,
//! never interpolated point estimates.
//!
//! Sixteen bins per power of two, exact through 31. Compact instances keep an
//! explicit overflow bucket.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_core::metrics::Histogram;
//! let mut timings = Histogram::<160>::new();
//! assert!(timings.record(0), "zero is a measurement");
//! assert!(timings.record(8192), "overflow is still counted");
//! let report = timings.summary();
//! assert_eq!(report.samples, 2, "accepted samples");
//! assert_eq!(report.overflow, 1, "outside the ordinary bins");
//! ```
use core::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Inclusive bucket interval in the recorded values' units; not an exact quantile.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::metrics::{Bounds, Histogram};
/// let mut timings = Histogram::<976>::new();
/// assert!(timings.record(33), "record the upper edge");
/// assert_eq!(
///     timings.quantile(50),
///     Some(Bounds {
///         lower: 32,
///         upper: 33
///     }),
///     "inclusive pair"
/// );
/// ```
pub struct Bounds {
    /// Smallest value assigned to this bucket.
    pub lower: u64,
    /// Largest value assigned to this bucket, including `u64::MAX` for overflow.
    pub upper: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
/// Immutable counts, exact extrema and bounded nearest-rank quantiles.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::metrics::{Distribution, Histogram};
/// let mut timings = Histogram::<32>::new();
/// assert!(timings.record(90), "retain overflow");
/// let report: Distribution = timings.summary();
/// assert_eq!(report.max, Some(90), "exact even outside ordinary bins");
/// ```
pub struct Distribution {
    /// Accepted observations, including overflow; freezes at `u32::MAX`.
    pub samples: u32,
    /// Accepted observations beyond the configured ordinary bins.
    pub overflow: u32,
    /// Saturating count of observations rejected after sample-count exhaustion.
    pub rejected: u32,
    /// Exact accepted minimum, including overflow values; `None` when empty.
    pub min: Option<u64>,
    /// Exact accepted maximum, including overflow values; `None` when empty.
    pub max: Option<u64>,
    /// Bucket containing rank `ceil(samples * 50 / 100)`, or `None` when empty.
    pub p50: Option<Bounds>,
    /// Bucket containing rank `ceil(samples * 95 / 100)`, or `None` when empty.
    pub p95: Option<Bounds>,
    /// Bucket containing rank `ceil(samples * 99 / 100)`, or `None` when empty.
    pub p99: Option<Bounds>,
}

/// Packed fixed-memory distribution with `N` ordinary bins and one overflow bin.
///
/// `N` must be a multiple of 16 in `32..=976`; 976 covers all `u64` values,
/// while 160 covers `0..=8191` before overflow. Recording never allocates.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::metrics::Histogram;
/// let mut timings = Histogram::<160>::new();
/// assert!(timings.record(8191), "last ordinary sample");
/// assert_eq!(timings.summary().overflow, 0, "ordinary bin");
/// ```
pub struct Histogram<const N: usize> {
    /// Least significant 16 bits of each ordinary bin's count.
    low: [u16; N],
    /// Count bits 16 through 23 for each ordinary bin.
    middle: [u8; N],
    // Unary high bytes: one zero terminates each bin's run of ones.
    // sum(high) <= floor(u32::MAX / 2^24) = 255, so N + 255 <= 1231 bits.
    /// Count bits 24 through 31 encoded as unary runs, each terminated by zero.
    high: [u32; 39],
    /// Number of unary one bits, at most 255 under the total-count bound.
    high_total: u8,
    /// Total accepted observations across ordinary and overflow bins.
    count: u32,
    /// Accepted observations whose index is at least `N`.
    overflow: u32,
    /// Saturating rejected-observation count after `count` reaches `u32::MAX`.
    rejected: u32,
    /// Exact minimum across accepted values; absent before the first record.
    min: Option<u64>,
    /// Exact maximum across accepted values; absent before the first record.
    max: Option<u64>,
}

#[derive(Default)]
/// Forward-only decoder reused for nondecreasing nearest-rank queries.
struct Cursor {
    /// First ordinary bin not yet accumulated.
    next_bin: usize,
    /// Bit offset of the next unary high-count run.
    high_bit: usize,
    /// Accepted observations in all previously decoded ordinary bins.
    cumulative: u64,
}

/// Returns the bin of `value` in 0..=975, with all units through 31 represented exactly.
///
/// Above 31 the top five bits select 16..=31. Each additional power
/// of two moves that interval forward by sixteen bins.
///
/// The last upper edge maps to slot 975.
/// See [`bins_cover_unsigned_domain`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/metrics.rs).
const fn index(value: u64) -> u64 {
    let shift = if value < 32 { 0 } else { value.ilog2().strict_sub(4) };
    u64::from(shift).strict_mul(16).strict_add(value >> shift)
}

/// Returns the inclusive range for an admitted `slot` in 0..=975.
///
/// The last slot has width 2^59. Its upper bound is formed by setting
/// the discarded low bits, without computing one past `u64::MAX`.
///
/// The final interval ends exactly at the unsigned maximum.
/// See [`bins_cover_unsigned_domain`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/metrics.rs).
const fn bounds(slot: u16) -> Bounds {
    let shift = (slot >> 4_u32).saturating_sub(1);
    let significant = if slot < 16 { slot } else { 16 | (slot & 15) };
    let lower = u64::from(significant) << shift;
    Bounds {
        lower,
        upper: lower | (1_u64 << shift).strict_sub(1),
    }
}

impl<const N: usize> Default for Histogram<N> {
    /// Returns an empty histogram.
    ///
    /// # Panics
    ///
    /// Panics for the same invalid `N` as [`Self::new`].
    ///
    /// The first overflow in a fresh 32-bin histogram increments both counters.
    /// See [`compact_debug_counts`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/metrics.rs).
    #[inline]
    fn default() -> Self { Self::new() }
}
impl<const N: usize> Histogram<N> {
    /// Returns an empty histogram.
    ///
    /// # Panics
    ///
    /// Panics unless `N` is a multiple of 16 in `32..=976`.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::metrics::Histogram;
    /// let empty = Histogram::<160>::new();
    /// assert_eq!(empty.summary().min, None, "no recorded zero");
    /// ```
    #[must_use = "retain the empty distribution to record measurements"]
    #[inline]
    pub const fn new() -> Self {
        assert!(
            N >= 32 && N <= 976 && N.is_multiple_of(16),
            "histogram capacity must be 32..=976 in groups of 16"
        );
        Self {
            low: [0; N],
            middle: [0; N],
            high: [0; 39],
            high_total: 0,
            count: 0,
            overflow: 0,
            rejected: 0,
            min: None,
            max: None,
        }
    }

    /// Records `value` in caller-selected units, updating its bin and exact extrema.
    /// Returns `true` on acceptance, including overflow-bin acceptance. At `u32::MAX`
    /// samples, returns `false` and only saturating-increments the rejection count.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::metrics::Histogram;
    /// let mut timings = Histogram::<160>::new();
    /// assert!(timings.record(u64::MAX), "overflow accepted");
    /// assert_eq!(timings.summary().max, Some(u64::MAX), "exact maximum");
    /// ```
    #[inline]
    #[must_use = "check whether the observation was accepted"]
    pub fn record(
        &mut self,
        value: u64,
    ) -> bool {
        if self.count == u32::MAX {
            self.rejected = self.rejected.saturating_add(1);
            return false;
        }
        // Both arrays share the same const length. A bin beyond their end
        // belongs to overflow. All supported targets represent indices to 975.
        let Ok(slot) = usize::try_from(index(value)) else {
            return false;
        };
        if let Some((low, middle)) = self.low.get_mut(slot).zip(self.middle.get_mut(slot)) {
            let (next_low, carry) = low.overflowing_add(1);
            if carry {
                let (next_middle, high_carry) = middle.overflowing_add(1);
                if high_carry {
                    if !Self::increment_high(&mut self.high, slot) {
                        return false;
                    }
                    self.high_total = self.high_total.strict_add(1);
                }
                *middle = next_middle;
            }
            *low = next_low;
        } else {
            self.overflow = self.overflow.strict_add(1);
        }
        // Every bin is bounded by the total, preflighted above.
        self.count = self.count.strict_add(1);
        self.min = Some(self.min.map_or(value, |old| old.min(value)));
        self.max = Some(self.max.map_or(value, |old| old.max(value)));
        true
    }

    // Insert a one before this bin's terminating zero. Only a 24-bit carry
    // reaches here, at most 255 times between clears. Work is bounded by 39
    // word scans, 31 zero selections and 39 word shifts; no allocation.
    /// Insert one unary high unit in `high` for `slot` after a 24-bit carry.
    ///
    /// Returns false without writing if no delimiter exists. For a live histogram
    /// the preflighted count guarantees at most 254 earlier carries, leaving
    /// room for all `N` delimiters, this one bit and the shifted suffix.
    ///
    /// Crossing the 24-bit limit shifts the delimiter even in the final bin.
    /// See [`every_bin_carries_without_changing_dense_distribution`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/metrics.rs).
    fn increment_high(
        high: &mut [u32; 39],
        slot: usize,
    ) -> bool {
        let Ok(mut remaining) = u32::try_from(slot) else {
            return false;
        };
        let mut words = high.iter_mut();
        let Some(word) = words.find(|candidate| {
            let available = candidate.count_zeros();
            if remaining < available {
                true
            } else {
                remaining = remaining.strict_sub(available);
                false
            }
        }) else {
            return false;
        };
        let mut zeros = !*word;
        for _ in 0..remaining {
            zeros &= zeros.strict_sub(1);
        }
        let bit = 1_u32 << zeros.trailing_zeros();
        let mask = bit.strict_sub(1);
        let mut carry = *word >> 31_u32;
        *word = (*word & mask) | ((*word & !mask) << 1_u32) | bit;
        for next in words {
            let prior = *next;
            *next = (prior << 1_u32) | carry;
            carry = prior >> 31_u32;
        }
        true
    }

    /// Returns inclusive bounds around nearest rank `ceil(count * percentile / 100)`.
    /// `percentile` outside `1..=100`, or an empty histogram, returns `None`.
    /// Bounds retain bin width and may extend beyond the exact observed extrema.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::metrics::Histogram;
    /// let mut timings = Histogram::<160>::new();
    /// assert_eq!(timings.quantile(50), None, "empty distribution");
    /// assert!(timings.record(8192), "first overflow value");
    /// assert_eq!(
    ///     timings.quantile(100).map(|range| range.lower),
    ///     Some(8192),
    ///     "overflow boundary"
    /// );
    /// assert_eq!(timings.quantile(101), None, "invalid percentile");
    /// ```
    #[must_use = "inspect the interval or handle an unavailable percentile"]
    #[inline]
    pub fn quantile(
        &self,
        percentile: u8,
    ) -> Option<Bounds> {
        if self.count == 0 || !(1..=100).contains(&percentile) {
            return None;
        }
        let rank = u64::from(self.count).strict_mul(u64::from(percentile)).div_ceil(100);
        self.bounds_at_rank(u32::try_from(rank).ok()?, &mut Cursor::default())
    }

    // Reuse a cursor only for nondecreasing, nonzero ranks. Summary decodes
    // each counter once; individual quantile queries start at the first bin.
    /// Returns the bucket containing one-based `rank` in `1..=count`.
    ///
    /// Advances `cursor` across ordinary bins. Reuse requires nondecreasing
    /// ranks on one unchanged histogram. An incomplete unary stream returns `None`.
    ///
    /// The maximum sample can occupy the overflow bin at count exhaustion.
    /// See [`compact_overflow_exhaustion_preserves_all_bins_and_extrema`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/metrics.rs).
    #[inline]
    fn bounds_at_rank(
        &self,
        rank: u32,
        cursor: &mut Cursor,
    ) -> Option<Bounds> {
        if self.high_total == 0 {
            self.advance::<false>(rank, cursor)?;
        } else {
            self.advance::<true>(rank, cursor)?;
        }
        let last = bounds(u16::try_from(cursor.next_bin.checked_sub(1)?).ok()?);
        if cursor.cumulative >= u64::from(rank) {
            return Some(last);
        }
        Some(Bounds {
            lower: last.upper.checked_add(1)?,
            upper: u64::MAX,
        })
    }

    /// Advance `cursor` to one-based `rank` or the end of the ordinary bins.
    ///
    /// Returns `None` for missing counter data. `HIGH` selects the unary
    /// decoder once per query, avoiding a high-bit test on every low-only bin.
    ///
    /// A count with all 255 high units still admits the final low carry.
    /// See [`exhausted_high_capacity_and_rejection_saturation_match_dense`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/metrics.rs).
    #[inline]
    fn advance<const HIGH: bool>(
        &self,
        rank: u32,
        cursor: &mut Cursor,
    ) -> Option<()> {
        while cursor.cumulative < u64::from(rank) && cursor.next_bin < N {
            let slot = cursor.next_bin;
            let low = *self.low.get(slot)?;
            let middle = *self.middle.get(slot)?;
            let mut count = u32::from(low) | (u32::from(middle) << 16_u32);
            if HIGH {
                while self.high.get(cursor.high_bit >> 5_u32)? & (1_u32 << (cursor.high_bit & 31)) != 0 {
                    count = count.strict_add(1_u32 << 24_u32);
                    cursor.high_bit = cursor.high_bit.strict_add(1);
                }
                cursor.high_bit = cursor.high_bit.strict_add(1);
            }
            cursor.cumulative = cursor.cumulative.strict_add(u64::from(count));
            cursor.next_bin = cursor.next_bin.strict_add(1);
        }
        Some(())
    }

    /// Returns current counts, exact extrema and p50/p95/p99 bounds in one forward
    /// decode. Empty histograms retain `None` extrema/quantiles, not valid zero samples.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::metrics::Histogram;
    /// let mut timings = Histogram::<160>::new();
    /// assert!(timings.record(2), "first sample");
    /// assert!(timings.record(8), "second sample");
    /// let report = timings.summary();
    /// assert_eq!(
    ///     report.p50.map(|range| range.upper),
    ///     Some(2),
    ///     "lower nearest rank"
    /// );
    /// assert_eq!(report.p99.map(|range| range.upper), Some(8), "second rank");
    /// ```
    #[must_use = "consume the snapshot before clearing the live counts"]
    #[inline]
    pub fn summary(&self) -> Distribution {
        let mut cursor = Cursor::default();
        let [p50, p95, p99] = [50_u64, 95, 99].map(|percentile| {
            if self.count == 0 {
                return None;
            }
            let rank = u64::from(self.count).strict_mul(percentile).div_ceil(100);
            self.bounds_at_rank(u32::try_from(rank).ok()?, &mut cursor)
        });
        Distribution {
            samples: self.count,
            overflow: self.overflow,
            rejected: self.rejected,
            min: self.min,
            max: self.max,
            p50,
            p95,
            p99,
        }
    }

    /// Clears every bin, extrema and rejection counter, restoring empty admission.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::metrics::Histogram;
    /// let mut timings = Histogram::<160>::new();
    /// assert!(timings.record(0), "measured zero");
    /// assert_eq!(timings.summary().min, Some(0), "before clear");
    /// timings.clear();
    /// assert_eq!(timings.summary().min, None, "no extrema after reset");
    /// ```
    #[inline]
    pub fn clear(&mut self) {
        self.low.fill(0);
        self.middle.fill(0);
        self.high.fill(0);
        self.high_total = 0;
        self.count = 0;
        self.overflow = 0;
        self.rejected = 0;
        self.min = None;
        self.max = None;
    }
}

impl<const N: usize> fmt::Debug for Histogram<N> {
    /// Show acceptance and overflow counts without reconstructing the compressed bins.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    ///
    /// One accepted overflow prints one sample and no rejections.
    /// See [`compact_debug_counts`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/metrics.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Histogram")
            .field("count", &self.count)
            .field("overflow", &self.overflow)
            .field("rejected", &self.rejected)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
/// Packed-counter regressions against the independently frozen dense implementation.
mod tests {
    extern crate std;
    use self::std::panic::catch_unwind;
    use super::*;

    /// Assigns `count` to the selected `slot` in the test `bins`.
    ///
    /// # Panics
    ///
    /// Panics if a fixture uses a slot outside its configured capacity.
    fn set_bin(
        bins: &mut [u32],
        slot: usize,
        count: u32,
    ) {
        let target = bins.get_mut(slot);
        assert!(target.is_some(), "fixture slot {slot} outside capacity");
        if let Some(counter) = target {
            *counter = count;
        }
    }

    /// Returns equivalent packed/dense states from `bins`, using each occupied bin's
    /// lower edge as its extrema representative.
    ///
    /// # Panics
    ///
    /// Panics for invalid `N` or total > `u32::MAX`.
    fn seeded<const N: usize>(bins: [u32; N]) -> (Histogram<N>, dense::Histogram<N>) {
        let mut packed = Histogram::new();
        let original = dense::Histogram::from_bins(bins);
        let mut words = packed.high.iter_mut();
        let mut active = words.next();
        let mut mask = 1_u32;
        for ((low, middle), count) in packed.low.iter_mut().zip(&mut packed.middle).zip(bins) {
            let [first, second, third, run] = count.to_le_bytes();
            *low = u16::from_le_bytes([first, second]);
            *middle = third;
            packed.high_total = packed.high_total.strict_add(run);
            for bit in 0..=run {
                if bit != run {
                    assert!(active.is_some(), "unary seed exceeds fixed storage");
                    if let Some(word) = active.as_deref_mut() {
                        *word |= mask;
                    }
                }
                mask = mask.rotate_left(1);
                if mask == 1 {
                    active = words.next();
                }
            }
        }
        packed.count = original.total();
        packed.min = original.minimum();
        packed.max = original.maximum();
        (packed, original)
    }

    /// Compares `packed` and `original` across all 256 percentile inputs.
    ///
    /// # Panics
    ///
    /// Panics if counts, intervals, extrema or rejection semantics differ.
    fn same<const N: usize>(
        packed: &Histogram<N>,
        original: &dense::Histogram<N>,
    ) {
        assert_eq!(packed.summary(), original.summary());
        for percentile in 0..=u8::MAX {
            assert_eq!(
                packed.quantile(percentile),
                original.quantile(percentile),
                "percentile {percentile}"
            );
        }
    }

    /// Checks constant construction and rejects unsupported widths on either side of the valid range.
    ///
    /// # Panics
    ///
    /// Panics if a supported constant has observations or any invalid capacity is accepted.
    #[test]
    fn exact_capacity_contract() {
        /// A compact timer histogram constructed entirely at compile time.
        const EMPTY: Histogram<160> = Histogram::new();
        assert_eq!(EMPTY.summary(), Distribution::default());
        assert!(catch_unwind(Histogram::<16>::new).is_err(), "below minimum");
        assert!(catch_unwind(Histogram::<33>::new).is_err(), "partial octave");
        assert!(catch_unwind(Histogram::<992>::new).is_err(), "above maximum");
    }

    /// Checks adjacent bin boundaries and monotonic coverage across the entire unsigned domain.
    ///
    /// # Panics
    ///
    /// Panics on a gap, overlap or incorrect edge assignment.
    #[test]
    fn bins_cover_unsigned_domain() {
        let mut next = Some(0_u64);
        for slot in 0_u16..976 {
            let bin = bounds(slot);
            assert_eq!(next, Some(bin.lower), "adjacent bin {slot}");
            assert_eq!(index(bin.lower), u64::from(slot), "lower edge");
            assert_eq!(index(bin.upper), u64::from(slot), "upper edge");
            next = bin.upper.checked_add(1);
        }
        assert_eq!(next, None, "last bucket ends at the unsigned maximum");
    }

    /// Missing high-bit delimiters cannot overwrite the fixed storage.
    ///
    /// # Panics
    ///
    /// Panics if the impossible full suffix is changed or accepted.
    #[test]
    fn missing_delimiter_is_rejected_before_mutation() {
        let mut high = [u32::MAX; 39];
        assert!(!Histogram::<976>::increment_high(&mut high, 975));
        assert_eq!(high, [u32::MAX; 39]);
    }

    /// Diagnostic formatting summarizes counters without dumping the packed storage.
    ///
    /// # Panics
    ///
    /// Panics on failed formatting or an unexpected counter.
    #[test]
    fn compact_debug_counts() {
        use core::fmt::Write as _;

        use heapless::String;
        let mut histogram = Histogram::<32>::default();
        assert!(histogram.record(32));
        let mut text = String::<96>::new();
        assert_eq!(write!(&mut text, "{histogram:?}"), Ok(()));
        assert_eq!(text.as_str(), "Histogram { count: 1, overflow: 1, rejected: 0, .. }");
    }

    #[test]
    /// Checks both packed carry boundaries at every bin against differently positioned high runs.
    ///
    /// # Panics
    ///
    /// Panics if either carry changes the admitted observations or summaries.
    fn every_bin_carries_without_changing_dense_distribution() {
        // A carry before, within or after another run moves a different suffix.
        // Exhaust all 976 positions, both low-counter boundaries and existing
        // high runs crossing word boundaries, without billions of insertions.
        for slot in 0_u16..976 {
            for count in [u32::from(u16::MAX), (1_u32 << 24_u32) - 1] {
                for occupied in [0_u16, 31, 512, 975] {
                    let mut bins = [0; 976];
                    set_bin(&mut bins, usize::from(occupied), (63_u32 << 24_u32) + 7);
                    set_bin(&mut bins, usize::from(slot), count);
                    let (mut packed, mut original) = seeded(bins);
                    let value = bounds(slot).lower;
                    for _ in 0..2_u8 {
                        assert_eq!(packed.record(value), original.record(value));
                        assert_eq!(packed.summary(), original.summary());
                    }
                }
            }
        }
    }

    #[test]
    /// Checks high-run exhaustion, rejection saturation and clear/reuse against dense counts.
    ///
    /// # Panics
    ///
    /// Panics if a full high run, saturation or reuse differs from the dense oracle.
    fn exhausted_high_capacity_and_rejection_saturation_match_dense() {
        for slot in 0_u16..976 {
            let mut carry_bins = [0; 976];
            set_bin(&mut carry_bins, usize::from(slot), u32::MAX - (1_u32 << 24_u32));
            let (mut carry_packed, mut carry_original) = seeded(carry_bins);
            assert!(carry_packed.record(bounds(slot).lower));
            assert!(carry_original.record(bounds(slot).lower));
            assert_eq!(carry_packed.summary(), carry_original.summary());
            let mut bins = [0; 976];
            set_bin(&mut bins, usize::from(slot), u32::MAX - 1);
            let (mut packed, mut original) = seeded(bins);
            let value = bounds(slot).lower;
            assert!(packed.record(value));
            assert!(original.record(value));
            packed.rejected = u32::MAX - 1;
            original.set_rejected(u32::MAX - 1);
            for rejected in [0, 1, u64::MAX] {
                assert!(!packed.record(rejected));
                assert!(!original.record(rejected));
            }
            assert_eq!(packed.summary(), original.summary());
            packed.clear();
            original.clear();
            assert!(packed.record(u64::MAX));
            assert!(original.record(u64::MAX));
            assert_eq!(packed.summary(), original.summary());
        }
        // All 255 high units already exist, spread over separate bins. A
        // final low carry must not overwrite their delimiters or overflow.
        let mut bins = [0; 976];
        for count in &mut bins[700..955] {
            *count = 1_u32 << 24_u32;
        }
        bins[975] = (1_u32 << 24_u32) - 2;
        let (mut packed, mut original) = seeded(bins);
        assert!(packed.record(u64::MAX));
        assert!(original.record(u64::MAX));
        same(&packed, &original);
        assert!(!packed.record(0));
        assert!(!original.record(0));
        same(&packed, &original);
    }

    #[test]
    /// Verifies the last accepted overflow sample freezes compact counts and exact extrema coherently.
    ///
    /// # Panics
    ///
    /// Panics if overflow is lost or mutates extrema after exhaustion.
    fn compact_overflow_exhaustion_preserves_all_bins_and_extrema() {
        let mut bins = [0; 160];
        bins[159] = u32::MAX - 1;
        let (mut packed, mut original) = seeded(bins);
        assert!(packed.record(u64::MAX));
        assert!(original.record(u64::MAX));
        same(&packed, &original);
        assert!(!packed.record(0));
        assert!(!original.record(0));
        same(&packed, &original);
    }

    /// Checks 96 deterministic distributions at valid capacity `N`, including boundary
    /// inserts and every percentile.
    ///
    /// # Panics
    ///
    /// Panics on an invalid generator index or any packed/dense disagreement.
    fn random_distributions<const N: usize>() {
        let mut seed = 9181_u64;
        for round in 0_u32..96 {
            let mut bins = [0_u32; N];
            let mut remaining = u32::MAX;
            for _ in 0..512_u16 {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                let [byte0, byte1, byte2, byte3, byte4, byte5, byte6, byte7] = seed.to_le_bytes();
                let draw = u32::from_le_bytes([byte0, byte1, byte2, byte3]);
                let position = u32::from_le_bytes([byte4, byte5, byte6, byte7]);
                let slot = usize::try_from(position).ok().and_then(|offset| offset.checked_rem(N));
                let width = round.strict_rem(25);
                let count = (draw & (1_u32 << width).strict_sub(1)).min(remaining);
                let selected = slot.and_then(|index| bins.get_mut(index));
                assert!(selected.is_some(), "every draw must map to a live bin");
                if let Some(bin) = selected {
                    *bin = bin.strict_add(count);
                }
                remaining = remaining.strict_sub(count);
            }
            let (mut packed, mut original) = seeded(bins);
            same(&packed, &original);
            for value in [0, 31, 32, 8191, 8192, u64::MAX] {
                assert_eq!(packed.record(value), original.record(value));
                same(&packed, &original);
            }
        }
    }

    #[test]
    /// Exercises exact-only, compact-overflow and full-range capacities with sparse/dense seeds.
    ///
    /// # Panics
    ///
    /// Panics if a seed is invalid or any reference comparison fails.
    fn seeded_sparse_dense_and_overflow_distributions_match_all_percentiles() {
        random_distributions::<32>();
        random_distributions::<160>();
        random_distributions::<976>();
    }

    #[test]
    /// Checks every full-range bucket edge and 20,000 deterministic streaming samples against the oracle.
    ///
    /// # Panics
    ///
    /// Panics if an endpoint, random observation or rank differs from the dense reference.
    fn all_value_bin_edges_and_random_streams_match_frozen_dense() {
        let mut packed = Histogram::<976>::new();
        let mut original = dense::Histogram::<976>::new();
        for slot in 0_u16..976 {
            let bucket = bounds(slot);
            for value in [
                bucket.lower.saturating_sub(1),
                bucket.lower,
                bucket.upper,
                bucket.upper.saturating_add(1),
            ] {
                assert_eq!(packed.record(value), original.record(value));
            }
            assert_eq!(packed.summary(), original.summary());
        }
        let mut seed = 19_u64;
        for step in 0_u32..20_000 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            assert_eq!(packed.record(seed), original.record(seed));
            if step.is_multiple_of(100) {
                same(&packed, &original);
            }
        }
        same(&packed, &original);
    }
    // The oracle retains the original exponent/subdivision formula and dense counters.
    // Checked conversions and shift-based division keep it independent of the packed implementation.
    /// Frozen dense arithmetic from commit `168cb0d7`; intentionally independent of packed helpers.
    mod dense {
        use super::{Bounds, Distribution};
        /// Reference histogram with one full-width counter per ordinary bin.
        pub(super) struct Histogram<const N: usize> {
            /// Ordinary counts, exposed only for test seeding.
            bins: [u32; N],
            /// Accepted samples, including overflow.
            count: u32,
            /// Samples outside the first `N` bins.
            overflow: u32,
            /// Saturating rejected count after sample exhaustion.
            rejected: u32,
            /// Exact minimum or `None` when empty.
            min: Option<u64>,
            /// Exact maximum or `None` when empty.
            max: Option<u64>,
        }

        /// Returns the independently computed full-range bucket `0..=975` for `value`.
        fn index(value: u64) -> Option<usize> {
            if value < 16 {
                return usize::try_from(value).ok();
            }
            let exponent = value.ilog2();
            let sub = value.strict_sub(1_u64 << exponent) >> exponent.strict_sub(4);
            let base = usize::try_from(exponent).ok()?.strict_sub(4).strict_mul(16);
            Some(16_usize.strict_add(base).strict_add(usize::try_from(sub).ok()?))
        }

        /// Returns independently computed inclusive bounds for a valid `index` below 976.
        fn bounds(index: usize) -> Option<Bounds> {
            let number = u64::try_from(index).ok()?;
            if number < 16 {
                return Some(Bounds {
                    lower: number,
                    upper: number,
                });
            }
            let offset = number.strict_sub(16);
            let exponent = 4_u64.strict_add(offset >> 4_u32);
            let width = 1_u64 << exponent.strict_sub(4);
            let lower = (1_u64 << exponent).strict_add((offset & 15).strict_mul(width));
            Some(Bounds {
                lower,
                upper: lower.strict_add(width.strict_sub(1)),
            })
        }

        impl<const N: usize> Default for Histogram<N> {
            /// Returns empty reference state with the capacity contract of `Self::new`.
            fn default() -> Self { Self::new() }
        }
        impl<const N: usize> Histogram<N> {
            /// Returns empty reference state.
            ///
            /// # Panics
            ///
            /// Panics unless `N` is a multiple of 16 in `32..=976`.
            pub(super) const fn new() -> Self {
                assert!(
                    N >= 32 && N <= 976 && N.is_multiple_of(16),
                    "histogram capacity must be 32..=976 in groups of 16"
                );
                Self {
                    bins: [0; N],
                    count: 0,
                    overflow: 0,
                    rejected: 0,
                    min: None,
                    max: None,
                }
            }

            /// Returns a dense baseline with `bins` represented by their lower edges.
            ///
            /// # Panics
            ///
            /// Panics if the total overflows or an occupied bin has no representable interval.
            pub(super) fn from_bins(bins: [u32; N]) -> Self {
                let mut reference = Self::new();
                for (slot, count) in bins.iter().copied().enumerate() {
                    reference.count = reference.count.strict_add(count);
                    if count != 0 {
                        let edge = bounds(slot).map(|range| range.lower);
                        assert!(edge.is_some(), "valid dense interval");
                        if reference.min.is_none() {
                            reference.min = edge;
                        }
                        reference.max = edge;
                    }
                }
                reference.bins = bins;
                reference
            }

            /// Returns accepted count before any rejection attempts.
            pub(super) const fn total(&self) -> u32 { self.count }

            /// Returns the least occupied lower edge, if present.
            pub(super) const fn minimum(&self) -> Option<u64> { self.min }

            /// Returns the greatest occupied lower edge, if present.
            pub(super) const fn maximum(&self) -> Option<u64> { self.max }

            /// Seeds the rejection counter with `value` for saturation testing.
            pub(super) const fn set_rejected(
                &mut self,
                value: u32,
            ) {
                self.rejected = value;
            }

            /// Records `value` and its exact extrema. Returns `true` when accepted,
            /// including overflow; returns `false` at count exhaustion and only increments rejections.
            pub(super) fn record(
                &mut self,
                value: u64,
            ) -> bool {
                if self.count == u32::MAX {
                    self.rejected = self.rejected.saturating_add(1);
                    return false;
                }
                let bin = index(value).and_then(|slot| self.bins.get_mut(slot));
                if let Some(counter) = bin {
                    *counter = counter.strict_add(1);
                } else {
                    self.overflow = self.overflow.strict_add(1);
                }
                self.count = self.count.strict_add(1);
                self.min = Some(self.min.map_or(value, |old| old.min(value)));
                self.max = Some(self.max.map_or(value, |old| old.max(value)));
                true
            }

            /// Returns the dense nearest-rank bin for `percentile` in `1..=100`;
            /// invalid percentiles or empty state return `None`. Overflow extends to `u64::MAX`.
            pub(super) fn quantile(
                &self,
                percentile: u8,
            ) -> Option<Bounds> {
                if self.count == 0 || !(1..=100).contains(&percentile) {
                    return None;
                }
                let rank = u64::from(self.count).strict_mul(u64::from(percentile)).div_ceil(100);
                let mut cumulative = 0_u64;
                for (index, &count) in self.bins.iter().enumerate() {
                    cumulative = cumulative.strict_add(u64::from(count));
                    if cumulative >= rank {
                        return bounds(index);
                    }
                }
                Some(Bounds {
                    lower: bounds(N.checked_sub(1)?)?.upper.saturating_add(1),
                    upper: u64::MAX,
                })
            }

            /// Returns counts, exact extrema and three independently scanned quantiles.
            pub(super) fn summary(&self) -> Distribution {
                Distribution {
                    samples: self.count,
                    overflow: self.overflow,
                    rejected: self.rejected,
                    min: self.min,
                    max: self.max,
                    p50: self.quantile(50),
                    p95: self.quantile(95),
                    p99: self.quantile(99),
                }
            }

            /// Resets all reference bins, counters and extrema to empty admission state.
            pub(super) fn clear(&mut self) {
                self.bins.fill(0);
                self.count = 0;
                self.overflow = 0;
                self.rejected = 0;
                self.min = None;
                self.max = None;
            }
        }
    }
    #[test]
    /// Verifies exhausted packed counts reject new extremes without corrupting quantile decoding.
    ///
    /// # Panics
    ///
    /// Panics if the final bin changes or a rejection is lost.
    fn exhausted_counts_do_not_corrupt_quantiles() {
        let mut histogram = Histogram::<32>::new();
        histogram.low[0] = u16::MAX;
        histogram.middle[0] = u8::MAX;
        histogram.high[..7].fill(u32::MAX);
        histogram.high[7] = u32::MAX >> 1_u32;
        histogram.high_total = 255;
        histogram.count = u32::MAX;
        histogram.min = Some(0);
        histogram.max = Some(0);
        assert!(!histogram.record(u64::MAX));
        assert_eq!(histogram.summary().rejected, 1);
        assert_eq!(histogram.summary().max, Some(0));
        assert_eq!(histogram.quantile(99), Some(Bounds { lower: 0, upper: 0 }));
    }
}
