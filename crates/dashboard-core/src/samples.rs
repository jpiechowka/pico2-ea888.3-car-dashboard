//! Canonical quantities and source/quality metadata. Numeric validity is separate
//! from vehicle support: a correctly decoded OBD reply is not ECU validation.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::acquisition::AcquisitionOwner;
//! use dashboard_core::samples::{Quality, Quantity, Sample, SensorId, Source};
//! let mut demo = AcquisitionOwner::demo();
//! let reading = Sample {
//!     value: Quantity::BoostBar(0.0),
//!     received_at_ms: 0,
//!     sequence: 1,
//!     source: Source::Demo,
//! };
//! assert_eq!(
//!     demo.ingest_sample(reading, 0),
//!     Ok(()),
//!     "admit a real zero in the simulation"
//! );
//! let snapshot = demo.snapshot();
//! assert_eq!(
//!     snapshot.value_at(SensorId::Boost, 500),
//!     Some(0.0),
//!     "inclusive age limit"
//! );
//! assert_eq!(
//!     snapshot.quality(SensorId::Boost, 501),
//!     Quality::Stale,
//!     "expired"
//! );
//! assert_eq!(
//!     snapshot.value_at(SensorId::Boost, 501),
//!     None,
//!     "no stale number"
//! );
//! ```
/// Explicit data provenance mode; transport loss never selects synthetic data.
///
/// # Examples
///
/// ```
/// use dashboard_core::samples::{DataMode, SensorId, Source};
/// let synthetic = Source::Demo;
/// assert!(
///     synthetic.matches(SensorId::Oil, DataMode::Demo),
///     "synthetic session"
/// );
/// assert!(
///     !synthetic.matches(SensorId::Oil, DataMode::Vehicle),
///     "no fallback to simulated data"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataMode {
    /// Source-checked vehicle samples; compatibility/qualification remains external.
    Vehicle,
    /// Synthetic samples used for preview/demo with separate source admission.
    Demo,
}

/// Stable canonical channel order used by eight-element acquisition arrays.
///
/// # Examples
///
/// ```
/// use dashboard_config::Channel;
/// use dashboard_core::samples::SensorId;
/// let channels = SensorId::ALL.map(SensorId::channel);
/// assert_eq!(
///     channels.first(),
///     Some(&Channel::Boost),
///     "relative boost first"
/// );
/// assert_eq!(channels.last(), Some(&Channel::Lambda), "lambda last");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum SensorId {
    /// Gauge pressure in bar relative to ambient, not absolute manifold pressure.
    Boost,
    /// Engine oil temperature in degrees Celsius.
    Oil,
    /// Engine coolant temperature in degrees Celsius.
    Water,
    /// Transmission oil temperature in degrees Celsius; no vehicle source inferred.
    Dsg,
    /// Intake air temperature in degrees Celsius.
    Iat,
    /// Exhaust temperature in degrees Celsius; no physical sensor location inferred.
    Egt,
    /// ECU/control-module supply volts, not a direct battery-terminal measurement.
    Battery,
    /// Dimensionless lambda ratio; AFR conversion requires a fuel assumption.
    Lambda,
}

impl SensorId {
    /// Complete array-index order; discriminants index this array and snapshot fields.
    pub const ALL: [Self; 8] = [
        Self::Boost,
        Self::Oil,
        Self::Water,
        Self::Dsg,
        Self::Iat,
        Self::Egt,
        Self::Battery,
        Self::Lambda,
    ];

    /// Return the element of `values` for this sensor in canonical channel order.
    /// Each sensor selects a distinct array position without runtime index arithmetic.
    ///
    /// After each lane receives its index, the lambda lane reads back seven.
    /// See [`canonical_lanes_round_trip`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/samples.rs).
    pub(crate) const fn lane<T>(
        self,
        values: &[T; 8],
    ) -> &T {
        match self {
            Self::Boost => &values[0],
            Self::Oil => &values[1],
            Self::Water => &values[2],
            Self::Dsg => &values[3],
            Self::Iat => &values[4],
            Self::Egt => &values[5],
            Self::Battery => &values[6],
            Self::Lambda => &values[7],
        }
    }

    /// Return an exclusive reference to this sensor's element in `values`.
    /// Its position is the same as for [`Self::lane`].
    ///
    /// Writing to the oil lane leaves the coolant lane available for its own index.
    /// See [`canonical_lanes_round_trip`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/samples.rs).
    pub(crate) const fn lane_mut<T>(
        self,
        values: &mut [T; 8],
    ) -> &mut T {
        match self {
            Self::Boost => &mut values[0],
            Self::Oil => &mut values[1],
            Self::Water => &mut values[2],
            Self::Dsg => &mut values[3],
            Self::Iat => &mut values[4],
            Self::Egt => &mut values[5],
            Self::Battery => &mut values[6],
            Self::Lambda => &mut values[7],
        }
    }

    /// Returns the corresponding configuration channel without changing units.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Channel;
    /// use dashboard_core::samples::SensorId;
    /// assert_eq!(
    ///     SensorId::Water.channel(),
    ///     Channel::Water,
    ///     "coolant configuration"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use the configuration channel corresponding to this sensor"]
    pub const fn channel(self) -> dashboard_config::Channel {
        use dashboard_config::Channel;
        match self {
            Self::Boost => Channel::Boost,
            Self::Oil => Channel::Oil,
            Self::Water => Channel::Water,
            Self::Dsg => Channel::Dsg,
            Self::Iat => Channel::Iat,
            Self::Egt => Channel::Egt,
            Self::Battery => Channel::Battery,
            Self::Lambda => Channel::Lambda,
        }
    }

    /// Returns the runtime channel corresponding exactly to configuration `channel`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Channel;
    /// use dashboard_core::samples::SensorId;
    /// assert_eq!(
    ///     SensorId::from_channel(Channel::Battery),
    ///     SensorId::Battery,
    ///     "module supply"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use the sensor selected by the configured channel"]
    pub const fn from_channel(channel: dashboard_config::Channel) -> Self {
        use dashboard_config::Channel;
        match channel {
            Channel::Boost => Self::Boost,
            Channel::Oil => Self::Oil,
            Channel::Water => Self::Water,
            Channel::Dsg => Self::Dsg,
            Channel::Iat => Self::Iat,
            Channel::Egt => Self::Egt,
            Channel::Battery => Self::Battery,
            Channel::Lambda => Self::Lambda,
        }
    }

    /// Returns the short static dashboard label, distinguishing relative boost and ECU volts.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::samples::SensorId;
    /// assert_eq!(
    ///     SensorId::Boost.label(),
    ///     "BOOST REL",
    ///     "pressure relative to ambient"
    /// );
    /// assert_eq!(SensorId::Battery.label(), "ECU V", "reported supply");
    /// ```
    #[inline]
    #[must_use = "Use the sensor label to identify the displayed quantity"]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Boost => "BOOST REL",
            Self::Oil => "OIL",
            Self::Water => "COOL",
            Self::Dsg => "DSG OIL",
            Self::Iat => "IAT",
            Self::Egt => "EGT",
            Self::Battery => "ECU V",
            Self::Lambda => "LAMBDA",
        }
    }

    /// Provisional presentation limits, not proven vehicle polling rates.
    /// Returns the maximum sample age in milliseconds for this channel.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::samples::SensorId;
    /// assert_eq!(SensorId::Boost.stale_after_ms(), 500, "relative pressure");
    /// assert_eq!(SensorId::Battery.stale_after_ms(), 2_000, "module voltage");
    /// ```
    #[inline]
    #[must_use = "Apply this sensor's maximum presentation age"]
    pub const fn stale_after_ms(self) -> u64 { u64::from(self.channel().freshness_cap()) }
}

/// Availability classification; a retained last-good value does not imply validity.
///
/// # Examples
///
/// ```
/// use dashboard_core::samples::{Quality, SampleMeta, SensorId};
/// let initial = SampleMeta::UNKNOWN;
/// assert_eq!(
///     initial.quality_at(SensorId::Oil, 0),
///     Quality::Unknown,
///     "no observation yet"
/// );
/// assert_ne!(
///     Quality::Unsupported.label(),
///     Quality::TransportError.label(),
///     "absence and link failure differ"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    /// No qualified sample or more specific failure has been observed.
    Unknown,
    /// Accepted value, subject to effective freshness/source checks at presentation.
    Valid,
    /// Previously accepted sample exceeded its effective age limit.
    Stale,
    /// Required capability/source is unavailable or not admitted.
    Unsupported,
    /// Link/session failure prevents using the retained sample.
    TransportError,
    /// Payload/value or timestamp consistency failed validation.
    InvalidPayload,
}

impl Quality {
    /// Returns the short diagnostic label; unavailable states are distinct from zero.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::samples::{Quality, SampleMeta};
    /// assert_eq!(SampleMeta::UNKNOWN.quality.label(), "NO DATA", "no sample");
    /// assert_eq!(
    ///     Quality::InvalidPayload.label(),
    ///     "INVALID",
    ///     "a rejected number"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use the label to explain the sample's availability"]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Unknown => "NO DATA",
            Self::Valid => "VALID",
            Self::Stale => "STALE",
            Self::Unsupported => "N/A",
            Self::TransportError => "LINK ERR",
            Self::InvalidPayload => "INVALID",
        }
    }
}

/// Typed provenance admitted independently from numeric and freshness validity.
///
/// # Examples
///
/// ```
/// use dashboard_core::samples::{DataMode, SensorId, Source};
/// let pressure = Source::ObdMapDifference { ecu: 0x7E8 };
/// assert!(
///     pressure.matches(SensorId::Boost, DataMode::Vehicle),
///     "derived relative pressure"
/// );
/// assert!(
///     !pressure.matches(SensorId::Dsg, DataMode::Vehicle),
///     "no transmission oil source"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// No source known; never admits a live numeric value.
    Unknown,
    /// Shared synthetic generator/fixture, admitted only in Demo mode.
    Demo,
    /// Generic OBD parameter from an 11-bit diagnostic responder.
    Obd {
        /// Response CAN ID; source matching accepts only 0x7E8..=0x7EF.
        ecu: u16,
        /// Service-01 PID matched to the canonical quantity by the allowlist.
        pid: u8,
    },
    /// Gauge pressure derived from same-ECU MAP and ambient pressure, with
    /// freshness/skew and MAP saturation checked by the decoder.
    ObdMapDifference {
        /// Common responder for both pressure inputs, in 0x7E8..=0x7EF.
        ecu: u16,
    },
}

impl Source {
    /// Returns whether provenance is allowed for `sensor` in explicit `mode`.
    /// Vehicle supports the listed temperature/voltage/wideband PIDs and derived
    /// boost only; Demo accepts only Demo. Does not establish decoder scaling,
    /// configured-source selection, operating context or exact ECU compatibility.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::samples::{DataMode, SensorId, Source};
    /// let coolant = Source::Obd {
    ///     ecu: 0x7EF,
    ///     pid: 0x05,
    /// };
    /// assert!(
    ///     coolant.matches(SensorId::Water, DataMode::Vehicle),
    ///     "upper responder bound"
    /// );
    /// assert!(
    ///     !coolant.matches(SensorId::Oil, DataMode::Vehicle),
    ///     "wrong quantity"
    /// );
    /// let outside = Source::Obd {
    ///     ecu: 0x7F0,
    ///     pid: 0x05,
    /// };
    /// assert!(
    ///     !outside.matches(SensorId::Water, DataMode::Vehicle),
    ///     "responder outside range"
    /// );
    /// ```
    #[inline]
    #[must_use = "Check the source against both the channel and the acquisition mode"]
    pub fn matches(
        self,
        sensor: SensorId,
        mode: DataMode,
    ) -> bool {
        match (mode, self, sensor) {
            (DataMode::Demo, Self::Demo, _) => true,
            (DataMode::Vehicle, Self::ObdMapDifference { ecu }, SensorId::Boost) => (0x7E8..=0x7EF).contains(&ecu),
            (DataMode::Vehicle, Self::Obd { ecu, pid }, channel) if (0x7E8..=0x7EF).contains(&ecu) => {
                matches!(
                    (channel, pid),
                    (SensorId::Water, 0x05)
                        | (SensorId::Iat, 0x0F)
                        | (SensorId::Oil, 0x5C)
                        | (SensorId::Battery, 0x42)
                        | (SensorId::Lambda, 0x24 | 0x34)
                )
            }
            _ => false,
        }
    }
}

/// Canonical numeric payload before validation.
///
/// Ingestion checks representability. Protocol decoders own physical and scaling
/// bounds. The constructors accept nonfinite values.
///
/// # Examples
///
/// ```
/// use dashboard_core::samples::{Quantity, SensorId};
/// let vacuum = Quantity::BoostBar(-0.25);
/// assert_eq!(vacuum.sensor(), SensorId::Boost, "relative pressure");
/// assert!(vacuum.value().is_sign_negative(), "vacuum keeps its sign");
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Quantity {
    /// Manifold pressure relative to ambient; negative vacuum is representable.
    BoostBar(
        /// Relative pressure in bar.
        f32,
    ),
    /// Engine oil temperature.
    EngineOilC(
        /// Degrees Celsius.
        f32,
    ),
    /// Engine coolant temperature.
    CoolantC(
        /// Degrees Celsius.
        f32,
    ),
    /// Transmission oil temperature; no source capability is implied.
    TransmissionOilC(
        /// Degrees Celsius.
        f32,
    ),
    /// Intake air temperature.
    IntakeC(
        /// Degrees Celsius.
        f32,
    ),
    /// Exhaust temperature, whose physical location is source-dependent.
    ExhaustC(
        /// Degrees Celsius.
        f32,
    ),
    /// Reported control-module supply potential.
    ModuleVolts(
        /// Volts.
        f32,
    ),
    /// Fuel-independent canonical mixture ratio, not a derived AFR.
    Lambda(
        /// Dimensionless lambda value.
        f32,
    ),
}

impl Quantity {
    /// Returns the canonical destination channel selected by this quantity variant.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::samples::{Quantity, SensorId};
    /// let oil = Quantity::TransmissionOilC(80.0);
    /// assert_eq!(
    ///     oil.sensor(),
    ///     SensorId::Dsg,
    ///     "gearbox and engine oil have separate lanes"
    /// );
    /// ```
    #[inline]
    #[must_use = "Route the quantity to its canonical sensor"]
    pub const fn sensor(self) -> SensorId {
        match self {
            Self::BoostBar(_) => SensorId::Boost,
            Self::EngineOilC(_) => SensorId::Oil,
            Self::CoolantC(_) => SensorId::Water,
            Self::TransmissionOilC(_) => SensorId::Dsg,
            Self::IntakeC(_) => SensorId::Iat,
            Self::ExhaustC(_) => SensorId::Egt,
            Self::ModuleVolts(_) => SensorId::Battery,
            Self::Lambda(_) => SensorId::Lambda,
        }
    }

    /// Returns the unchanged numeric payload in the variant's canonical units;
    /// no finite/range/source validation is performed.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::samples::Quantity;
    /// let signed = Quantity::BoostBar(-0.0);
    /// assert_eq!(
    ///     signed.value().to_bits(),
    ///     (-0.0_f32).to_bits(),
    ///     "signed zero survives"
    /// );
    /// let invalid = Quantity::Lambda(f32::NAN);
    /// assert!(invalid.value().is_nan(), "access does not validate");
    /// ```
    #[inline]
    #[must_use = "Validate the raw numeric payload before admitting it"]
    pub const fn value(self) -> f32 {
        match self {
            Self::BoostBar(value)
            | Self::EngineOilC(value)
            | Self::CoolantC(value)
            | Self::TransmissionOilC(value)
            | Self::IntakeC(value)
            | Self::ExhaustC(value)
            | Self::ModuleVolts(value)
            | Self::Lambda(value) => value,
        }
    }
}

/// Typed candidate observation; construction alone does not qualify its value.
///
/// # Examples
///
/// ```
/// use dashboard_core::acquisition::AcquisitionOwner;
/// use dashboard_core::samples::{Quantity, Sample, SampleError, Source};
/// let mut demo = AcquisitionOwner::demo();
/// let sample = Sample {
///     value: Quantity::ModuleVolts(13.5),
///     received_at_ms: 12,
///     sequence: 1,
///     source: Source::Demo,
/// };
/// assert_eq!(
///     demo.ingest_sample(sample, 11),
///     Err(SampleError::Future),
///     "receive time is ahead"
/// );
/// assert_eq!(
///     demo.ingest_sample(sample, 12),
///     Ok(()),
///     "rejection left sequence available"
/// );
/// assert_eq!(
///     demo.ingest_sample(sample, 12),
///     Err(SampleError::OutOfOrder),
///     "cannot replay"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    /// Canonical quantity identifying its sensor and units.
    pub value: Quantity,
    /// Original receive/capture timestamp in monotonic milliseconds.
    pub received_at_ms: u64,
    /// Nonzero strictly increasing per-channel producer sequence.
    pub sequence: u64,
    /// Provenance bound to the decoder/session producing the sample.
    pub source: Source,
}

/// Admission failure for a typed scalar or per-cylinder observation.
///
/// Time, order and source rejections leave acquisition unchanged. A numeric
/// failure consumes the candidate sequence and records invalid quality.
///
/// # Examples
///
/// ```
/// use dashboard_core::acquisition::AcquisitionOwner;
/// use dashboard_core::samples::{Quality, Quantity, Sample, SampleError, SensorId, Source};
/// let mut demo = AcquisitionOwner::demo();
/// let bad = Sample {
///     value: Quantity::EngineOilC(f32::NAN),
///     received_at_ms: 10,
///     sequence: 1,
///     source: Source::Demo,
/// };
/// assert_eq!(
///     demo.ingest_sample(bad, 10),
///     Err(SampleError::InvalidValue),
///     "numeric fault"
/// );
/// assert_eq!(
///     demo.snapshot().quality(SensorId::Oil, 10),
///     Quality::InvalidPayload,
///     "published fault"
/// );
/// assert_eq!(
///     demo.ingest_sample(bad, 10),
///     Err(SampleError::OutOfOrder),
///     "numeric faults consume identity"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleError {
    /// Sample receive time is later than the supplied ingestion clock.
    Future,
    /// Sequence/time is replayed, regressed or older than a known status change.
    OutOfOrder,
    /// Provenance mismatches channel/mode/configuration or changes within a channel.
    Source,
    /// Nonfinite value or one outside the scalar statistics or ignition range.
    InvalidValue,
}

/// Channel metadata published coherently with its retained statistics.
///
/// # Examples
///
/// ```
/// use dashboard_core::samples::{Quality, SampleMeta, SensorId, Source};
/// let meta = SampleMeta {
///     received_at_ms: Some(10),
///     status_at_ms: 10,
///     sequence: 1,
///     source: Source::Demo,
///     quality: Quality::Valid,
/// };
/// assert_eq!(
///     meta.quality_at(SensorId::Boost, 10),
///     Quality::Valid,
///     "consistent sample"
/// );
/// let inconsistent = SampleMeta {
///     status_at_ms: 11,
///     ..meta
/// };
/// assert_eq!(
///     inconsistent.quality_at(SensorId::Boost, 11),
///     Quality::InvalidPayload,
///     "receive and valid status must agree"
/// );
/// let fault = SampleMeta {
///     quality: Quality::TransportError,
///     ..inconsistent
/// };
/// assert_eq!(
///     fault.quality_at(SensorId::Boost, 11),
///     Quality::TransportError,
///     "later fault retained"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SampleMeta {
    /// Timestamp of last accepted good sample, or `None` before one exists.
    pub received_at_ms: Option<u64>,
    /// Last sample/fault status timestamp in monotonic milliseconds.
    pub status_at_ms: u64,
    /// Last consumed typed sample sequence; faults need not advance this counter.
    pub sequence: u64,
    /// Admitted source, including a numerically invalid candidate. Retained through faults.
    pub source: Source,
    /// Stored quality; effective freshness is calculated at the reader's clock.
    pub quality: Quality,
}

impl SampleMeta {
    /// No good sample, source or sequence; zero timestamps are not validity evidence.
    pub const UNKNOWN: Self = Self {
        received_at_ms: None,
        status_at_ms: 0,
        sequence: 0,
        source: Source::Unknown,
        quality: Quality::Unknown,
    };

    /// Returns finite `value` for `sensor` in `mode` only when `sampled_at_ms`
    /// equals the metadata receive time and quality is fresh at `now_ms`, using
    /// the channel age cap. Times are monotonic milliseconds.
    ///
    /// Returns `None` for an absent number, an inconsistent timestamp or sequence,
    /// a mismatched source, an unavailable status or an expired reading.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::samples::{DataMode, Quality, SampleMeta, SensorId, Source};
    /// let meta = SampleMeta {
    ///     received_at_ms: Some(10),
    ///     status_at_ms: 10,
    ///     sequence: 1,
    ///     source: Source::Demo,
    ///     quality: Quality::Valid,
    /// };
    /// let sensor = SensorId::Boost;
    /// assert_eq!(
    ///     meta.value_at(sensor, DataMode::Demo, Some(0.0), Some(10), 11),
    ///     Some(0.0),
    ///     "matching observation"
    /// );
    /// assert_eq!(
    ///     meta.value_at(sensor, DataMode::Demo, Some(0.0), Some(9), 11),
    ///     None,
    ///     "wrong observation time"
    /// );
    /// assert_eq!(
    ///     meta.value_at(sensor, DataMode::Vehicle, Some(0.0), Some(10), 11),
    ///     None,
    ///     "wrong session"
    /// );
    /// ```
    #[inline]
    #[must_use = "Handle the absence of a qualified reading"]
    pub fn value_at(
        self,
        sensor: SensorId,
        mode: DataMode,
        value: Option<f32>,
        sampled_at_ms: Option<u64>,
        now_ms: u64,
    ) -> Option<f32> {
        self.value_with_freshness(sensor, mode, value, sampled_at_ms, now_ms, sensor.stale_after_ms())
    }

    /// Returns finite `value` for `sensor` in `mode` at monotonic `now_ms` only
    /// when source matches, stored quality is Valid, and `sampled_at_ms` equals
    /// the last-good timestamp. `freshness_ms` may tighten but never extend the
    /// channel cap. Returns `None` on any failed check without altering metadata.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::samples::{DataMode, Quality, SampleMeta, SensorId, Source};
    /// let meta = SampleMeta {
    ///     received_at_ms: Some(10),
    ///     status_at_ms: 10,
    ///     sequence: 1,
    ///     source: Source::Demo,
    ///     quality: Quality::Valid,
    /// };
    /// let sensor = SensorId::Battery;
    /// assert_eq!(
    ///     meta.value_with_freshness(sensor, DataMode::Demo, Some(13.5), Some(10), 60, 50),
    ///     Some(13.5),
    ///     "exact age"
    /// );
    /// assert_eq!(
    ///     meta.value_with_freshness(sensor, DataMode::Demo, Some(13.5), Some(10), 61, 50),
    ///     None,
    ///     "configured cap"
    /// );
    /// assert_eq!(
    ///     meta.value_with_freshness(
    ///         sensor,
    ///         DataMode::Demo,
    ///         Some(f32::INFINITY),
    ///         Some(10),
    ///         60,
    ///         50
    ///     ),
    ///     None,
    ///     "nonfinite input"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use only values within the effective freshness limit"]
    pub fn value_with_freshness(
        self,
        sensor: SensorId,
        mode: DataMode,
        value: Option<f32>,
        sampled_at_ms: Option<u64>,
        now_ms: u64,
        freshness_ms: u64,
    ) -> Option<f32> {
        if self.quality_with_freshness(sensor, now_ms, freshness_ms) != Quality::Valid
            || !self.source.matches(sensor, mode)
            || sampled_at_ms != self.received_at_ms
        {
            return None;
        }
        value.filter(|number| number.is_finite())
    }

    /// Returns effective quality for `sensor` at monotonic `now_ms` milliseconds
    /// using its presentation cap; retained non-Valid quality is never promoted.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::samples::{Quality, SampleMeta, SensorId, Source};
    /// let meta = SampleMeta {
    ///     received_at_ms: Some(10),
    ///     status_at_ms: 10,
    ///     sequence: 1,
    ///     source: Source::Demo,
    ///     quality: Quality::Valid,
    /// };
    /// let sensor = SensorId::Boost;
    /// assert_eq!(
    ///     meta.quality_at(sensor, 9),
    ///     Quality::InvalidPayload,
    ///     "future receipt"
    /// );
    /// let missing_id = SampleMeta {
    ///     sequence: 0,
    ///     ..meta
    /// };
    /// assert_eq!(
    ///     missing_id.quality_at(sensor, 10),
    ///     Quality::InvalidPayload,
    ///     "zero is not a producer identity"
    /// );
    /// ```
    #[inline]
    #[must_use = "Read the effective status at the presentation clock"]
    pub fn quality_at(
        self,
        sensor: SensorId,
        now_ms: u64,
    ) -> Quality {
        self.quality_with_freshness(sensor, now_ms, sensor.stale_after_ms())
    }

    /// Returns effective quality for `sensor` at monotonic `now_ms` milliseconds,
    /// capped by both `freshness_ms` and the channel policy.
    ///
    /// This checks time and status only. Use [`Self::value_with_freshness`] to
    /// check provenance and the corresponding numeric observation as well.
    ///
    /// A stored `Valid` reading requires a nonzero sequence, matching receipt and
    /// status times, and a receipt no later than the reader clock. Inconsistent
    /// metadata yields `InvalidPayload`. Age above the inclusive cap yields
    /// `Stale`. Other stored qualities pass through unchanged, so a fault can
    /// have a later status time than the last good value.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::samples::{Quality, SampleMeta, SensorId, Source};
    /// let meta = SampleMeta {
    ///     received_at_ms: Some(10),
    ///     status_at_ms: 10,
    ///     sequence: 1,
    ///     source: Source::Demo,
    ///     quality: Quality::Valid,
    /// };
    /// let sensor = SensorId::Boost;
    /// assert_eq!(
    ///     meta.quality_with_freshness(sensor, 510, u64::MAX),
    ///     Quality::Valid,
    ///     "500 ms inclusive"
    /// );
    /// assert_eq!(
    ///     meta.quality_with_freshness(sensor, 511, u64::MAX),
    ///     Quality::Stale,
    ///     "cannot extend channel limit"
    /// );
    /// ```
    #[inline]
    #[must_use = "Apply both the configured age and the channel cap to the status"]
    pub fn quality_with_freshness(
        self,
        sensor: SensorId,
        now_ms: u64,
        freshness_ms: u64,
    ) -> Quality {
        if self.quality != Quality::Valid {
            return self.quality;
        }
        // Both admission paths publish these fields together. Imported or
        // edited snapshots can otherwise present an impossible "valid" zero.
        if self.sequence == 0 || self.received_at_ms != Some(self.status_at_ms) {
            return Quality::InvalidPayload;
        }
        match self.received_at_ms.and_then(|at| now_ms.checked_sub(at)) {
            Some(age) if age <= sensor.stale_after_ms().min(freshness_ms) => Quality::Valid,
            Some(_) => Quality::Stale,
            None => Quality::InvalidPayload,
        }
    }
}

#[cfg(test)]
/// Inconsistent metadata must not turn a retained value into a live reading.
mod tests {
    use super::*;

    /// Each sensor must address the same lane for immutable and exclusive access.
    ///
    /// # Panics
    /// If either mapping drifts from canonical order or aliases another channel.
    #[test]
    fn canonical_lanes_round_trip() {
        let mut lanes = [None; 8];
        for (index, sensor) in SensorId::ALL.into_iter().enumerate() {
            assert_eq!(sensor.channel().index(), index, "{sensor:?}");
            let entry = sensor.lane_mut(&mut lanes);
            assert_eq!(*entry, None);
            *entry = Some(index);
        }
        for (index, sensor) in SensorId::ALL.into_iter().enumerate() {
            assert_eq!(*sensor.lane(&lanes), Some(index));
            assert_eq!(lanes.get(index), Some(&Some(index)));
        }
    }

    /// A valid reading always has one nonzero sequence and one consistent time.
    /// A transport fault keeps its own later timestamp and quality.
    ///
    /// # Panics
    /// If impossible metadata admits a number or a real time-zero sample is lost.
    #[test]
    fn contradictory_valid_metadata_cannot_publish() {
        let start = SampleMeta {
            received_at_ms: Some(0),
            status_at_ms: 0,
            sequence: 1,
            source: Source::Demo,
            quality: Quality::Valid,
        };
        let read =
            |meta: SampleMeta| meta.value_at(SensorId::Boost, DataMode::Demo, Some(0.0), meta.received_at_ms, 10);
        assert_eq!(read(start), Some(0.0));
        for inconsistent in [
            SampleMeta {
                status_at_ms: 11,
                ..start
            },
            SampleMeta {
                status_at_ms: 1,
                ..start
            },
            SampleMeta {
                received_at_ms: Some(1),
                ..start
            },
            SampleMeta { sequence: 0, ..start },
        ] {
            assert_eq!(read(inconsistent), None, "{inconsistent:?}");
            assert_eq!(inconsistent.quality_at(SensorId::Boost, 10), Quality::InvalidPayload);
        }
        let fault = SampleMeta {
            status_at_ms: 9,
            quality: Quality::TransportError,
            ..start
        };
        assert_eq!(read(fault), None);
        assert_eq!(fault.quality_at(SensorId::Boost, 10), Quality::TransportError);
    }
}
