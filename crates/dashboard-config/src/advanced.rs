//! Presentation and warning schema introduced in v4 and retained in the current payload.
//! Bounded wire adapters preserve declaration order without allocation-dependent serde flattening.
use core::str;

use serde::de::Error as _;
use serde::ser::SerializeStruct as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{Channel, Color};

/// Display units only; validation rejects combinations incompatible with the measurement channel.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Channel, Readout};
/// assert!(
///     Readout::FollowBoost.compatible(Channel::Boost),
///     "unit toggle applies to boost"
/// );
/// ```
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Readout {
    /// Temperature in degrees Celsius.
    Celsius,
    /// Temperature converted to degrees Fahrenheit.
    Fahrenheit,
    /// Pressure follows the runtime bar/PSI toggle.
    FollowBoost,
    /// Fixed bar display, unaffected by the toggle.
    Bar,
    /// Fixed PSI display, unaffected by the toggle.
    Psi,
    /// Fixed kilopascal display.
    Kpa,
    /// ECU supply voltage in volts.
    Volts,
    /// Dimensionless lambda without a fuel conversion.
    Lambda,
    /// Fuel-assumption-derived equivalent AFR.
    Afr,
    /// Lambda primary readout with equivalent AFR decoration.
    LambdaAndAfr,
    /// Four signed correction numbers in degrees.
    IgnitionNumeric,
    /// Four raw-sign statuses: negative is RET, otherwise OK for fresh samples.
    IgnitionStatus,
    /// Four simultaneous raw-sign statuses and signed correction numbers.
    IgnitionStatusAndNumber,
}
/// Ignition warning text layout; the shared threshold, dwell and message remain in `WarningSettings`.
///
/// # Examples
///
/// ```
/// use dashboard_config::{AdvancedDisplay, IgnitionWarningPresentation};
/// assert_eq!(
///     AdvancedDisplay::for_ignition().ignition_warning,
///     IgnitionWarningPresentation::Global,
///     "one group warning by default"
/// );
/// ```
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum IgnitionWarningPresentation {
    /// One configured message for any qualifying cylinder; required for scalar widgets.
    Global,
    /// One bounded line per affected fresh cylinder, prefixing the shared configured message.
    CylinderLines,
}
/// Optional second pressure unit; active visibility additionally depends on widget capabilities.
///
/// # Examples
///
/// ```
/// use dashboard_config::{AdvancedDisplay, Channel, Secondary};
/// assert_eq!(
///     AdvancedDisplay::for_channel(Channel::Boost, false).secondary,
///     Secondary::None,
///     "secondary pressure starts hidden"
/// );
/// ```
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Secondary {
    /// No secondary pressure readout.
    None,
    /// Secondary bar readout.
    Bar,
    /// Secondary PSI readout.
    Psi,
    /// Secondary kilopascal readout.
    Kpa,
}
/// Extremum selected for gauge peak indication; raw statistics remain independent of smoothing.
///
/// # Examples
///
/// ```
/// use dashboard_config::{AdvancedDisplay, Channel, PeakSelection};
/// assert_eq!(
///     AdvancedDisplay::for_channel(Channel::Oil, false).peak_mode,
///     PeakSelection::Off,
///     "no initial peak marker"
/// );
/// ```
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PeakSelection {
    /// No peak marker.
    Off,
    /// Indicate the retained maximum.
    Maximum,
    /// Indicate the retained minimum.
    Minimum,
}
/// Gauge reference decoration; none of these modes establishes an ECU target.
///
/// # Examples
///
/// ```
/// use dashboard_config::{AdvancedDisplay, ReferenceMode};
/// assert_eq!(
///     AdvancedDisplay::for_ignition().reference_mode,
///     ReferenceMode::Off,
///     "the four-cylinder group has no reference marker"
/// );
/// ```
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReferenceMode {
    /// No reference marker.
    Off,
    /// Canonical zero marker where visible in the gauge span.
    Zero,
    /// Explicit finite channel-domain reference value.
    Manual,
}
/// Warning presentation ordering; severity labels do not qualify thresholds or measurements.
///
/// # Examples
///
/// ```
/// use dashboard_config::{AdvancedWarning, Priority};
/// assert_eq!(
///     AdvancedWarning::default().priority,
///     Priority::Normal,
///     "default warning priority"
/// );
/// ```
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Priority {
    /// Lowest presentation priority.
    Low,
    /// Default presentation priority.
    Normal,
    /// Elevated presentation priority.
    High,
    /// Highest presentation priority.
    Critical,
}

impl Readout {
    /// Return whether this readout represents `channel`, including the independent cylinder group.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Readout, WidgetChannel};
    /// assert!(
    ///     Readout::IgnitionNumeric.compatible_widget(WidgetChannel::IgnitionRetard),
    ///     "group supports degrees"
    /// );
    /// assert!(
    ///     !Readout::Celsius.compatible_widget(WidgetChannel::IgnitionRetard),
    ///     "no temperature conversion"
    /// );
    /// ```
    #[inline]
    #[must_use = "check the widget selector before choosing units"]
    pub const fn compatible_widget(
        self,
        channel: crate::WidgetChannel,
    ) -> bool {
        match channel.scalar() {
            Some(scalar) => self.compatible(scalar),
            None => {
                matches!(
                    self,
                    Self::IgnitionNumeric | Self::IgnitionStatus | Self::IgnitionStatusAndNumber
                )
            }
        }
    }

    /// Return whether this mode includes any fuel-assumption-derived AFR output.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Readout;
    /// assert!(
    ///     Readout::LambdaAndAfr.includes_afr(),
    ///     "dual readout includes AFR"
    /// );
    /// assert!(
    ///     !Readout::Lambda.includes_afr(),
    ///     "lambda alone has no conversion"
    /// );
    /// ```
    #[inline]
    #[must_use = "keep the AFR mirror synchronized with the readout"]
    pub const fn includes_afr(self) -> bool { matches!(self, Self::Afr | Self::LambdaAndAfr) }

    /// Return whether these units can represent `channel`; no value conversion occurs.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Channel, Readout};
    /// assert!(
    ///     Readout::Fahrenheit.compatible(Channel::Water),
    ///     "coolant temperature"
    /// );
    /// assert!(
    ///     !Readout::Fahrenheit.compatible(Channel::Battery),
    ///     "not voltage"
    /// );
    /// ```
    #[inline]
    #[must_use = "check scalar compatibility before selecting units"]
    pub const fn compatible(
        self,
        channel: Channel,
    ) -> bool {
        match channel {
            Channel::Boost => matches!(self, Self::FollowBoost | Self::Bar | Self::Psi | Self::Kpa),
            Channel::Battery => matches!(self, Self::Volts),
            Channel::Lambda => matches!(self, Self::Lambda | Self::Afr | Self::LambdaAndAfr),
            Channel::Oil | Channel::Water | Channel::Dsg | Channel::Iat | Channel::Egt => {
                matches!(self, Self::Celsius | Self::Fahrenheit)
            }
        }
    }
}

/// Printable ASCII label. Only unused slots in [`BandSet`] lack a label buffer.
/// An active band with no text still owns a buffer containing five zero bytes.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Band, BandLabel};
/// let label: BandLabel = Band::EMPTY.text;
/// assert_eq!(label, Band::EMPTY.text, "empty labels are stable");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BandLabel {
    /// Up to five non-NUL bytes followed by zeroes, absent only in private trailing storage.
    bytes: Option<[u8; 5]>,
}

/// Up to three contiguous bands. Replace the whole set using [`AdvancedDisplay::set_bands`].
///
/// # Examples
///
/// ```
/// use dashboard_config::{AdvancedDisplay, BandSet};
/// let display = AdvancedDisplay::for_ignition();
/// let bands: BandSet = display.band_set;
/// assert_eq!(
///     bands,
///     AdvancedDisplay::for_ignition().band_set,
///     "empty sets compare equal"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BandSet {
    /// Active entries start at zero. Inactive entries never escape via the public slice.
    entries: [Band; 3],
}

impl BandSet {
    /// Empty prefix, distinct from three active bands with empty labels.
    const EMPTY: Self = Self {
        entries: [Band {
            text: BandLabel { bytes: None },
            ..Band::EMPTY
        }; 3],
    };
}

/// One bounded gauge band. Constructor validates its label only; full admission checks endpoints/contrast.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Band, Color};
/// let candidate = Band::new(1.0, 2.0, Color(0xFFFF), "HOT");
/// assert_eq!(
///     candidate.as_ref().map(Band::label),
///     Ok("HOT"),
///     "label retained"
/// );
/// ```
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    /// Lower canonical endpoint, finite and below `max` after configuration admission.
    pub min: f32,
    /// Upper canonical endpoint; adjacent bands may touch but may not overlap.
    pub max: f32,
    /// RGB565 band color, required to contrast with the gauge track.
    pub color: Color,
    /// Optional display label with structural validation retained on replacement.
    pub text: BandLabel,
}
impl Band {
    /// Blank candidate with an active empty label. Admission still rejects equal zero endpoints.
    pub const EMPTY: Self = Self {
        min: 0.0,
        max: 0.0,
        color: Color(0),
        text: BandLabel { bytes: Some([0; 5]) },
    };

    /// Return a band with `min`, `max`, `color` and validated optional ASCII `label`.
    /// Label errors return `ErrorCode::Text`; endpoint/channel/contrast checks are deferred to admission.
    ///
    /// # Errors
    /// Returns [`crate::ErrorCode::Text`] if a nonempty label exceeds five printable ASCII bytes or contains only
    /// spaces.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Band, Color, ErrorCode};
    /// assert_eq!(
    ///     Band::new(1.0, 2.0, Color(0), "      "),
    ///     Err(ErrorCode::Text),
    ///     "oversized title"
    /// );
    /// assert_eq!(
    ///     Band::new(1.0, 2.0, Color(0), "LIMIT")
    ///         .as_ref()
    ///         .map(Band::label),
    ///     Ok("LIMIT"),
    ///     "five bytes fit"
    /// );
    /// ```
    #[inline]
    pub fn new(
        min: f32,
        max: f32,
        color: Color,
        label: &str,
    ) -> Result<Self, crate::ErrorCode> {
        let mut band = Self {
            min,
            max,
            color,
            ..Self::EMPTY
        };
        band.set_label(label)?;
        Ok(band)
    }

    /// Return the active zero-to-five-byte label; safe constructors preserve UTF-8/length invariants.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Band, Color};
    /// let band = Band::new(1.0, 2.0, Color(0), "AC ");
    /// assert!(
    ///     band.as_ref().is_ok_and(|value| Band::label(value) == "AC "),
    ///     "trailing ASCII spaces are preserved"
    /// );
    /// ```
    #[inline]
    #[must_use = "the label borrows its band"]
    pub fn label(&self) -> &str {
        let Some(bytes) = self.text.bytes.as_ref() else {
            return "";
        };
        // Private construction accepts only printable ASCII. A replacement character
        // makes any invariant breach visible and is never admitted on re-import.
        str::from_utf8(bytes).unwrap_or("\u{fffd}").trim_end_matches('\0')
    }

    /// Replace with `label`, allowing empty or at most five printable ASCII bytes, never all spaces.
    /// Returns `Text` without modifying prior bytes on rejection; success clears unused storage.
    ///
    /// # Errors
    /// Returns [`crate::ErrorCode::Text`] on invalid text without replacing the label.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Band, ErrorCode};
    /// let mut band = Band::EMPTY;
    /// assert_eq!(band.set_label("LOW"), Ok(()), "valid label");
    /// assert_eq!(band.set_label(" "), Err(ErrorCode::Text), "blank label");
    /// assert_eq!(band.label(), "LOW", "failed edit is atomic");
    /// ```
    #[inline]
    pub fn set_label(
        &mut self,
        label: &str,
    ) -> Result<(), crate::ErrorCode> {
        if label.len() > 5
            || !label.bytes().all(|byte| (32..=126).contains(&byte))
            || (!label.is_empty() && label.bytes().all(|byte| byte == b' '))
        {
            return Err(crate::ErrorCode::Text);
        }
        let mut bytes = [0; 5];
        let target = bytes.get_mut(..label.len()).ok_or(crate::ErrorCode::Text)?;
        target.copy_from_slice(label.as_bytes());
        self.text = BandLabel { bytes: Some(bytes) };
        Ok(())
    }
}
impl Serialize for Band {
    /// Write the four-field logical band to `serializer`; returns serializer output/error, omitting storage padding.
    ///
    /// A LOW band and critical warning survive owned and in-place admission in
    /// [`current_corpus_matches_owned_decode_and_every_truncated_prefix`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/slot.rs).
    #[inline]
    fn serialize<S>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut fields = serializer.serialize_struct("Band", 4)?;
        fields.serialize_field("min", &self.min)?;
        fields.serialize_field("max", &self.max)?;
        fields.serialize_field("color", &self.color)?;
        fields.serialize_field("label", self.label())?;
        fields.end()
    }
}
impl<'de> Deserialize<'de> for Band {
    /// Read a bounded band from `deserializer`; returns shape/label errors, with numeric admission deferred.
    ///
    /// A LOW band and critical warning survive owned and in-place admission in
    /// [`current_corpus_matches_owned_decode_and_every_truncated_prefix`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/slot.rs).
    #[inline]
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        /// Four-field wire shape; string capacity is enforced before label construction.
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            /// Candidate lower canonical endpoint.
            min: f32,
            /// Candidate upper canonical endpoint.
            max: f32,
            /// RGB565 band color.
            color: Color,
            /// Optional printable label, at most five UTF-8 bytes before ASCII validation.
            label: heapless::String<5>,
        }
        let wire = Wire::deserialize(deserializer)?;
        Self::new(wire.min, wire.max, wire.color, &wire.label).map_err(|code| {
            D::Error::custom(core::format_args!(
                "band label must be printable ASCII, at most five bytes and non-space if nonempty ({code:?})"
            ))
        })
    }
}

/// Fixed 64-byte presentation extension with at most three inline bands.
/// Safe mutators preserve collection/label invariants; whole-config validation admits numeric semantics.
///
/// # Examples
///
/// ```
/// use dashboard_config::{AdvancedDisplay, Channel, Readout};
/// let display = AdvancedDisplay::for_channel(Channel::Boost, false);
/// assert_eq!(
///     display.readout,
///     Readout::FollowBoost,
///     "use the dashboard pressure toggle"
/// );
/// ```
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AdvancedDisplay {
    /// Fixed storage containing only structurally checked active labels.
    pub band_set: BandSet,
    /// Canonical reference value; always finite and channel-bounded in manual mode.
    pub reference: f32,
    /// Smoothing time constant: zero disables, otherwise 50..=5,000 milliseconds.
    pub smoothing_ms: u16,
    /// Peak indicator hold, 100..=60,000 milliseconds.
    pub peak_hold_ms: u16,
    /// Primary display units; compatible with the channel after admission.
    pub readout: Readout,
    /// Optional secondary pressure units; non-boost channels require `None`.
    pub secondary: Secondary,
    /// Selected extremum marker, independent of raw warning evaluation.
    pub peak_mode: PeakSelection,
    /// Reference-marker policy; manual values are not ECU targets.
    pub reference_mode: ReferenceMode,
    /// Ignition popup layout; scalar widgets require Global. Does not alter shared warning evaluation.
    pub ignition_warning: IgnitionWarningPresentation,
}
impl AdvancedDisplay {
    /// Return four-cylinder defaults without scalar features; one-decimal precision belongs to `DisplayOptions`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{AdvancedDisplay, Readout};
    /// assert_eq!(
    ///     AdvancedDisplay::for_ignition().readout,
    ///     Readout::IgnitionStatusAndNumber,
    ///     "show both status and degrees"
    /// );
    /// ```
    #[inline]
    #[must_use = "apply these defaults to a four-cylinder tile"]
    pub const fn for_ignition() -> Self {
        Self {
            band_set: BandSet::EMPTY,
            reference: 0.0,
            smoothing_ms: 0,
            peak_hold_ms: 750,
            readout: Readout::IgnitionStatusAndNumber,
            secondary: Secondary::None,
            peak_mode: PeakSelection::Off,
            reference_mode: ReferenceMode::Off,
            ignition_warning: IgnitionWarningPresentation::Global,
        }
    }

    /// Return defaults for `channel`; `afr` adds AFR only for lambda.
    /// Bands/smoothing/markers are off and peak hold is 750 ms; numeric reference is zero.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{AdvancedDisplay, Channel, Readout};
    /// assert_eq!(
    ///     AdvancedDisplay::for_channel(Channel::Lambda, true).readout,
    ///     Readout::LambdaAndAfr,
    ///     "include AFR by request"
    /// );
    /// assert_eq!(
    ///     AdvancedDisplay::for_channel(Channel::Water, true).readout,
    ///     Readout::Celsius,
    ///     "ignore AFR outside lambda"
    /// );
    /// ```
    #[inline]
    #[must_use = "store the channel-specific display settings"]
    pub const fn for_channel(
        channel: Channel,
        afr: bool,
    ) -> Self {
        Self {
            band_set: BandSet::EMPTY,
            reference: 0.0,
            smoothing_ms: 0,
            peak_hold_ms: 750,
            readout: match channel {
                Channel::Boost => Readout::FollowBoost,
                Channel::Battery => Readout::Volts,
                Channel::Lambda => {
                    if afr {
                        Readout::LambdaAndAfr
                    } else {
                        Readout::Lambda
                    }
                }
                Channel::Oil | Channel::Water | Channel::Dsg | Channel::Iat | Channel::Egt => Readout::Celsius,
            },
            secondary: Secondary::None,
            peak_mode: PeakSelection::Off,
            reference_mode: ReferenceMode::Off,
            ignition_warning: IgnitionWarningPresentation::Global,
        }
    }

    /// Return the zero-to-three active bands, excluding inactive storage.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{AdvancedDisplay, Channel};
    /// let display = AdvancedDisplay::for_channel(Channel::Water, false);
    /// assert!(display.bands().is_empty(), "unused entries remain private");
    /// ```
    #[inline]
    #[must_use = "inspect only the active bands"]
    pub const fn bands(&self) -> &[Band] {
        let mut active = self.band_set.entries.as_slice();
        while let Some((last, prefix)) = active.split_last()
            && last.text.bytes.is_none()
        {
            active = prefix;
        }
        active
    }

    /// Replace active band `index` with `label`, returning precise field context on rejection.
    /// Out-of-range index reports `BandCount`; invalid text reports `BandLabel(index)`.
    /// Failure preserves prior bytes; visibility does not affect edit validity.
    ///
    /// # Errors
    /// Reports an inactive index or invalid text without changing any band.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{AdvancedDisplay, Band, Channel, Field};
    /// let mut display = AdvancedDisplay::for_channel(Channel::Water, false);
    /// assert_eq!(display.set_bands(&[Band::EMPTY]), Ok(()), "one candidate");
    /// assert_eq!(display.set_band_label(0, "WARM"), Ok(()), "active index");
    /// assert!(matches!(display.set_band_label(2, "BAD"),Err(error) if error.field==Field::BandCount),"inactive row");
    /// assert_eq!(
    ///     display
    ///         .set_band_label(1, "HOT")
    ///         .err()
    ///         .map(|error| error.field),
    ///     Some(Field::BandCount),
    ///     "no second band"
    /// );
    /// ```
    #[inline]
    pub fn set_band_label(
        &mut self,
        index: usize,
        label: &str,
    ) -> Result<(), crate::ValidationError> {
        let bounds = crate::ValidationError::new(crate::ErrorCode::Bounds, crate::Field::BandCount);
        let Ok(coordinate) = u8::try_from(index) else {
            return Err(bounds);
        };
        let band = self
            .band_set
            .entries
            .get_mut(index)
            .filter(|band| band.text.bytes.is_some())
            .ok_or(bounds)?;
        band.set_label(label)
            .map_err(|code| crate::ValidationError::new(code, crate::Field::BandLabel(coordinate)))
    }

    /// Copy at most three `bands`, returning a `BandCount` error without mutation if oversized.
    /// Success clears unused entries. Endpoint/order/contrast validation remains a separate admission step.
    ///
    /// # Errors
    /// More than three entries leave the previous set unchanged.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{AdvancedDisplay, Band, Channel, Field};
    /// let mut display = AdvancedDisplay::for_channel(Channel::Water, false);
    /// assert_eq!(
    ///     display.set_bands(&[Band::EMPTY; 3]),
    ///     Ok(()),
    ///     "three candidate slots fit"
    /// );
    /// assert_eq!(
    ///     display
    ///         .set_bands(&[Band::EMPTY; 4])
    ///         .err()
    ///         .map(|error| error.field),
    ///     Some(Field::BandCount),
    ///     "four do not"
    /// );
    /// assert!(matches!(display.set_bands(&[Band::EMPTY;5]),Err(error) if error.field==Field::BandCount),"reject oversize input");
    /// assert_eq!(display.bands().len(), 3, "rejected edits preserve the set");
    /// ```
    #[inline]
    pub fn set_bands(
        &mut self,
        bands: &[Band],
    ) -> Result<(), crate::ValidationError> {
        let mut updated = BandSet::EMPTY;
        let active = updated
            .entries
            .get_mut(..bands.len())
            .ok_or_else(|| crate::ValidationError::new(crate::ErrorCode::Bounds, crate::Field::BandCount))?;
        active.copy_from_slice(bands);
        self.band_set = updated;
        Ok(())
    }
}
impl Serialize for AdvancedDisplay {
    /// Serialize nine logical fields to `serializer`; returns serializer output/error and excludes inactive bands.
    ///
    /// A LOW band and critical warning survive owned and in-place admission in
    /// [`current_corpus_matches_owned_decode_and_every_truncated_prefix`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/slot.rs).
    #[inline]
    fn serialize<S>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut fields = serializer.serialize_struct("AdvancedDisplay", 9)?;
        fields.serialize_field("bands", self.bands())?;
        fields.serialize_field("reference", &self.reference)?;
        fields.serialize_field("smoothing_ms", &self.smoothing_ms)?;
        fields.serialize_field("peak_hold_ms", &self.peak_hold_ms)?;
        fields.serialize_field("readout", &self.readout)?;
        fields.serialize_field("secondary", &self.secondary)?;
        fields.serialize_field("peak_mode", &self.peak_mode)?;
        fields.serialize_field("reference_mode", &self.reference_mode)?;
        fields.serialize_field("ignition_warning", &self.ignition_warning)?;
        fields.end()
    }
}
impl<'de> Deserialize<'de> for AdvancedDisplay {
    /// Deserialize `deserializer` into fixed storage; returns wire/label/capacity errors, deferring semantic
    /// validation.
    ///
    /// A LOW band and critical warning survive owned and in-place admission in
    /// [`current_corpus_matches_owned_decode_and_every_truncated_prefix`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/slot.rs).
    #[inline]
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        // heapless visits one Band at a time. Its length is bounded before the
        // tiny collection is copied; no Widget collection temporary exists.
        /// Bounded logical extension; visits one band at a time before copying the tiny collection.
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            /// At most three candidate bands, with structurally admitted labels.
            bands: heapless::Vec<Band, 3>,
            /// Candidate canonical reference.
            reference: f32,
            /// Candidate smoothing milliseconds.
            smoothing_ms: u16,
            /// Candidate peak-hold milliseconds.
            peak_hold_ms: u16,
            /// Candidate primary units.
            readout: Readout,
            /// Candidate secondary pressure units.
            secondary: Secondary,
            /// Extremum marker selection.
            peak_mode: PeakSelection,
            /// Reference marker selection.
            reference_mode: ReferenceMode,
            /// Required schema-seven ignition popup layout; scalar candidates require Global.
            ignition_warning: IgnitionWarningPresentation,
        }
        let wire = Wire::deserialize(deserializer)?;
        let mut result = Self {
            reference: wire.reference,
            smoothing_ms: wire.smoothing_ms,
            peak_hold_ms: wire.peak_hold_ms,
            readout: wire.readout,
            secondary: wire.secondary,
            peak_mode: wire.peak_mode,
            reference_mode: wire.reference_mode,
            ignition_warning: wire.ignition_warning,
            ..Self::for_channel(Channel::Boost, false)
        };
        result
            .set_bands(&wire.bands)
            .map_err(|error| D::Error::custom(core::format_args!("at most three bands ({error:?})")))?;
        Ok(result)
    }
}

/// Fixed warning extension flattened by the explicit [`crate::WarningSettings`] wire adapter.
///
/// # Examples
///
/// ```
/// use dashboard_config::AdvancedWarning;
/// let warning = AdvancedWarning::DEFAULT;
/// assert_eq!(warning.snooze_s, 0, "snooze starts disabled");
/// assert!(!warning.latch, "warnings initially clear automatically");
/// ```
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdvancedWarning {
    /// Upper trigger edge for window modes; exact positive zero is required otherwise.
    pub trigger_high: f32,
    /// Upper clear edge for window modes; exact positive zero is required otherwise.
    pub clear_high: f32,
    /// Snooze seconds: zero disables, otherwise 5..=900; enabled snooze needs onboard acknowledgment.
    pub snooze_s: u16,
    /// Relative popup ordering only; does not qualify the rule as a safe vehicle alarm.
    pub priority: Priority,
    /// Retain acknowledgment state according to runtime warning policy; requires an onboard action.
    pub latch: bool,
}
impl AdvancedWarning {
    /// Non-window positive-zero edges, no latch/snooze and normal priority.
    pub const DEFAULT: Self = Self {
        trigger_high: 0.0,
        clear_high: 0.0,
        snooze_s: 0,
        priority: Priority::Normal,
        latch: false,
    };
}
impl Default for AdvancedWarning {
    /// Return [`Self::DEFAULT`].
    ///
    /// A LOW band and critical warning survive owned and in-place admission in
    /// [`current_corpus_matches_owned_decode_and_every_truncated_prefix`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/slot.rs).
    #[inline]
    fn default() -> Self { Self::DEFAULT }
}

// Human fields are flat and Postcard uses precisely the same declaration order.
// serde flatten requires alloc and is unsupported by Postcard; this explicit
// adapter also preserves deny_unknown_fields and duplicate-field rejection.
impl Serialize for crate::WarningSettings {
    /// Write fourteen flat fields to `serializer` in fixed Postcard order; returns serializer output/error.
    /// Explicit flattening preserves no-allocation binary encoding and human field names.
    ///
    /// A LOW band and critical warning survive owned and in-place admission in
    /// [`current_corpus_matches_owned_decode_and_every_truncated_prefix`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/slot.rs).
    #[inline]
    fn serialize<S>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut fields = serializer.serialize_struct("WarningSettings", 14)?;
        fields.serialize_field("enabled", &self.enabled)?;
        fields.serialize_field("applicability", &self.applicability)?;
        fields.serialize_field("mode", &self.mode)?;
        fields.serialize_field("trigger", &self.trigger)?;
        fields.serialize_field("clear", &self.clear)?;
        fields.serialize_field("min_load_percent", &self.min_load_percent)?;
        fields.serialize_field("on_ms", &self.on_ms)?;
        fields.serialize_field("off_ms", &self.off_ms)?;
        fields.serialize_field("message", &self.message)?;
        fields.serialize_field("trigger_high", &self.advanced.trigger_high)?;
        fields.serialize_field("clear_high", &self.advanced.clear_high)?;
        fields.serialize_field("snooze_s", &self.advanced.snooze_s)?;
        fields.serialize_field("priority", &self.advanced.priority)?;
        fields.serialize_field("latch", &self.advanced.latch)?;
        fields.end()
    }
}
impl<'de> Deserialize<'de> for crate::WarningSettings {
    /// Decode fourteen flat fields from `deserializer`; returns shape/capacity errors, with semantic admission
    /// deferred. Derived wire adapter rejects unknown/duplicate map fields and preserves binary declaration order.
    ///
    /// A LOW band and critical warning survive owned and in-place admission in
    /// [`current_corpus_matches_owned_decode_and_every_truncated_prefix`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/slot.rs).
    #[inline]
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        /// Logical flattened warning wire shape; declaration order is part of the binary format.
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            /// Candidate rule participation flag.
            enabled: bool,
            /// Allowed data modes.
            applicability: crate::Applicability,
            /// Predicate and hysteresis shape.
            mode: crate::LimitMode,
            /// Candidate lower/single trigger threshold.
            trigger: f32,
            /// Candidate lower/single clear threshold.
            clear: f32,
            /// Candidate qualifying load percentage.
            min_load_percent: f32,
            /// Candidate activation dwell milliseconds.
            on_ms: u16,
            /// Candidate clear dwell milliseconds.
            off_ms: u16,
            /// Candidate warning message, at most twenty UTF-8 bytes before ASCII admission.
            message: heapless::String<{ crate::MAX_WARNING_MESSAGE_BYTES }>,
            /// Candidate upper trigger-window edge.
            trigger_high: f32,
            /// Candidate upper clear-window edge.
            clear_high: f32,
            /// Candidate snooze seconds.
            snooze_s: u16,
            /// Presentation priority.
            priority: Priority,
            /// Acknowledgment-latch policy.
            latch: bool,
        }
        let wire = Wire::deserialize(deserializer)?;
        Ok(Self {
            enabled: wire.enabled,
            applicability: wire.applicability,
            mode: wire.mode,
            trigger: wire.trigger,
            clear: wire.clear,
            min_load_percent: wire.min_load_percent,
            on_ms: wire.on_ms,
            off_ms: wire.off_ms,
            message: wire.message,
            advanced: AdvancedWarning {
                trigger_high: wire.trigger_high,
                clear_high: wire.clear_high,
                snooze_s: wire.snooze_s,
                priority: wire.priority,
                latch: wire.latch,
            },
        })
    }
}
/// Exact inline band storage contract.
const _: () = assert!(size_of::<Band>() == 16, "Band must occupy 16 bytes");
/// Exact display-extension storage contract.
const _: () = assert!(
    size_of::<AdvancedDisplay>() == 64,
    "AdvancedDisplay must occupy 64 bytes"
);
/// Exact warning-extension storage contract.
const _: () = assert!(
    size_of::<AdvancedWarning>() == 12,
    "AdvancedWarning must occupy 12 bytes"
);

#[cfg(test)]
/// Active prefix and printable-label regression coverage.
mod band_tests {
    use super::{AdvancedDisplay, Band, Channel, Color};
    use crate::{ErrorCode, Field};

    /// Exercises every capacity, empty active labels, mutation atomicity and tail clearing.
    ///
    /// # Panics
    /// Panics on loss of an active band, exposure of a trailing slot or mutation after rejection.
    #[test]
    fn active_prefix_survives_label_edits_and_rejected_replacements() {
        let mut display = AdvancedDisplay::for_channel(Channel::Oil, false);
        let mut band = Band::EMPTY;
        band.color = Color(1);
        for entries in [&[][..], &[band][..], &[band, band][..], &[band, band, band][..]] {
            assert_eq!(display.set_bands(entries), Ok(()));
            assert_eq!(display.bands(), entries);
            assert_eq!(
                display
                    .set_band_label(entries.len(), "X")
                    .err()
                    .map(|error| error.field),
                Some(Field::BandCount)
            );
        }
        assert_eq!(display.set_band_label(2, "12345"), Ok(()));
        assert_eq!(display.set_band_label(2, "A "), Ok(()));
        assert_eq!(display.bands().last().map(Band::label), Some("A "));
        let before = display;
        for invalid in ["123456", " ", "a\0b", "\u{80}"] {
            assert_eq!(
                display
                    .set_band_label(2, invalid)
                    .err()
                    .map(|error| (error.code, error.field)),
                Some((ErrorCode::Text, Field::BandLabel(2)))
            );
            assert_eq!(display, before);
        }
        assert_eq!(
            display.set_bands(&[band; 4]).err().map(|error| error.field),
            Some(Field::BandCount)
        );
        assert_eq!(display, before);
        assert_eq!(display.set_bands(&[]), Ok(()));
        assert_eq!(display, AdvancedDisplay::for_channel(Channel::Oil, false));
    }
}
