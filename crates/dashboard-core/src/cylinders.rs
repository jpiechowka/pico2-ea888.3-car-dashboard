//! Four independent signed ignition-correction observations, with no ECU producer.
//! The degree range is a display representation bound, not a vehicle safety limit.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::acquisition::AcquisitionOwner;
//! use dashboard_core::ignition::{Cylinder, IgnitionSample};
//! use dashboard_core::samples::{DataMode, Quality, SampleError, Source};
//! let candidate = IgnitionSample {
//!     cylinder: Cylinder::Two,
//!     degrees: -2.5,
//!     received_at_ms: 10,
//!     sequence: 1,
//!     source: Source::Demo,
//! };
//! let mut vehicle = AcquisitionOwner::new();
//! assert_eq!(
//!     vehicle.ingest_ignition(candidate, 10),
//!     Err(SampleError::Source),
//!     "demo input rejected"
//! );
//! assert_eq!(
//!     vehicle.snapshot().ignition().quality_at(Cylinder::Two, 10),
//!     Quality::Unsupported,
//!     "vehicle remains unsupported"
//! );
//! let mut demo = AcquisitionOwner::demo();
//! assert_eq!(
//!     demo.ingest_ignition(candidate, 10),
//!     Ok(()),
//!     "synthetic session"
//! );
//! let group = demo.snapshot().ignition();
//! assert_eq!(
//!     group.value_at(Cylinder::Two, DataMode::Demo, 10),
//!     Some(-2.5),
//!     "signed correction"
//! );
//! assert_eq!(
//!     group.quality_at(Cylinder::One, 10),
//!     Quality::Unknown,
//!     "independent cylinder"
//! );
//! ```
use crate::samples::{DataMode, Quality, SampleError, Source};

/// Inclusive local presentation age in milliseconds; not a qualified polling rate.
pub const FRESHNESS_MS: u64 = 500;

/// Cylinder number in display order; neither firing order nor physical position.
///
/// # Examples
///
/// ```
/// use dashboard_core::acquisition::AcquisitionOwner;
/// use dashboard_core::ignition::Cylinder;
/// use dashboard_core::samples::DataMode;
/// let mut demo = AcquisitionOwner::demo();
/// assert!(
///     demo.ingest_ignition_demo([0.0, -2.5, 1.25, -0.0], 0),
///     "first batch"
/// );
/// let group = demo.snapshot().ignition();
/// assert_eq!(
///     group.value_at(Cylinder::Two, DataMode::Demo, 0),
///     Some(-2.5),
///     "second slot"
/// );
/// assert_eq!(
///     group.value_at(Cylinder::Three, DataMode::Demo, 0),
///     Some(1.25),
///     "third slot"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Cylinder {
    /// Top-left cylinder number one.
    One,
    /// Top-right cylinder number two.
    Two,
    /// Bottom-left cylinder number three.
    Three,
    /// Bottom-right cylinder number four.
    Four,
}
impl Cylinder {
    /// Complete stable order for the four independently qualified observations.
    pub const ALL: [Self; 4] = [Self::One, Self::Two, Self::Three, Self::Four];

    /// Returns the bounded zero-based observation index in `0..4`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ignition::Cylinder;
    /// assert_eq!(Cylinder::One.index(), 0, "first display lane");
    /// assert_eq!(Cylinder::Four.index(), 3, "last display lane");
    /// ```
    #[inline]
    #[must_use = "Use the zero-based cylinder position for display order"]
    pub const fn index(self) -> usize {
        match self {
            Self::One => 0,
            Self::Two => 1,
            Self::Three => 2,
            Self::Four => 3,
        }
    }

    /// Return this cylinder's observation borrowed from one coherent `snapshot`.
    ///
    /// At 501 ms, cylinder two remains fresh while cylinder one has expired.
    /// See [`cylinders_expire_independently_and_reset_does_not_refresh`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/ignition.rs).
    const fn read(
        self,
        snapshot: &IgnitionSnapshot,
    ) -> &CylinderObservation {
        let [one, two, three, four] = snapshot.observations.each_ref();
        match self {
            Self::One => one,
            Self::Two => two,
            Self::Three => three,
            Self::Four => four,
        }
    }

    /// Return an exclusive reference to this cylinder in the mutable `snapshot`.
    ///
    /// Replacing cylinder four at 502 ms leaves the earlier cylinder two sample stale.
    /// See [`cylinders_expire_independently_and_reset_does_not_refresh`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/ignition.rs).
    const fn edit(
        self,
        snapshot: &mut IgnitionSnapshot,
    ) -> &mut CylinderObservation {
        let [one, two, three, four] = snapshot.observations.each_mut();
        match self {
            Self::One => one,
            Self::Two => two,
            Self::Three => three,
            Self::Four => four,
        }
    }
}

/// Provenance of the last ordered candidate, independent of numeric validity.
/// There is no qualified vehicle ignition source.
///
/// # Examples
///
/// ```
/// use dashboard_core::acquisition::AcquisitionOwner;
/// use dashboard_core::ignition::{Cylinder, IgnitionSource};
/// let mut demo = AcquisitionOwner::demo();
/// assert!(
///     demo.ingest_ignition_demo([f32::NAN, -2.5, f32::NAN, f32::NAN], 0),
///     "only cylinder two admitted"
/// );
/// let group = demo.snapshot().ignition();
/// assert_eq!(
///     group.source(Cylinder::One),
///     IgnitionSource::Unknown,
///     "skipped invalid batch entry"
/// );
/// assert_eq!(
///     group.source(Cylinder::Two),
///     IgnitionSource::Demo,
///     "accepted synthetic observation"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum IgnitionSource {
    /// No accepted synthetic candidate yet.
    Unknown,
    /// Synthetic input admitted only while the owner is in Demo mode.
    Demo,
}

/// Unvalidated candidate; admission independently checks source, order and degrees.
///
/// # Examples
///
/// ```
/// use dashboard_core::acquisition::AcquisitionOwner;
/// use dashboard_core::ignition::{Cylinder, IgnitionSample};
/// use dashboard_core::samples::{SampleError, Source};
/// let mut demo = AcquisitionOwner::demo();
/// let sample = IgnitionSample {
///     cylinder: Cylinder::Three,
///     degrees: -1.25,
///     received_at_ms: 15,
///     sequence: 7,
///     source: Source::Demo,
/// };
/// assert_eq!(
///     demo.ingest_ignition(sample, 14),
///     Err(SampleError::Future),
///     "not yet received"
/// );
/// assert_eq!(demo.ingest_ignition(sample, 15), Ok(()), "first admission");
/// assert_eq!(
///     demo.ingest_ignition(sample, 15),
///     Err(SampleError::OutOfOrder),
///     "cannot replay"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IgnitionSample {
    /// Independent destination cylinder number.
    pub cylinder: Cylinder,
    /// Signed correction degrees; admitted finite range is `-327.68..=327.67`.
    pub degrees: f32,
    /// Original receive/capture time in monotonic milliseconds, including zero.
    pub received_at_ms: u64,
    /// Nonzero strictly increasing per-cylinder producer sequence.
    pub sequence: u64,
    /// Candidate provenance; only `Source::Demo` in `DataMode::Demo` is admitted.
    pub source: Source,
}

/// Fixed 32-byte state: last-good value plus separate status and ordering metadata.
#[derive(Clone, Copy, Debug, PartialEq)]
struct CylinderObservation {
    /// Last-good monotonic receive milliseconds, meaningful only with `has_value`.
    received_at_ms: u64,
    /// Last accepted candidate/fault time; clock reversal never rewinds this field.
    status_at_ms: u64,
    /// Last consumed typed candidate sequence, including numeric failures.
    sequence: u64,
    /// Last-good finite signed degrees; inaccessible without value qualification.
    degrees: f32,
    /// Stored status; fresh values additionally require a checked current age.
    quality: Quality,
    /// Compact source retained through numeric failures and explicit faults.
    source: IgnitionSource,
    /// Explicit presence preserves receive time zero and the full u64 range.
    has_value: bool,
}
impl CylinderObservation {
    /// Returns empty storage whose status reflects explicit `mode` availability.
    ///
    /// A vehicle starts unsupported. An empty demo starts with unknown quality.
    /// See [`vehicle_stays_unsupported_and_new_demo_stays_unknown`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/ignition.rs).
    const fn empty(mode: DataMode) -> Self {
        Self {
            received_at_ms: 0,
            status_at_ms: 0,
            sequence: 0,
            degrees: 0.0,
            quality: match mode {
                DataMode::Demo => Quality::Unknown,
                DataMode::Vehicle => Quality::Unsupported,
            },
            source: IgnitionSource::Unknown,
            has_value: false,
        }
    }
}

/// Coherent 128-byte cylinder group; readers cannot mutate or fabricate observations.
///
/// # Examples
///
/// ```
/// use dashboard_core::ignition::{Cylinder, IgnitionSnapshot};
/// use dashboard_core::samples::{DataMode, Quality};
/// let unsupported = IgnitionSnapshot::EMPTY;
/// for cylinder in Cylinder::ALL {
///     assert_eq!(
///         unsupported.quality_at(cylinder, 0),
///         Quality::Unsupported,
///         "no vehicle source"
///     );
///     assert_eq!(
///         unsupported.value_at(cylinder, DataMode::Vehicle, 0),
///         None,
///         "no implied zero"
///     );
/// }
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IgnitionSnapshot {
    /// Independent observations in cylinder-number order, copied with acquisition state.
    observations: [CylinderObservation; 4],
}
impl IgnitionSnapshot {
    /// Initial vehicle state with unsupported quality and no inferred zero reading.
    pub const EMPTY: Self = Self::for_mode(DataMode::Vehicle);

    /// Returns empty group storage for an owner's immutable source `mode`.
    ///
    /// A vehicle rejects four demo zeroes and keeps all four cylinders unsupported.
    /// See [`vehicle_stays_unsupported_and_new_demo_stays_unknown`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/ignition.rs).
    pub(crate) const fn for_mode(mode: DataMode) -> Self {
        Self {
            observations: [CylinderObservation::empty(mode); 4],
        }
    }

    /// Returns signed degrees for `cylinder` only in Demo `mode` with admitted
    /// provenance and valid checked age at monotonic `now_ms`; otherwise `None`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::ignition::{Cylinder, IgnitionSnapshot};
    /// use dashboard_core::samples::DataMode;
    /// let mut demo = AcquisitionOwner::demo();
    /// assert!(
    ///     demo.ingest_ignition_demo([0.0, -2.5, 1.25, -0.0], 0),
    ///     "first batch"
    /// );
    /// let group = demo.snapshot().ignition();
    /// let cylinder = Cylinder::Four;
    /// let correction = IgnitionSnapshot::value_at(&group, cylinder, DataMode::Demo, 0);
    /// assert_eq!(
    ///     correction.map(f32::to_bits),
    ///     Some((-0.0_f32).to_bits()),
    ///     "exact signed zero"
    /// );
    /// assert_eq!(
    ///     IgnitionSnapshot::value_at(&group, cylinder, DataMode::Vehicle, 0),
    ///     None,
    ///     "wrong mode"
    /// );
    /// assert_eq!(
    ///     IgnitionSnapshot::value_at(&group, cylinder, DataMode::Demo, 501),
    ///     None,
    ///     "expired"
    /// );
    /// ```
    #[inline]
    #[must_use = "Handle unavailable corrections separately from zero degrees"]
    pub fn value_at(
        &self,
        cylinder: Cylinder,
        mode: DataMode,
        now_ms: u64,
    ) -> Option<f32> {
        let observation = cylinder.read(self);
        (mode == DataMode::Demo
            && observation.source == IgnitionSource::Demo
            && self.quality_at(cylinder, now_ms) == Quality::Valid)
            .then_some(observation.degrees)
    }

    /// Returns effective `cylinder` quality at monotonic `now_ms` milliseconds.
    ///
    /// A valid observation remains fresh at exactly 500 ms and becomes stale
    /// at 501 ms. If the read precedes its receipt or status time, return
    /// `InvalidPayload`. Other stored qualities pass through unchanged.
    /// Reading does not refresh or otherwise change the observation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::ignition::{Cylinder, FRESHNESS_MS, IgnitionSnapshot};
    /// use dashboard_core::samples::Quality;
    /// let mut demo = AcquisitionOwner::demo();
    /// assert!(demo.ingest_ignition_demo([-1.0; 4], 1), "received at 1 ms");
    /// let group = demo.snapshot().ignition();
    /// let cylinder = Cylinder::One;
    /// assert_eq!(
    ///     IgnitionSnapshot::quality_at(&group, cylinder, 0),
    ///     Quality::InvalidPayload,
    ///     "before receipt"
    /// );
    /// assert_eq!(
    ///     IgnitionSnapshot::quality_at(&group, cylinder, 1_u64.strict_add(FRESHNESS_MS)),
    ///     Quality::Valid,
    ///     "inclusive age"
    /// );
    /// assert_eq!(
    ///     IgnitionSnapshot::quality_at(&group, cylinder, 502),
    ///     Quality::Stale,
    ///     "501 ms old"
    /// );
    /// ```
    #[inline]
    #[must_use = "Check this cylinder's freshness independently of its neighbours"]
    pub fn quality_at(
        &self,
        cylinder: Cylinder,
        now_ms: u64,
    ) -> Quality {
        let observation = cylinder.read(self);
        if observation.quality != Quality::Valid {
            return observation.quality;
        }
        if !observation.has_value || now_ms < observation.status_at_ms {
            return Quality::InvalidPayload;
        }
        match now_ms.checked_sub(observation.received_at_ms) {
            None => Quality::InvalidPayload,
            Some(age) if age > FRESHNESS_MS => Quality::Stale,
            Some(_) => Quality::Valid,
        }
    }

    /// Returns admitted provenance for `cylinder`, retained through faults.
    /// A synthetic candidate can establish provenance even when its degrees
    /// are invalid and no last-good reading exists.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::ignition::{Cylinder, IgnitionSample, IgnitionSnapshot, IgnitionSource};
    /// use dashboard_core::samples::{SampleError, Source};
    /// let mut demo = AcquisitionOwner::demo();
    /// let bad = IgnitionSample {
    ///     cylinder: Cylinder::One,
    ///     degrees: f32::NAN,
    ///     received_at_ms: 1,
    ///     sequence: 1,
    ///     source: Source::Demo,
    /// };
    /// assert_eq!(
    ///     demo.ingest_ignition(bad, 1),
    ///     Err(SampleError::InvalidValue),
    ///     "numeric fault"
    /// );
    /// let group = demo.snapshot().ignition();
    /// assert_eq!(
    ///     IgnitionSnapshot::source(&group, Cylinder::One),
    ///     IgnitionSource::Demo,
    ///     "source admitted"
    /// );
    /// assert_eq!(group.received_at_ms(Cylinder::One), None, "no good value");
    /// ```
    #[inline]
    #[must_use = "Use the recorded cylinder provenance when interpreting a correction"]
    pub const fn source(
        &self,
        cylinder: Cylinder,
    ) -> IgnitionSource {
        cylinder.read(self).source
    }

    /// Returns last-good receive milliseconds for `cylinder`, or `None` before a
    /// good sample. Faults and statistics resets do not refresh this timestamp.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::ignition::{Cylinder, IgnitionSnapshot};
    /// use dashboard_core::samples::Quality;
    /// let mut demo = AcquisitionOwner::demo();
    /// let cylinder = Cylinder::Three;
    /// assert_eq!(
    ///     IgnitionSnapshot::received_at_ms(&demo.snapshot().ignition(), cylinder),
    ///     None,
    ///     "not sampled"
    /// );
    /// assert!(demo.ingest_ignition_demo([-1.0; 4], 0), "valid at boot");
    /// assert!(
    ///     demo.mark_ignition_fault(cylinder, Quality::TransportError, 10),
    ///     "later fault"
    /// );
    /// assert_eq!(
    ///     IgnitionSnapshot::received_at_ms(&demo.snapshot().ignition(), cylinder),
    ///     Some(0),
    ///     "fault preserves receipt"
    /// );
    /// ```
    #[inline]
    #[must_use = "Distinguish a missing receipt from a sample at boot"]
    pub const fn received_at_ms(
        &self,
        cylinder: Cylinder,
    ) -> Option<u64> {
        let observation = cylinder.read(self);
        if observation.has_value {
            Some(observation.received_at_ms)
        } else {
            None
        }
    }

    /// Return the most recent status time for `cylinder` in monotonic milliseconds.
    ///
    /// Samples, numeric failures and explicit faults set this time. Owner clock
    /// reversal can advance it to the previous watermark. Its initial value of
    /// zero does not establish that a measurement exists.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::ignition::{Cylinder, IgnitionSnapshot};
    /// use dashboard_core::samples::Quality;
    /// let mut demo = AcquisitionOwner::demo();
    /// let cylinder = Cylinder::Two;
    /// assert!(
    ///     demo.ingest_ignition_demo([-1.0; 4], 10),
    ///     "initial observation"
    /// );
    /// assert!(
    ///     demo.mark_ignition_fault(cylinder, Quality::TransportError, 20),
    ///     "later failure"
    /// );
    /// let group = demo.snapshot().ignition();
    /// assert_eq!(
    ///     IgnitionSnapshot::status_at_ms(&group, cylinder),
    ///     20,
    ///     "fault status time"
    /// );
    /// assert_eq!(group.received_at_ms(cylinder), Some(10), "last good time");
    /// ```
    #[inline]
    #[must_use = "Check the latest status time before applying a recovery"]
    pub const fn status_at_ms(
        &self,
        cylinder: Cylinder,
    ) -> u64 {
        cylinder.read(self).status_at_ms
    }

    /// Returns the last consumed sequence for `cylinder`, or zero before admission.
    /// Invalid typed corrections consume their sequence. Explicit faults and
    /// invalid entries in a synthetic batch leave it unchanged.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::ignition::{Cylinder, IgnitionSample, IgnitionSnapshot};
    /// use dashboard_core::samples::{Quality, SampleError, Source};
    /// let mut demo = AcquisitionOwner::demo();
    /// let cylinder = Cylinder::One;
    /// assert!(demo.ingest_ignition_demo([0.0; 4], 0), "first batch");
    /// let bad = IgnitionSample {
    ///     cylinder,
    ///     degrees: 327.68,
    ///     received_at_ms: 5,
    ///     sequence: 2,
    ///     source: Source::Demo,
    /// };
    /// assert_eq!(
    ///     demo.ingest_ignition(bad, 5),
    ///     Err(SampleError::InvalidValue),
    ///     "above signed range"
    /// );
    /// assert!(
    ///     demo.mark_ignition_fault(cylinder, Quality::TransportError, 6),
    ///     "subsequent explicit fault"
    /// );
    /// let group = demo.snapshot().ignition();
    /// assert_eq!(
    ///     IgnitionSnapshot::sequence(&group, cylinder),
    ///     2,
    ///     "only the typed input consumed an ID"
    /// );
    /// assert_eq!(
    ///     IgnitionSnapshot::sequence(&group, Cylinder::Two),
    ///     1,
    ///     "independent sequence"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use the consumed sequence when rejecting replayed candidates"]
    pub const fn sequence(
        &self,
        cylinder: Cylinder,
    ) -> u64 {
        cylinder.read(self).sequence
    }

    /// Checks `sample` against `mode`, monotonic `now_ms` and retained identity.
    /// Returns source/future/order errors without mutation; numeric checking is
    /// separate because a typed numeric failure must publish a fault.
    ///
    /// # Errors
    /// Return `Future` for receipt after the reader clock, `Source` outside
    /// synthetic mode, or `OutOfOrder` for a replay or regressed status.
    ///
    /// Replaying sequence two after a 10 ms observation leaves the publication unchanged.
    /// See [`rejection_is_atomic_and_status_time_blocks_old_recovery`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/ignition.rs).
    pub(crate) fn check_sample(
        &self,
        sample: IgnitionSample,
        mode: DataMode,
        now_ms: u64,
    ) -> Result<(), SampleError> {
        let previous = sample.cylinder.read(self);
        if sample.received_at_ms > now_ms {
            return Err(SampleError::Future);
        }
        if mode != DataMode::Demo || sample.source != Source::Demo {
            return Err(SampleError::Source);
        }
        if sample.sequence <= previous.sequence
            || (previous.has_value && sample.received_at_ms <= previous.received_at_ms)
            || sample.received_at_ms < previous.status_at_ms
        {
            return Err(SampleError::OutOfOrder);
        }
        Ok(())
    }

    /// Consumes already source/time/order-checked `sample` after outer counter
    /// preflight. Returns numeric validity; invalid degrees hide but retain the
    /// last-good value/time and consume the candidate's sequence/status timestamp.
    ///
    /// A nonfinite typed sample at 1 ms consumes sequence two but preserves the good receipt at zero.
    /// See [`numeric_bounds_typed_faults_and_batch_ignore_are_distinct`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/ignition.rs).
    pub(crate) fn accept(
        &mut self,
        sample: IgnitionSample,
    ) -> bool {
        let observation = sample.cylinder.edit(self);
        let valid = valid_degrees(sample.degrees);
        if valid {
            observation.degrees = sample.degrees;
            observation.received_at_ms = sample.received_at_ms;
            observation.has_value = true;
        }
        observation.status_at_ms = sample.received_at_ms;
        observation.sequence = sample.sequence;
        observation.source = IgnitionSource::Demo;
        observation.quality = if valid { Quality::Valid } else { Quality::InvalidPayload };
        valid
    }

    /// Returns whether fault `quality` changes `cylinder` at monotonic `at_ms`
    /// milliseconds without regressing its status time. Reject `Valid`, `Stale`
    /// and exact duplicate faults before publication counter checks.
    ///
    /// A second transport failure at the same 20 ms timestamp does not change the snapshot.
    /// See [`rejection_is_atomic_and_status_time_blocks_old_recovery`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/ignition.rs).
    pub(crate) fn accepts_fault(
        &self,
        cylinder: Cylinder,
        quality: Quality,
        at_ms: u64,
    ) -> bool {
        let previous = cylinder.read(self);
        !matches!(quality, Quality::Valid | Quality::Stale)
            && at_ms >= previous.status_at_ms
            && (previous.quality != quality || previous.status_at_ms != at_ms)
    }

    /// Applies previously checked fault `quality` to `cylinder` at `at_ms`
    /// milliseconds. Caller preflights outer sequence; last-good source/time stay.
    ///
    /// A transport failure at 20 ms prevents recovery with an older 19 ms observation.
    /// See [`rejection_is_atomic_and_status_time_blocks_old_recovery`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/ignition.rs).
    pub(crate) const fn fault(
        &mut self,
        cylinder: Cylinder,
        quality: Quality,
        at_ms: u64,
    ) {
        let observation = cylinder.edit(self);
        observation.quality = quality;
        observation.status_at_ms = at_ms;
    }

    /// Returns whether any stored valid observation needs sticky reversal invalidation.
    ///
    /// Four fresh corrections at 100 ms require invalidation on a reversal from 200 to 99 ms.
    /// See [`clock_reversal_is_sticky_until_new_sample`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/ignition.rs).
    pub(crate) fn has_valid_observation(&self) -> bool {
        self.observations
            .iter()
            .any(|observation| observation.quality == Quality::Valid)
    }

    /// Invalidates stored valid samples after outer counter preflight on owner
    /// reversal. `watermark_ms` is the greatest previous owner time; no status
    /// rewinds and old samples cannot revive merely as the reader clock catches up.
    ///
    /// After a 200 to 99 ms reversal, a new observation at 201 ms restores only cylinder one.
    /// See [`clock_reversal_is_sticky_until_new_sample`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/ignition.rs).
    pub(crate) fn invalidate_clock(
        &mut self,
        watermark_ms: u64,
    ) {
        for observation in &mut self.observations {
            if observation.quality == Quality::Valid {
                observation.quality = Quality::InvalidPayload;
                observation.status_at_ms = observation.status_at_ms.max(watermark_ms);
            }
        }
    }
}

/// Returns whether `degrees` is finite and within the signed hundredth-degree
/// range. No rounding is performed. This check does not qualify vehicle support.
///
/// The demo accepts 327.67 degrees and rejects 327.68 degrees.
/// See [`numeric_bounds_typed_faults_and_batch_ignore_are_distinct`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/ignition.rs).
pub(crate) fn valid_degrees(degrees: f32) -> bool {
    let (minimum, maximum) = dashboard_config::WidgetChannel::IgnitionRetard.domain();
    degrees.is_finite() && (minimum..=maximum).contains(&degrees)
}

/// Preserves the agreed single-observation layout on host, Wasm and ARM.
const _: () = assert!(size_of::<CylinderObservation>() == 32, "cylinder storage grew");
/// Preserves the complete publication/owner allocation budget for all four cylinders.
const _: () = assert!(size_of::<IgnitionSnapshot>() == 128, "group storage grew");
