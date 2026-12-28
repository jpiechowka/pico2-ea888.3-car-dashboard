//! Source-scoped policies. No vehicle alarm is enabled without an explicit rule.
//! Dwell advances on new measurements, never on repeated display frames.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::acquisition::AcquisitionOwner;
//! use dashboard_core::alarms::{AlarmEngine, Status, demo_rules};
//! use dashboard_core::samples::SensorId;
//! let mut owner = AcquisitionOwner::demo();
//! let hot = [0.0, 90.0, 110.0, 80.0, 30.0, 700.0, 13.8, 1.0];
//! let bank = AlarmEngine::new(demo_rules());
//! let statuses = bank.map(|mut engine| {
//!     [0_u64, 500, 1000].map(|now| {
//!         assert!(owner.ingest_batch(hot, now), "new synthetic sample");
//!         engine
//!             .update(&owner.snapshot(), &[None; 8], now)
//!             .status(SensorId::Water)
//!     })
//! });
//! assert_eq!(
//!     statuses,
//!     Ok([Status::Pending, Status::Pending, Status::Active]),
//!     "one second of sustained heat"
//! );
//! ```
use core::fmt;

use crate::acquisition::DashboardSnapshot;
use crate::samples::{DataMode, SampleMeta, SensorId, Source};
use crate::warning_state::{CommandResult, WarningCommand};

/// Per-widget immutable policy binding, episode memory and acknowledgment fencing.
mod configured;
pub use configured::{RuleAlerts, RuleEngine, RuleIndex};

/// Shared storage for one immutable warning policy, owned by acquisition.
///
/// Configured owners use widget order. The legacy demo uses only the first eight raw lanes in sensor order.
/// Its channel publication never escapes as a configured warning.
pub(crate) struct RuleEngineState {
    /// Per-widget raw decisions and remembered episodes.
    states: [configured::EpisodeState; dashboard_config::MAX_WIDGETS],
    /// Coherent published raw status/masks and command result.
    alerts: RuleAlerts,
    /// Exact source binding per canonical channel, absent when unqualified/disabled.
    sources: [Option<Source>; 8],
    /// Configured/applicable rule mask; source/context may still be unavailable.
    enabled: u64,
    /// Greatest accepted raw-evaluation time in milliseconds.
    last_ms: u64,
    /// Newest admitted command, used for exact idempotence and stale rejection.
    last_command: WarningCommand,
    /// Result cached for an exact repeat of `last_command`.
    last_result: CommandResult,
}

/// Compact, already source/quality/time-checked view; no history copy for policy evaluation.
pub(crate) struct Inputs<'sample> {
    /// Source/sequence/capture metadata corresponding to each qualified value.
    pub metadata: &'sample [SampleMeta; 8],
    /// Already freshness/source/mode/timestamp-qualified canonical channel values.
    pub values: [Option<f32>; 8],
    /// Immutable per-channel freshness milliseconds, capped again for contextual rules.
    pub freshness: &'sample [u16; 8],
}

/// Canonical-unit hysteresis conditions, independently qualified by source/context.
///
/// # Examples
///
/// ```
/// use dashboard_core::alarms::{Limit, PolicyError, Rule};
/// use dashboard_core::samples::{SensorId, Source};
/// let band = Limit::OutsideWindow {
///     low_on: 11.0,
///     low_off: 12.0,
///     high_on: 15.0,
///     high_off: 14.0,
/// };
/// let accepted = Rule::new(
///     SensorId::Battery,
///     Source::Demo,
///     band,
///     500,
///     300,
///     "voltage fixture",
/// );
/// assert_eq!(
///     accepted.map(|rule| rule.reference()),
///     Ok("voltage fixture"),
///     "nested clear interval"
/// );
/// let inverted = Limit::High {
///     on: 90.0,
///     off: 95.0,
/// };
/// assert!(
///     matches!(
///         Rule::new(SensorId::Water, Source::Demo, inverted, 500, 300, "fixture"),
///         Err(PolicyError::Threshold)
///     ),
///     "clear above trigger"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Limit {
    /// Activate at/above on, clear at/below off; not permitted for raw lambda.
    High {
        /// Inclusive activation threshold; greater than off.
        on: f32,
        /// Inclusive clear threshold; less than on.
        off: f32,
    },
    /// Activate at/below on, clear at/above off; not permitted for raw lambda.
    Low {
        /// Inclusive activation threshold; less than off.
        on: f32,
        /// Inclusive clear threshold; greater than on.
        off: f32,
    },
    /// Activate at or beyond either outer edge. Clear between the inner edges, inclusive.
    OutsideWindow {
        /// Low activation edge, below `low_off`.
        low_on: f32,
        /// Low clear edge, no greater than `high_off`.
        low_off: f32,
        /// High activation edge, above `high_off`.
        high_on: f32,
        /// High clear edge, no less than `low_off`.
        high_off: f32,
    },
    /// Activate between the inner edges, inclusive. Clear at or beyond either outer edge.
    InsideWindow {
        /// Low activation edge, above `low_off` and no greater than `high_on`.
        low_on: f32,
        /// Low clear edge, below `low_on`.
        low_off: f32,
        /// High activation edge, below `high_off` and no less than `low_on`.
        high_on: f32,
        /// High clear edge, above `high_on`.
        high_off: f32,
    },
    /// Absolute lambda deviation from a qualified explicit target under load.
    LambdaDeviation {
        /// Inclusive deviation activation threshold, greater than off.
        on: f32,
        /// Inclusive nonnegative deviation clear threshold.
        off: f32,
        /// Inclusive required operating load percentage in 0..=100.
        min_load: f32,
    },
}
impl Limit {
    /// Return the inclusive trigger and clear decisions for qualified `value`.
    /// Lambda inputs are absolute deviations. Other inputs retain canonical units.
    ///
    /// Coolant triggers at 110 degrees and clears at 105 degrees in the synthetic rule.
    /// See [`hysteresis_and_dwell_require_new_samples_not_repeated_render_ticks`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/alarms.rs).
    const fn conditions(
        self,
        value: f32,
    ) -> (bool, bool) {
        match self {
            Self::High { on, off } | Self::LambdaDeviation { on, off, min_load: _ } => (value >= on, value <= off),
            Self::Low { on, off } => (value <= on, value >= off),
            Self::OutsideWindow {
                low_on,
                low_off,
                high_on,
                high_off,
            } => {
                (
                    value <= low_on || value >= high_on,
                    value >= low_off && value <= high_off,
                )
            }
            Self::InsideWindow {
                low_on,
                low_off,
                high_on,
                high_off,
            } => {
                (
                    value >= low_on && value <= high_on,
                    value <= low_off || value >= high_off,
                )
            }
        }
    }
}

/// Invalid rule construction/admission; no partially constructed engine is returned.
///
/// # Examples
///
/// ```
/// use dashboard_core::alarms::{Limit, PolicyError, Rule};
/// use dashboard_core::samples::{SensorId, Source};
/// let high = Limit::High {
///     on: 110.0,
///     off: 105.0,
/// };
/// assert!(
///     matches!(
///         Rule::new(SensorId::Water, Source::Demo, high, 0, 500, "fixture"),
///         Err(PolicyError::Dwell)
///     ),
///     "zero dwell rejected"
/// );
/// assert!(
///     matches!(
///         Rule::new(SensorId::Water, Source::Demo, high, 1, 1, " "),
///         Err(PolicyError::Evidence)
///     ),
///     "blank reference rejected"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolicyError {
    /// Nonfinite, inverted or channel-inappropriate hysteresis parameters.
    Threshold,
    /// Provenance cannot supply the rule's canonical channel/mode.
    Source,
    /// On/off dwell is zero or greater than 30,000 milliseconds.
    Dwell,
    /// Human-supplied evidence/reference text is empty after trimming.
    Evidence,
    /// A per-channel rule was inserted into another channel's array slot.
    Slot,
}

/// Validated source-scoped rule; a reference string does not itself prove ECU qualification.
///
/// # Examples
///
/// ```
/// use dashboard_core::alarms::{Limit, PolicyError, Rule};
/// use dashboard_core::samples::{SensorId, Source};
/// let high = Limit::High {
///     on: 110.0,
///     off: 105.0,
/// };
/// let rule = Rule::new(
///     SensorId::Water,
///     Source::Demo,
///     high,
///     500,
///     300,
///     "coolant fixture",
/// );
/// assert_eq!(
///     rule.map(|accepted| accepted.reference()),
///     Ok("coolant fixture"),
///     "retain the policy origin"
/// );
/// assert!(
///     matches!(
///         Rule::new(SensorId::Lambda, Source::Demo, high, 500, 300, "fixture"),
///         Err(PolicyError::Threshold)
///     ),
///     "raw lambda cannot use a high limit"
/// );
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Rule {
    /// Canonical channel evaluated by this rule.
    sensor: SensorId,
    /// Exact provenance required for every admitted measurement.
    source: Source,
    /// Canonical-unit activation/clear hysteresis.
    limit: Limit,
    /// Consecutive qualified-measurement activation dwell in milliseconds.
    on_ms: u64,
    /// Consecutive qualified-measurement clear dwell in milliseconds.
    off_ms: u64,
    /// Nonempty source/user-policy reference retained for inspection, not authenticated.
    reference: &'static str,
}
impl Rule {
    /// Returns whether lambda/ECU-voltage/EGT needs independently verified operating context.
    ///
    /// Voltage at 11.5 V cannot trigger without a running engine signal.
    /// See [`voltage_needs_running_and_egt_needs_measured_manifold_provenance`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/alarms.rs).
    const fn contextual(self) -> bool { matches!(self.sensor, SensorId::Lambda | SensorId::Battery | SensorId::Egt) }

    /// Returns a rule for `sensor` from exact `source` with `limit` hysteresis.
    ///
    /// Both activation `on_ms` and clearing `off_ms` require 1 to 30,000 milliseconds
    /// of qualifying measurements. The `reference` records the policy origin.
    ///
    /// # Errors
    ///
    /// Reject mismatched provenance, nonfinite or unordered thresholds, the wrong
    /// lambda policy, dwell outside the inclusive bounds or blank evidence.
    /// The reference itself does not qualify a vehicle threshold.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::alarms::{Limit, PolicyError, Rule};
    /// use dashboard_core::samples::{SensorId, Source};
    /// let high = Limit::High {
    ///     on: 110.0,
    ///     off: 105.0,
    /// };
    /// assert_eq!(
    ///     Rule::new(SensorId::Water, Source::Demo, high, 1, 30_000, "fixture")
    ///         .map(|rule| rule.reference()),
    ///     Ok("fixture"),
    ///     "inclusive dwell limits"
    /// );
    /// assert!(
    ///     matches!(
    ///         Rule::new(SensorId::Water, Source::Unknown, high, 1, 1, "fixture"),
    ///         Err(PolicyError::Source)
    ///     ),
    ///     "unknown source"
    /// );
    /// ```
    #[inline]
    pub fn new(
        sensor: SensorId,
        source: Source,
        limit: Limit,
        on_ms: u64,
        off_ms: u64,
        reference: &'static str,
    ) -> Result<Self, PolicyError> {
        let mode = if source == Source::Demo {
            DataMode::Demo
        } else {
            DataMode::Vehicle
        };
        if !source.matches(sensor, mode) {
            return Err(PolicyError::Source);
        }
        let valid = match limit {
            Limit::High { on, off } => on.is_finite() && off.is_finite() && on > off && sensor != SensorId::Lambda,
            Limit::Low { on, off } => on.is_finite() && off.is_finite() && on < off && sensor != SensorId::Lambda,
            Limit::OutsideWindow {
                low_on,
                low_off,
                high_on,
                high_off,
            } => {
                [low_on, low_off, high_on, high_off].into_iter().all(f32::is_finite)
                    && low_on < low_off
                    && low_off <= high_off
                    && high_off < high_on
                    && sensor != SensorId::Lambda
            }
            Limit::InsideWindow {
                low_on,
                low_off,
                high_on,
                high_off,
            } => {
                [low_on, low_off, high_on, high_off].into_iter().all(f32::is_finite)
                    && low_off < low_on
                    && low_on <= high_on
                    && high_on < high_off
                    && sensor != SensorId::Lambda
            }
            Limit::LambdaDeviation { on, off, min_load } => {
                on.is_finite()
                    && off.is_finite()
                    && on > off
                    && off >= 0.0
                    && min_load.is_finite()
                    && (0.0..=100.0).contains(&min_load)
                    && sensor == SensorId::Lambda
            }
        };
        if !valid {
            return Err(PolicyError::Threshold);
        }
        if on_ms == 0 || off_ms == 0 || on_ms > 30_000 || off_ms > 30_000 {
            return Err(PolicyError::Dwell);
        }
        if reference.trim().is_empty() {
            return Err(PolicyError::Evidence);
        }
        Ok(Self {
            sensor,
            source,
            limit,
            on_ms,
            off_ms,
            reference,
        })
    }

    /// Returns the original untrimmed reference text supplied when constructing the rule.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::alarms::{Limit, Rule};
    /// use dashboard_core::samples::{SensorId, Source};
    /// let high = Limit::High {
    ///     on: 110.0,
    ///     off: 105.0,
    /// };
    /// let admitted = Rule::new(SensorId::Water, Source::Demo, high, 500, 300, "  bench  ");
    /// assert_eq!(
    ///     admitted.map(|rule| Rule::reference(&rule)),
    ///     Ok("  bench  "),
    ///     "original spelling"
    /// );
    /// ```
    #[inline]
    #[must_use = "Keep the rule evidence with its displayed policy"]
    pub const fn reference(&self) -> &'static str { self.reference }
}

/// EGT measurement semantics; only measured manifold context admits a legacy EGT rule.
///
/// # Examples
///
/// ```
/// use dashboard_core::acquisition::AcquisitionOwner;
/// use dashboard_core::alarms::{AlarmEngine, EgtLocation, Status, demo_contexts, demo_rules};
/// use dashboard_core::samples::SensorId;
/// let mut demo = AcquisitionOwner::demo();
/// assert!(
///     demo.ingest_batch([0.0, 90.0, 95.0, 80.0, 30.0, 1050.0, 11.0, 1.0], 0),
///     "demo sample"
/// );
/// let snapshot = demo.snapshot();
/// let mut contexts = demo_contexts(&snapshot);
/// for context in contexts.iter_mut().flatten() {
///     context.egt_location = EgtLocation::Catalyst;
/// }
/// let decision = AlarmEngine::new(demo_rules())
///     .map(|mut engine| engine.update(&snapshot, &contexts, 0).status(SensorId::Egt));
/// assert_eq!(
///     decision,
///     Ok(Status::Unavailable),
///     "catalyst is not a manifold measurement"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EgtLocation {
    /// No qualified location/model information.
    Unknown,
    /// Qualified physical measurement at the exhaust manifold.
    MeasuredManifold,
    /// Catalyst-associated temperature, not interchangeable with manifold measurement.
    Catalyst,
    /// Computed temperature rather than the required physical manifold sensor.
    Modeled,
}

/// Context is explicitly bound to the exact measured sample and source. The
/// acquisition owner must establish the operating inputs from verified signals.
///
/// # Examples
///
/// ```
/// use dashboard_core::acquisition::AcquisitionOwner;
/// use dashboard_core::alarms::{AlarmEngine, Context, Status, demo_contexts, demo_rules};
/// use dashboard_core::samples::SensorId;
/// let mut demo = AcquisitionOwner::demo();
/// assert!(
///     demo.ingest_batch([0.0, 90.0, 95.0, 80.0, 30.0, 1050.0, 11.0, 1.0], 0),
///     "demo sample"
/// );
/// let snapshot = demo.snapshot();
/// let contexts = demo_contexts(&snapshot).map(|entry| {
///     entry.map(|data| {
///         Context {
///             running: None,
///             ..data
///         }
///     })
/// });
/// let decision = AlarmEngine::new(demo_rules()).map(|mut engine| {
///     engine
///         .update(&snapshot, &contexts, 0)
///         .status(SensorId::Battery)
/// });
/// assert_eq!(
///     decision,
///     Ok(Status::Unavailable),
///     "voltage requires explicit running state"
/// );
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Context {
    /// Exact provenance of the associated canonical sample.
    pub source: Source,
    /// Associated sample's per-channel producer sequence.
    pub sequence: u64,
    /// Context observation time in monotonic milliseconds; source sample skew <=250 ms.
    pub received_at_ms: u64,
    /// Verified engine-running signal, absent when unknown.
    pub running: Option<bool>,
    /// Verified warm operating state required for lambda deviation policy.
    pub warm: Option<bool>,
    /// Verified finite operating load in 0..=100 percent, if known.
    pub load_percent: Option<f32>,
    /// Verified fuel-cut state; lambda rules require explicit false.
    pub fuel_cut: Option<bool>,
    /// Qualified dimensionless target lambda; admission requires 0.01..=2.0.
    pub target_lambda: Option<f32>,
    /// Physical/model semantics of an EGT sample.
    pub egt_location: EgtLocation,
}

/// Raw decision state; remembered latch/acknowledgment/snooze is tracked separately.
///
/// # Examples
///
/// ```
/// use dashboard_core::alarms::{AlarmEngine, Status, demo_rules};
/// use dashboard_core::samples::SensorId;
/// let initial =
///     AlarmEngine::new(demo_rules()).map(|engine| engine.snapshot().status(SensorId::Water));
/// assert_eq!(
///     initial,
///     Ok(Status::Unavailable),
///     "policy exists but lacks a measurement"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// No enabled rule in this slot/mode.
    Disabled,
    /// Enabled rule lacks current qualified measurement/context continuity.
    Unavailable,
    /// Qualified condition is not active and is not in activation dwell.
    Normal,
    /// Qualified activation dwell is accumulating from distinct measurements.
    Pending,
    /// Qualified active condition, including clear dwell until it completes.
    Active,
}

/// Copyable legacy per-channel policy publication with independent expiry guards.
///
/// # Examples
///
/// ```
/// use dashboard_core::alarms::{Alerts, Status};
/// use dashboard_core::samples::SensorId;
/// assert_eq!(
///     Alerts::DISABLED.status(SensorId::Battery),
///     Status::Disabled,
///     "no policy"
/// );
/// assert_eq!(Alerts::DISABLED.priority(), None, "no popup");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Alerts {
    /// Raw engine status in canonical channel order.
    states: [Status; 8],
    /// Inclusive freshness/context deadlines in monotonic milliseconds.
    expires: [u64; 8],
    /// Last non-reversed engine evaluation time; readers reject earlier times.
    evaluated_at: u64,
}
impl Alerts {
    /// All slots disabled with no measurements or timing evidence required.
    pub const DISABLED: Self = Self {
        states: [Status::Disabled; 8],
        expires: [0; 8],
        evaluated_at: 0,
    };

    /// Rendering may suppress expired alarms but must never advance dwell.
    /// Returns a copy qualified against coherent `samples` at monotonic `now`
    /// milliseconds; does not modify the acquisition engine or sample metadata.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::alarms::{AlarmEngine, Alerts, Status, demo_rules};
    /// use dashboard_core::samples::SensorId;
    /// let mut owner = AcquisitionOwner::demo();
    /// let hot = [0.0, 90.0, 110.0, 80.0, 30.0, 700.0, 13.8, 1.0];
    /// assert!(owner.ingest_batch(hot, 0), "first sample");
    /// let sample = owner.snapshot();
    /// let projection = AlarmEngine::new(demo_rules()).map(|mut engine| {
    ///     let pending = engine.update(&sample, &[None; 8], 0);
    ///     Alerts::at(pending, &sample, 3001).status(SensorId::Water)
    /// });
    /// assert_eq!(
    ///     projection,
    ///     Ok(Status::Unavailable),
    ///     "coolant expired before display"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use the qualified copy for this presentation time"]
    pub fn at(
        mut self,
        samples: &DashboardSnapshot,
        now: u64,
    ) -> Self {
        for id in SensorId::ALL {
            *id.lane_mut(&mut self.states) = self.status_at(samples, id, now);
        }
        self
    }

    /// Returns status for `id` using current `samples` at `now` milliseconds;
    /// a reversed clock, expired deadline or absent value makes enabled rules
    /// Unavailable. Disabled slots remain Disabled regardless of data.
    ///
    /// At 1000 ms, an intervening normal sample leaves coolant pending.
    /// See [`acquisition_evaluates_normal_samples_and_faults_before_watch_coalescing`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/alarms.rs).
    pub(crate) fn status_at(
        &self,
        samples: &DashboardSnapshot,
        id: SensorId,
        now: u64,
    ) -> Status {
        let status = *id.lane(&self.states);
        if status != Status::Disabled
            && (now < self.evaluated_at || now > *id.lane(&self.expires) || samples.value_at(id, now).is_none())
        {
            Status::Unavailable
        } else {
            status
        }
    }

    /// Returns whether stored channel `id` status is Active; does not refresh expiry.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::alarms::Alerts;
    /// use dashboard_core::samples::SensorId;
    /// assert!(
    ///     !Alerts::DISABLED.active(SensorId::Water),
    ///     "no trigger without a rule"
    /// );
    /// ```
    #[inline]
    #[must_use = "Check whether this channel is active"]
    pub const fn active(
        self,
        id: SensorId,
    ) -> bool {
        matches!(*id.lane(&self.states), Status::Active)
    }

    /// Returns stored raw status for `id`, without present-time qualification.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::alarms::{Alerts, Status};
    /// use dashboard_core::samples::SensorId;
    /// assert_eq!(
    ///     Alerts::DISABLED.status(SensorId::Boost),
    ///     Status::Disabled,
    ///     "boost is disabled"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use the stored state or qualify it at display time"]
    pub const fn status(
        self,
        id: SensorId,
    ) -> Status {
        *id.lane(&self.states)
    }

    /// Returns the first stored Active channel in fixed legacy display priority,
    /// or `None`; caller qualifies expiry first. This is not calibrated severity.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::alarms::{AlarmEngine, Alerts, demo_rules};
    /// use dashboard_core::samples::SensorId;
    /// assert_eq!(Alerts::DISABLED.priority(), None, "no active channel");
    /// let mut owner = AcquisitionOwner::demo();
    /// let hot = [0.0, 130.0, 110.0, 80.0, 30.0, 700.0, 13.8, 1.0];
    /// let first = AlarmEngine::new(demo_rules()).map(|mut engine| {
    ///     for now in [0_u64, 1000] {
    ///         assert!(owner.ingest_batch(hot, now), "new synthetic sample");
    ///         let alerts = engine.update(&owner.snapshot(), &[None; 8], now);
    ///         assert_eq!(
    ///             alerts.active(SensorId::Oil),
    ///             now == 1000,
    ///             "oil shares the dwell"
    ///         );
    ///     }
    ///     Alerts::priority(engine.snapshot())
    /// });
    /// assert_eq!(first, Ok(Some(SensorId::Water)), "coolant precedes oil");
    /// ```
    #[inline]
    #[must_use = "Handle the selected alarm or the absence of an active rule"]
    pub fn priority(self) -> Option<SensorId> {
        [
            SensorId::Water,
            SensorId::Oil,
            SensorId::Dsg,
            SensorId::Egt,
            SensorId::Lambda,
            SensorId::Battery,
            SensorId::Boost,
            SensorId::Iat,
        ]
        .into_iter()
        .find(|&id| self.active(id))
    }
}

// A compact state per rule: four timestamps/counters plus flag bits. No
// sentinel timestamp is reserved, so u64::MAX remains representable.
/// Compact dwell/episode substrate shared by legacy and configured policies.
#[derive(Clone, Copy)]
struct State {
    /// Last consumed scalar sequence or group owner raw sequence, when SEEN is set.
    sequence: u64,
    /// Last scalar capture time or greatest qualified group capture milliseconds,
    /// meaningful when SEEN is set; distinct group dwell uses supporting captures.
    at: u64,
    /// Last qualified context timestamp, meaningful when CONTEXT is set.
    context_at: u64,
    /// Beginning of current activation/clear dwell in milliseconds, when PENDING.
    since: u64,
    /// Validity/dwell/raw and remembered episode flags; no timestamp sentinel required.
    flags: u16,
    /// Group-only per-cylinder hysteresis bits; scalar rules keep zero.
    group_hysteresis: u8,
    /// Group-only members observed during the current remembered episode.
    group_members: u8,
}
impl Default for State {
    /// Returns unseen, invalid and inactive state with no remembered episode.
    ///
    /// A fresh state has zero flags and no consumed timestamp.
    /// See [`constant_state_and_disabled_engine_match_original_default_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/alarms.rs).
    fn default() -> Self { Self::EMPTY }
}
/// A sample identity has been consumed, including rejected-context samples.
const SEEN: u16 = 1;
/// Prior qualified contextual timestamp is available for continuity checks.
const CONTEXT: u16 = 2;
/// Current raw decision has completed activation dwell.
const ACTIVE: u16 = 4;
/// A qualifying activation/clear dwell is in progress.
const PENDING: u16 = 8;
/// Raw decision currently has qualified measurement/context inputs.
const VALID: u16 = 16;
/// Configured episode remains remembered until qualified clear plus acknowledgment.
const LATCHED: u16 = 32;
/// Current episode has received a qualified acknowledgment.
const ACKNOWLEDGED: u16 = 64;
/// Current/remembered episode completed qualified clear dwell.
const CLEARED: u16 = 128;
/// Pending dwell is clearing rather than activating.
const PENDING_CLEAR: u16 = 256;

impl State {
    /// Unseen state; all raw and remembered flags clear.
    const EMPTY: Self = Self {
        sequence: 0,
        at: 0,
        context_at: 0,
        since: 0,
        flags: 0,
        group_hysteresis: 0,
        group_members: 0,
    };

    /// Returns last consumed `(sequence, timestamp_ms)`, or `None` before consumption.
    ///
    /// Replaying the 10 ms observation at 508 ms leaves activation incomplete.
    /// See [`hysteresis_and_dwell_require_new_samples_not_repeated_render_ticks`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/alarms.rs).
    fn seen(&self) -> Option<(u64, u64)> { (self.flags & SEEN != 0).then_some((self.sequence, self.at)) }

    /// Records consumed `sequence` at monotonic sample `at` milliseconds; callers
    /// establish ordering before invoking this unchecked identity assignment.
    ///
    /// A 0 ms voltage sample remains consumed when context arrives at 400 ms.
    /// See [`invalid_context_consumes_a_sample_and_cannot_backdate_dwell_on_repair`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/alarms.rs).
    const fn record(
        &mut self,
        sequence: u64,
        at: u64,
    ) {
        self.flags |= SEEN;
        self.sequence = sequence;
        self.at = at;
    }

    /// Consumes a newer source-matching value from `samples` for `rule` so rejected
    /// context cannot later backdate dwell. `_now` is intentionally unused because
    /// value qualification already happened upstream; no raw status is promoted.
    ///
    /// A new sample on a reversal from 1500 to 1499 ms stays consumed at 1500 ms.
    /// See [`clock_fault_consumes_rejected_data_before_recovery`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/alarms.rs).
    fn consume(
        &mut self,
        rule: Rule,
        samples: &Inputs<'_>,
        _now: u64,
    ) {
        let meta = rule.sensor.lane(samples.metadata);
        if meta.source == rule.source
            && rule.sensor.lane(&samples.values).is_some()
            && let Some(at) = meta.received_at_ms
            && self.seen().is_none_or(|(seq, time)| meta.sequence > seq && at >= time)
        {
            self.record(meta.sequence, at);
        }
    }

    /// Clears raw validity/activation/dwell while retaining consumed identity and
    /// configured remembered episode flags for explicit acknowledgment/clear.
    ///
    /// A 3501 ms evaluation drops coolant last sampled at 500 ms.
    /// See [`disabled_unknown_stale_gap_and_clock_failure_suppress_alarms`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/alarms.rs).
    const fn invalidate(&mut self) { self.flags &= !(ACTIVE | PENDING | VALID | PENDING_CLEAR); }

    /// Returns Unavailable, Active, Pending or Normal in precedence order from flags.
    ///
    /// The active status survives clear dwell until its final sample at 1000 ms.
    /// See [`hysteresis_and_dwell_require_new_samples_not_repeated_render_ticks`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/alarms.rs).
    const fn status(&self) -> Status {
        if self.flags & VALID == 0 {
            Status::Unavailable
        } else if self.flags & ACTIVE != 0 {
            Status::Active
        } else if self.flags & PENDING != 0 {
            Status::Pending
        } else {
            Status::Normal
        }
    }

    /// Evaluates `rule` with qualified `samples`, optional verified `context`, and
    /// monotonic `now` milliseconds; returns updated raw status and writes `expires`
    /// only on a newly qualified measurement.
    ///
    /// Replays never advance dwell. Missing timestamps, source or context failure
    /// and time or gap violations invalidate the raw state. Joint dwell
    /// spans later first timestamp through earlier latest timestamp; remembered
    /// latch clear may qualify after raw freshness was lost.
    ///
    /// A missing receipt cannot start dwell or replace an earlier deadline.
    /// See [`missing_receipt_cannot_start_dwell`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/alarms.rs).
    fn advance(
        &mut self,
        rule: Rule,
        samples: &Inputs<'_>,
        context: Option<Context>,
        now: u64,
        expires: &mut u64,
    ) -> Status {
        let Some(value) = AlarmEngine::value(rule, samples, context, now) else {
            // Consume invalid context too: repairing it cannot backdate dwell.
            self.consume(rule, samples, now);
            self.invalidate();
            return Status::Unavailable;
        };
        let meta = rule.sensor.lane(samples.metadata);
        let Some(at) = meta.received_at_ms else {
            self.invalidate();
            return Status::Unavailable;
        };
        let freshness = u64::from(*rule.sensor.lane(samples.freshness));
        if let Some((sequence, previous_at)) = self.seen() {
            if meta.sequence < sequence || at < previous_at || (meta.sequence == sequence && at != previous_at) {
                self.invalidate();
                return Status::Unavailable;
            }
            if meta.sequence == sequence {
                return self.status();
            }
            let max_gap = (if rule.contextual() {
                500
            } else {
                rule.sensor.stale_after_ms()
            })
            .min(freshness);
            if at.strict_sub(previous_at) > max_gap {
                self.invalidate();
            }
        }
        self.record(meta.sequence, at);
        let context_at = if rule.contextual() {
            context.map(|observation| observation.received_at_ms)
        } else {
            None
        };
        if let Some(current) = context_at {
            if self.flags & CONTEXT != 0 {
                if current < self.context_at {
                    self.invalidate();
                    return Status::Unavailable;
                }
                if current.strict_sub(self.context_at) > freshness.min(500) {
                    self.invalidate();
                }
            }
            self.context_at = current;
            self.flags |= CONTEXT;
        } else {
            self.flags &= !CONTEXT;
        }
        self.flags |= VALID;
        *expires = at
            .saturating_add(rule.sensor.stale_after_ms().min(freshness))
            .min(context_at.map_or(u64::MAX, |captured| captured.saturating_add(freshness.min(500))));
        let condition_at = at.max(context_at.unwrap_or(at));
        let (trigger, clear) = rule.limit.conditions(value);
        let active = self.flags & ACTIVE != 0;
        // An uncleared episode may qualify an off dwell after raw freshness was
        // lost. This uses the same admitted samples and pending timestamp, without
        // manufacturing raw Active or skipping the next on dwell.
        let clearing = active || (self.flags & (LATCHED | CLEARED) == LATCHED && clear);
        let qualifying = if clearing { clear } else { trigger };
        if qualifying {
            if self.flags & PENDING == 0 || (self.flags & PENDING_CLEAR != 0) != clearing {
                self.since = condition_at;
                self.flags |= PENDING;
                if clearing {
                    self.flags |= PENDING_CLEAR;
                } else {
                    self.flags &= !PENDING_CLEAR;
                }
            }
            let supported_until = at.min(context_at.unwrap_or(at));
            if supported_until.saturating_sub(self.since) >= if clearing { rule.off_ms } else { rule.on_ms } {
                if clearing {
                    self.flags &= !ACTIVE;
                    self.flags |= CLEARED;
                } else {
                    self.flags |= ACTIVE;
                    self.flags &= !CLEARED;
                }
                self.flags &= !(PENDING | PENDING_CLEAR);
            }
        } else {
            self.flags &= !PENDING;
        }
        self.status()
    }
}

/// Tracks eight independently qualified channel policies.
///
/// Submit every accepted sample and fault before publishing the latest state.
/// Sequence gaps cannot distinguish an omitted fault from an omitted good sample.
///
/// # Examples
///
/// ```
/// use dashboard_core::alarms::{AlarmEngine, Status, demo_rules};
/// use dashboard_core::samples::SensorId;
/// let initial =
///     AlarmEngine::new(demo_rules()).map(|engine| engine.snapshot().status(SensorId::Boost));
/// assert_eq!(initial, Ok(Status::Disabled), "synthetic boost rule is off");
/// ```
pub struct AlarmEngine {
    /// Immutable optional rules in matching channel slots.
    rules: [Option<Rule>; 8],
    /// Single-owner per-rule consumption and dwell state.
    states: [State; 8],
    /// Last published raw statuses and expiry deadlines.
    alerts: Alerts,
    /// Whether at least one rule exists; permits cheap no-policy acquisition path.
    enabled: bool,
}
impl AlarmEngine {
    /// Empty legacy engine with no active policy.
    const DISABLED: Self = Self {
        rules: [None; 8],
        states: [State::EMPTY; 8],
        alerts: Alerts::DISABLED,
        enabled: false,
    };

    /// Returns an engine for validated `rules` in canonical channel order, with
    /// present rules initially unavailable.
    ///
    /// # Errors
    ///
    /// Returns [`PolicyError::Slot`] if any enabled rule occupies a different sensor's slot.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::alarms::{AlarmEngine, Alerts, PolicyError, demo_rules};
    /// assert_eq!(
    ///     AlarmEngine::new([None; 8]).map(|engine| engine.snapshot()),
    ///     Ok(Alerts::DISABLED),
    ///     "empty bank"
    /// );
    /// let mut misplaced = demo_rules();
    /// misplaced.rotate_left(1);
    /// assert!(
    ///     matches!(AlarmEngine::new(misplaced), Err(PolicyError::Slot)),
    ///     "do not reinterpret rule channels"
    /// );
    /// ```
    #[inline]
    pub fn new(rules: [Option<Rule>; 8]) -> Result<Self, PolicyError> {
        for (sensor, rule) in SensorId::ALL.into_iter().zip(&rules) {
            if rule.is_some_and(|candidate| candidate.sensor != sensor) {
                return Err(PolicyError::Slot);
            }
        }
        Ok(Self {
            rules,
            alerts: Alerts {
                states: rules.map(initial_status),
                ..Alerts::DISABLED
            },
            enabled: rules.iter().any(Option::is_some),
            ..Self::DISABLED
        })
    }

    /// Returns raw published alerts; readers must qualify their expiry at display time.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::alarms::{AlarmEngine, Status, demo_rules};
    /// use dashboard_core::samples::SensorId;
    /// let initial = AlarmEngine::new(demo_rules())
    ///     .map(|engine| AlarmEngine::snapshot(&engine).status(SensorId::Battery));
    /// assert_eq!(
    ///     initial,
    ///     Ok(Status::Unavailable),
    ///     "battery needs a qualified sample"
    /// );
    /// ```
    #[inline]
    #[must_use = "Qualify the raw snapshot before display"]
    pub const fn snapshot(&self) -> Alerts { self.alerts }

    /// Returns the canonical policy value for `rule` from qualified `samples` at
    /// `now` milliseconds and optional `context`, or `None` on admission failure.
    ///
    /// Context must match source and sequence. Its age may not exceed either
    /// the channel limit or 500 ms, and sample skew must not exceed 250 ms.
    /// Lambda returns absolute target deviation after load/warm/running/fuel-cut
    /// checks; voltage requires running and EGT requires measured-manifold semantics.
    ///
    /// A modeled exhaust temperature cannot support a manifold alarm.
    /// See [`voltage_needs_running_and_egt_needs_measured_manifold_provenance`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/alarms.rs).
    fn value(
        rule: Rule,
        samples: &Inputs<'_>,
        context: Option<Context>,
        now: u64,
    ) -> Option<f32> {
        let id = rule.sensor;
        let meta = id.lane(samples.metadata);
        if meta.source != rule.source {
            return None;
        }
        let value = id.lane(&samples.values).filter(|number| number.is_finite())?;
        if !rule.contextual() {
            return Some(value);
        }
        let observed = context?;
        if observed.source != meta.source
            || observed.sequence != meta.sequence
            || now.checked_sub(observed.received_at_ms)? > u64::from(*id.lane(samples.freshness)).min(500)
            || observed.received_at_ms.abs_diff(meta.received_at_ms?) > 250
        {
            return None;
        }
        match id {
            SensorId::Battery if observed.running == Some(true) => Some(value),
            SensorId::Egt if observed.egt_location == EgtLocation::MeasuredManifold => Some(value),
            SensorId::Lambda => {
                let Limit::LambdaDeviation {
                    min_load,
                    on: _,
                    off: _,
                } = rule.limit
                else {
                    return None;
                };
                let load = observed.load_percent?;
                let target = observed.target_lambda?;
                if observed.running != Some(true)
                    || observed.warm != Some(true)
                    || observed.fuel_cut != Some(false)
                    || !load.is_finite()
                    || !(min_load..=100.0).contains(&load)
                    || !target.is_finite()
                    || !(0.01..=2.0).contains(&target)
                    || value <= 0.0
                {
                    return None;
                }
                Some((value - target).abs())
            }
            SensorId::Battery
            | SensorId::Egt
            | SensorId::Boost
            | SensorId::Oil
            | SensorId::Water
            | SensorId::Dsg
            | SensorId::Iat => None,
        }
    }

    /// Evaluates coherent `samples` with per-channel verified `contexts` at `now`
    /// milliseconds and returns updated alerts. Every admitted sample/fault must
    /// reach the owner before coalescing; repeated snapshots cannot advance dwell.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::alarms::{AlarmEngine, Status, demo_rules};
    /// use dashboard_core::samples::SensorId;
    /// let mut owner = AcquisitionOwner::demo();
    /// let hot = [0.0, 90.0, 110.0, 80.0, 30.0, 700.0, 13.8, 1.0];
    /// assert!(owner.ingest_batch(hot, 0), "one hot sample");
    /// let sample = owner.snapshot();
    /// let later = AlarmEngine::new(demo_rules()).map(|mut engine| {
    ///     let first = engine.update(&sample, &[None; 8], 0);
    ///     assert_eq!(
    ///         first.status(SensorId::Water),
    ///         Status::Pending,
    ///         "dwell started"
    ///     );
    ///     AlarmEngine::update(&mut engine, &sample, &[None; 8], 1000).status(SensorId::Water)
    /// });
    /// assert_eq!(
    ///     later,
    ///     Ok(Status::Pending),
    ///     "replaying the same sample cannot finish dwell"
    /// );
    /// ```
    #[inline]
    pub fn update(
        &mut self,
        samples: &DashboardSnapshot,
        contexts: &[Option<Context>; 8],
        now: u64,
    ) -> Alerts {
        let input = Inputs {
            metadata: samples.metadata(),
            values: SensorId::ALL.map(|id| samples.value_at(id, now)),
            freshness: samples.freshness_caps(),
        };
        self.update_inputs(&input, contexts, now)
    }

    /// Return the alerts after evaluating qualified `samples` and matching `contexts` at `now` ms.
    /// Reversals invalidate dwell without rolling the publication clock backwards.
    ///
    /// The 250 ms skew allowance cannot substitute for continuous joint support.
    /// See [`context_skew_cannot_bridge_a_gap_or_backdate_sustained_condition`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/alarms.rs).
    fn update_inputs(
        &mut self,
        samples: &Inputs<'_>,
        contexts: &[Option<Context>; 8],
        now: u64,
    ) -> Alerts {
        evaluate_channels(
            &self.rules,
            self.states.iter_mut(),
            &mut self.alerts,
            samples,
            contexts,
            now,
        );
        self.alerts
    }
}

/// Return unavailable until the first sample if `rule` is present, otherwise disabled.
///
/// The enabled battery slot starts unavailable before the first measurement.
/// See [`invalid_context_consumes_a_sample_and_cannot_backdate_dwell_on_repair`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/alarms.rs).
const fn initial_status(rule: Option<Rule>) -> Status {
    if rule.is_some() {
        Status::Unavailable
    } else {
        Status::Disabled
    }
}

/// Advance the eight canonical `states` with their slot-validated `rules`, qualified
/// `samples` and matching `contexts`.
///
/// At a reversed `now` (ms), consume new sample
/// identities but retain prior deadlines and the highest clock in `alerts`.
/// The standalone engine and the acquisition bank use the same transition.
///
/// The first new observation after clock recovery restarts activation dwell.
/// See [`clock_fault_consumes_rejected_data_before_recovery`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/alarms.rs).
fn evaluate_channels<'state>(
    rules: &[Option<Rule>; 8],
    states: impl Iterator<Item = &'state mut State>,
    alerts: &mut Alerts,
    samples: &Inputs<'_>,
    contexts: &[Option<Context>; 8],
    now: u64,
) {
    let reversed = now < alerts.evaluated_at;
    alerts.evaluated_at = alerts.evaluated_at.max(now);
    let inputs = rules.iter().zip(states).zip(contexts);
    let outputs = alerts.states.iter_mut().zip(&mut alerts.expires);
    for (((&rule, state), &context), (status, expires)) in inputs.zip(outputs) {
        if reversed {
            if let Some(active) = rule {
                state.consume(active, samples, now);
            }
            state.invalidate();
            *status = initial_status(rule);
            continue;
        }
        if let Some(active) = rule {
            *status = state.advance(active, samples, context, now, expires);
        }
    }
}

/// Return a synthetic rule for `sensor` with the supplied `limit`. The fixture test
/// revalidates every entry using the external rule admission path.
///
/// The oil fixture uses 1000 ms on and 500 ms off.
/// See [`synthetic_bank_is_valid_in_channel_order`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/alarms.rs).
const fn synthetic(
    sensor: SensorId,
    limit: Limit,
) -> Rule {
    Rule {
        sensor,
        source: Source::Demo,
        limit,
        on_ms: 1000,
        off_ms: 500,
        reference: "synthetic UI fixture",
    }
}

// Immutable rules live once in flash. Only the raw dwell state is needed in RAM.
/// Synthetic fixtures in canonical channel order, with boost disabled.
static DEMO_RULES: [Option<Rule>; 8] = [
    None,
    Some(synthetic(SensorId::Oil, Limit::High { on: 130.0, off: 125.0 })),
    Some(synthetic(SensorId::Water, Limit::High { on: 110.0, off: 105.0 })),
    Some(synthetic(SensorId::Dsg, Limit::High { on: 120.0, off: 115.0 })),
    Some(synthetic(SensorId::Iat, Limit::High { on: 60.0, off: 55.0 })),
    Some(synthetic(
        SensorId::Egt,
        Limit::High {
            on: 1050.0,
            off: 1000.0,
        },
    )),
    Some(synthetic(SensorId::Battery, Limit::Low { on: 11.5, off: 12.0 })),
    Some(synthetic(
        SensorId::Lambda,
        Limit::LambdaDeviation {
            on: 0.15,
            off: 0.05,
            min_load: 60.0,
        },
    )),
];

/// Returns independent synthetic channels with 1,000 ms on and 500 ms off
/// dwell. These fixtures exercise the UI and have no vehicle authority.
///
/// # Examples
///
/// ```
/// use dashboard_core::alarms::{AlarmEngine, Status, demo_rules};
/// use dashboard_core::samples::SensorId;
///
/// let pending = AlarmEngine::new(demo_rules()).map(|engine| {
///     let alerts = engine.snapshot();
///     (
///         alerts.status(SensorId::Boost),
///         alerts.status(SensorId::Water),
///     )
/// });
/// assert_eq!(
///     pending,
///     Ok((Status::Disabled, Status::Unavailable)),
///     "demo starts without samples"
/// );
/// ```
#[inline]
#[must_use = "Use these rules only with synthetic measurements"]
pub fn demo_rules() -> [Option<Rule>; 8] { DEMO_RULES }

/// Returns synthetic context for timestamped demo entries in `samples`.
///
/// Each matching entry retains its sample identity and assumes a running warm
/// engine, 80 percent load, no fuel cut, target lambda 1.0 and measured manifold
/// exhaust temperature. Other entries are `None`. Quality is checked separately.
///
/// # Examples
///
/// ```
/// use dashboard_core::acquisition::AcquisitionOwner;
/// use dashboard_core::alarms::demo_contexts;
/// let vehicle = AcquisitionOwner::new().snapshot();
/// assert!(
///     demo_contexts(&vehicle).iter().all(Option::is_none),
///     "vehicle data never gains demo context"
/// );
/// let mut demo = AcquisitionOwner::demo();
/// assert!(
///     demo.ingest_batch([0.0, 90.0, 95.0, 80.0, 30.0, 700.0, 13.8, 1.0], 7),
///     "one sample per lane"
/// );
/// let contexts = demo_contexts(&demo.snapshot());
/// assert_eq!(
///     contexts
///         .last()
///         .copied()
///         .flatten()
///         .map(|entry| (entry.sequence, entry.received_at_ms)),
///     Some((1, 7)),
///     "retain lambda identity"
/// );
/// ```
#[inline]
#[must_use = "Pair the generated context with the original synthetic snapshot"]
pub fn demo_contexts(samples: &DashboardSnapshot) -> [Option<Context>; 8] {
    demo_contexts_for(samples.mode(), samples.metadata())
}

/// Returns per-channel synthetic context from explicit `mode` and `metadata`,
/// preserving each sample's sequence/time; requires Demo mode/source and a timestamp.
///
/// Three demo batches retain independent capture identities across a normal sample.
/// See [`acquisition_evaluates_normal_samples_and_faults_before_watch_coalescing`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/alarms.rs).
pub(crate) fn demo_contexts_for(
    mode: DataMode,
    metadata: &[SampleMeta; 8],
) -> [Option<Context>; 8] {
    SensorId::ALL.map(|sensor| {
        let meta = sensor.lane(metadata);
        if mode != DataMode::Demo || meta.source != Source::Demo {
            return None;
        }
        Some(Context {
            source: Source::Demo,
            sequence: meta.sequence,
            received_at_ms: meta.received_at_ms?,
            running: Some(true),
            warm: Some(true),
            load_percent: Some(80.0),
            fuel_cut: Some(false),
            target_lambda: Some(1.0),
            egt_location: EgtLocation::MeasuredManifold,
        })
    })
}

impl fmt::Debug for AlarmEngine {
    /// Show policy activation and the monotonic evaluation boundary.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("AlarmEngine")
            .field("enabled", &self.enabled)
            .field("last_ms", &self.alerts.evaluated_at)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
/// Regression for constant construction state matching the original constructors.
mod construction_tests {
    use core::iter::once;

    use super::*;
    use crate::samples::Quality;
    /// A finite prefiltered number with a missing receipt must fail closed even if its source matches.
    ///
    /// # Panics
    ///
    /// Panics if contradictory input starts dwell, invents a receipt or overwrites the deadline.
    #[test]
    fn missing_receipt_cannot_start_dwell() {
        let rule = synthetic(SensorId::Water, Limit::High { on: 110.0, off: 105.0 });
        let mut metadata = [SampleMeta::UNKNOWN; 8];
        *SensorId::Water.lane_mut(&mut metadata) = SampleMeta {
            source: Source::Demo,
            quality: Quality::Valid,
            sequence: 1,
            ..SampleMeta::UNKNOWN
        };
        let mut inputs = Inputs {
            metadata: &metadata,
            values: [None; 8],
            freshness: &[500; 8],
        };
        *SensorId::Water.lane_mut(&mut inputs.values) = Some(112.0);
        let mut state = State::default();
        let mut expires = 17;
        assert_eq!(
            state.advance(rule, &inputs, None, 10, &mut expires),
            Status::Unavailable,
            "missing receive time"
        );
        assert_eq!(state.seen(), None, "no consumed timestamp");
        assert_eq!(expires, 17, "no new expiry");
    }

    /// Require every fixed fixture to pass normal admission in its canonical
    /// slot. Boost alone is disabled and no rule accepts vehicle data.
    ///
    /// # Panics
    ///
    /// Panics if a fixture changes channel, source or dwell, or fails admission.
    #[test]
    fn synthetic_bank_is_valid_in_channel_order() {
        for (sensor, candidate) in SensorId::ALL.into_iter().zip(&DEMO_RULES) {
            let Some(rule) = *candidate else {
                assert_eq!(sensor, SensorId::Boost);
                continue;
            };
            assert_ne!(sensor, SensorId::Boost);
            assert_eq!(rule.sensor, sensor);
            assert_eq!(rule.source, Source::Demo);
            assert_eq!((rule.on_ms, rule.off_ms), (1000, 500));
            assert_eq!(
                Rule::new(sensor, rule.source, rule.limit, rule.on_ms, rule.off_ms, rule.reference)
                    .map(|admitted| admitted.sensor),
                Ok(sensor),
                "fixture admission preserves its sensor"
            );
        }
    }
    /// Returns unit after comparing constant/default empty state and disabled
    /// engine fields.
    ///
    /// # Panics
    ///
    /// Panics if constant initialization differs from a fresh disabled policy.
    #[test]
    fn constant_state_and_disabled_engine_match_original_default_fields() {
        let fresh = State::default();
        for state in [fresh, State::EMPTY] {
            assert_eq!(
                (state.sequence, state.at, state.context_at, state.since, state.flags),
                (0, 0, 0, 0, 0)
            );
        }
        let original = AlarmEngine::new([None; 8]);
        assert_eq!(
            original.as_ref().map(AlarmEngine::snapshot),
            Ok(Alerts::DISABLED),
            "an empty rule bank is valid"
        );
        for engine in original.iter().chain(once(&AlarmEngine::DISABLED)) {
            assert!(engine.rules.iter().all(Option::is_none));
            assert_eq!(engine.alerts, Alerts::DISABLED);
            assert_eq!(engine.alerts.evaluated_at, 0);
            assert!(!engine.enabled);
            for state in engine.states {
                assert_eq!(
                    (state.sequence, state.at, state.context_at, state.since, state.flags),
                    (0, 0, 0, 0, 0)
                );
            }
        }
    }
}
