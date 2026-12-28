//! Single-channel accepted values, elapsed-time sampling and immutable graph snapshots.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::sensor_state::{PeakMode, SensorState};
//! let mut channel = SensorState::new();
//! assert!(channel.ingest(10.0, 0, PeakMode::Maximum), "first sample");
//! assert!(
//!     channel.ingest(12.0, 200, PeakMode::Maximum),
//!     "higher reading"
//! );
//! let frame = channel.snapshot();
//! assert_eq!(frame.maximum(), Some(12.0), "raw maximum");
//! assert_eq!(
//!     frame.get_average(),
//!     Some(10.0),
//!     "five-second sampling interval"
//! );
//! assert!(frame.is_new_peak_at(949), "highlight still visible");
//! assert!(!frame.is_new_peak_at(950), "exclusive deadline");
//! ```
use core::fmt;
use core::num::NonZeroU32;
use core::ops::Range;

use super::extrema::{Extrema, valid_sample};
use super::finite_optional::FiniteOptional;
use super::series::{History, HistoryData, HistoryView};
use crate::config::{HISTORY_SIZE, TREND_THRESHOLD};

/// Exact graph proof, issued only by the acquisition owner. Channel participates
/// because public snapshot arrays may move a copied sensor to another slot.
///
/// # Examples
///
/// ```
/// use dashboard_core::acquisition::AcquisitionOwner;
/// use dashboard_core::samples::SensorId;
/// use dashboard_core::sensor_state::GraphCacheIdentity;
/// let owner = AcquisitionOwner::demo();
/// let samples = owner.snapshot();
/// let oil = samples.sensor(SensorId::Oil).graph_cache_identity();
/// let coolant = samples.sensor(SensorId::Water).graph_cache_identity();
/// assert!(
///     matches!(oil, Some(GraphCacheIdentity { .. })),
///     "owner issued a graph identity"
/// );
/// assert_ne!(
///     oil, coolant,
///     "different channels cannot share a cache proof"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GraphCacheIdentity {
    /// Non-reused acquisition run origin, absent identities disable reuse entirely.
    origin: NonZeroU32,
    /// Checked graph content/time revision within this owner.
    revision: u32,
    /// Channel provenance independent of the snapshot's array location.
    channel: dashboard_config::Channel,
}

/// Number of admitted five-second average samples retained.
const AVG_BUFFER_SIZE: usize = 60;

/// Minimum accepted-sample spacing for the rolling average, in milliseconds.
pub const AVG_SAMPLE_PERIOD_MS: u64 = 5_000;

/// Legacy graph capacity, matching the canonical history's sixty buckets.
pub const GRAPH_HISTORY_SIZE: usize = 60;

/// Legacy default 120-second graph bucket period; configured duration may differ.
pub const GRAPH_SAMPLE_PERIOD_MS: u64 = 2_000;

/// Duration of the legacy new-extremum highlight, in milliseconds.
pub const PEAK_HOLD_MS: u64 = 750;

/// Minimum spacing of accepted trend samples, in milliseconds.
const TREND_SAMPLE_PERIOD_MS: u64 = 200;
/// Width of each recent/older trend comparison window and snapshot trend age limit.
const TREND_WINDOW_MS: u64 = 2_000;

/// Which extension of lifetime extrema triggers the legacy highlight.
///
/// # Examples
///
/// ```
/// use dashboard_core::sensor_state::{PeakMode, SensorState};
/// let mut channel = SensorState::new();
/// assert!(channel.ingest(10.0, 0, PeakMode::Range), "first sample");
/// assert!(!channel.is_new_peak(), "initial extrema do not flash");
/// assert!(channel.ingest(9.0, 1, PeakMode::Range), "lower endpoint");
/// assert!(channel.is_new_peak(), "range includes new minima");
/// ```
#[derive(Clone, Copy, Debug)]
pub enum PeakMode {
    /// No new-peak highlights, while numeric extrema still update.
    None,
    /// A value strictly above an existing maximum highlights.
    Maximum,
    /// A value strictly outside either existing bound highlights.
    Range,
}

/// Presentation data only. Sampling rings and accumulation stay with the
/// acquisition owner; a coalesced snapshot already includes every accepted peak.
///
/// # Examples
///
/// ```
/// use dashboard_core::sensor_state::{SensorSnapshot, SensorState};
/// let mut channel = SensorState::new();
/// assert_eq!(
///     channel.snapshot(),
///     SensorSnapshot::EMPTY,
///     "no initial measurement"
/// );
/// assert!(channel.update_at(-0.0, false, 0), "admit signed zero");
/// let frame = channel.snapshot();
/// assert_eq!(
///     frame.value().map(f32::to_bits),
///     Some((-0.0_f32).to_bits()),
///     "preserve signed zero"
/// );
/// ```
#[derive(Clone, Copy, Debug)]
pub struct SensorSnapshot {
    /// Last accepted canonical value, or absent before first sample.
    value: FiniteOptional,
    /// Minimum since statistics reset, including retained current value at reset.
    minimum: FiniteOptional,
    /// Maximum since statistics reset, including retained current value at reset.
    maximum: FiniteOptional,
    /// Mean of up to sixty five-second samples, not a time-weighted interpolation.
    average: FiniteOptional,
    /// Significant rising/falling trend; `None` for insufficient/flat comparison.
    trend: Option<bool>,
    /// Original last-good sample timestamp in monotonic milliseconds.
    sampled_at_ms: Option<u64>,
    /// Exclusive legacy highlight expiry, with saturating millisecond addition.
    peak_until_ms: Option<u64>,
    /// Fixed canonical graph data and explicit gaps.
    graph: HistoryData,
    /// Optional acquisition-issued graph proof; absence requires conservative redraw.
    graph_identity: Option<GraphCacheIdentity>,
}

// Runtime cache proof does not change semantic snapshot equality.
impl PartialEq for SensorSnapshot {
    /// Returns semantic equality with `other`, excluding runtime graph-cache identity.
    ///
    /// Opposite zero signs compare equal in snapshots while getters preserve the original bits.
    /// See [`scalar_snapshot_signed_zero_equality_is_numeric`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/snapshot_storage.rs).
    #[inline]
    fn eq(
        &self,
        other: &Self,
    ) -> bool {
        self.value == other.value
            && self.minimum == other.minimum
            && self.maximum == other.maximum
            && self.average == other.average
            && self.trend == other.trend
            && self.sampled_at_ms == other.sampled_at_ms
            && self.peak_until_ms == other.peak_until_ms
            && self.graph == other.graph
    }
}

impl SensorSnapshot {
    /// No accepted value/statistics; empty graph and unavailable cache identity.
    pub const EMPTY: Self = Self {
        value: FiniteOptional::NONE,
        minimum: FiniteOptional::NONE,
        maximum: FiniteOptional::NONE,
        average: FiniteOptional::NONE,
        trend: None,
        sampled_at_ms: None,
        peak_until_ms: None,
        graph: HistoryData::EMPTY,
        graph_identity: None,
    };

    /// Returns exact owner/channel/revision proof, or `None` for untracked/exhausted data.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::samples::SensorId;
    /// use dashboard_core::sensor_state::SensorSnapshot;
    /// assert_eq!(
    ///     SensorSnapshot::EMPTY.graph_cache_identity(),
    ///     None,
    ///     "no acquisition owner"
    /// );
    /// let owner = AcquisitionOwner::demo();
    /// let samples = owner.snapshot();
    /// assert!(
    ///     SensorSnapshot::graph_cache_identity(samples.sensor(SensorId::Oil)).is_some(),
    ///     "tracked channel"
    /// );
    /// ```
    #[inline]
    #[must_use = "Check graph identity before reusing retained pixels"]
    pub const fn graph_cache_identity(&self) -> Option<GraphCacheIdentity> { self.graph_identity }

    /// Returns retained canonical value without source/freshness qualification.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::{SensorSnapshot, SensorState};
    /// let mut channel = SensorState::new();
    /// assert!(channel.update_at(2.0, false, 10), "first reading");
    /// let frame = channel.snapshot();
    /// assert_eq!(SensorSnapshot::EMPTY.value(), None, "no sample");
    /// assert_eq!(SensorSnapshot::value(&frame), Some(2.0), "retained reading");
    /// ```
    #[inline]
    #[must_use = "Handle the absence of an accepted reading"]
    pub const fn value(&self) -> Option<f32> { self.value.get() }

    /// Returns retained minimum, or `None` before accepted data.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::{SensorSnapshot, SensorState};
    /// let mut channel = SensorState::new();
    /// assert_eq!(SensorSnapshot::EMPTY.minimum(), None, "empty range");
    /// assert!(channel.update_at(4.0, false, 0), "first");
    /// assert!(channel.update_at(3.0, false, 10), "lower");
    /// assert_eq!(
    ///     SensorSnapshot::minimum(&channel.snapshot()),
    ///     Some(3.0),
    ///     "lower endpoint"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use only initialized minima"]
    pub const fn minimum(&self) -> Option<f32> { self.minimum.get() }

    /// Returns retained maximum, or `None` before accepted data.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::{SensorSnapshot, SensorState};
    /// let mut channel = SensorState::new();
    /// assert_eq!(SensorSnapshot::EMPTY.maximum(), None, "empty range");
    /// assert!(channel.update_at(-4.0, false, 0), "first");
    /// assert!(channel.update_at(-3.0, false, 10), "higher");
    /// assert_eq!(
    ///     SensorSnapshot::maximum(&channel.snapshot()),
    ///     Some(-3.0),
    ///     "no invented zero"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use only initialized maxima"]
    pub const fn maximum(&self) -> Option<f32> { self.maximum.get() }

    /// Merge valid extrema from `earlier` without changing the current reading.
    ///
    /// Browser replay calls this when old samples leave the graph window. The
    /// caller must keep both snapshots within the same source, run and reset
    /// interval. Equal bounds keep the earlier bit pattern, including signed
    /// zero. The timestamp, graph, average and cache proof stay unchanged.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::{SensorSnapshot, SensorState};
    /// let mut channel = SensorState::new();
    /// assert!(channel.update_at(9.0, false, 0), "earlier peak");
    /// let earlier = channel.snapshot();
    /// let mut replay = SensorState::new();
    /// assert!(replay.update_at(3.0, false, 100), "later measurement");
    /// let mut current = replay.snapshot();
    /// let combined_peak = {
    ///     SensorSnapshot::retain_extrema_from(&mut current, &earlier);
    ///     current.maximum()
    /// };
    /// assert_eq!(combined_peak, Some(9.0), "merge old maximum");
    /// assert_eq!(current.value(), Some(3.0), "retain latest number");
    /// assert_eq!(current.sampled_at_ms(), Some(100), "retain latest time");
    /// ```
    #[inline]
    pub fn retain_extrema_from(
        &mut self,
        earlier: &Self,
    ) {
        // Preserve the measured replay tie policy even when the compiler folds a
        // comparison. f32::min/max can return either sign for equal signed zeros.
        if let Some(minimum) = earlier.minimum().filter(|number| valid_sample(*number))
            && self.minimum().is_none_or(|current| minimum <= current)
        {
            self.minimum = earlier.minimum;
        }
        if let Some(maximum) = earlier.maximum().filter(|number| valid_sample(*number))
            && self.maximum().is_none_or(|current| maximum >= current)
        {
            self.maximum = earlier.maximum;
        }
    }

    /// Returns the captured rolling mean in canonical units, or `None` without samples.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::{SensorSnapshot, SensorState};
    /// let mut channel = SensorState::new();
    /// assert_eq!(SensorSnapshot::EMPTY.get_average(), None, "no samples");
    /// assert!(channel.update_at(4.0, false, 0), "first");
    /// assert!(channel.update_at(6.0, false, 5000), "second");
    /// assert_eq!(
    ///     SensorSnapshot::get_average(&channel.snapshot()),
    ///     Some(5.0),
    ///     "captured mean"
    /// );
    /// ```
    #[inline]
    #[must_use = "Handle an empty average separately from zero"]
    pub const fn get_average(&self) -> Option<f32> { self.average.get() }

    /// Returns original last-good sample time in monotonic milliseconds.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::{SensorSnapshot, SensorState};
    /// let mut channel = SensorState::new();
    /// assert!(channel.update_at(2.0, false, 10), "first reading");
    /// let frame = channel.snapshot();
    /// assert_eq!(SensorSnapshot::EMPTY.sampled_at_ms(), None, "no timestamp");
    /// channel.tick(600);
    /// assert_eq!(
    ///     SensorSnapshot::sampled_at_ms(&frame),
    ///     Some(10),
    ///     "timer omitted from reading time"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use the original sample time when checking freshness"]
    pub const fn sampled_at_ms(&self) -> Option<u64> { self.sampled_at_ms }

    /// Returns captured rising/falling trend at monotonic `now_ms` milliseconds,
    /// or `None` for no trend, reversed time, or last sample older than two seconds.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::{SensorSnapshot, SensorState};
    /// let mut channel = SensorState::new();
    /// assert!(channel.update_at(1.0, false, 0), "older window");
    /// assert!(channel.update_at(3.0, false, 2200), "recent window");
    /// let frame = channel.snapshot();
    /// assert_eq!(
    ///     SensorSnapshot::get_trend_at(&frame, 4200),
    ///     Some(true),
    ///     "inclusive two-second age"
    /// );
    /// assert_eq!(
    ///     SensorSnapshot::get_trend_at(&frame, 4201),
    ///     None,
    ///     "trend expired"
    /// );
    /// assert_eq!(
    ///     SensorSnapshot::get_trend_at(&frame, 2199),
    ///     None,
    ///     "read before last sample"
    /// );
    /// ```
    #[inline]
    #[must_use = "Check trend availability at the display time"]
    pub fn get_trend_at(
        &self,
        now_ms: u64,
    ) -> Option<bool> {
        let age = now_ms.checked_sub(self.sampled_at_ms?)?;
        if age <= TREND_WINDOW_MS { self.trend } else { None }
    }

    /// Returns whether a legacy new-peak highlight remains live at `now_ms`
    /// milliseconds, requiring last sample <= now < expiry. No freshness proof added.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::{SensorSnapshot, SensorState};
    /// let mut channel = SensorState::new();
    /// assert!(channel.update_at(9.0, true, 100), "requested highlight");
    /// let frame = channel.snapshot();
    /// assert!(
    ///     !SensorSnapshot::is_new_peak_at(&frame, 99),
    ///     "before observation"
    /// );
    /// assert!(
    ///     SensorSnapshot::is_new_peak_at(&frame, 849),
    ///     "last active millisecond"
    /// );
    /// assert!(!SensorSnapshot::is_new_peak_at(&frame, 850), "expired");
    /// ```
    #[inline]
    #[must_use = "Use the highlight only while its deadline is live"]
    pub fn is_new_peak_at(
        &self,
        now_ms: u64,
    ) -> bool {
        self.sampled_at_ms.is_some_and(|at| at <= now_ms) && self.peak_until_ms.is_some_and(|until| now_ms < until)
    }

    /// Returns immutable chronological graph points and gaps from this snapshot.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::{SensorSnapshot, SensorState};
    /// let mut channel = SensorState::new();
    /// assert!(channel.update_at(2.0, false, 10), "first reading");
    /// let frame = channel.snapshot();
    /// channel.reset_graph();
    /// assert_eq!(
    ///     SensorSnapshot::history(&frame).count(),
    ///     1,
    ///     "immutable published graph"
    /// );
    /// assert_eq!(channel.history().count(), 0, "owner started a new graph");
    /// ```
    #[inline]
    #[must_use = "Inspect the chronological graph"]
    pub const fn history(&self) -> HistoryView<'_> { self.graph.view() }
}

/// Single acquisition owner's statistics; timers never invent measurements.
///
/// # Examples
///
/// ```
/// use dashboard_core::sensor_state::SensorState;
/// let mut channel = SensorState::new();
/// assert!(channel.update_at(2.0, false, 0), "first reading");
/// assert!(!channel.update_at(7.0, true, 0), "duplicate time");
/// assert_eq!(channel.value(), Some(2.0), "original sample preserved");
/// assert!(!channel.is_new_peak(), "no false peak");
/// ```
pub struct SensorState {
    /// Last accepted canonical value, independent of outer source/quality metadata.
    value: FiniteOptional,
    /// Accepted min/max since reset.
    extrema: Extrema,
    /// Trend sample ring in insertion order modulo its capacity.
    history: [f32; HISTORY_SIZE],
    /// Original trend sample timestamps in milliseconds, parallel to `history`.
    history_time_ms: [u64; HISTORY_SIZE],
    /// Next trend write slot.
    history_index: usize,
    /// Initialized trend slots, capped at `HISTORY_SIZE`.
    history_count: usize,
    /// Timestamp of last trend admission for 200 ms decimation.
    trend_last_sample_ms: Option<u64>,
    /// Nonnegative significant difference between window means, in canonical units.
    trend_threshold: f32,
    /// Last accepted raw sample time; strictly increases across ingestion.
    last_sample_ms: Option<u64>,
    /// Latest non-reversed timer observation for highlight expiry.
    last_tick_ms: Option<u64>,
    /// Exclusive millisecond deadline for legacy new-extremum highlight.
    peak_until_ms: Option<u64>,

    /// Cached legacy highlight state; snapshot readers also evaluate timestamp expiry.
    is_new_peak: bool,

    /// Five-second-decimated canonical samples for the rolling arithmetic mean.
    avg_buffer: [f32; AVG_BUFFER_SIZE],
    /// Next average write/eviction slot.
    avg_index: usize,
    /// Initialized average slots, at most sixty.
    avg_count: usize,
    /// Running sum of initialized average slots; finite sample bound limits magnitude.
    avg_sum: f32,
    /// Timestamp of last average admission, absent after reset.
    avg_last_sample_ms: Option<u64>,

    /// Independent elapsed-time bucket history with gaps and checked revision.
    graph: History,
}

impl SensorState {
    /// Return the highlight at the last accepted sample or timer update.
    /// Use [`SensorSnapshot::is_new_peak_at`] to check a later presentation time.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::{PeakMode, SensorState};
    /// let mut state = SensorState::new();
    /// assert!(state.ingest(1.0, 0, PeakMode::Maximum), "seed");
    /// assert!(!state.is_new_peak(), "first sample");
    /// assert!(state.ingest(2.0, 1, PeakMode::Maximum), "new maximum");
    /// assert!(state.is_new_peak(), "peak visible");
    /// state.tick(1_000);
    /// assert!(!state.is_new_peak(), "expired");
    /// ```
    #[inline]
    #[must_use = "Use this observation only until the next sample or tick."]
    pub const fn is_new_peak(&self) -> bool { self.is_new_peak }

    #[cfg(test)]
    /// Forces graph `revision` for exhaustion fixtures without altering graph contents.
    ///
    /// Starting one below the maximum exposes the last tracked oil snapshot before overflow.
    /// See [`exhausted_revision_publishes_without_sample_and_never_freezes_either_buffer`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/acquisition.rs).
    pub(crate) const fn force_revision_for_test(
        &mut self,
        revision: u32,
    ) {
        self.graph.force_revision(revision);
    }

    /// Returns checked graph revision, or sticky `None` after exhaustion.
    ///
    /// The second graph clear after forcing the penultimate revision publishes exhaustion.
    /// See [`exhausted_revision_publishes_without_sample_and_never_freezes_either_buffer`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/acquisition.rs).
    pub(crate) const fn graph_revision(&self) -> Option<u32> { self.graph.revision() }

    /// Returns empty statistics with default trend threshold and 120-second graph.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::SensorState;
    /// let channel = SensorState::new();
    /// assert_eq!(channel.value(), None, "empty");
    /// assert_eq!(channel.history().duration_seconds(), 120, "default graph");
    /// ```
    #[inline]
    #[must_use = "Keep the new measurement state"]
    pub const fn new() -> Self {
        Self {
            value: FiniteOptional::NONE,
            extrema: Extrema::new(),
            history: [0.0; HISTORY_SIZE],
            history_time_ms: [0; HISTORY_SIZE],
            history_index: 0,
            history_count: 0,
            trend_last_sample_ms: None,
            trend_threshold: TREND_THRESHOLD,
            last_sample_ms: None,
            last_tick_ms: None,
            peak_until_ms: None,
            is_new_peak: false,
            avg_buffer: [0.0; AVG_BUFFER_SIZE],
            avg_index: 0,
            avg_count: 0,
            avg_sum: 0.0,
            avg_last_sample_ms: None,
            graph: History::new(120),
        }
    }

    /// Returns last accepted canonical value without source/freshness admission.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::SensorState;
    /// let mut channel = SensorState::new();
    /// assert_eq!(channel.value(), None, "initially absent");
    /// assert!(channel.update_at(0.0, false, 0), "accepted zero");
    /// assert_eq!(channel.value(), Some(0.0), "measured zero");
    /// ```
    #[inline]
    #[must_use = "Handle the absence of an accepted reading"]
    pub const fn value(&self) -> Option<f32> { self.value.get() }

    /// Returns last accepted sample's monotonic millisecond timestamp.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::SensorState;
    /// let mut channel = SensorState::new();
    /// assert_eq!(channel.sampled_at_ms(), None, "unobserved");
    /// assert!(channel.update_at(12.0, false, 0), "boot sample");
    /// channel.tick(750);
    /// assert_eq!(channel.sampled_at_ms(), Some(0), "ticks do not refresh");
    /// ```
    #[inline]
    #[must_use = "Use the original sample time when checking freshness"]
    pub const fn sampled_at_ms(&self) -> Option<u64> { self.last_sample_ms }

    /// Returns a coherent presentation copy without graph-cache proof.
    ///
    /// # Panics
    ///
    /// Panics if the owner's bounded statistics have become nonfinite.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::SensorState;
    /// let mut channel = SensorState::new();
    /// assert!(channel.update_at(2.0, false, 0), "first reading");
    /// let before = channel.snapshot();
    /// assert!(channel.update_at(3.0, false, 5000), "new sample");
    /// assert_eq!(before.value(), Some(2.0), "copy is stable");
    /// assert_eq!(channel.snapshot().value(), Some(3.0), "new snapshot");
    /// ```
    #[inline]
    #[must_use = "Consume the coherent presentation copy"]
    pub fn snapshot(&self) -> SensorSnapshot { self.snapshot_with_identity(None) }

    /// Returns a presentation copy with exact graph identity from optional
    /// acquisition `origin`, current graph revision and `channel`; either missing
    /// origin/revision disables proof while preserving numeric data.
    ///
    /// # Panics
    ///
    /// Panics if the owner's bounded statistics have become nonfinite.
    ///
    /// After exhaustion, fresh oil samples publish without cache identity.
    /// See [`exhausted_revision_publishes_without_sample_and_never_freezes_either_buffer`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/acquisition.rs).
    pub(crate) fn tracked_snapshot(
        &self,
        origin: Option<NonZeroU32>,
        channel: dashboard_config::Channel,
    ) -> SensorSnapshot {
        let identity = origin.zip(self.graph.revision()).map(|(run, revision)| {
            GraphCacheIdentity {
                origin: run,
                revision,
                channel,
            }
        });
        self.snapshot_with_identity(identity)
    }

    /// Returns all presentation fields with supplied `graph_identity`; caller
    /// guarantees any identity corresponds to these current graph contents.
    ///
    /// # Panics
    ///
    /// Panics on nonfinite statistics. Admitted extrema are bounded to one million
    /// in magnitude and the mean uses up to sixty admitted values.
    ///
    /// A reset clears the mean but preserves the exact signed bits of the current value.
    /// See [`scalar_snapshot_preserves_finite_bits_and_reset_absence`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/snapshot_storage.rs).
    fn snapshot_with_identity(
        &self,
        graph_identity: Option<GraphCacheIdentity>,
    ) -> SensorSnapshot {
        SensorSnapshot {
            value: self.value,
            minimum: FiniteOptional::statistic(self.minimum()),
            maximum: FiniteOptional::statistic(self.maximum()),
            average: FiniteOptional::statistic(self.get_average()),
            trend: self.get_trend(),
            sampled_at_ms: self.last_sample_ms,
            peak_until_ms: self.peak_until_ms,
            graph: self.graph.data(),
            graph_identity,
        }
    }

    /// Returns minimum since reset, or `None` before a valid sample.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::SensorState;
    /// let mut channel = SensorState::new();
    /// assert_eq!(channel.minimum(), None, "not initialized");
    /// assert!(channel.update_at(4.0, false, 0), "positive measurement");
    /// assert_eq!(channel.minimum(), Some(4.0), "no zero seed");
    /// ```
    #[inline]
    #[must_use = "Use only initialized minima"]
    pub fn minimum(&self) -> Option<f32> { self.extrema.min() }

    /// Returns maximum since reset, or `None` before a valid sample.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::SensorState;
    /// let mut channel = SensorState::new();
    /// assert_eq!(channel.maximum(), None, "not initialized");
    /// assert!(channel.update_at(-4.0, false, 0), "negative measurement");
    /// assert_eq!(channel.maximum(), Some(-4.0), "no zero seed");
    /// ```
    #[inline]
    #[must_use = "Use only initialized maxima"]
    pub fn maximum(&self) -> Option<f32> { self.extrema.max() }

    /// Apply all measurement-derived state through the same acceptance gate.
    ///
    /// Returns whether canonical `value` at `sampled_at_ms` milliseconds is finite,
    /// within +/-1,000,000 and strictly newer. `peak_mode` selects highlight policy;
    /// first valid data initializes extrema without producing a highlight.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::{PeakMode, SensorState};
    /// let mut channel = SensorState::new();
    /// assert!(channel.ingest(3.0, 10, PeakMode::Maximum), "initial value");
    /// assert!(
    ///     !channel.ingest(f32::INFINITY, 11, PeakMode::Maximum),
    ///     "invalid magnitude"
    /// );
    /// assert!(
    ///     channel.ingest(4.0, 11, PeakMode::Maximum),
    ///     "timestamp still available"
    /// );
    /// assert!(channel.is_new_peak(), "strictly higher");
    /// ```
    #[inline]
    pub fn ingest(
        &mut self,
        value: f32,
        sampled_at_ms: u64,
        peak_mode: PeakMode,
    ) -> bool {
        let peak = match peak_mode {
            PeakMode::None => false,
            PeakMode::Maximum => self.extrema.would_raise(value),
            PeakMode::Range => self.extrema.would_extend(value),
        };
        self.update_at(value, peak, sampled_at_ms)
    }

    /// Returns empty state with significant trend difference `threshold` in
    /// canonical units; negative/nonfinite input retains the default threshold.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::SensorState;
    /// let mut channel = SensorState::with_trend_threshold(1.0);
    /// assert!(channel.update_at(1.0, false, 0), "older window");
    /// assert!(channel.update_at(2.0, false, 2200), "recent window");
    /// assert_eq!(
    ///     channel.get_trend(),
    ///     None,
    ///     "threshold equality is not significant"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use the initialized channel with this threshold"]
    pub const fn with_trend_threshold(threshold: f32) -> Self {
        let mut state = Self::new();
        if threshold.is_finite() && threshold >= 0.0 {
            state.trend_threshold = threshold;
        }
        state
    }

    /// Reject invalid, repeated or out-of-order measurements before mutation.
    ///
    /// On success, stores canonical `value` at `sampled_at_ms` milliseconds and
    /// updates extrema, graph and due trend/average samples. `is_max_updated`
    /// requests a 750 ms highlight; caller determines its semantic validity.
    /// No catch-up samples are synthesized. Returns `false` without mutation
    /// on rejection or an invalid destination in either sampling ring.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::SensorState;
    /// let mut channel = SensorState::new();
    /// assert!(channel.update_at(1.0, false, 10), "valid reading");
    /// assert!(!channel.update_at(2.0, true, 9), "earlier reading");
    /// assert!(!channel.update_at(f32::NAN, true, 11), "nonfinite input");
    /// assert_eq!(channel.maximum(), Some(1.0), "rejections are atomic");
    /// ```
    #[inline]
    pub fn update_at(
        &mut self,
        value: f32,
        is_max_updated: bool,
        sampled_at_ms: u64,
    ) -> bool {
        if !valid_sample(value) || self.last_sample_ms.is_some_and(|last| sampled_at_ms <= last) {
            return false;
        }
        let Ok(current) = FiniteOptional::try_from_option(Some(value)) else {
            return false;
        };

        // Validate both due destinations before committing any raw or derived state.
        let trend = if sample_due(self.trend_last_sample_ms, sampled_at_ms, TREND_SAMPLE_PERIOD_MS) {
            let Some(destinations) = self
                .history
                .get_mut(self.history_index)
                .zip(self.history_time_ms.get_mut(self.history_index))
            else {
                return false;
            };
            Some(destinations)
        } else {
            None
        };
        let average = if sample_due(self.avg_last_sample_ms, sampled_at_ms, AVG_SAMPLE_PERIOD_MS) {
            let Some(destination) = self.avg_buffer.get_mut(self.avg_index) else {
                return false;
            };
            Some(destination)
        } else {
            None
        };

        self.last_sample_ms = Some(sampled_at_ms);
        self.value = current;
        self.extrema.record(value);
        if is_max_updated {
            let until = sampled_at_ms.saturating_add(PEAK_HOLD_MS);
            self.peak_until_ms = Some(until);
            self.is_new_peak = self.last_tick_ms.is_none_or(|now| now < until);
        }
        if let Some((number, time)) = trend {
            *number = value;
            *time = sampled_at_ms;
            self.history_index = self.history_index.strict_add(1).rem_euclid(HISTORY_SIZE);
            self.history_count = self.history_count.saturating_add(1).min(HISTORY_SIZE);
            self.trend_last_sample_ms = Some(sampled_at_ms);
        }
        if let Some(destination) = average {
            if self.avg_count >= AVG_BUFFER_SIZE {
                self.avg_sum -= *destination;
            } else {
                self.avg_count = self.avg_count.strict_add(1);
            }
            *destination = value;
            self.avg_sum += value;
            self.avg_index = self.avg_index.strict_add(1).rem_euclid(AVG_BUFFER_SIZE);
            self.avg_last_sample_ms = Some(sampled_at_ms);
        }
        self.graph.observe(value, sampled_at_ms);
        true
    }

    /// Advances graph gaps at `now_ms` milliseconds and expires highlights. Graph
    /// clock reversal clears/reanchors history; highlight timing ignores reversed
    /// ticks. Does not insert values into averages, trends or extrema.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::SensorState;
    /// let mut channel = SensorState::new();
    /// assert!(channel.update_at(1.0, true, 0), "highlight");
    /// channel.tick(750);
    /// assert!(!channel.is_new_peak(), "expired");
    /// channel.tick(5000);
    /// assert_eq!(channel.history().count(), 1, "no invented samples");
    /// ```
    #[inline]
    pub fn tick(
        &mut self,
        now_ms: u64,
    ) {
        let visited = self.graph.advance(now_ms);
        debug_assert!(visited <= super::series::BUCKETS, "expired more than one full graph");
        if self.last_tick_ms.is_some_and(|last| now_ms < last) {
            return;
        }
        self.last_tick_ms = Some(now_ms);
        if self.peak_until_ms.is_some_and(|until| now_ms >= until) {
            self.peak_until_ms = None;
            self.is_new_peak = false;
        }
    }

    /// Returns arithmetic mean of admitted average samples, or `None` when empty;
    /// elapsed gaps are not filled or weighted as repeated measurements.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::SensorState;
    /// let mut channel = SensorState::new();
    /// assert_eq!(channel.get_average(), None, "empty mean");
    /// assert!(channel.update_at(1.0, false, 0), "first value");
    /// assert!(channel.update_at(9.0, false, 4999), "between samples");
    /// assert!(channel.update_at(3.0, false, 5000), "next due sample");
    /// assert_eq!(
    ///     channel.get_average(),
    ///     Some(2.0),
    ///     "only due samples contribute"
    /// );
    /// ```
    #[inline]
    #[must_use = "Handle an empty average separately from zero"]
    pub fn get_average(&self) -> Option<f32> {
        if self.avg_count == 0 {
            None
        } else {
            Some(self.avg_sum / f32::from(u16::try_from(self.avg_count).ok()?))
        }
    }

    /// Clears only the rolling average and its sampling clock, preserving raw data.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::SensorState;
    /// let mut channel = SensorState::new();
    /// assert!(channel.update_at(2.0, false, 0), "first reading");
    /// channel.reset_average();
    /// assert_eq!(channel.get_average(), None, "mean cleared");
    /// assert!(
    ///     channel.update_at(6.0, false, 1),
    ///     "next sample seeds the mean"
    /// );
    /// assert_eq!(
    ///     channel.get_average(),
    ///     Some(6.0),
    ///     "sampling immediately rearmed"
    /// );
    /// ```
    #[inline]
    pub const fn reset_average(&mut self) {
        self.avg_buffer = [0.0; AVG_BUFFER_SIZE];
        self.avg_index = 0;
        self.avg_count = 0;
        self.avg_sum = 0.0;
        self.avg_last_sample_ms = None;
    }

    /// Returns current immutable graph values, timestamps and explicit gaps.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::SensorState;
    /// let mut channel = SensorState::new();
    /// assert!(channel.update_at(2.0, false, 0), "first reading");
    /// assert_eq!(
    ///     channel.history().point(59),
    ///     Some((0, Some(2.0))),
    ///     "newest screen slot"
    /// );
    /// ```
    #[inline]
    #[must_use = "Inspect the chronological graph"]
    pub const fn history(&self) -> HistoryView<'_> { self.graph.view() }

    /// Set graph duration to `seconds`. A change reanchors the graph without altering statistics or raw values.
    ///
    /// # Panics
    ///
    /// Panics unless the duration is 10 through 900 seconds, inclusive.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::SensorState;
    /// let mut channel = SensorState::new();
    /// assert!(channel.update_at(2.0, false, 0), "first reading");
    /// channel.set_history_duration(10);
    /// assert_eq!(channel.history().duration_seconds(), 10, "new duration");
    /// assert_eq!(channel.history().count(), 0, "old buckets cleared");
    /// assert_eq!(
    ///     channel.get_average(),
    ///     Some(2.0),
    ///     "other statistics preserved"
    /// );
    /// ```
    #[inline]
    pub fn set_history_duration(
        &mut self,
        seconds: u16,
    ) {
        self.graph.set_duration(seconds);
    }

    /// Creates a graph gap at monotonic event `now_ms` and its preceding retained
    /// bucket, without altering last-good numeric statistics or their timestamp.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::SensorState;
    /// let mut channel = SensorState::new();
    /// assert!(channel.update_at(2.0, false, 0), "first reading");
    /// assert!(channel.update_at(4.0, false, 2000), "second bucket");
    /// channel.invalidate_history(2001);
    /// assert_eq!(
    ///     channel.history().count(),
    ///     0,
    ///     "fault and predecessor are gaps"
    /// );
    /// assert_eq!(channel.value(), Some(4.0), "last good number retained");
    /// ```
    #[inline]
    pub fn invalidate_history(
        &mut self,
        now_ms: u64,
    ) {
        self.graph.invalidate(now_ms);
    }

    /// Clears graph validity/duplicate history while retaining its duration/clock.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::SensorState;
    /// let mut channel = SensorState::new();
    /// assert!(channel.update_at(2.0, false, 0), "first reading");
    /// channel.reset_graph();
    /// assert_eq!(channel.history().count(), 0, "graph cleared");
    /// assert_eq!(channel.maximum(), Some(2.0), "extrema retained");
    /// ```
    #[inline]
    pub fn reset_graph(&mut self) { self.graph.clear(); }

    /// Clears the legacy new-extremum highlight and its expiry deadline.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::SensorState;
    /// let mut channel = SensorState::new();
    /// assert!(channel.update_at(4.0, true, 10), "highlight");
    /// channel.reset_peak();
    /// assert!(!channel.snapshot().is_new_peak_at(11), "deadline removed");
    /// assert_eq!(channel.maximum(), Some(4.0), "maximum retained");
    /// ```
    #[inline]
    pub const fn reset_peak(&mut self) {
        self.is_new_peak = false;
        self.peak_until_ms = None;
    }

    /// Empties trend sampling history; next accepted sample can seed a new window.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::SensorState;
    /// let mut channel = SensorState::new();
    /// assert!(channel.update_at(1.0, false, 0), "older window");
    /// assert!(channel.update_at(3.0, false, 2200), "recent window");
    /// assert_eq!(channel.get_trend(), Some(true), "rising");
    /// channel.reset_trend();
    /// assert_eq!(channel.get_trend(), None, "windows empty");
    /// ```
    #[inline]
    pub const fn reset_trend(&mut self) {
        self.history_count = 0;
        self.history_index = 0;
        self.trend_last_sample_ms = None;
    }

    /// Keep the accepted current measurement; restart derived statistics.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::SensorState;
    /// let mut channel = SensorState::new();
    /// assert!(channel.update_at(2.0, false, 0), "first reading");
    /// assert!(channel.update_at(9.0, true, 5000), "second sample");
    /// channel.reset_statistics();
    /// assert_eq!(
    ///     (channel.minimum(), channel.maximum()),
    ///     (Some(9.0), Some(9.0)),
    ///     "seed with latest value"
    /// );
    /// assert_eq!(channel.get_average(), None, "clear mean");
    /// assert!(!channel.update_at(9.0, true, 5000), "replay still rejected");
    /// ```
    #[inline]
    pub fn reset_statistics(&mut self) {
        self.reset_average();
        self.reset_graph();
        self.reset_peak();
        self.reset_trend();
        self.extrema = Extrema::new();
        if let Some(value) = self.value() {
            self.extrema.reset_to(value);
        }
    }

    /// Return `Some(true)` for a significant rise or `Some(false)` for a fall.
    ///
    /// Compare the mean for ages up to 2 seconds against the mean for ages
    /// above 2 and up to 4 seconds, relative to the last accepted sample.
    /// At 200 ms minimum spacing, at most 21 of the 50 stored samples can
    /// contribute. Physical order within each sum is stable across ring wrap.
    /// Return `None` when either window is empty or the absolute difference is
    /// at most the threshold. Callers independently check the latest sample's age.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::sensor_state::SensorState;
    /// let mut channel = SensorState::new();
    /// assert!(channel.update_at(2.0, false, 0), "first reading");
    /// assert_eq!(channel.get_trend(), None, "no older window");
    /// assert!(channel.update_at(0.0, false, 2200), "new window");
    /// assert_eq!(channel.get_trend(), Some(false), "falling");
    /// ```
    #[inline]
    #[must_use = "Distinguish rising, falling and unavailable trends"]
    pub fn get_trend(&self) -> Option<bool> {
        let latest = self.last_sample_ms?;
        let mut recent = (0.0_f32, 0_u16);
        let mut older = (0.0_f32, 0_u16);
        // No more than 21 samples fit both inclusive windows at 200 ms
        // spacing. Visit the newest candidates in physical (not time) order
        // so floating-point summation is unchanged even across a ring wrap.
        let limit = usize::try_from(TREND_WINDOW_MS.strict_mul(2).strict_div(TREND_SAMPLE_PERIOD_MS))
            .ok()?
            .saturating_add(1)
            .min(self.history_count);
        let head = self.history_index;
        let prefix = head.saturating_sub(limit)..head;
        let suffix = self.history_count.checked_sub(limit.saturating_sub(head))?..self.history_count;
        let segment = |range: Range<usize>| {
            Some(
                self.history
                    .get(range.clone())?
                    .iter()
                    .zip(self.history_time_ms.get(range)?),
            )
        };
        for (&value, &sampled) in segment(prefix)?.chain(segment(suffix)?) {
            let age = latest.saturating_sub(sampled);
            if age <= TREND_WINDOW_MS {
                recent.0 += value;
                recent.1 = recent.1.strict_add(1);
                continue;
            }
            if age <= 2 * TREND_WINDOW_MS {
                older.0 += value;
                older.1 = older.1.strict_add(1);
            }
        }
        if recent.1 == 0 || older.1 == 0 {
            None
        } else {
            let diff = recent.0 / f32::from(recent.1) - older.0 / f32::from(older.1);
            (diff.abs() > self.trend_threshold).then_some(diff > 0.0)
        }
    }
}

/// Returns whether no `last_ms` exists or `sampled_at_ms` is at least `period_ms`
/// later. All times are monotonic milliseconds.
///
/// Reversed time never admits a sample. Missed periods produce no catch-up samples.
///
/// A sample at 4999 ms leaves the first average unchanged. A 5000 ms sample enters the mean.
/// See [`sampling_uses_measurement_timestamps_and_never_replays_render_ticks`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/sensor_history.rs).
fn sample_due(
    last_ms: Option<u64>,
    sampled_at_ms: u64,
    period_ms: u64,
) -> bool {
    last_ms.is_none_or(|last| sampled_at_ms.checked_sub(last).is_some_and(|age| age >= period_ms))
}

impl Default for SensorState {
    /// Returns empty state with the default trend threshold and graph duration.
    ///
    /// A default channel publishes an empty snapshot before its first measurement.
    /// See [`default_state_debug_only_reports_occupancy_and_time`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/state/sensor_state.rs).
    #[inline]
    fn default() -> Self { Self::new() }
}

impl fmt::Debug for SensorState {
    /// Report sample timing and occupancy without exposing stored measurements.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    ///
    /// The summary retains the sample time 12 ms and omits the measurement 987.
    /// See [`default_state_debug_only_reports_occupancy_and_time`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/state/sensor_state.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("SensorState")
            .field("last_sample_ms", &self.last_sample_ms)
            .field("last_tick_ms", &self.last_tick_ms)
            .field("history_count", &self.history_count)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    //! Recovery boundaries for rolling storage and time.
    use super::{HISTORY_SIZE, PeakMode, SensorState};

    /// Reference the full physical ring, independent of the fast two-slice scan.
    /// Return the direction for `sensor` using both inclusive age boundaries.
    ///
    /// [`trend_windows_keep_full_scan_results_across_wrap`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/state/sensor_state.rs)
    /// checks the first eligible pair, a full ring and every wrap position.
    fn full_trend(sensor: &SensorState) -> Option<bool> {
        let latest = sensor.last_sample_ms?;
        let mut recent = 0.0_f32;
        let mut recent_count = 0_u16;
        let mut older = 0.0_f32;
        let mut older_count = 0_u16;
        for (&value, &time) in sensor
            .history
            .iter()
            .zip(&sensor.history_time_ms)
            .take(sensor.history_count)
        {
            match latest.checked_sub(time)? {
                0..=2000 => {
                    recent += value;
                    recent_count = recent_count.strict_add(1);
                }
                2001..=4000 => {
                    older += value;
                    older_count = older_count.strict_add(1);
                }
                _ => {}
            }
        }
        if recent_count == 0 || older_count == 0 {
            return None;
        }
        let change = recent / f32::from(recent_count) - older / f32::from(older_count);
        (change.abs() > sensor.trend_threshold).then_some(change > 0.0)
    }

    /// Check every cursor, irregular gaps, threshold rounding and a post-reset ring.
    ///
    /// # Panics
    /// Fails if a valid sample is rejected or the optimized scan changes the result.
    #[test]
    fn trend_windows_keep_full_scan_results_across_wrap() {
        let mut sensor = SensorState::with_trend_threshold(0.0);
        let mut now = 0_u64;
        for step in [200, 201, 199, 1000, 4000, 4001] {
            sensor.reset_trend();
            assert_eq!(sensor.get_trend(), None, "cleared ring");
            for index in 0..HISTORY_SIZE.strict_mul(4) {
                let value = match index.rem_euclid(5) {
                    0 => 1_000_000.0,
                    1 => 0.03125,
                    2 => -1_000_000.0,
                    3 => -0.02,
                    _ => 0.02,
                };
                assert!(sensor.update_at(value, false, now), "accepted at {now}");
                assert_eq!(sensor.get_trend(), full_trend(&sensor), "step {step} at {index}");
                now = now.strict_add(step);
            }
        }
        assert!(sensor.update_at(1.0, false, u64::MAX), "last instant");
        assert_eq!(sensor.get_trend(), None, "no earlier observations in the window");
    }

    /// A broken write cursor cannot commit part of a new measurement.
    ///
    /// # Panics
    ///
    /// Panics if a cursor is dereferenced out of bounds or raw, peak or graph state changes.
    #[test]
    fn cursor_fault_rejects_the_whole_measurement() {
        for trend in [true, false] {
            let mut sensor = SensorState::new();
            assert!(sensor.ingest(1.0, 0, PeakMode::Maximum), "first valid observation");
            let before = sensor.snapshot();
            if trend {
                sensor.history_index = sensor.history.len();
            } else {
                sensor.avg_index = sensor.avg_buffer.len();
            }
            assert!(!sensor.ingest(2.0, 5000, PeakMode::Maximum), "broken write cursor");
            assert_eq!(sensor.snapshot(), before, "no partial update");
            assert!(!sensor.is_new_peak, "failed sample cannot start a highlight");
        }
    }

    /// Preserve the measured merge behavior for opposite zero signs.
    ///
    /// The pre-migration renderer selected the earlier bound on both ties. A
    /// separate constant-folded minimum or maximum can choose a different sign.
    ///
    /// # Panics
    ///
    /// Panics if the merged bounds or the independent retained reading change sign.
    #[test]
    fn replay_merge_preserves_signed_zero_ties() {
        for (value, earlier) in [(0.0_f32, -0.0_f32), (-0.0_f32, 0.0_f32)] {
            let mut older = SensorState::new();
            let mut newer = SensorState::new();
            assert!(older.update_at(earlier, false, 0), "first zero");
            assert!(newer.update_at(value, false, 1), "second zero");
            let mut current = newer.snapshot();
            current.retain_extrema_from(&older.snapshot());
            assert_eq!(
                current.minimum().map(f32::to_bits),
                Some(earlier.to_bits()),
                "minimum sign"
            );
            assert_eq!(
                current.maximum().map(f32::to_bits),
                Some(earlier.to_bits()),
                "maximum sign"
            );
            assert_eq!(
                current.value().map(f32::to_bits),
                Some(value.to_bits()),
                "latest reading"
            );
        }
    }

    /// The default state starts empty. Debug formatting exposes timing but no stored sensor values.
    ///
    /// # Panics
    ///
    /// Panics if an observation leaks, the summary exceeds its buffer or a sink failure is hidden.
    #[test]
    fn default_state_debug_only_reports_occupancy_and_time() {
        use core::fmt::{Error, Write as _};

        use heapless::String;
        let mut channel = SensorState::default();
        assert_eq!(channel.snapshot(), super::SensorSnapshot::EMPTY, "default contents");
        assert!(channel.ingest(987.0, 12, PeakMode::Maximum), "sample");
        let mut summary = String::<160>::new();
        assert_eq!(write!(summary, "{channel:?}"), Ok(()), "bounded debug");
        assert!(summary.contains("Some(12)"), "retain the last time");
        assert!(!summary.contains("987"), "omit the number");
        let mut short = String::<4>::new();
        assert_eq!(write!(short, "{channel:?}"), Err(Error), "propagate sink failure");
    }
}
