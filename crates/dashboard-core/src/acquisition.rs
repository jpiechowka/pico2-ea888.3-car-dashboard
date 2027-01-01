//! Single-owner measurement statistics, published as bounded coherent snapshots.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::acquisition::{
//!     AcquisitionOwner,
//!     DashboardSnapshot,
//!     ResetRequests,
//!     SensorId,
//! };
//! let mut owner = AcquisitionOwner::demo();
//! let mut resets = ResetRequests::default();
//! let mut display = DashboardSnapshot::EMPTY;
//! assert!(owner.ingest_batch([1.0; 8], 0), "start a replay");
//! assert!(
//!     owner.reset_statistics(resets.request()),
//!     "process the latest request"
//! );
//! assert!(display.accept(owner.snapshot()), "consume the publication");
//! assert!(
//!     resets.acknowledge(display.reset_generation()),
//!     "the owner applied the reset"
//! );
//! assert_eq!(
//!     display.value_at(SensorId::Lambda, 0),
//!     Some(1.0),
//!     "retain the raw sample"
//! );
//! ```
#[cfg(feature = "alloc")]
use alloc::boxed::Box;
#[cfg(all(feature = "alloc", target_has_atomic = "ptr"))]
use alloc::sync::Arc;
#[cfg(test)]
use core::any::Any;
use core::num::{NonZeroU32, NonZeroU64};
use core::sync::atomic::{AtomicU32, Ordering};
use core::{array, fmt};

use dashboard_config::{SourceResolution, ValidatedConfig, resolve_source};

use crate::alarms::{Alerts, Context, Inputs, RuleAlerts, RuleEngineState, RuleIndex, Status, demo_contexts_for};
use crate::cache_diagnostics::{CacheExhaustionCause, CacheExhaustionStatus};
use crate::cylinders::{Cylinder, IgnitionSample, IgnitionSnapshot, valid_degrees};
use crate::extrema::valid_sample;
use crate::peak_hold::{PeakHolds, PeakSnapshot};
pub use crate::samples::SensorId;
use crate::samples::{DataMode, Quality, Sample, SampleError, SampleMeta, Source};
use crate::sensor_state::{PeakMode, SensorSnapshot, SensorState};
use crate::warning_state::{CommandResult, WarningCommand, WarningEligibility};

#[cfg(not(target_has_atomic = "32"))]
compile_error!("graph cache identities require 32-bit atomics");
/// Process-wide non-reusing run-origin issuer; relaxed atomics provide uniqueness only.
struct OriginIssuer(
    /// Next origin to issue; `u32::MAX` is permanent exhaustion.
    AtomicU32,
);
impl OriginIssuer {
    /// Return an issuer starting at `next`. Zero and the maximum represent terminal issuers.
    ///
    /// Zero is rejected twice without consuming the first valid origin.
    /// See [`zero_origin_is_terminal`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    const fn new(next: u32) -> Self { Self(AtomicU32::new(next)) }

    /// Return the prior, unique origin. The relaxed update issues an ID only,
    /// never a memory barrier for the data published with that ID.
    ///
    /// # Errors
    /// Zero and `u32::MAX` never advance. The retryable closure has no side effects.
    ///
    /// Zero is rejected twice without consuming the first valid origin.
    /// See [`zero_origin_is_terminal`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    fn issue(&self) -> Result<NonZeroU32, ()> {
        let prior = self
            .0
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
                NonZeroU32::new(next)?.get().checked_add(1)
            })
            .map_err(|_terminal| ())?;
        NonZeroU32::new(prior).ok_or(())
    }
}
/// Shared issuer across all borrowed/owned acquisition models in this process/boot.
static ORIGIN_ISSUER: OriginIssuer = OriginIssuer::new(1);

/// Number of canonical channels, indexed in [`SensorId::ALL`] order.
pub const SENSOR_COUNT: usize = SensorId::ALL.len();
/// Per-channel presentation age caps in milliseconds, copied from shared schema.
const DEFAULT_FRESHNESS: [u16; SENSOR_COUNT] = [
    SensorId::Boost.channel().freshness_cap(),
    SensorId::Oil.channel().freshness_cap(),
    SensorId::Water.channel().freshness_cap(),
    SensorId::Dsg.channel().freshness_cap(),
    SensorId::Iat.channel().freshness_cap(),
    SensorId::Egt.channel().freshness_cap(),
    SensorId::Battery.channel().freshness_cap(),
    SensorId::Lambda.channel().freshness_cap(),
];
/// Empty channel statistics, with channel-specific trend thresholds for EGT/volts/lambda.
const SENSOR_BASE: [SensorState; SENSOR_COUNT] = [
    SensorState::new(),
    SensorState::new(),
    SensorState::new(),
    SensorState::new(),
    SensorState::new(),
    SensorState::with_trend_threshold(5.0),
    SensorState::with_trend_threshold(0.05),
    SensorState::with_trend_threshold(0.1),
];

/// A copied pending reset could be issued or acknowledged twice.
impl !Copy for ResetRequests {}

/// UI-side reset identity tracking; only the newest request can acknowledge success.
///
/// # Examples
///
/// ```
/// use dashboard_core::acquisition::ResetRequests;
/// let mut reset = ResetRequests::default();
/// let pending = reset.request();
/// assert!(!reset.acknowledge(0), "zero is reserved");
/// assert!(reset.acknowledge(pending), "latest request completed");
/// ```
#[derive(Default, Debug)]
pub struct ResetRequests {
    /// Greatest issued nonzero reset request ID; zero before first request.
    requested: u64,
    /// Greatest accepted acknowledgment, initially zero.
    acknowledged: u64,
}

impl ResetRequests {
    /// Return the next reset ID, superseding all previous requests.
    ///
    /// # Panics
    /// An exhausted counter stops before changing the pending identity.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::ResetRequests;
    /// let mut reset = ResetRequests::default();
    /// let first = reset.request();
    /// let second = reset.request();
    /// assert_eq!((first, second), (1, 2), "IDs begin at one");
    /// ```
    #[inline]
    pub const fn request(&mut self) -> u64 {
        assert!(self.requested != u64::MAX, "reset generation exhausted");
        self.requested = self.requested.strict_add(1);
        self.requested
    }

    /// Show success once, only after the latest actual request is acknowledged.
    /// Returns true for exact latest `generation` not already acknowledged;
    /// stale, zero, future or duplicate replies return false without mutation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::ResetRequests;
    /// let mut reset = ResetRequests::default();
    /// let old = reset.request();
    /// let latest = reset.request();
    /// assert!(!reset.acknowledge(old), "superseded");
    /// assert!(reset.acknowledge(latest), "current");
    /// assert!(!reset.acknowledge(latest), "already reported");
    /// ```
    #[inline]
    pub const fn acknowledge(
        &mut self,
        generation: u64,
    ) -> bool {
        if generation != self.requested || generation <= self.acknowledged {
            return false;
        }
        self.acknowledged = generation;
        true
    }
}

/// Private origin and checked counter; absence disables transport deduplication.
///
/// # Examples
///
/// ```
/// use dashboard_core::acquisition::{AcquisitionOwner, PublicationIdentity};
/// let mut owner = AcquisitionOwner::demo();
/// let before: Option<PublicationIdentity> = owner.snapshot().publication_identity();
/// assert!(owner.reset_statistics(1), "publish a reset");
/// assert_ne!(
///     before,
///     owner.snapshot().publication_identity(),
///     "reset changes the revision"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PublicationIdentity {
    /// Non-reused acquisition origin, ordering independent owner instances.
    origin: NonZeroU32,
    /// Nonzero checked publication revision, independent of raw sample sequence.
    revision: NonZeroU64,
    /// Exhaustion causes participate even if their change did not advance publication.
    diagnostics: CacheExhaustionStatus,
}

impl PublicationIdentity {
    /// Combine the producer `origin`, publication `revision` and current cache `diagnostics`.
    /// An absent origin or exhausted zero revision requires an unconditional publication.
    ///
    /// A graph can lose its identity without a new measurement.
    /// See [`exhausted_revision_publishes_without_sample_and_never_freezes_either_buffer`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    fn from_parts(
        origin: Option<NonZeroU32>,
        revision: u64,
        diagnostics: CacheExhaustionStatus,
    ) -> Option<Self> {
        Some(Self {
            origin: origin?,
            revision: NonZeroU64::new(revision)?,
            diagnostics,
        })
    }
}

/// Coherent acquisition publication; consumers evaluate freshness at their own
/// monotonic time and never advance producer warning dwell by redrawing.
///
/// # Examples
///
/// ```
/// use dashboard_core::acquisition::{DashboardSnapshot, SensorId};
/// use dashboard_core::samples::Quality;
/// let empty = DashboardSnapshot::EMPTY;
/// assert_eq!(
///     empty.quality(SensorId::Water, 0),
///     Quality::Unknown,
///     "no startup sample"
/// );
/// assert_eq!(empty.value_at(SensorId::Water, 0), None, "no temperature");
/// ```
#[derive(Clone, Copy, Debug)]
pub struct DashboardSnapshot {
    /// Independently qualified synthetic cylinder corrections; Vehicle is unsupported.
    ignition: IgnitionSnapshot,
    /// Last-good canonical values/statistics by channel; not inherently fresh.
    sensors: [SensorSnapshot; SENSOR_COUNT],
    /// Source, sample identity and quality corresponding to each channel's statistics.
    metadata: [SampleMeta; SENSOR_COUNT],
    /// Explicit vehicle/synthetic source admission mode.
    mode: DataMode,
    /// Checked raw sample/fault publication count; timing-only changes do not advance it.
    sequence: u64,
    /// Latest applied statistics-reset request, zero before any reset.
    reset_generation: u64,
    /// Legacy per-channel alarm state; disabled for configured owners.
    alerts: Alerts,
    /// Configured per-widget episodes and command acknowledgment state.
    rule_alerts: RuleAlerts,
    /// Configured sample age limits in milliseconds, additionally capped per channel.
    freshness: [u16; SENSOR_COUNT],
    /// Bounded union of exhausted identity domains affecting this publication.
    cache_exhaustion: CacheExhaustionStatus,
    /// Unique run origin, absent after issuer exhaustion or on EMPTY.
    origin: Option<NonZeroU32>,
    /// Transport revision. Zero means untracked here and is sticky only on an exhausted producer.
    publication: u64,
    /// Per-widget held raw extrema; producer ticking owns expiry.
    peaks: PeakSnapshot,
}

impl DashboardSnapshot {
    /// Vehicle-mode absence with alarms disabled and no trusted transport/cache identity.
    pub const EMPTY: Self = Self {
        ignition: IgnitionSnapshot::EMPTY,
        sensors: [SensorSnapshot::EMPTY; SENSOR_COUNT],
        metadata: [SampleMeta::UNKNOWN; SENSOR_COUNT],
        mode: DataMode::Vehicle,
        sequence: 0,
        reset_generation: 0,
        alerts: Alerts::DISABLED,
        rule_alerts: RuleAlerts::DISABLED,
        freshness: DEFAULT_FRESHNESS,
        cache_exhaustion: CacheExhaustionStatus::EMPTY,
        origin: None,
        publication: 0,
        peaks: PeakSnapshot::EMPTY,
    };

    /// Return the four frozen cylinder observations. Check freshness with the
    /// consuming clock and [`Self::mode`] before presenting a value.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::DashboardSnapshot;
    /// use dashboard_core::ignition::Cylinder;
    /// use dashboard_core::samples::Quality;
    /// let group = DashboardSnapshot::EMPTY.ignition();
    /// assert_eq!(
    ///     group.quality_at(Cylinder::One, 0),
    ///     Quality::Unsupported,
    ///     "vehicle startup"
    /// );
    /// ```
    #[inline]
    #[must_use = "An observation is not necessarily fresh."]
    pub const fn ignition(&self) -> IgnitionSnapshot { self.ignition }

    /// Return a shared view of all channel statistics in [`SensorId::ALL`] order.
    /// This does not evaluate freshness or source admission.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::DashboardSnapshot;
    /// assert!(
    ///     DashboardSnapshot::EMPTY
    ///         .sensors()
    ///         .iter()
    ///         .all(|lane| lane.value().is_none()),
    ///     "no fabricated startup readings"
    /// );
    /// ```
    #[inline]
    #[must_use = "Read qualified values through value_at."]
    pub const fn sensors(&self) -> &[SensorSnapshot; SENSOR_COUNT] { &self.sensors }

    /// Return the matching timestamps, quality and sources by reference in lane order.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::DashboardSnapshot;
    /// use dashboard_core::samples::SampleMeta;
    /// assert!(
    ///     DashboardSnapshot::EMPTY
    ///         .metadata()
    ///         .iter()
    ///         .all(|entry| *entry == SampleMeta::UNKNOWN),
    ///     "no startup source"
    /// );
    /// ```
    #[inline]
    #[must_use = "Evaluate the retained quality at the consumption time."]
    pub const fn metadata(&self) -> &[SampleMeta; SENSOR_COUNT] { &self.metadata }

    /// Return the source policy used to interpret measurements in this snapshot.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::DashboardSnapshot;
    /// use dashboard_core::samples::DataMode;
    /// assert_eq!(
    ///     DashboardSnapshot::EMPTY.mode(),
    ///     DataMode::Vehicle,
    ///     "no synthetic fallback"
    /// );
    /// ```
    #[inline]
    #[must_use = "Check source policy before displaying a retained reading."]
    pub const fn mode(&self) -> DataMode { self.mode }

    /// Return the accepted sample and fault count. Clock-only updates do not advance it.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::{AcquisitionOwner, DashboardSnapshot};
    /// let mut owner = AcquisitionOwner::demo();
    /// assert!(owner.ingest_batch([1.0; 8], 0), "initial batch");
    /// let snapshot: DashboardSnapshot = owner.snapshot();
    /// assert_eq!(snapshot.sequence(), 1, "one batch");
    /// ```
    #[inline]
    #[must_use = "Use publication_identity for transport deduplication."]
    pub const fn sequence(&self) -> u64 { self.sequence }

    /// Return the last applied statistics reset generation. Zero means no reset.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::{AcquisitionOwner, DashboardSnapshot};
    /// let mut owner = AcquisitionOwner::demo();
    /// assert!(owner.reset_statistics(1), "first reset");
    /// let snapshot: DashboardSnapshot = owner.snapshot();
    /// assert_eq!(snapshot.reset_generation(), 1, "applied generation");
    /// ```
    #[inline]
    #[must_use = "Match the request before acknowledging a reset."]
    pub const fn reset_generation(&self) -> u64 { self.reset_generation }

    /// Select `mode` for an empty boot or offline sample set before live publication.
    /// Clear the transport revision without changing observations or issuing a run identity.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::DashboardSnapshot;
    /// use dashboard_core::samples::DataMode;
    /// let mut frame = DashboardSnapshot::EMPTY;
    /// frame.set_mode(DataMode::Demo);
    /// assert_eq!(frame.mode(), DataMode::Demo, "boot placeholder");
    /// assert_eq!(frame.publication_identity(), None, "no producer");
    /// ```
    #[inline]
    pub const fn set_mode(
        &mut self,
        mode: DataMode,
    ) {
        self.publication = 0;
        self.mode = mode;
    }

    /// Return mutable statistics for offline reconstruction or appearance preview.
    /// Retire the copy's transport revision before exposing mutable storage. The
    /// original producer is unaffected. The historical warning run ID is retained.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::{AcquisitionOwner, DashboardSnapshot};
    /// let original = AcquisitionOwner::demo().snapshot();
    /// let mut copy: DashboardSnapshot = original;
    /// copy.sensors_mut().swap(0, 1);
    /// assert_eq!(copy.publication_identity(), None, "edited copy");
    /// assert!(
    ///     original.publication_identity().is_some(),
    ///     "original retained"
    /// );
    /// ```
    #[inline]
    pub const fn sensors_mut(&mut self) -> &mut [SensorSnapshot; SENSOR_COUNT] {
        self.publication = 0;
        &mut self.sensors
    }

    /// Return mutable source records for offline replay. Invalidate this copy's
    /// transport revision even if the caller ultimately leaves all lanes unchanged.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::{AcquisitionOwner, DashboardSnapshot};
    /// use dashboard_core::samples::SampleMeta;
    /// let mut frame: DashboardSnapshot = AcquisitionOwner::demo().snapshot();
    /// frame.metadata_mut().fill(SampleMeta::UNKNOWN);
    /// assert_eq!(frame.publication_revision(), None, "manual replay");
    /// ```
    #[inline]
    pub const fn metadata_mut(&mut self) -> &mut [SampleMeta; SENSOR_COUNT] {
        self.publication = 0;
        &mut self.metadata
    }

    /// Transport equality includes diagnostic-only transitions without advancing
    /// the raw sample sequence (or warning dwell).
    /// Returns exact deduplication proof, or `None` without an origin/nonzero revision.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::{AcquisitionOwner, DashboardSnapshot};
    /// assert_eq!(
    ///     DashboardSnapshot::EMPTY.publication_identity(),
    ///     None,
    ///     "no producer"
    /// );
    /// let snapshot: DashboardSnapshot = AcquisitionOwner::new().snapshot();
    /// assert!(
    ///     snapshot.publication_identity().is_some(),
    ///     "a fresh owner issued a proof"
    /// );
    /// ```
    #[inline]
    #[must_use = "compare proofs before skipping a publication"]
    pub fn publication_identity(&self) -> Option<PublicationIdentity> {
        PublicationIdentity::from_parts(self.origin, self.publication, self.cache_exhaustion)
    }

    /// Returns the nonzero revision through `u64::MAX`, independent of sample sequence and reset generation.
    ///
    /// `None` also covers [`Self::EMPTY`] and offline edits. [`Self::accept`] can restore a
    /// tracked snapshot. Only an exhausted producer permanently stops issuing revisions.
    /// Compare [`Self::publication_identity`] for deduplication because the revision alone lacks the origin.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::{AcquisitionOwner, DashboardSnapshot};
    /// let first: DashboardSnapshot = AcquisitionOwner::demo().snapshot();
    /// assert_eq!(
    ///     first.publication_revision(),
    ///     Some(1),
    ///     "revision precedes samples"
    /// );
    /// assert_eq!(
    ///     DashboardSnapshot::EMPTY.publication_revision(),
    ///     None,
    ///     "untracked"
    /// );
    /// ```
    #[inline]
    #[must_use = "use the revision only when it is present"]
    pub fn publication_revision(&self) -> Option<u64> { NonZeroU64::new(self.publication).map(NonZeroU64::get) }

    /// Returns acquisition-run identity for warning commands, or `None` when untracked.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::{AcquisitionOwner, DashboardSnapshot};
    /// let current: DashboardSnapshot = AcquisitionOwner::new().snapshot();
    /// assert!(current.warning_run_id().is_some(), "a fresh run is tracked");
    /// assert_eq!(
    ///     DashboardSnapshot::EMPTY.warning_run_id(),
    ///     None,
    ///     "no command identity"
    /// );
    /// ```
    #[inline]
    #[must_use = "bind commands to the current acquisition run"]
    pub fn warning_run_id(&self) -> Option<u64> { self.origin.map(NonZeroU64::from).map(NonZeroU64::get) }

    /// MAX is terminal identity exhaustion; acknowledgment is disabled.
    /// Returns the configured engine's event watermark; zero precedes any activation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::DashboardSnapshot;
    /// assert_eq!(
    ///     DashboardSnapshot::EMPTY.warning_event_serial(),
    ///     0,
    ///     "no episode has started"
    /// );
    /// ```
    #[inline]
    #[must_use = "bind acknowledgment to the presented episodes"]
    pub const fn warning_event_serial(&self) -> u64 { self.rule_alerts.event_serial() }

    /// Returns the last configured warning-command result, or EMPTY before any result.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::DashboardSnapshot;
    /// use dashboard_core::warning_state::CommandResult;
    /// assert_eq!(
    ///     DashboardSnapshot::EMPTY.warning_command_result(),
    ///     CommandResult::EMPTY,
    ///     "nothing acknowledged"
    /// );
    /// ```
    #[inline]
    #[must_use = "keep the result tied to its request ID"]
    pub const fn warning_command_result(&self) -> CommandResult { self.rule_alerts.result() }

    /// Returns effective raw status and remembered episode flags for widget
    /// `index` at monotonic `now` milliseconds; does not expire producer snoozes.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::DashboardSnapshot;
    /// use dashboard_core::alarms::RuleIndex;
    /// let visible = RuleIndex::new(0).map(|rule| {
    ///     DashboardSnapshot::EMPTY
    ///         .warning_eligibility(rule, 0)
    ///         .visible()
    /// });
    /// assert_eq!(visible, Some(false), "no configured warning");
    /// ```
    #[inline]
    #[must_use = "check latching and qualification before displaying warnings"]
    pub fn warning_eligibility(
        &self,
        index: RuleIndex,
        now: u64,
    ) -> WarningEligibility {
        self.rule_alerts.eligibility(index, self, now)
    }

    /// Returns fresh active cylinder bits for grouped rule `index` at `now`
    /// milliseconds. Scalar/disabled/pending/unavailable rules return zero.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::DashboardSnapshot;
    /// use dashboard_core::alarms::RuleIndex;
    /// let mask =
    ///     RuleIndex::new(0).map(|rule| DashboardSnapshot::EMPTY.ignition_warning_mask_at(rule, 10));
    /// assert_eq!(mask, Some(0), "missing cylinders cannot qualify");
    /// ```
    #[inline]
    #[must_use = "check which cylinders still have fresh evidence"]
    pub fn ignition_warning_mask_at(
        &self,
        index: RuleIndex,
        now: u64,
    ) -> u8 {
        self.rule_alerts.ignition_mask_at(index, self, now)
    }

    /// Returns remembered cylinder membership of a latched grouped `index`,
    /// including unavailable members. These bits never qualify a live value.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::DashboardSnapshot;
    /// use dashboard_core::alarms::RuleIndex;
    /// let mask =
    ///     RuleIndex::new(0).map(|rule| DashboardSnapshot::EMPTY.ignition_warning_latched_mask(rule));
    /// assert_eq!(mask, Some(0), "no retained cylinder membership");
    /// ```
    #[inline]
    #[must_use = "use remembered membership only for latched episodes"]
    pub fn ignition_warning_latched_mask(
        &self,
        index: RuleIndex,
    ) -> u8 {
        self.rule_alerts.ignition_latched_mask(index)
    }

    /// Returns held canonical extremum for widget `index` only if its channel
    /// is currently value-qualified at `now` milliseconds; otherwise `None`.
    /// Producer tick owns hold deadlines; this read does not recompute their expiry.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::DashboardSnapshot;
    /// use dashboard_core::alarms::RuleIndex;
    /// let held = RuleIndex::new(0).map(|rule| DashboardSnapshot::EMPTY.peak_at(rule, 0));
    /// assert_eq!(held, Some(None), "a valid slot can lack a peak");
    /// ```
    #[inline]
    #[must_use = "honor channel availability before presenting the peak"]
    pub fn peak_at(
        &self,
        index: RuleIndex,
        now: u64,
    ) -> Option<f32> {
        let _qualified = self.value_at(self.rule_alerts.channel(index)?, now)?;
        self.peaks.value(index)
    }

    /// Returns raw held extrema/presence; callers separately apply channel freshness.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::DashboardSnapshot;
    /// assert_eq!(
    ///     DashboardSnapshot::EMPTY.peaks().valid_mask(),
    ///     0,
    ///     "no raw peaks at startup"
    /// );
    /// ```
    #[inline]
    #[must_use = "qualify each retained peak against the current clock"]
    pub const fn peaks(&self) -> &PeakSnapshot { &self.peaks }

    /// Returns bounded exhaustion metadata without changing rendering correctness.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::DashboardSnapshot;
    /// use dashboard_core::cache_diagnostics::CacheExhaustionStatus;
    /// assert_eq!(
    ///     DashboardSnapshot::EMPTY.cache_exhaustion_status(),
    ///     CacheExhaustionStatus::EMPTY,
    ///     "absence is not exhaustion"
    /// );
    /// ```
    #[inline]
    #[must_use = "report exhausted identity domains without retrying"]
    pub const fn cache_exhaustion_status(&self) -> CacheExhaustionStatus { self.cache_exhaustion }

    /// Returns legacy alerts qualified at `now_ms` milliseconds, suppressing
    /// stale/future/unavailable samples without advancing alarm dwell.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::{AcquisitionOwner, DashboardSnapshot, SensorId};
    /// use dashboard_core::alarms::Status;
    /// let start: DashboardSnapshot = AcquisitionOwner::demo().snapshot();
    /// assert_eq!(
    ///     start.alerts_at(0).status(SensorId::Oil),
    ///     Status::Unavailable,
    ///     "no oil sample"
    /// );
    /// ```
    #[inline]
    #[must_use = "display only the qualified channel alerts"]
    pub fn alerts_at(
        &self,
        now_ms: u64,
    ) -> Alerts {
        self.alerts.at(self, now_ms)
    }

    /// Returns raw configured status for widget `index` at `now_ms` milliseconds;
    /// expired/reversed/unavailable data becomes Unavailable, disabled stays Disabled.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::DashboardSnapshot;
    /// use dashboard_core::alarms::{RuleIndex, Status};
    /// let state = RuleIndex::new(0).map(|rule| DashboardSnapshot::EMPTY.rule_status_at(rule, 0));
    /// assert_eq!(state, Some(Status::Disabled), "no policy bound");
    /// ```
    #[inline]
    #[must_use = "distinguish disabled rules from missing measurements"]
    pub fn rule_status_at(
        &self,
        index: RuleIndex,
        now_ms: u64,
    ) -> Status {
        self.rule_alerts.status_at(index, self, now_ms)
    }

    /// Returns whether widget `index` has qualified raw Active status at `now_ms`
    /// milliseconds; remembered latches alone do not count as active measurements.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::DashboardSnapshot;
    /// use dashboard_core::alarms::RuleIndex;
    /// let active = RuleIndex::new(0).map(|rule| DashboardSnapshot::EMPTY.rule_active_at(rule, 0));
    /// assert_eq!(active, Some(false), "disabled is never active");
    /// ```
    #[inline]
    #[must_use = "check the raw widget state before signalling"]
    pub fn rule_active_at(
        &self,
        index: RuleIndex,
        now_ms: u64,
    ) -> bool {
        self.rule_status_at(index, now_ms) == Status::Active
    }

    /// Returns whether legacy channel `id` is raw Active at `now_ms` milliseconds.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::{AcquisitionOwner, DashboardSnapshot, SensorId};
    /// let mut owner = AcquisitionOwner::demo();
    /// for at in [0, 500, 1000] {
    ///     assert!(owner.ingest_batch([130.0; 8], at), "admit hot oil");
    /// }
    /// let readings: DashboardSnapshot = owner.snapshot();
    /// assert!(
    ///     readings.alarm_active_at(SensorId::Oil, 1000),
    ///     "dwell complete"
    /// );
    /// assert!(!readings.alarm_active_at(SensorId::Oil, 4001), "expired");
    /// ```
    #[inline]
    #[must_use = "check the qualified alarm for this channel"]
    pub fn alarm_active_at(
        &self,
        id: SensorId,
        now_ms: u64,
    ) -> bool {
        self.alerts.status_at(self, id, now_ms) == Status::Active
    }

    /// Return the immutable per-sensor presentation caps in milliseconds for
    /// alarm evaluation. For example, battery context still has a 500 ms cap
    /// when the measurement itself remains usable for two seconds.
    ///
    /// Time zero is valid. An oil transport fault advances the owner once, and its duplicate does nothing.
    /// See [`sample_fault_and_reset_keep_independent_identities`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    pub(crate) const fn freshness_caps(&self) -> &[u16; SENSOR_COUNT] { &self.freshness }

    /// Returns effective quality for channel `id` at monotonic `now_ms`
    /// milliseconds using configured and channel age caps; does not validate provenance.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::{AcquisitionOwner, DashboardSnapshot, SensorId};
    /// use dashboard_core::samples::Quality;
    /// let mut owner = AcquisitionOwner::demo();
    /// assert!(owner.ingest_batch([0.0; 8], 0), "time zero is valid");
    /// let frame: DashboardSnapshot = owner.snapshot();
    /// assert_eq!(
    ///     frame.quality(SensorId::Boost, 500),
    ///     Quality::Valid,
    ///     "inclusive"
    /// );
    /// assert_eq!(
    ///     frame.quality(SensorId::Boost, 501),
    ///     Quality::Stale,
    ///     "expired"
    /// );
    /// ```
    #[inline]
    #[must_use = "report the reason a measurement is unavailable"]
    pub fn quality(
        &self,
        id: SensorId,
        now_ms: u64,
    ) -> Quality {
        id.lane(&self.metadata)
            .quality_with_freshness(id, now_ms, u64::from(*id.lane(&self.freshness)))
    }

    /// Returns canonical value for `id` at monotonic `now_ms` milliseconds only
    /// when finite, source/mode-qualified, timestamp-consistent and fresh; else `None`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::{AcquisitionOwner, DashboardSnapshot, SensorId};
    /// let mut owner = AcquisitionOwner::demo();
    /// assert!(
    ///     owner.ingest_batch([0.0; 8], 10),
    ///     "zero boost is representable"
    /// );
    /// let frame: DashboardSnapshot = owner.snapshot();
    /// assert_eq!(frame.value_at(SensorId::Boost, 10), Some(0.0), "zero bar");
    /// assert_eq!(
    ///     frame.value_at(SensorId::Boost, 9),
    ///     None,
    ///     "clock precedes sample"
    /// );
    /// ```
    #[inline]
    #[must_use = "handle missing or stale data explicitly"]
    pub fn value_at(
        &self,
        id: SensorId,
        now_ms: u64,
    ) -> Option<f32> {
        let sensor = self.sensor(id);
        id.lane(&self.metadata).value_with_freshness(
            id,
            self.mode,
            sensor.value(),
            sensor.sampled_at_ms(),
            now_ms,
            u64::from(*id.lane(&self.freshness)),
        )
    }

    /// Returns retained statistics for `id`; use [`Self::value_at`] for live values.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::{AcquisitionOwner, DashboardSnapshot, SensorId};
    /// let mut owner = AcquisitionOwner::demo();
    /// assert!(owner.ingest_batch([85.0; 8], 3), "admit temperature");
    /// let frame: DashboardSnapshot = owner.snapshot();
    /// assert_eq!(
    ///     frame.sensor(SensorId::Oil).sampled_at_ms(),
    ///     Some(3),
    ///     "capture time"
    /// );
    /// ```
    #[inline]
    #[must_use = "use retained statistics separately from the live reading"]
    pub const fn sensor(
        &self,
        id: SensorId,
    ) -> &SensorSnapshot {
        id.lane(&self.sensors)
    }

    /// Replaces this snapshot with `incoming` and returns true unless both have
    /// identity proof and incoming is older or exactly duplicate. Equal revision
    /// with changed diagnostic metadata is accepted. Missing proof on either side
    /// conservatively accepts, so exhaustion never freezes state or reuses an ID.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::{AcquisitionOwner, DashboardSnapshot};
    /// let owner = AcquisitionOwner::demo();
    /// let mut display = DashboardSnapshot::EMPTY;
    /// assert!(display.accept(owner.snapshot()), "first tracked update");
    /// assert!(!display.accept(owner.snapshot()), "duplicate proof");
    /// ```
    #[inline]
    pub fn accept(
        &mut self,
        incoming: Self,
    ) -> bool {
        if let (Some(current), Some(next)) = (self.publication_identity(), incoming.publication_identity())
            && (next.origin < current.origin
                || (next.origin == current.origin && (next.revision < current.revision || next == current)))
        {
            return false;
        }
        *self = incoming;
        true
    }
}

// Runtime transport proof, like graph proof, is not semantic snapshot data.
impl PartialEq for DashboardSnapshot {
    /// Returns semantic equality with `other`, excluding origin/publication proofs
    /// but including quality, exhaustion metadata, alarms, held peaks and statistics.
    #[inline]
    fn eq(
        &self,
        other: &Self,
    ) -> bool {
        self.ignition == other.ignition
            && self.sensors == other.sensors
            && self.metadata == other.metadata
            && self.mode == other.mode
            && self.sequence == other.sequence
            && self.reset_generation == other.reset_generation
            && self.alerts == other.alerts
            && self.rule_alerts == other.rule_alerts
            && self.freshness == other.freshness
            && self.cache_exhaustion == other.cache_exhaustion
            && self.peaks == other.peaks
    }
}

/// Active interpretation of the common alarm bank. A fixed mode prevents
/// channel-indexed replay data from escaping as widget-indexed episodes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Policy {
    /// Historical per-channel replay or the unconfigured vehicle.
    Legacy,
    /// Per-widget rules bound to the owner's immutable configuration.
    Configured,
}

// Keep the 64-lane bank inline. Boxing would require a firmware allocator,
// and storing both engines would duplicate dwell state on the Pico.
/// Single-owner policy storage. Its interpretation never changes after construction.
struct Alarms {
    /// Construction-time interpretation of activation state.
    policy: Policy,
    /// Shared raw states. Legacy uses eight lanes and has no command authority.
    bank: RuleEngineState,
}

impl Alarms {
    /// Return the immutable widget bank only when channel replay is inactive.
    ///
    /// Mismatched policy storage fails before either run is initialized.
    /// See [`fixed_construction_variant_matches_only_its_bound_configuration`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    const fn configured(&self) -> Option<&RuleEngineState> {
        match self.policy {
            Policy::Configured => Some(&self.bank),
            Policy::Legacy => None,
        }
    }

    /// Return exclusive widget state for ignition, expiration and commands.
    ///
    /// A latched boost warning stays visible after the untracked run rejects acknowledgment.
    /// See [`exhausted_run_keeps_warning_visibility_and_rejects_commands`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    const fn configured_mut(&mut self) -> Option<&mut RuleEngineState> {
        match self.policy {
            Policy::Configured => Some(&mut self.bank),
            Policy::Legacy => None,
        }
    }

    /// Evaluate qualified `inputs` and `contexts` at `now` ms. A bound `config`
    /// also qualifies independent `ignition` evidence and sequence. Return
    /// whether the active publication changed. Unconfigured vehicle is disabled.
    ///
    /// Demo oil needs 1000 ms of fresh evidence. A duplicate tick cannot advance that dwell.
    /// See [`channel_replay_preserves_dwell_expiry_and_isolates_widget_commands`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    fn update_inputs(
        &mut self,
        config: Option<&ValidatedConfig>,
        inputs: &Inputs<'_>,
        contexts: &[Option<Context>; 8],
        now: u64,
        ignition: (&IgnitionSnapshot, u64),
    ) -> bool {
        if let Some(policy) = config {
            let before = self.bank.snapshot();
            self.bank.update_inputs(policy, inputs, contexts, now, ignition);
            before != self.bank.snapshot()
        } else {
            self.bank.update_demo(inputs, contexts, now)
        }
    }
}

/// Indivisible mutable state owned alongside an immutable configuration handle.
struct AcquisitionState {
    /// Single-owner independent cylinder observations, without history or scalar alarms.
    ignition: IgnitionSnapshot,
    /// Single-owner per-channel statistics and sampling rings.
    sensors: [SensorState; SENSOR_COUNT],
    /// Per-channel accepted provenance, ordering and quality metadata.
    metadata: [SampleMeta; SENSOR_COUNT],
    /// Explicit source-admission mode, fixed during owner construction.
    mode: DataMode,
    /// Checked raw sample/fault publication counter; panic at exhaustion.
    sequence: u64,
    /// Greatest applied statistics-reset request ID.
    reset_generation: u64,
    /// Legacy or configured mutable policy storage, fixed during construction.
    alarms: Alarms,
    /// Optional verified operating context attached to each channel's latest sample.
    contexts: [Option<Context>; SENSOR_COUNT],
    /// Exact configured source per channel; `None` disables typed configured admission.
    expected_sources: [Option<Source>; SENSOR_COUNT],
    /// Configured sample freshness milliseconds, bounded again at read time.
    freshness: [u16; SENSOR_COUNT],
    /// Non-reused acquisition identity; absent permanently after issuer exhaustion.
    origin: Option<NonZeroU32>,
    /// Checked publication revision, with sticky zero on exhaustion.
    publication: u64,
    /// Raw per-widget extrema retained before snapshot coalescing.
    peaks: PeakHolds,
    /// Greatest observed mutation/tick time in milliseconds for peak reversal handling.
    last_ms: u64,
}

impl AcquisitionState {
    /// Flash-constructible configured storage before immutable policy initialization.
    const CONFIGURED_BASE: Self = Self::base(Policy::Configured);
    /// Flash-constructible legacy vehicle storage, with all alarms disabled.
    const LEGACY_BASE: Self = Self::base(Policy::Legacy);

    /// Return empty construction storage with the fixed `policy`. The owner
    /// installs its immutable configuration before issuing an origin.
    ///
    /// A ten-second lambda history applies to both configured modes while the legacy window stays at 120 seconds.
    /// See [`constructor_initial_fields_preserve_history_policy_and_empty_runtime_state`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    const fn base(policy: Policy) -> Self {
        Self {
            ignition: IgnitionSnapshot::EMPTY,
            sensors: SENSOR_BASE,
            metadata: [SampleMeta::UNKNOWN; SENSOR_COUNT],
            mode: DataMode::Vehicle,
            sequence: 0,
            reset_generation: 0,
            alarms: Alarms {
                policy,
                bank: RuleEngineState::EMPTY,
            },
            contexts: [None; SENSOR_COUNT],
            expected_sources: [None; SENSOR_COUNT],
            freshness: DEFAULT_FRESHNESS,
            origin: None,
            publication: 1,
            peaks: PeakHolds::EMPTY,
            last_ms: 0,
        }
    }

    /// Return the next measurement identity without publishing it.
    ///
    /// # Panics
    /// The last identity may be published once. Stop before changing any
    /// value, quality or history if no successor is representable.
    ///
    /// At the terminal sequence, reversing the clock fails before cylinder status is mutated.
    /// See [`all_cylinder_mutations_preflight_outer_sequence`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    const fn next_sequence(&self) -> u64 {
        assert!(self.sequence != u64::MAX, "measurement sequence exhausted");
        self.sequence.strict_add(1)
    }

    /// Advances transport publication revision; overflow becomes sticky zero so
    /// consumers fall back to unconditional acceptance without affecting samples.
    ///
    /// After revision overflow, the next statistics reset remains visible without a reusable identity.
    /// See [`publication_exhaustion_disables_deduplication_without_freezing_state`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    fn publish_change(&mut self) {
        // Zero is sticky exhaustion; every subsequent snapshot is untracked.
        if self.publication != 0 {
            self.publication = self.publication.checked_add(1).unwrap_or(0);
        }
    }

    /// Invalidates grouped policy support before new observations replace gap
    /// evidence. Untouched cylinders are qualified at `now` milliseconds. An
    /// optional typed `replacement` qualifies its prior support at the incoming
    /// capture time, preserving capture-contiguous evidence despite delivery lag.
    /// Caller must preflight all required counters before invoking this mutation.
    ///
    /// Receipt at 500 ms qualifies cylinder one even if delivery at 1000 ms finds its sibling stale.
    /// See [`delayed_typed_capture_preserves_contiguous_support_without_reviving_siblings`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/ignition_warnings.rs).
    fn prepare_ignition(
        &mut self,
        now: u64,
        replacement: Option<(Cylinder, u64)>,
    ) {
        let Some(engine) = self.alarms.configured_mut() else {
            return;
        };
        let mut unavailable = 0_u8;
        for cylinder in Cylinder::ALL {
            let at = replacement
                .filter(|&(replaced, _)| replaced == cylinder)
                .map_or(now, |(_, captured)| captured);
            if self.ignition.value_at(cylinder, self.mode, at).is_none() {
                unavailable |= 1 << cylinder.index();
            }
        }
        engine.invalidate_ignition_support(unavailable);
    }

    /// Break the graph of `id` across a time reversal or a gap longer than
    /// that sensor's configured freshness at `now` ms. No history means no gap.
    ///
    /// A fault at 10 ms blocks an oil sample from 9 ms. A later receipt can restore the reading.
    /// See [`sample_fault_and_reset_keep_independent_identities`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    fn prepare_history(
        &mut self,
        id: SensorId,
        now: u64,
    ) {
        let state = id.lane_mut(&mut self.sensors);
        if id.lane(&self.metadata).received_at_ms.is_some_and(|at| {
            now.checked_sub(at)
                .is_none_or(|age| age > u64::from(*id.lane(&self.freshness)))
        }) && state.history().count() != 0
        {
            state.invalidate_history(now);
        }
    }

    /// Advances history/highlight/held-peak/snooze expiry at `now` milliseconds
    /// using immutable optional `config`; reversed time clears held peaks and
    /// invalidates alarm freshness and makes existing valid cylinder observations
    /// sticky `InvalidPayload`. Publication advances only for changed presentation state.
    ///
    /// # Panics
    /// Reversing time with valid cylinder data and an exhausted measurement counter stops before invalidation.
    ///
    /// A reversed tick invalidates the last cylinder reading until a new admissible sample arrives.
    /// See [`clock_reversal_is_sticky_until_new_sample`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/ignition.rs).
    fn tick(
        &mut self,
        config: Option<&ValidatedConfig>,
        now: u64,
    ) {
        let mut changed = false;
        if now < self.last_ms {
            if self.ignition.has_valid_observation() {
                let next = self.next_sequence();
                self.ignition.invalidate_clock(self.last_ms);
                self.sequence = next;
                changed = true;
            }
            changed |= self.peaks.snapshot().valid_mask() != 0;
            self.peaks.clear();
        }
        self.last_ms = self.last_ms.max(now);
        if let Some(policy) = config {
            let fresh = SensorId::ALL.map(|id| {
                id.lane(&self.metadata)
                    .quality_with_freshness(id, now, u64::from(*id.lane(&self.freshness)))
                    == Quality::Valid
            });
            changed |= self.peaks.expire(policy, fresh, now);
        }
        for id in SensorId::ALL {
            let previous = id.lane(&self.sensors);
            let before = (
                previous.history().newest_ordinal(),
                previous.history().validity(),
                previous.graph_revision(),
                previous.is_new_peak(),
            );
            self.prepare_history(id, now);
            let sensor = id.lane_mut(&mut self.sensors);
            sensor.tick(now);
            changed |= before
                != (
                    sensor.history().newest_ordinal(),
                    sensor.history().validity(),
                    sensor.graph_revision(),
                    sensor.is_new_peak(),
                );
        }
        if changed {
            self.publish_change();
        }
        self.update_alarms(config, now);
        if self.alarms.configured_mut().is_some_and(|engine| engine.expire(now)) {
            self.publish_change();
        }
    }

    /// Admits typed `sample` at monotonic `now_ms` using immutable optional `config`,
    /// with no operating context. Returns the contextual admission result; rules
    /// requiring context remain unavailable rather than inferring engine conditions.
    ///
    /// # Errors
    /// Future, source and ordering errors preserve state. Invalid numbers
    /// publish a fault and retain the last good statistics.
    ///
    /// # Panics
    /// An exhausted measurement counter stops admission before mutation.
    ///
    /// A fault at 10 ms blocks an oil sample from 9 ms. A later receipt can restore the reading.
    /// See [`sample_fault_and_reset_keep_independent_identities`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    fn ingest_sample(
        &mut self,
        config: Option<&ValidatedConfig>,
        sample: Sample,
        now_ms: u64,
    ) -> Result<(), SampleError> {
        self.ingest_contextual(config, sample, None, now_ms)
    }

    /// Context must come from verified operating signals. Absent context keeps
    /// contextual rules unavailable; no inference from voltage or lambda alone.
    /// Checks typed `sample` at `now_ms` milliseconds against immutable `config`
    /// and optional verified `context`. Returns future/source/order errors before
    /// mutation. Invalid numeric input consumes sample/status sequence, clears graph/
    /// peak validity and updates alarms, returning `InvalidValue` while retaining
    /// last-good values and statistics.
    ///
    /// # Errors
    /// Future, source and ordering errors preserve state. Invalid numbers
    /// publish a fault and retain the last good statistics.
    ///
    /// # Panics
    /// An exhausted measurement counter stops admission before mutation.
    ///
    /// A fault at 10 ms blocks an oil sample from 9 ms. A later receipt can restore the reading.
    /// See [`sample_fault_and_reset_keep_independent_identities`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    fn ingest_contextual(
        &mut self,
        config: Option<&ValidatedConfig>,
        sample: Sample,
        context: Option<Context>,
        now_ms: u64,
    ) -> Result<(), SampleError> {
        let sensor = sample.value.sensor();
        let previous = *sensor.lane(&self.metadata);
        if sample.received_at_ms > now_ms {
            return Err(SampleError::Future);
        }
        if !sample.source.matches(sensor, self.mode)
            || (config.is_some() && *sensor.lane(&self.expected_sources) != Some(sample.source))
            || (previous.source != Source::Unknown && previous.source != sample.source)
        {
            return Err(SampleError::Source);
        }
        if sample.sequence <= previous.sequence
            || previous.received_at_ms.is_some_and(|at| sample.received_at_ms <= at)
            || sample.received_at_ms < previous.status_at_ms
        {
            return Err(SampleError::OutOfOrder);
        }
        let next = self.next_sequence();
        let value = sample.value.value();
        // Shared statistics already reject nonfinite/unrepresentable values.
        // Protocol-specific ranges belong to the decoder, not an alarm rule.
        self.prepare_history(sensor, sample.received_at_ms);
        let state = sensor.lane_mut(&mut self.sensors);
        let valid = state.ingest(value, sample.received_at_ms, *sensor.lane(&PEAK_MODES));
        if !valid {
            state.invalidate_history(sample.received_at_ms);
        }
        *sensor.lane_mut(&mut self.metadata) = SampleMeta {
            received_at_ms: if valid {
                Some(sample.received_at_ms)
            } else {
                previous.received_at_ms
            },
            status_at_ms: sample.received_at_ms,
            sequence: sample.sequence,
            source: sample.source,
            quality: if valid { Quality::Valid } else { Quality::InvalidPayload },
        };
        self.sequence = next;
        self.publish_change();
        *sensor.lane_mut(&mut self.contexts) = context;
        if let Some(policy) = config {
            if previous
                .received_at_ms
                .is_some_and(|at| sample.received_at_ms.saturating_sub(at) > u64::from(*sensor.lane(&self.freshness)))
            {
                self.peaks.clear_channel(policy, sensor);
            }
            if valid
                && now_ms >= self.last_ms
                && sensor.lane(&self.metadata).quality_with_freshness(
                    sensor,
                    now_ms,
                    u64::from(*sensor.lane(&self.freshness)),
                ) == Quality::Valid
            {
                self.peaks.sample(policy, sensor, value, sample.received_at_ms);
            } else {
                self.peaks.clear_channel(policy, sensor);
            }
        }
        self.last_ms = self.last_ms.max(now_ms);
        self.update_alarms(config, now_ms);
        if valid { Ok(()) } else { Err(SampleError::InvalidValue) }
    }

    /// Publishes non-Valid/non-Stale `quality` for `sensor` at `at_ms` milliseconds,
    /// using immutable `config` to clear matching holds/update alarms. Returns true
    /// when changed; rejects regressed/identical status or unsupported quality.
    /// Keeps the last-good statistics and source.
    ///
    /// # Panics
    /// Publishing a new fault with an exhausted measurement counter stops before mutation.
    ///
    /// A fault at 10 ms blocks an oil sample from 9 ms. A later receipt can restore the reading.
    /// See [`sample_fault_and_reset_keep_independent_identities`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    fn mark_fault(
        &mut self,
        config: Option<&ValidatedConfig>,
        sensor: SensorId,
        quality: Quality,
        at_ms: u64,
    ) -> bool {
        let meta = sensor.lane(&self.metadata);
        if matches!(quality, Quality::Valid | Quality::Stale)
            || at_ms < meta.status_at_ms
            || (meta.quality == quality && meta.status_at_ms == at_ms)
        {
            return false;
        }
        let next = self.next_sequence();
        let updated = sensor.lane_mut(&mut self.metadata);
        updated.quality = quality;
        updated.status_at_ms = at_ms;
        self.sequence = next;
        self.publish_change();
        sensor.lane_mut(&mut self.sensors).invalidate_history(at_ms);
        *sensor.lane_mut(&mut self.contexts) = None;
        if let Some(policy) = config {
            self.peaks.clear_channel(policy, sensor);
        }
        self.last_ms = self.last_ms.max(at_ms);
        self.update_alarms(config, at_ms);
        true
    }

    /// Admits Demo `values` in canonical channel order at `captured_ms`, using
    /// immutable optional `config`. Returns whether any channel accepted a newer
    /// finite/bounded sample; Vehicle mode returns false. Invalid/stale entries
    /// leave their channel unchanged. Preflights global/all channel counters and
    /// updates synthetic contexts only after a channel is accepted.
    ///
    /// # Panics
    /// Counter exhaustion stops the whole batch before the first channel changes.
    ///
    /// Demo oil needs 1000 ms of fresh evidence. A duplicate tick cannot advance that dwell.
    /// See [`channel_replay_preserves_dwell_expiry_and_isolates_widget_commands`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    fn ingest_batch(
        &mut self,
        config: Option<&ValidatedConfig>,
        values: [f32; SENSOR_COUNT],
        captured_ms: u64,
    ) -> bool {
        // Synthetic/demo fixture helper. Vehicle ingestion requires typed,
        // source-checked samples. The last canonical channel is lambda.
        if self.mode != DataMode::Demo {
            return false;
        }
        // Exhaustion is terminal, and must fail before partially changing data.
        let next_sequence = self.next_sequence();
        let channel_sequences = self.metadata.map(|meta| {
            assert_ne!(meta.sequence, u64::MAX, "channel sequence exhausted");
            meta.sequence.strict_add(1)
        });
        let mut accepted = false;
        for ((id, value), sequence) in SensorId::ALL.into_iter().zip(values).zip(channel_sequences) {
            let previous = *id.lane(&self.metadata);
            if captured_ms > previous.status_at_ms && valid_sample(value) {
                self.prepare_history(id, captured_ms);
            }
            if captured_ms < previous.status_at_ms
                || !id
                    .lane_mut(&mut self.sensors)
                    .ingest(value, captured_ms, *id.lane(&PEAK_MODES))
            {
                continue;
            }
            accepted = true;
            if let Some(policy) = config {
                if previous
                    .received_at_ms
                    .is_some_and(|at| captured_ms.saturating_sub(at) > u64::from(*id.lane(&self.freshness)))
                {
                    self.peaks.clear_channel(policy, id);
                }
                if captured_ms >= self.last_ms {
                    self.peaks.sample(policy, id, value, captured_ms);
                } else {
                    self.peaks.clear_channel(policy, id);
                }
            }
            *id.lane_mut(&mut self.metadata) = SampleMeta {
                received_at_ms: Some(captured_ms),
                status_at_ms: captured_ms,
                sequence,
                source: Source::Demo,
                quality: Quality::Valid,
            };
        }
        if accepted {
            self.last_ms = self.last_ms.max(captured_ms);
            self.sequence = next_sequence;
            self.publish_change();
            self.contexts = demo_contexts_for(self.mode, &self.metadata);
            self.update_alarms(config, captured_ms);
        }
        accepted
    }

    /// Acknowledged in the next published snapshot. Replays cannot reset twice.
    /// Applies newer `generation`, clearing derived statistics and held peaks while
    /// retaining raw values/quality/source. Returns true when applied, false for
    /// zero/older/duplicate generations; alarm episode state is not reset.
    ///
    /// After revision overflow, the next statistics reset remains visible without a reusable identity.
    /// See [`publication_exhaustion_disables_deduplication_without_freezing_state`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    fn reset_statistics(
        &mut self,
        generation: u64,
    ) -> bool {
        if generation <= self.reset_generation {
            return false;
        }
        for state in &mut self.sensors {
            state.reset_statistics();
        }
        self.peaks.clear();
        self.reset_generation = generation;
        self.publish_change();
        true
    }

    /// Returns the union of issuer, graph and warning exhaustion plus immutable
    /// optional `config` identity status; reading does not restore or consume IDs.
    ///
    /// An exhausted oil graph changes the proof without advancing the raw count. Both framebuffers redraw.
    /// See [`exhausted_revision_publishes_without_sample_and_never_freezes_either_buffer`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    fn cache_exhaustion_status(
        &self,
        config: Option<&ValidatedConfig>,
    ) -> CacheExhaustionStatus {
        let mut status = config.map_or(CacheExhaustionStatus::EMPTY, |policy| {
            CacheExhaustionStatus::from_config(policy.cache_identity_status())
        });
        if self.origin.is_none() {
            status = status.union(CacheExhaustionStatus::from_cause(
                CacheExhaustionCause::AcquisitionIssuer,
            ));
        }
        if let Some(engine) = self.alarms.configured() {
            status = status.union(engine.exhaustion_status());
        }
        for (index, sensor) in self.sensors.iter().enumerate() {
            if sensor.graph_revision().is_none()
                && let Some(id) = SensorId::ALL.get(index)
            {
                status = status.union(CacheExhaustionStatus::from_cause(CacheExhaustionCause::GraphRevision(
                    id.channel(),
                )));
            }
        }
        status
    }

    // Keep publication scratch out of the async acquisition poll frame, which
    // is also resident while the much larger Vehicle constructor runs.
    #[inline(never)]
    /// Returns a coherent copy with immutable optional `config` exhaustion metadata
    /// and exact graph proofs where available. Does not tick freshness or hold expiry.
    ///
    /// # Panics
    /// A corrupt nonfinite statistic violates sensor admission and stops publication.
    ///
    /// An exhausted oil graph changes the proof without advancing the raw count. Both framebuffers redraw.
    /// See [`exhausted_revision_publishes_without_sample_and_never_freezes_either_buffer`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    fn snapshot(
        &self,
        config: Option<&ValidatedConfig>,
    ) -> DashboardSnapshot {
        DashboardSnapshot {
            ignition: self.ignition,
            // Build from references. Both arrays have SENSOR_COUNT lanes, so
            // from_fn never requests a missing element. Retain the checked access
            // and an unavailable fallback rather than indexing a future shorter table.
            sensors: array::from_fn(|index| {
                let (Some(sensor), Some(id)) = (self.sensors.get(index), SensorId::ALL.get(index)) else {
                    return SensorSnapshot::EMPTY;
                };
                sensor.tracked_snapshot(self.origin, id.channel())
            }),
            metadata: self.metadata,
            mode: self.mode,
            sequence: self.sequence,
            reset_generation: self.reset_generation,
            alerts: match self.alarms.policy {
                Policy::Legacy => self.alarms.bank.legacy_snapshot(),
                Policy::Configured => Alerts::DISABLED,
            },
            rule_alerts: self
                .alarms
                .configured()
                .map_or(RuleAlerts::DISABLED, RuleEngineState::snapshot),
            freshness: self.freshness,
            cache_exhaustion: self.cache_exhaustion_status(config),
            origin: self.origin,
            publication: self.publication,
            peaks: self.peaks.snapshot(),
        }
    }

    /// Re-evaluates all enabled policy inputs at `now_ms` milliseconds from current
    /// qualified values/contexts, using immutable `config` for configured rules.
    /// Advances publication only for changed alerts; repeated samples cannot advance dwell.
    ///
    /// Demo oil needs 1000 ms of fresh evidence. A duplicate tick cannot advance that dwell.
    /// See [`channel_replay_preserves_dwell_expiry_and_isolates_widget_commands`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    fn update_alarms(
        &mut self,
        config: Option<&ValidatedConfig>,
        now_ms: u64,
    ) {
        if !self.alarms.bank.enabled() {
            return;
        }
        let values = SensorId::ALL.map(|id| {
            let state = id.lane(&self.sensors);
            id.lane(&self.metadata).value_with_freshness(
                id,
                self.mode,
                state.value(),
                state.sampled_at_ms(),
                now_ms,
                u64::from(*id.lane(&self.freshness)),
            )
        });
        // The policy variant is fixed for this owner. Only the active
        // engine can change, so avoid copying the inactive alert set.
        if self.alarms.update_inputs(
            config,
            &Inputs {
                metadata: &self.metadata,
                values,
                freshness: &self.freshness,
            },
            &self.contexts,
            now_ms,
            (&self.ignition, self.sequence),
        ) {
            self.publish_change();
        }
    }
}

/// An immutable configuration binding to one admitted document.
///
/// Only this module can implement the trait. A switchable provider could
/// otherwise apply one document's alarm state to another document's readings.
/// See the [implementation restriction](https://doc.rust-lang.org/nightly/unstable-book/language-features/impl-restriction.html).
///
/// # Examples
///
/// ```
/// use core::ptr;
///
/// use dashboard_config::{default_config, validate};
/// use dashboard_core::acquisition::ConfigurationHandle;
///
/// let bound = validate(default_config()).is_ok_and(|config| {
///     ptr::eq(
///         ConfigurationHandle::configuration(&&config),
///         ptr::from_ref(&config),
///     )
/// });
/// assert!(bound, "the handle must retain the original document");
/// ```
pub impl(self) trait ConfigurationHandle {
    /// Returns the same immutable validated document for this handle's lifetime.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::acquisition::ConfigurationHandle;
    ///
    /// let mut draft = default_config();
    /// draft.reduced_motion = true;
    /// let enabled = validate(draft).map(|config| {
    ///     ConfigurationHandle::configuration(&&config)
    ///         .config()
    ///         .reduced_motion
    /// });
    /// assert_eq!(enabled, Ok(true), "read the admitted motion preference");
    /// ```
    fn configuration(&self) -> &ValidatedConfig;
}
impl ConfigurationHandle for &ValidatedConfig {
    /// Returns the borrowed validated document without copying or rebinding it.
    #[inline]
    fn configuration(&self) -> &ValidatedConfig { self }
}
#[cfg(feature = "alloc")]
impl ConfigurationHandle for Box<ValidatedConfig> {
    /// Returns the boxed validated document as a shared borrow.
    #[inline]
    fn configuration(&self) -> &ValidatedConfig { self }
}

#[cfg(all(feature = "alloc", target_has_atomic = "ptr"))]
impl ConfigurationHandle for Arc<ValidatedConfig> {
    /// Returns the admitted shared document. Cloning the handle cannot replace
    /// the owner's policy. See [`shared_policy_cannot_be_replaced_through_a_clone`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    #[inline]
    fn configuration(&self) -> &ValidatedConfig { self }
}

/// Measurement state and its immutable configuration have one indivisible lifetime.
///
/// # Examples
///
/// ```
/// use core::ptr;
///
/// use dashboard_config::{default_config, validate};
/// use dashboard_core::acquisition::AcquisitionOwner;
///
/// let retained = validate(default_config()).is_ok_and(|config| {
///     let mut owner = AcquisitionOwner::demo_configured(&config);
///     owner.tick(10);
///     owner
///         .configuration()
///         .is_some_and(|bound| ptr::eq(bound, ptr::from_ref(&config)))
/// });
/// assert!(retained, "advancing time cannot switch policy");
/// ```
///
/// Storage cannot be named or constructed by applications.
/// ```compile_fail,E0603
/// use dashboard_core::acquisition::AcquisitionState;
/// ```
/// ```compile_fail,E0603
/// use dashboard_core::alarms::RuleEngineState;
/// ```
/// The config getter provides only an immutable borrow.
/// ```compile_fail,E0308
/// use dashboard_core::acquisition::AcquisitionModel;
/// let config = dashboard_config::validate(dashboard_config::default_config())?;
/// let owner = AcquisitionModel::demo_configured(&config);
/// let _: Option<&mut dashboard_config::ValidatedConfig> = owner.configuration();
/// # Ok::<(), dashboard_config::ValidationError>(())
/// ```
/// ```compile_fail,E0616
/// use dashboard_core::acquisition::AcquisitionModel;
/// let mut owner = AcquisitionModel::demo();
/// owner.state.tick(None, 0);
/// ```
/// Neither the configuration handle nor state can be replaced independently.
/// ```compile_fail,E0616
/// use dashboard_core::acquisition::AcquisitionModel;
/// let mut owner = AcquisitionModel::demo();
/// owner.configuration = None;
/// ```
/// External handles cannot switch configurations behind the owner.
/// The pinned compiler reports this restriction without a numbered error.
/// ```compile_fail
/// use dashboard_core::acquisition::ConfigurationHandle;
/// struct Switching(dashboard_config::ValidatedConfig);
/// impl ConfigurationHandle for Switching {
///     fn configuration(&self) -> &dashboard_config::ValidatedConfig { &self.0 }
/// }
/// ```
/// No operation accepts a replacement configuration.
/// Construction phases are not application APIs.
/// ```compile_fail,E0624
/// use dashboard_core::acquisition::AcquisitionModel;
/// let owner = AcquisitionModel::session_base::<false>(None);
/// assert!(owner.configuration().is_none());
/// ```
/// ```compile_fail,E0624
/// use dashboard_core::acquisition::AcquisitionModel;
/// let mut owner = AcquisitionModel::new();
/// owner.initialize_for_session(0x7E8);
/// ```
/// ```compile_fail,E0061
/// use dashboard_core::acquisition::AcquisitionModel;
/// let config = dashboard_config::validate(dashboard_config::default_config())?;
/// let mut owner = AcquisitionModel::demo();
/// assert!(owner.ingest_batch(&config, [0.; 8], 0));
/// # Ok::<(), dashboard_config::ValidationError>(())
/// ```
/// ```compile_fail,E0061
/// use dashboard_core::acquisition::AcquisitionModel;
/// let config = dashboard_config::validate(dashboard_config::default_config())?;
/// let mut owner = AcquisitionModel::demo();
/// owner.tick(&config, 0);
/// # Ok::<(), dashboard_config::ValidationError>(())
/// ```
pub struct AcquisitionOwner<C: ConfigurationHandle> {
    /// Immutable policy binding, absent only for legacy source/replay owners.
    configuration: Option<C>,
    /// Mutable sampling/quality/policy state that cannot be replaced independently.
    state: AcquisitionState,
}
/// Existing constructor path for the acquisition owner. Typed borrows specify
/// `AcquisitionModel<&ValidatedConfig>`. Studio shares the same document.
pub use self::AcquisitionOwner as AcquisitionModel;

impl Default for AcquisitionOwner<&ValidatedConfig> {
    /// Returns an empty legacy Vehicle owner with alarms disabled.
    #[inline]
    fn default() -> Self { Self::new() }
}
impl<'cfg> AcquisitionOwner<&'cfg ValidatedConfig> {
    /// Returns an empty Vehicle owner with generic typed-source checks and no
    /// configured source policy or enabled alarms; does not issue ECU requests.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::samples::DataMode;
    /// let mut vehicle = AcquisitionOwner::new();
    /// assert_eq!(
    ///     vehicle.snapshot().mode(),
    ///     DataMode::Vehicle,
    ///     "vehicle startup"
    /// );
    /// assert!(
    ///     !vehicle.ingest_batch([1.0; 8], 0),
    ///     "demo injection rejected"
    /// );
    /// ```
    #[inline]
    #[must_use = "keep the vehicle owner to admit source-checked samples"]
    pub fn new() -> Self {
        let mut owner = Self::session_base::<false>(None);
        owner.initialize_for_session(0);
        owner
    }

    /// Returns an empty synthetic owner with legacy demo alarm fixtures; no data
    /// is generated until explicitly ingested.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::samples::DataMode;
    /// let replay = AcquisitionOwner::demo();
    /// assert_eq!(
    ///     replay.snapshot().mode(),
    ///     DataMode::Demo,
    ///     "synthetic input only"
    /// );
    /// assert_eq!(replay.snapshot().sequence(), 0, "no fabricated reading");
    /// ```
    #[inline]
    #[must_use = "retain the synthetic owner for the duration of the replay"]
    pub fn demo() -> Self {
        let mut owner = Self::session_base::<false>(None);
        owner.state.mode = DataMode::Demo;
        owner.state.ignition = IgnitionSnapshot::for_mode(DataMode::Demo);
        owner.state.alarms.bank.initialize_demo();
        owner.state.origin = ORIGIN_ISSUER.issue().ok();
        owner
    }

    /// Returns a Vehicle owner immutably bound to `config`, resolving allowed
    /// sources for response CAN ID `ecu` and request ID ecu-8. Invalid/unqualified
    /// routes resolve absent, not live support. Performs no transport operation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::samples::{Quantity, Sample, SampleError, Source};
    /// let result = validate(default_config()).map(|policy| {
    ///     let mut vehicle = AcquisitionOwner::configured(&policy, 0x7E8);
    ///     vehicle.ingest_sample(
    ///         Sample {
    ///             value: Quantity::CoolantC(89.0),
    ///             received_at_ms: 10,
    ///             sequence: 1,
    ///             source: Source::Obd { ecu: 0x7E9, pid: 5 },
    ///         },
    ///         10,
    ///     )
    /// });
    /// assert_eq!(result, Ok(Err(SampleError::Source)), "another responder");
    /// ```
    #[inline]
    #[must_use = "retain this responder-specific owner"]
    pub fn configured(
        config: &'cfg ValidatedConfig,
        ecu: u16,
    ) -> Self {
        let mut owner = Self::session_base::<true>(Some(config));
        owner.initialize_for_session(ecu);
        owner
    }

    // Diagnostics construction only; neither base nor finishing is a public
    // acquisition operation. None remains valid issuer exhaustion after finish.
    /// Return empty storage bound to `config` for initialization exactly once.
    ///
    /// # Panics
    /// If `CONFIGURED` differs from the handle's presence, before any origin is issued.
    #[inline]
    /// Mismatched policy storage fails before either run is initialized.
    /// See [`fixed_construction_variant_matches_only_its_bound_configuration`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    pub(crate) fn session_base<const CONFIGURED: bool>(config: Option<&'cfg ValidatedConfig>) -> Self {
        assert!(
            CONFIGURED == config.is_some(),
            "construction variant matches bound configuration"
        );
        Self {
            configuration: config,
            state: const {
                if CONFIGURED {
                    AcquisitionState::CONFIGURED_BASE
                } else {
                    AcquisitionState::LEGACY_BASE
                }
            },
        }
    }

    /// Finishes freshly constructed session storage for responder `ecu`, issuing
    /// one origin and binding configured sources when present. Construction-only:
    /// must not be rerun on a populated owner's sampling/policy state.
    ///
    /// Mismatched policy storage fails before either run is initialized.
    /// See [`fixed_construction_variant_matches_only_its_bound_configuration`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    pub(crate) fn initialize_for_session(
        &mut self,
        ecu: u16,
    ) {
        if let Some(config) = self.configuration {
            let sources = Self::configured_sources(config, ecu);
            Self::initialize_bound_policy(&mut self.state, config, DataMode::Vehicle, sources);
        } else {
            self.state.origin = ORIGIN_ISSUER.issue().ok();
        }
    }

    /// Returns exact admitted OBD sources from immutable `config` for response
    /// `ecu` and checked ecu-8 request; disabled, candidate, non-OBD or mismatched
    /// routes become `None` rather than inheriting a generic PID.
    ///
    /// A ten-second lambda history applies to both configured modes while the legacy window stays at 120 seconds.
    /// See [`constructor_initial_fields_preserve_history_policy_and_empty_runtime_state`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    fn configured_sources(
        config: &ValidatedConfig,
        ecu: u16,
    ) -> [Option<Source>; SENSOR_COUNT] {
        SensorId::ALL.map(|id| {
            match resolve_source(config, id.channel(), ecu.checked_sub(8)?, ecu) {
                SourceResolution::Obd {
                    pid,
                    period_ms: _,
                    freshness_ms: _,
                } => Some(Source::Obd { ecu, pid }),
                SourceResolution::Disabled
                | SourceResolution::Unavailable {
                    definition: _,
                    reason: _,
                } => None,
            }
        })
    }
}
impl<C: ConfigurationHandle> AcquisitionOwner<C> {
    /// Returns a fresh owner holding immutable `configuration` in `mode` with
    /// supplied per-channel `sources`; initializes policy/history without an
    /// intermediate legacy state allocation.
    ///
    /// A ten-second lambda history applies to both configured modes while the legacy window stays at 120 seconds.
    /// See [`constructor_initial_fields_preserve_history_policy_and_empty_runtime_state`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    fn with_configuration(
        configuration: C,
        mode: DataMode,
        sources: [Option<Source>; SENSOR_COUNT],
    ) -> Self {
        let mut state = AcquisitionState::CONFIGURED_BASE;
        Self::initialize_bound_policy(&mut state, configuration.configuration(), mode, sources);
        Self {
            configuration: Some(configuration),
            state,
        }
    }

    /// Bind an empty `state` to the retained `config`, initialize history
    /// periods and issue its unique origin. `mode` and `sources` cannot change.
    ///
    /// A ten-second lambda history applies to both configured modes while the legacy window stays at 120 seconds.
    /// See [`constructor_initial_fields_preserve_history_policy_and_empty_runtime_state`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    fn initialize_bound_policy(
        state: &mut AcquisitionState,
        config: &ValidatedConfig,
        mode: DataMode,
        sources: [Option<Source>; SENSOR_COUNT],
    ) {
        state.mode = mode;
        state.ignition = IgnitionSnapshot::for_mode(mode);
        state.expected_sources = sources;
        state.freshness = config.config().sources.map(|source| source.freshness_ms);
        state.alarms.bank.initialize_bound_policy(config, mode, sources);
        state.origin = ORIGIN_ISSUER.issue().ok();
        for (sensor, seconds) in state.sensors.iter_mut().zip(config.config().history_seconds) {
            sensor.set_history_duration(seconds);
        }
    }

    /// Returns a synthetic owner bound to immutable `config` (borrowed, boxed or shared)
    /// with Demo sources for all channels; preserves the configuration's policy/history.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// let accepted = validate(default_config()).map(|policy| {
    ///     let mut owner = AcquisitionOwner::demo_configured(&policy);
    ///     owner.ingest_batch([1.0; 8], 0)
    /// });
    /// assert_eq!(accepted, Ok(true), "bound demo accepts synthetic data");
    /// ```
    #[inline]
    #[must_use = "keep the owner bound to its synthetic policy"]
    pub fn demo_configured(config: C) -> Self {
        Self::with_configuration(config, DataMode::Demo, [Some(Source::Demo); SENSOR_COUNT])
    }

    /// Returns the immutable bound document, or `None` for legacy owners.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// let legacy = AcquisitionOwner::new();
    /// assert!(
    ///     legacy.configuration().is_none(),
    ///     "no implicit source overrides"
    /// );
    /// ```
    #[inline]
    #[must_use = "use the configuration bound to this run"]
    pub fn configuration(&self) -> Option<&ValidatedConfig> {
        self.configuration.as_ref().map(ConfigurationHandle::configuration)
    }

    /// Admits signed-degree `sample` at monotonic `now_ms` only in Demo mode.
    /// Source/future/order failures preserve all state. Invalid degrees publish
    /// `InvalidPayload` and consume candidate identity, retaining hidden last-good
    /// data. Returns numeric admission status. Updates grouped warning policy
    /// without adding scalar measurements, history or peak holds.
    ///
    /// # Errors
    /// Reject future timestamps, source mismatches and replay before mutation.
    /// Invalid degrees publish a fault and retain the last good correction.
    ///
    /// # Panics
    /// An exhausted measurement counter stops admission before mutation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::ignition::{Cylinder, IgnitionSample};
    /// use dashboard_core::samples::{SampleError, Source};
    /// let mut owner = AcquisitionOwner::demo();
    /// let sample = IgnitionSample {
    ///     cylinder: Cylinder::One,
    ///     degrees: -2.5,
    ///     received_at_ms: 10,
    ///     sequence: 1,
    ///     source: Source::Demo,
    /// };
    /// assert_eq!(
    ///     owner.ingest_ignition(sample, 9),
    ///     Err(SampleError::Future),
    ///     "before capture"
    /// );
    /// assert_eq!(owner.ingest_ignition(sample, 10), Ok(()), "admit once");
    /// assert_eq!(
    ///     owner.ingest_ignition(sample, 10),
    ///     Err(SampleError::OutOfOrder),
    ///     "duplicate"
    /// );
    /// ```
    #[inline]
    pub fn ingest_ignition(
        &mut self,
        sample: IgnitionSample,
        now_ms: u64,
    ) -> Result<(), SampleError> {
        self.state.ignition.check_sample(sample, self.state.mode, now_ms)?;
        let next = self.state.next_sequence();
        self.state
            .prepare_ignition(now_ms, Some((sample.cylinder, sample.received_at_ms)));
        let valid = self.state.ignition.accept(sample);
        self.state.sequence = next;
        self.state.last_ms = self.state.last_ms.max(now_ms);
        self.state.publish_change();
        self.state.update_alarms(
            self.configuration.as_ref().map(ConfigurationHandle::configuration),
            now_ms,
        );
        if valid { Ok(()) } else { Err(SampleError::InvalidValue) }
    }

    /// Admits four independent signed-degree Demo `values` in cylinder-number
    /// order at `captured_ms` milliseconds. Returns whether any entry changed;
    /// Vehicle, invalid numeric entries and duplicate/regressed times are ignored.
    /// Preflights the outer counter and every accepted cylinder counter before
    /// any mutation. One accepted batch consumes one measurement identity.
    ///
    /// # Panics
    /// An exhausted outer or admitted cylinder identity stops the whole batch.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::ignition::Cylinder;
    /// let mut owner = AcquisitionOwner::demo();
    /// assert!(
    ///     owner.ingest_ignition_demo([-2.5, f32::NAN, 0.0, 0.0], 10),
    ///     "partial batch"
    /// );
    /// assert_eq!(
    ///     owner.snapshot().ignition().sequence(Cylinder::Two),
    ///     0,
    ///     "bad lane unchanged"
    /// );
    /// assert!(
    ///     !owner.ingest_ignition_demo([-2.5, f32::NAN, 0.0, 0.0], 10),
    ///     "repeat"
    /// );
    /// ```
    #[inline]
    pub fn ingest_ignition_demo(
        &mut self,
        values: [f32; 4],
        captured_ms: u64,
    ) -> bool {
        if self.state.mode != DataMode::Demo {
            return false;
        }
        let mut accepted = 0_u8;
        for (cylinder, degrees) in Cylinder::ALL.into_iter().zip(values) {
            if valid_degrees(degrees)
                && self
                    .state
                    .ignition
                    .received_at_ms(cylinder)
                    .is_none_or(|at| captured_ms > at)
                && captured_ms >= self.state.ignition.status_at_ms(cylinder)
            {
                assert_ne!(
                    self.state.ignition.sequence(cylinder),
                    u64::MAX,
                    "cylinder sequence exhausted"
                );
                accepted |= 1 << cylinder.index();
            }
        }
        if accepted == 0 {
            return false;
        }
        let next = self.state.next_sequence();
        self.state.prepare_ignition(captured_ms, None);
        for (cylinder, degrees) in Cylinder::ALL.into_iter().zip(values) {
            if accepted & (1 << cylinder.index()) != 0 {
                let valid = self.state.ignition.accept(IgnitionSample {
                    cylinder,
                    degrees,
                    received_at_ms: captured_ms,
                    sequence: self.state.ignition.sequence(cylinder).strict_add(1),
                    source: Source::Demo,
                });
                debug_assert!(valid, "the admitted mask contains only checked degrees");
            }
        }
        self.state.sequence = next;
        self.state.last_ms = self.state.last_ms.max(captured_ms);
        self.state.publish_change();
        self.state.update_alarms(
            self.configuration.as_ref().map(ConfigurationHandle::configuration),
            captured_ms,
        );
        true
    }

    /// Marks `cylinder` with unavailable `quality` at non-regressed monotonic
    /// `at_ms`, preserving hidden last-good data and source. Returns false for
    /// Valid/Stale or duplicate/older faults. Never creates a valid value or scalar warning.
    ///
    /// # Panics
    /// Publishing a new fault with an exhausted measurement counter stops before mutation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::ignition::Cylinder;
    /// use dashboard_core::samples::Quality;
    /// let mut owner = AcquisitionOwner::demo();
    /// assert!(
    ///     owner.mark_ignition_fault(Cylinder::Two, Quality::TransportError, 10),
    ///     "publish"
    /// );
    /// assert!(
    ///     !owner.mark_ignition_fault(Cylinder::Two, Quality::TransportError, 10),
    ///     "duplicate"
    /// );
    /// ```
    #[inline]
    pub fn mark_ignition_fault(
        &mut self,
        cylinder: Cylinder,
        quality: Quality,
        at_ms: u64,
    ) -> bool {
        if !self.state.ignition.accepts_fault(cylinder, quality, at_ms) {
            return false;
        }
        let next = self.state.next_sequence();
        self.state.ignition.fault(cylinder, quality, at_ms);
        self.state.sequence = next;
        self.state.last_ms = self.state.last_ms.max(at_ms);
        self.state.publish_change();
        self.state.update_alarms(
            self.configuration.as_ref().map(ConfigurationHandle::configuration),
            at_ms,
        );
        true
    }

    /// Admits typed `sample` at monotonic `now_ms` milliseconds without operating
    /// context. Returns success or sample error. Future/source/order rejection
    /// preserves state; invalid numeric input publishes `InvalidPayload` and clears
    /// graph/holds while retaining last-good statistics.
    ///
    /// # Errors
    /// Future, source and ordering errors preserve state. Invalid numbers
    /// publish a fault and retain the last good statistics.
    ///
    /// # Panics
    /// An exhausted measurement counter stops admission before mutation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::samples::{Quantity, Sample, SampleError, Source};
    /// let mut owner = AcquisitionOwner::new();
    /// let sample = Sample {
    ///     value: Quantity::CoolantC(95.0),
    ///     received_at_ms: 20,
    ///     sequence: 1,
    ///     source: Source::Obd { ecu: 0x7E8, pid: 5 },
    /// };
    /// assert_eq!(
    ///     owner.ingest_sample(sample, 19),
    ///     Err(SampleError::Future),
    ///     "clock"
    /// );
    /// assert_eq!(owner.ingest_sample(sample, 20), Ok(()), "fresh coolant");
    /// ```
    #[inline]
    pub fn ingest_sample(
        &mut self,
        sample: Sample,
        now_ms: u64,
    ) -> Result<(), SampleError> {
        self.state.ingest_sample(
            self.configuration.as_ref().map(ConfigurationHandle::configuration),
            sample,
            now_ms,
        )
    }

    /// Context must come from verified operating signals, with matching source and time.
    /// Admits `sample` with optional `context` at monotonic `now_ms` milliseconds.
    /// Returns the same admission/error semantics as [`Self::ingest_sample`]; context
    /// qualification belongs to the rule engine and is not inferred from the value.
    ///
    /// # Errors
    /// Future, source and ordering errors preserve state. Invalid numbers
    /// publish a fault and retain the last good statistics.
    ///
    /// # Panics
    /// An exhausted measurement counter stops admission before mutation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::{AcquisitionOwner, SensorId};
    /// use dashboard_core::samples::{Quality, Quantity, Sample, SampleError, Source};
    /// let mut owner = AcquisitionOwner::demo();
    /// let sample = Sample {
    ///     value: Quantity::Lambda(f32::NAN),
    ///     received_at_ms: 1,
    ///     sequence: 1,
    ///     source: Source::Demo,
    /// };
    /// assert_eq!(
    ///     owner.ingest_contextual(sample, None, 1),
    ///     Err(SampleError::InvalidValue),
    ///     "nonfinite"
    /// );
    /// assert_eq!(
    ///     owner.snapshot().quality(SensorId::Lambda, 1),
    ///     Quality::InvalidPayload,
    ///     "fault visible"
    /// );
    /// ```
    #[inline]
    pub fn ingest_contextual(
        &mut self,
        sample: Sample,
        context: Option<Context>,
        now_ms: u64,
    ) -> Result<(), SampleError> {
        self.state.ingest_contextual(
            self.configuration.as_ref().map(ConfigurationHandle::configuration),
            sample,
            context,
            now_ms,
        )
    }

    /// In Demo mode, ingests canonical `values` in sensor order at `captured_ms`
    /// milliseconds; returns whether any valid newer entry was accepted. Vehicle
    /// mode rejects batches. Invalid entries are ignored, unlike typed invalid-value
    /// fault publication.
    ///
    /// # Panics
    /// A Demo batch requires an available outer identity and one available
    /// sequence per channel, including channels that will reject the value.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// let mut owner = AcquisitionOwner::demo();
    /// assert!(!owner.ingest_batch([f32::NAN; 8], 0), "all malformed");
    /// assert!(owner.ingest_batch([1.0; 8], 0), "fresh batch");
    /// assert_eq!(
    ///     owner.snapshot().sequence(),
    ///     1,
    ///     "one measurement identity for the batch"
    /// );
    /// ```
    #[inline]
    pub fn ingest_batch(
        &mut self,
        values: [f32; SENSOR_COUNT],
        captured_ms: u64,
    ) -> bool {
        self.state.ingest_batch(
            self.configuration.as_ref().map(ConfigurationHandle::configuration),
            values,
            captured_ms,
        )
    }

    /// Return the outer sample counter without copying the sensor histories.
    /// Fault publication advances it once, while an ignored fault leaves it alone.
    ///
    /// Time zero is valid. An oil transport fault advances the owner once, and its duplicate does nothing.
    /// See [`sample_fault_and_reset_keep_independent_identities`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    pub(crate) const fn sample_sequence(&self) -> u64 { self.state.sequence }

    /// Marks `sensor` with fault `quality` at monotonic `at_ms` milliseconds,
    /// preserving last-good statistics but clearing history/holds/context. Returns
    /// false for Valid/Stale, regressed or duplicate statuses.
    ///
    /// # Panics
    /// Publishing a new fault with an exhausted measurement counter stops before mutation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::{AcquisitionOwner, SensorId};
    /// use dashboard_core::samples::Quality;
    /// let mut owner = AcquisitionOwner::new();
    /// assert!(
    ///     !owner.mark_fault(SensorId::Oil, Quality::Valid, 1),
    ///     "a fault cannot supply data"
    /// );
    /// assert!(
    ///     owner.mark_fault(SensorId::Oil, Quality::TransportError, 1),
    ///     "publish transport loss"
    /// );
    /// ```
    #[inline]
    pub fn mark_fault(
        &mut self,
        sensor: SensorId,
        quality: Quality,
        at_ms: u64,
    ) -> bool {
        self.state.mark_fault(
            self.configuration.as_ref().map(ConfigurationHandle::configuration),
            sensor,
            quality,
            at_ms,
        )
    }

    /// Advance freshness and invalidate expired dwell without inventing measurements.
    /// Uses monotonic `now_ms` milliseconds; clock reversal clears held peaks and
    /// graph continuity and makes policy data unavailable rather than rewinding dwell.
    /// Existing valid cylinder observations become sticky `InvalidPayload` until a new
    /// sample is accepted.
    ///
    /// # Panics
    /// Reversing time with valid cylinder data and an exhausted measurement counter stops before invalidation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::ignition::Cylinder;
    /// use dashboard_core::samples::Quality;
    /// let mut owner = AcquisitionOwner::demo();
    /// assert!(owner.ingest_ignition_demo([-1.0; 4], 20), "seed");
    /// owner.tick(19);
    /// assert_eq!(
    ///     owner.snapshot().ignition().quality_at(Cylinder::One, 20),
    ///     Quality::InvalidPayload,
    ///     "reversal remains visible"
    /// );
    /// ```
    #[inline]
    pub fn tick(
        &mut self,
        now_ms: u64,
    ) {
        self.state.tick(
            self.configuration.as_ref().map(ConfigurationHandle::configuration),
            now_ms,
        );
    }

    /// Call after admitting all iteration inputs, then tick timed expiries and publish.
    /// Applies fenced `command` at monotonic `now_ms` milliseconds after updating
    /// alarm qualification; returns accepted/rejected rule masks. Legacy owners
    /// reject every command; configured commands require current run/event identity.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::warning_state::{CommandResult, WarningCommand};
    /// let mut owner = AcquisitionOwner::new();
    /// let ack = WarningCommand {
    ///     request_id: 1,
    ///     run_id: 1,
    ///     observed_event_serial: 1,
    ///     rules: 1,
    /// };
    /// assert_eq!(
    ///     owner.apply_warning_command(ack, 10),
    ///     CommandResult::rejected(ack),
    ///     "legacy owner"
    /// );
    /// ```
    #[inline]
    pub fn apply_warning_command(
        &mut self,
        command: WarningCommand,
        now_ms: u64,
    ) -> CommandResult {
        let config = self.configuration.as_ref().map(ConfigurationHandle::configuration);
        self.state.update_alarms(config, now_ms);
        let run = self.state.origin.map(NonZeroU64::from).map(NonZeroU64::get);
        let (result, changed) = match (self.state.alarms.configured_mut(), config) {
            (Some(engine), Some(policy)) => {
                let before = engine.snapshot();
                let result = engine.apply_command(policy, command, run, now_ms);
                (result, before != engine.snapshot())
            }
            _ => (CommandResult::rejected(command), false),
        };
        if changed {
            self.state.publish_change();
        }
        result
    }

    /// Applies newer reset `generation` and returns true, clearing derived
    /// statistics/holds while retaining current values and alarm episodes. Returns
    /// false for zero/duplicate/older requests; acknowledgment appears in snapshots.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// let mut owner = AcquisitionOwner::demo();
    /// assert!(owner.reset_statistics(7), "new generation");
    /// assert!(!owner.reset_statistics(7), "already applied");
    /// assert_eq!(
    ///     owner.snapshot().reset_generation(),
    ///     7,
    ///     "published acknowledgment"
    /// );
    /// ```
    #[inline]
    pub fn reset_statistics(
        &mut self,
        generation: u64,
    ) -> bool {
        self.state.reset_statistics(generation)
    }

    /// Returns current bounded exhaustion causes without issuing IDs or mutating state.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::cache_diagnostics::CacheExhaustionStatus;
    /// let start = AcquisitionOwner::new();
    /// assert_eq!(
    ///     start.cache_exhaustion_status(),
    ///     CacheExhaustionStatus::EMPTY,
    ///     "tracked owner"
    /// );
    /// ```
    #[inline]
    #[must_use = "report exhausted identity domains without retrying"]
    pub fn cache_exhaustion_status(&self) -> CacheExhaustionStatus {
        self.state.cache_exhaustion_status(self.configuration())
    }

    /// Returns the current snapshot identity without copying the measurements.
    /// Compare only within the same producer step. A missing origin or exhausted
    /// revision returns `None` and requires sending the snapshot.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// let owner = AcquisitionOwner::new();
    /// assert_eq!(
    ///     owner.publication_identity(),
    ///     owner.snapshot().publication_identity(),
    ///     "same producer and exhaustion state"
    /// );
    /// ```
    #[inline]
    #[must_use = "compare complete proofs only while the producer remains unchanged"]
    pub fn publication_identity(&self) -> Option<PublicationIdentity> {
        PublicationIdentity::from_parts(
            self.state.origin,
            self.state.publication,
            self.cache_exhaustion_status(),
        )
    }

    #[inline(never)]
    /// Returns a coherent presentation copy; caller ticks timed state before
    /// publication and readers still qualify freshness against their current clock.
    ///
    /// # Panics
    /// A corrupt nonfinite statistic stops publication. Typed and Demo admissions
    /// reject nonfinite readings before inserting them into statistics.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// let mut owner = AcquisitionOwner::demo();
    /// let held = owner.snapshot();
    /// assert!(owner.ingest_batch([1.0; 8], 0), "seed");
    /// assert_eq!(
    ///     (held.sequence(), owner.snapshot().sequence()),
    ///     (0, 1),
    ///     "copies stay frozen"
    /// );
    /// ```
    #[must_use = "publish the coherent snapshot to the reader"]
    pub fn snapshot(&self) -> DashboardSnapshot { self.state.snapshot(self.configuration()) }
}

/// Legacy highlight policy: temperature maxima, voltage range, none for boost/lambda.
const PEAK_MODES: [PeakMode; SENSOR_COUNT] = [
    PeakMode::None,
    PeakMode::Maximum,
    PeakMode::Maximum,
    PeakMode::Maximum,
    PeakMode::Maximum,
    PeakMode::Maximum,
    PeakMode::Range,
    PeakMode::None,
];

#[cfg(test)]
/// Return the literal or formatted text for caught panic `payload`. Other
/// payload types have no message and cannot satisfy an exact panic check.
///
/// At the terminal sequence, reversing the clock fails before cylinder status is mutated.
/// See [`all_cylinder_mutations_preflight_outer_sequence`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
fn panic_message(payload: &dyn Any) -> Option<&str> {
    extern crate alloc;
    use alloc::string::String;
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
}

#[cfg(test)]
/// Construction, identity exhaustion and retained-render correctness regressions.
mod cache_tests {
    extern crate alloc;
    extern crate std;
    use core::ptr;

    #[cfg(not(feature = "alloc"))]
    use self::alloc::boxed::Box;
    use self::alloc::format;
    use self::alloc::string::String;
    use self::std::panic::catch_unwind;
    use super::*;
    use crate::ble::session::fixture_checks::{Checked as _, check, check_eq};
    use crate::ble::session::fixture_rejections::Rejected as _;
    use crate::cache_diagnostics::CacheExhaustionSeen;
    use crate::colors::BLACK;
    use crate::display::{FrameBuffer, St7789Renderer};
    use crate::instrument_panel::{DashboardCache, DashboardScene};
    use crate::redraw::FpsMode;
    use crate::vehicle_status::VehicleStatus;

    /// Return success if replay edits invalidate only the copy's transport proof.
    ///
    /// # Errors
    /// Reports an untracked owner, stale suppression of an edited copy, or
    /// unexpected changes to the original sample, warning run or sequence.
    #[test]
    fn offline_edits_retire_only_the_copied_transport_revision() -> Result<(), String> {
        let mut owner = AcquisitionOwner::demo();
        check!(owner.ingest_batch([70.0; SENSOR_COUNT], 0));
        let published = owner.snapshot();
        let identity = published.publication_identity().checked()?;
        let mut reader = published;
        check!(!reader.accept(published));
        let mut edited = published;
        edited.metadata_mut().fill(SampleMeta::UNKNOWN);
        check_eq!(edited.publication_identity(), None);
        check!(reader.accept(edited));
        check_eq!(reader.quality(SensorId::Water, 0), Quality::Unknown);
        check_eq!(reader.warning_run_id(), published.warning_run_id());
        check_eq!(reader.sequence(), published.sequence());
        check!(reader.accept(published));
        check_eq!(reader.value_at(SensorId::Water, 0), Some(70.0));
        check_eq!(owner.snapshot().publication_identity(), Some(identity));
        reader.sensors_mut().fill(SensorSnapshot::EMPTY);
        check_eq!(reader.publication_identity(), None);
        check!(reader.accept(published));
        reader.set_mode(DataMode::Vehicle);
        check_eq!(reader.publication_identity(), None);
        check_eq!(reader.value_at(SensorId::Water, 0), None);
        check_eq!(owner.snapshot().mode(), DataMode::Demo);
        Ok(())
    }

    /// Compare the shared bank to the standalone policy through activation,
    /// time reversal, replay, clear dwell and expiry.
    ///
    /// Both public alert surfaces stay disjoint even when all seven demo alarms fire.
    ///
    /// # Errors
    /// Return a failure for a rejected synthetic rule or a mismatch in channel, timing or command state.
    #[test]
    fn channel_replay_preserves_dwell_expiry_and_isolates_widget_commands() -> Result<(), String> {
        use crate::alarms::{AlarmEngine, demo_contexts, demo_rules};

        check!(size_of::<Alarms>() <= 4376, "inline alarm allocation grew");
        let mut reference = AlarmEngine::new(demo_rules()).checked()?;
        let mut owner = AcquisitionModel::demo();
        check_eq!(owner.snapshot().alerts, reference.snapshot());
        check_eq!(AcquisitionModel::new().snapshot().alerts, Alerts::DISABLED);
        let hot = [1.0, 135.0, 115.0, 125.0, 65.0, 1100.0, 11.0, 1.25];
        let cool = [1.0, 100.0, 90.0, 85.0, 30.0, 800.0, 13.0, 1.0];
        for (at, values, oil_status) in [
            (0, Some(hot), Status::Pending),
            (500, Some(hot), Status::Pending),
            (1000, Some(hot), Status::Active),
            (1000, None, Status::Active),
            (999, None, Status::Unavailable),
            (1000, None, Status::Unavailable),
            (1100, Some(hot), Status::Pending),
            (1600, Some(hot), Status::Pending),
            (2100, Some(hot), Status::Active),
            (2200, Some(cool), Status::Active),
            (2700, Some(cool), Status::Normal),
            (100_000, None, Status::Unavailable),
        ] {
            if let Some(batch) = values {
                check!(owner.ingest_batch(batch, at), "admit demo batch at {at} ms");
            } else {
                owner.tick(at);
            }
            let snapshot = owner.snapshot();
            let expected = reference.update(&snapshot, &demo_contexts(&snapshot), at);
            check_eq!(snapshot.alerts, expected, "channel publication at {at} ms");
            check_eq!(snapshot.alerts.status(SensorId::Oil), oil_status, "oil at {at} ms");
            check_eq!(snapshot.rule_alerts, RuleAlerts::DISABLED);
            if at == 2100 {
                for sensor in SensorId::ALL {
                    check_eq!(snapshot.alerts.active(sensor), sensor != SensorId::Boost, "{sensor:?}");
                }
            }
        }
        let command = WarningCommand {
            request_id: 1,
            run_id: 1,
            observed_event_serial: 1,
            rules: u64::MAX,
        };
        check_eq!(
            owner.apply_warning_command(command, 100_000),
            CommandResult::rejected(command)
        );
        Ok(())
    }

    /// Check agreement between construction flags, retained handles and new run identities.
    ///
    /// # Errors
    /// Return a failure for invalid defaults, an accepted mismatch or a changed configuration binding.
    #[test]
    fn fixed_construction_variant_matches_only_its_bound_configuration() -> Result<(), String> {
        let config = dashboard_config::validate(dashboard_config::default_config()).checked()?;
        for configured in [false, true] {
            let result = catch_unwind(|| {
                if configured {
                    AcquisitionModel::session_base::<true>(None)
                } else {
                    AcquisitionModel::session_base::<false>(Some(&config))
                }
            });
            let cause = result.rejected()?;
            check_eq!(
                panic_message(&*cause),
                Some("construction variant matches bound configuration")
            );
        }
        let mut legacy = AcquisitionModel::session_base::<false>(None);
        let mut configured = AcquisitionModel::session_base::<true>(Some(&config));
        check!(legacy.state.origin.is_none() && configured.state.origin.is_none());
        check!(legacy.state.alarms.configured().is_none());
        check!(configured.state.alarms.configured().is_some());
        legacy.initialize_for_session(0x7E8);
        configured.initialize_for_session(0x7E8);
        check!(legacy.state.origin.is_some() && configured.state.origin.is_some());
        check!(legacy.configuration().is_none());
        check!(ptr::eq(configured.configuration().checked()?, ptr::from_ref(&config)));
        check_eq!(legacy.state.mode, DataMode::Vehicle);
        check_eq!(configured.state.mode, DataMode::Vehicle);
        Ok(())
    }

    /// Compare initial sources, history periods and quality across constructors.
    ///
    /// # Errors
    /// Return a failure for missing widgets, invalid policy, nonempty statistics or mismatched source slots.
    #[test]
    fn constructor_initial_fields_preserve_history_policy_and_empty_runtime_state() -> Result<(), String> {
        let mut raw = dashboard_config::default_config();
        *SensorId::Lambda.lane_mut(&mut raw.history_seconds) = 10;
        raw.widgets.first_mut().checked()?.warning.enabled = true;
        raw.widgets.first_mut().checked()?.warning.applicability = dashboard_config::Applicability::DemoOnly;
        let config = dashboard_config::validate(raw).checked()?;
        let configured = AcquisitionModel::configured(&config, 0x7E8);
        let demo = AcquisitionModel::demo_configured(&config);
        let legacy = AcquisitionModel::new();
        for owner in [&configured, &demo, &legacy] {
            let state = &owner.state;
            check_eq!(state.metadata, [SampleMeta::UNKNOWN; 8]);
            check_eq!(
                (state.sequence, state.reset_generation, state.publication, state.last_ms),
                (0, 0, 1, 0)
            );
            check!(state.contexts.iter().all(Option::is_none));
            check!(state.origin.is_some());
            for id in SensorId::ALL {
                let sensor = id.lane(&state.sensors);
                let changed = owner.configuration.is_some() && id == SensorId::Lambda;
                check_eq!(sensor.graph_revision(), Some(u32::from(changed)));
                check_eq!(
                    sensor.snapshot().history().duration_seconds(),
                    if changed { 10 } else { 120 }
                );
            }
        }
        check_eq!(legacy.state.freshness, DEFAULT_FRESHNESS);
        check_eq!(legacy.state.expected_sources, [None; 8]);
        check_eq!(configured.state.mode, DataMode::Vehicle);
        check_eq!(demo.state.mode, DataMode::Demo);
        check_eq!(
            configured.state.freshness,
            config.config().sources.map(|source| source.freshness_ms)
        );
        check_eq!(demo.state.expected_sources, [Some(Source::Demo); 8]);
        check_eq!(
            configured.state.expected_sources,
            [
                None,
                Some(Source::Obd { ecu: 0x7E8, pid: 0x5C }),
                Some(Source::Obd { ecu: 0x7E8, pid: 0x05 }),
                None,
                Some(Source::Obd { ecu: 0x7E8, pid: 0x0F }),
                None,
                Some(Source::Obd { ecu: 0x7E8, pid: 0x42 }),
                None
            ]
        );
        let rule = RuleIndex::new(0).checked()?;
        let vehicle_rules = configured.state.alarms.configured().checked()?;
        let demo_rules = demo.state.alarms.configured().checked()?;
        check!(!vehicle_rules.enabled());
        check!(demo_rules.enabled());
        check_eq!(vehicle_rules.snapshot().channel(rule), Some(SensorId::Boost));
        check_eq!(demo_rules.snapshot().channel(rule), Some(SensorId::Boost));
        check_eq!(configured.snapshot().warning_command_result(), CommandResult::EMPTY);
        check_eq!(demo.snapshot().warning_event_serial(), 0);
        Ok(())
    }

    /// Verify that publication overflow disables deduplication while samples,
    /// ticks and reset acknowledgments continue.
    ///
    /// # Panics
    /// If a publication remains tracked after overflow or misses a display update.
    #[test]
    fn publication_exhaustion_disables_deduplication_without_freezing_state() {
        let mut model = AcquisitionModel::demo();
        assert!(model.ingest_batch([1.0; 8], 0), "seed the raw measurement");
        model.tick(2_000);
        model.state.publication = u64::MAX - 1;
        model.state.publish_change();
        let mut displayed = model.snapshot();
        assert_eq!(displayed.publication_revision(), Some(u64::MAX));
        assert_eq!(model.publication_identity(), displayed.publication_identity());
        model.tick(6_000);
        let exhausted = model.snapshot();
        assert_eq!(exhausted.publication_revision(), None);
        assert_eq!(exhausted.publication_identity(), None);
        assert_eq!(model.publication_identity(), None);
        assert_eq!(exhausted.sequence, displayed.sequence);
        assert!(displayed.accept(exhausted));
        assert!(displayed.accept(exhausted)); // Explicit conservative fallback.
        assert!(model.ingest_batch([2.0; 8], 6_001), "samples survive exhaustion");
        assert!(displayed.accept(model.snapshot()));
        assert_eq!(displayed.sensors[1].maximum(), Some(2.0));
        assert!(model.reset_statistics(1), "reset still advances");
        assert!(displayed.accept(model.snapshot()));
        assert_eq!(displayed.reset_generation, 1);
        assert_eq!(displayed.publication_identity(), None);
    }

    #[cfg(all(feature = "alloc", target_has_atomic = "ptr"))]
    /// Confirm two handles share one document until the caller replaces its copy.
    ///
    /// # Errors
    /// Return a fixture failure on invalid documents, changed policy or lost ownership.
    #[test]
    fn shared_policy_cannot_be_replaced_through_a_clone() -> Result<(), String> {
        use dashboard_config::{default_config, validate};

        let mut policy = Arc::new(validate(default_config()).checked()?);
        let owner = AcquisitionOwner::demo_configured(Arc::clone(&policy));
        check!(ptr::eq(owner.configuration().checked()?, Arc::as_ptr(&policy)));
        check!(Arc::get_mut(&mut policy).is_none());
        let original = policy.config().reduced_motion;
        let mut replacement = default_config();
        replacement.reduced_motion = !original;
        *Arc::make_mut(&mut policy) = validate(replacement).checked()?;
        check_eq!(owner.configuration().checked()?.config().reduced_motion, original);
        check_eq!(policy.config().reduced_motion, !original);
        check!(!ptr::eq(owner.configuration().checked()?, Arc::as_ptr(&policy)));
        Ok(())
    }

    #[cfg(feature = "alloc")]
    /// Verify that exhausted borrowed and owned models retain their distinct
    /// immutable policies and coherent samples.
    ///
    /// # Errors
    /// Return a failure for fixture errors or any mismatch in run identity, alerts or raw values.
    #[test]
    fn exhausted_origins_preserve_owned_and_borrowed_policy_binding() -> Result<(), String> {
        use dashboard_config::{default_config, validate};
        let mut raw = default_config();
        raw.widgets.first_mut().checked()?.warning.enabled = true;
        raw.widgets.first_mut().checked()?.warning.trigger = 1.5;
        raw.widgets.first_mut().checked()?.warning.clear = 1.0;
        raw.widgets.first_mut().checked()?.warning.on_ms = 500;
        let original = validate(raw.clone()).checked()?;
        let mut borrowed = AcquisitionModel::demo_configured(&original);
        let mut owned = AcquisitionOwner::demo_configured(Box::new(original.clone()));
        raw.widgets.first_mut().checked()?.warning.trigger = 3.0;
        raw.widgets.first_mut().checked()?.warning.clear = 2.5;
        let mut replacement = AcquisitionOwner::demo_configured(Box::new(validate(raw).checked()?));
        let exhausted = OriginIssuer::new(u32::MAX);
        borrowed.state.origin = exhausted.issue().ok();
        owned.state.origin = exhausted.issue().ok();
        replacement.state.origin = exhausted.issue().ok();
        let rule = RuleIndex::new(0).checked()?;
        for (at, expected) in [(0, Status::Pending), (250, Status::Pending), (500, Status::Active)] {
            let values = [2.0, 90.0, 95.0, 80.0, 30.0, 700.0, 13.8, 1.0];
            check!(borrowed.ingest_batch(values, at), "borrowed admission at {at}");
            check!(owned.ingest_batch(values, at), "boxed admission at {at}");
            check!(replacement.ingest_batch(values, at), "replacement admission at {at}");
            check_eq!(owned.snapshot(), borrowed.snapshot());
            check_eq!(owned.snapshot().rule_status_at(rule, at), expected);
            check_eq!(replacement.snapshot().rule_status_at(rule, at), Status::Normal);
            check!(
                owned
                    .snapshot()
                    .sensors
                    .iter()
                    .all(|sensor| sensor.graph_cache_identity().is_none())
            );
        }
        check_eq!(
            owned.cache_exhaustion_status(),
            CacheExhaustionStatus::from_cause(CacheExhaustionCause::AcquisitionIssuer)
        );
        check_eq!(exhausted.issue(), Err(()));
        Ok(())
    }

    /// Exercise admitted time zero and a late delivery without advancing a faulted lane.
    ///
    /// # Errors
    /// Return the missing value, wrong lifetime, changed clock or unexpected sample count.
    #[test]
    fn sample_fault_and_reset_keep_independent_identities() -> Result<(), String> {
        use crate::samples::Quantity;
        let mut owner = AcquisitionModel::demo();
        let initial = Sample {
            value: Quantity::EngineOilC(80.0),
            received_at_ms: 0,
            sequence: 1,
            source: Source::Demo,
        };
        check_eq!(owner.ingest_sample(initial, 0), Ok(()));
        let retained = owner.snapshot();
        check_eq!(
            retained.freshness_caps(),
            &SensorId::ALL.map(|id| id.channel().freshness_cap())
        );
        check_eq!(retained.sensor(SensorId::Oil).history().count(), 1);
        check_eq!(owner.sample_sequence(), 1);
        check!(owner.mark_fault(SensorId::Oil, Quality::TransportError, 10));
        check!(!owner.mark_fault(SensorId::Oil, Quality::TransportError, 10));
        check_eq!(owner.sample_sequence(), 2);
        let late = Sample {
            received_at_ms: 9,
            sequence: 2,
            ..initial
        };
        check_eq!(owner.ingest_contextual(late, None, 11), Err(SampleError::OutOfOrder));
        check_eq!(owner.snapshot().quality(SensorId::Oil, 11), Quality::TransportError);
        check_eq!(owner.snapshot().sensor(SensorId::Oil).history().bounds(), None);
        check_eq!(
            owner.ingest_contextual(
                Sample {
                    received_at_ms: 11,
                    ..late
                },
                None,
                11
            ),
            Ok(())
        );
        check!(owner.reset_statistics(4));
        check!(!owner.reset_statistics(3));
        check_eq!(owner.sample_sequence(), 3);
        let current = owner.snapshot();
        check_eq!(current.reset_generation, 4);
        check_eq!(current.value_at(SensorId::Oil, 11), Some(80.0));
        check_eq!(retained.reset_generation, 0);
        check_eq!(retained.value_at(SensorId::Oil, 0), Some(80.0));
        Ok(())
    }

    /// The last reset can complete even if the next request fails before mutation.
    ///
    /// # Errors
    /// Return a failure on identity reuse, an unexpected panic or a lost acknowledgment.
    #[test]
    fn reset_generation_exhaustion_preserves_last_receipt() -> Result<(), String> {
        use core::panic::AssertUnwindSafe;
        let mut resets = ResetRequests {
            requested: u64::MAX - 1,
            acknowledged: 0,
        };
        check_eq!(resets.request(), u64::MAX);
        let cause = catch_unwind(AssertUnwindSafe(|| resets.request())).rejected()?;
        check_eq!(panic_message(&*cause), Some("reset generation exhausted"));
        check!(resets.acknowledge(u64::MAX));
        check!(!resets.acknowledge(u64::MAX));
        Ok(())
    }

    /// A reserved zero issuer must fail closed without advancing into the live namespace.
    ///
    /// # Panics
    /// If the invalid state panics, issues an origin or advances.
    #[test]
    fn zero_origin_is_terminal() {
        let issuer = OriginIssuer::new(0);
        assert_eq!(issuer.issue(), Err(()));
        assert_eq!(issuer.issue(), Err(()));
        assert_eq!(issuer.0.load(Ordering::Relaxed), 0);
    }

    /// Verify that the final issued origin remains valid and exhaustion
    /// diagnostics remain set through resets and invalid data.
    ///
    /// # Panics
    /// If exhaustion is reported on the last success or is later forgotten.
    #[test]
    fn actual_origin_failure_is_sticky_and_last_success_has_no_diagnostic() {
        let issuer = OriginIssuer::new(u32::MAX - 1);
        let mut model = AcquisitionModel::demo();
        model.state.origin = issuer.issue().ok();
        assert!(model.state.origin.is_some());
        assert_eq!(model.snapshot().cache_exhaustion_status(), CacheExhaustionStatus::EMPTY);
        model.state.origin = issuer.issue().ok();
        assert_eq!(issuer.issue(), Err(()));
        let exhausted = CacheExhaustionStatus::from_cause(CacheExhaustionCause::AcquisitionIssuer);
        assert_eq!(model.publication_identity(), None);
        assert_eq!(model.snapshot().cache_exhaustion_status(), exhausted);
        assert!(model.reset_statistics(1), "first reset must be accepted");
        assert!(!model.ingest_batch([f32::NAN; 8], 0), "reject an all-invalid batch");
        assert_eq!(model.snapshot().cache_exhaustion_status(), exhausted);
        assert_eq!(
            DashboardSnapshot::EMPTY.cache_exhaustion_status(),
            CacheExhaustionStatus::EMPTY
        );
    }

    /// Verify that graph-proof exhaustion publishes diagnostics without a
    /// new sample and both retained framebuffers match full redraws.
    ///
    /// # Errors
    /// Return a failure for a missing diagnostic, suppressed update or partial redraw differing from the full frame.
    #[test]
    fn exhausted_revision_publishes_without_sample_and_never_freezes_either_buffer() -> Result<(), String> {
        let mut model = AcquisitionModel::demo();
        check!(model.ingest_batch([1.0, 90.0, 95.0, 80.0, 30.0, 750.0, 13.8, 1.0], 0));
        model.state.sensors[1].force_revision_for_test(u32::MAX - 1);
        model.state.sensors[1].reset_graph();
        let before = model.snapshot();
        check!(before.sensors[1].graph_cache_identity().is_some());
        check_eq!(before.cache_exhaustion_status(), CacheExhaustionStatus::EMPTY);
        model.state.sensors[1].reset_graph();
        let failed = model.snapshot();
        check_eq!(model.publication_identity(), failed.publication_identity());
        check_eq!(failed.sequence, before.sequence);
        check_eq!(failed.reset_generation, before.reset_generation);
        check!(
            failed.publication_identity() != before.publication_identity(),
            "graph exhaustion must change publication"
        );
        let mut accepted = before;
        let mut seen = CacheExhaustionSeen::new();
        check_eq!(seen.observe(failed.cache_exhaustion_status()).causes().count(), 1);
        check!(accepted.accept(failed));
        let mut cache = DashboardCache::new();
        let mut frames = [Box::new(FrameBuffer::new()), Box::new(FrameBuffer::new())];
        let mut full = Box::new(FrameBuffer::new());
        for step in 1_u8..5 {
            check!(model.ingest_batch(
                [1.0, 90.0 + f32::from(step) * 2.0, 95.0, 80.0, 30.0, 750.0, 13.8, 1.0],
                u64::from(step).strict_mul(2000),
            ));
            let snapshot = model.snapshot();
            check_eq!(snapshot.sensors[1].graph_cache_identity(), None);
            // Sink has already dropped the one report. Drawing is independent.
            check_eq!(seen.observe(snapshot.cache_exhaustion_status()).causes().count(), 0);
            let scene = DashboardScene {
                readings: None,
                layout: None,
                measurements: &snapshot,
                now_ms: u64::from(step).strict_mul(2000),
                status: VehicleStatus::Demo,
                blink_on: false,
                boost_psi: false,
                fps_mode: FpsMode::Off,
                fps_instant: 0.0,
                fps_average: 0.0,
                backgrounds: [BLACK; 8],
                overlay: None,
            };
            scene.draw_full(&mut St7789Renderer::new(&mut full));
            for (buffer, frame) in frames.iter_mut().enumerate() {
                let redraw = cache.draw(&mut St7789Renderer::new(frame), buffer, &scene);
                check!(redraw.cells & (1_u8 << 4) != 0, "redraw the untracked oil cell");
                check!(frame.as_ref() == full.as_ref());
            }
        }
        check!(model.reset_statistics(1), "keep the diagnostic through reset");
        check_eq!(
            model.snapshot().cache_exhaustion_status(),
            failed.cache_exhaustion_status()
        );
        model.state.sensors[5].force_revision_for_test(u32::MAX);
        model.state.sensors[5].reset_graph();
        check_eq!(
            seen.observe(model.snapshot().cache_exhaustion_status()).causes().next(),
            Some(CacheExhaustionCause::GraphRevision(dashboard_config::Channel::Egt))
        );
        Ok(())
    }
}

#[cfg(test)]
/// Warning-run exhaustion and borrowed/boxed command-path equivalence regressions.
mod warning_tests {
    extern crate alloc;
    use self::alloc::format;
    use self::alloc::string::String;
    use super::*;
    use crate::ble::session::fixture_checks::{Checked as _, check, check_eq};
    /// Returns one validated latched boost rule with 100 ms dwell and reachable
    /// acknowledgment.
    ///
    /// # Errors
    /// Report missing controls or widgets and any policy validation error.
    ///
    /// Boost above the configured limit remains visible when an exhausted run rejects acknowledgment.
    /// See [`exhausted_run_keeps_warning_visibility_and_rejects_commands`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    fn config() -> Result<ValidatedConfig, String> {
        let mut draft = dashboard_config::default_config();
        draft.widgets.truncate(1);
        let warning = &mut draft.widgets.first_mut().checked()?.warning;
        warning.enabled = true;
        warning.trigger = 2.;
        warning.clear = 1.;
        warning.on_ms = 100;
        warning.advanced.latch = true;
        draft.controls.screens[0].buttons[0].tap = dashboard_config::ControlAction::AcknowledgeWarnings;
        dashboard_config::validate(draft).checked()
    }
    /// Verify that an exhausted run retains warning visibility but rejects
    /// acknowledgment identity.
    ///
    /// # Errors
    /// Return a failure for rule setup failure, a missing episode or an acknowledged untracked warning.
    #[test]
    fn exhausted_run_keeps_warning_visibility_and_rejects_commands() -> Result<(), String> {
        let policy = config()?;
        let mut model = AcquisitionModel::demo_configured(&policy);
        model.state.origin = None;
        for at in [0, 100] {
            check!(model.ingest_batch([3., 90., 95., 80., 30., 700., 13.8, 1.], at));
        }
        check_eq!(model.snapshot().warning_run_id(), None);
        check_eq!(
            model
                .apply_warning_command(
                    WarningCommand {
                        request_id: 1,
                        run_id: 0,
                        observed_event_serial: 1,
                        rules: 1
                    },
                    100
                )
                .rejected,
            1
        );
        let eligibility = model.snapshot().warning_eligibility(RuleIndex::new(0).checked()?, 100);
        check!(eligibility.visible());
        check!(!eligibility.acknowledged);
        Ok(())
    }
    #[cfg(feature = "alloc")]
    /// Verify that borrowed and boxed owners apply equivalent run-adjusted
    /// commands and episode eligibility.
    ///
    /// # Errors
    /// Return a failure for a missing identity, a rejected eligible command or unequal acknowledgment results.
    #[test]
    fn owned_alias_uses_the_same_command_and_episode_implementation() -> Result<(), String> {
        let policy = config()?;
        let mut borrowed = AcquisitionModel::demo_configured(&policy);
        let mut owned = AcquisitionOwner::demo_configured(Box::new(config()?));
        for at in [0, 100] {
            let values = [3., 90., 95., 80., 30., 700., 13.8, 1.];
            check!(borrowed.ingest_batch(values, at), "borrowed admission at {at}");
            check!(owned.ingest_batch(values, at), "boxed admission at {at}");
        }
        let borrowed_snapshot = borrowed.snapshot();
        let owned_snapshot = owned.snapshot();
        let command = WarningCommand {
            request_id: 1,
            run_id: borrowed_snapshot.warning_run_id().checked()?,
            observed_event_serial: 1,
            rules: 1,
        };
        check_eq!(
            borrowed.apply_warning_command(command, 100),
            owned.apply_warning_command(
                WarningCommand {
                    run_id: owned_snapshot.warning_run_id().checked()?,
                    ..command
                },
                100
            )
        );
        let outcome = borrowed.snapshot().warning_command_result();
        check_eq!(
            (outcome.accepted, outcome.rejected),
            (1, 0),
            "both facades must accept the observed warning"
        );
        check_eq!(
            borrowed
                .snapshot()
                .warning_eligibility(RuleIndex::new(0).checked()?, 100),
            owned.snapshot().warning_eligibility(RuleIndex::new(0).checked()?, 100)
        );
        Ok(())
    }
}

#[cfg(test)]
/// Terminal raw-sequence guards at each cylinder mutation boundary.
mod ignition_sequence_tests {
    extern crate alloc;
    extern crate std;
    use core::panic::AssertUnwindSafe;

    use self::alloc::format;
    use self::alloc::string::String;
    use self::std::panic::catch_unwind;
    use super::*;
    use crate::ble::session::fixture_checks::{check, check_eq};
    use crate::ble::session::fixture_rejections::Rejected as _;

    /// Catches exhausted outer counters changing a cylinder, publication or clock
    /// watermark before the panic, including a reversed tick's sticky fault.
    ///
    /// # Errors
    /// Return a failure for the wrong panic cause or mutation of time, measurements or publication proof.
    #[test]
    fn all_cylinder_mutations_preflight_outer_sequence() -> Result<(), String> {
        for operation in 0_u8..4 {
            let mut owner = AcquisitionModel::demo();
            check!(owner.ingest_ignition_demo([-1.0; 4], 100), "seed all cylinders");
            owner.state.sequence = u64::MAX;
            let before = owner.snapshot();
            let before_time = owner.state.last_ms;
            // Return any normal outcome to the outer test. An assertion
            // inside catch_unwind could impersonate the expected panic.
            let result = catch_unwind(AssertUnwindSafe(|| {
                match operation {
                    0 => {
                        owner
                            .ingest_ignition(
                                IgnitionSample {
                                    cylinder: Cylinder::One,
                                    degrees: f32::NAN,
                                    received_at_ms: 101,
                                    sequence: 2,
                                    source: Source::Demo,
                                },
                                101,
                            )
                            .is_ok()
                    }
                    1 => owner.ingest_ignition_demo([-2.0; 4], 101),
                    2 => owner.mark_ignition_fault(Cylinder::Four, Quality::TransportError, 101),
                    _ => {
                        owner.tick(99);
                        owner.snapshot().sequence != before.sequence
                    }
                }
            }));
            let cause = result.rejected()?;
            let message = panic_message(&*cause);
            check_eq!(message, Some("measurement sequence exhausted"), "operation {operation}");
            check_eq!(owner.snapshot(), before);
            check_eq!(owner.snapshot().publication_identity(), before.publication_identity());
            check_eq!(owner.state.last_ms, before_time);
        }
        Ok(())
    }

    /// Catches using raw sequence as publication identity or dropping grouped
    /// changes after publication exhaustion; numeric acquisition must remain live.
    ///
    /// # Errors
    /// Return a failure for a lost sample or a repeated publication identity.
    #[test]
    fn exhausted_publication_identity_does_not_freeze_cylinders() -> Result<(), String> {
        let mut owner = AcquisitionModel::demo();
        owner.state.publication = u64::MAX;
        check!(owner.ingest_ignition_demo([0.0, -1.0, -2.0, -3.0], 0));
        let mut displayed = owner.snapshot();
        check_eq!(displayed.publication_identity(), None);
        check!(owner.ingest_ignition_demo([0.0, -1.0, -2.0, -4.0], 1));
        check!(displayed.accept(owner.snapshot()));
        check_eq!(
            displayed.ignition.value_at(Cylinder::Four, DataMode::Demo, 1),
            Some(-4.0)
        );
        Ok(())
    }
}

impl<C: ConfigurationHandle> fmt::Debug for AcquisitionOwner<C> {
    /// Report acquisition progress without formatting configuration or raw samples.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("AcquisitionOwner")
            .field("state_mode", &self.state.mode)
            .field("state_sequence", &self.state.sequence)
            .field("state_reset_generation", &self.state.reset_generation)
            .finish_non_exhaustive()
    }
}
