//! Store an unresolved clock request and preserve its source across wire round trips.
//!
//! Build adapters check the named profile's Expert policy, then call [`crate::resolve()`].
//! A custom request always needs Expert approval, even when it matches a catalogue entry.

use core::fmt::{self, Debug, Formatter};

use crate::{CustomClock, ProfileId, Voltage};

/// An owned clock request, including the origin of its frequencies and voltage.
///
/// Use [`Self::named`] for a catalogue item or [`Self::custom`] for caller-supplied values.
/// Neither constructor validates clocks. [`crate::resolve()`] checks the input before
/// register generation and rounds only the named legacy 290 MHz preset.
///
/// # Examples
///
/// ```rust
/// use dashboard_build_profiles::{ClockSelection, ProfileId, resolve};
///
/// let request = ClockSelection::named(ProfileId::Legacy290Spi72);
/// let clocks = resolve(request).map(|clock| (clock.actual_cpu_hz, clock.actual_spi_hz));
/// assert_eq!(
///     clocks,
///     Ok((290_400_000, 48_400_000)),
///     "legacy rounding is intentional"
/// );
/// ```
// The old enum alternated between a one-byte ID and a twelve-byte request.
// Keep one flat request and its provenance in the same twelve-byte footprint.
// Private fields prevent pairing a named ID with different caller-supplied
// clocks. Never infer identity from the numbers or serialize this layout.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ClockSelection {
    /// Full requested CPU frequency in Hz, before any admission or legacy rounding.
    cpu_hz: u32,
    /// Full requested SPI ceiling in Hz, before quantization.
    spi_max_hz: u32,
    /// Selected regulator setpoint, independent of clock representability.
    voltage: Voltage,
    /// Exact catalogue identity or `None` for explicitly supplied clocks.
    origin: Option<ProfileId>,
}

impl ClockSelection {
    /// Return the canonical input for `id`, retaining its named policy and aliases.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_build_profiles::{ClockSelection, ProfileId};
    ///
    /// let stock = ClockSelection::named(ProfileId::Stock);
    /// assert_eq!(
    ///     stock.requested().spi_max_hz,
    ///     62_500_000,
    ///     "stock keeps its historical SPI cap"
    /// );
    /// ```
    #[inline]
    #[must_use = "check the profile policy and resolve this request before building"]
    pub const fn named(id: ProfileId) -> Self {
        let profile = id.profile();
        Self {
            cpu_hz: profile.requested_cpu_hz,
            spi_max_hz: profile.requested_spi_hz,
            voltage: profile.voltage,
            origin: Some(id),
        }
    }

    /// Return an explicit request preserving both unsigned frequencies in `clock`.
    ///
    /// Zero, out-of-range and inexact values survive until [`crate::resolve()`] reports
    /// the appropriate error. Matching a preset never grants its admission policy.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_build_profiles::{ClockError, ClockSelection, CustomClock, Voltage, resolve};
    ///
    /// let raw = CustomClock {
    ///     cpu_hz: u32::MAX,
    ///     spi_max_hz: 0,
    ///     voltage: Voltage::V1_10,
    /// };
    /// let selection = ClockSelection::custom(raw);
    /// assert_eq!(
    ///     selection.requested(),
    ///     raw,
    ///     "retain both extremes for repair"
    /// );
    /// assert_eq!(
    ///     resolve(selection),
    ///     Err(ClockError::CpuOutOfRange),
    ///     "CPU is checked first"
    /// );
    /// ```
    #[inline]
    #[must_use = "custom inputs require Expert approval and clock resolution"]
    pub const fn custom(clock: CustomClock) -> Self {
        Self {
            cpu_hz: clock.cpu_hz,
            spi_max_hz: clock.spi_max_hz,
            voltage: clock.voltage,
            origin: None,
        }
    }

    /// Return the selected profile ID, or `None` for every custom request.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_build_profiles::{ClockSelection, ProfileId};
    ///
    /// let stock = ClockSelection::named(ProfileId::Stock);
    /// let explicit = ClockSelection::custom(stock.requested());
    /// assert_eq!(
    ///     stock.profile_id(),
    ///     Some(ProfileId::Stock),
    ///     "named selection"
    /// );
    /// assert_eq!(
    ///     explicit.profile_id(),
    ///     None,
    ///     "equal numbers preserve custom provenance"
    /// );
    /// ```
    #[inline]
    #[must_use = "named and custom requests have different admission rules"]
    pub const fn profile_id(self) -> Option<ProfileId> { self.origin }

    /// Return the requested CPU and SPI Hz and voltage, without provenance.
    ///
    /// Resolve the original selection to retain named rounding. Turning these values
    /// into a new custom request deliberately requires an exact CPU frequency.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_build_profiles::{ClockSelection, ProfileId, resolve};
    ///
    /// let legacy = ClockSelection::named(ProfileId::Legacy290Spi72);
    /// let request = legacy.requested();
    /// assert_eq!(
    ///     request.cpu_hz, 290_000_000,
    ///     "the catalogue stores the requested frequency"
    /// );
    /// let exact = resolve(ClockSelection::custom(request));
    /// assert_eq!(
    ///     exact.map(|clock| clock.actual_cpu_hz),
    ///     Ok(290_000_000),
    ///     "custom is exact"
    /// );
    /// ```
    #[inline]
    #[must_use = "the returned values are requests, not measured frequencies"]
    pub const fn requested(self) -> CustomClock {
        CustomClock {
            cpu_hz: self.cpu_hz,
            spi_max_hz: self.spi_max_hz,
            voltage: self.voltage,
        }
    }
}

impl Debug for ClockSelection {
    /// Return the original named or custom diagnostic representation written to `f`.
    ///
    /// A named stock request still prints `Named(Stock)`, without exposing internal fields.
    /// See [`diagnostics_preserve_the_origin_of_equal_requests`][test].
    ///
    /// # Errors
    ///
    /// Propagates errors writing the tuple or its payload.
    ///
    /// [test]: https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-build-profiles/tests/resolver.rs
    #[inline]
    fn fmt(
        &self,
        f: &mut Formatter<'_>,
    ) -> fmt::Result {
        match self.origin {
            Some(id) => f.debug_tuple("Named").field(&id).finish(),
            None => f.debug_tuple("Custom").field(&self.requested()).finish(),
        }
    }
}

/// Preserve the externally tagged Serde interface independently of in-memory storage.
#[cfg(feature = "serde")]
mod wire {
    use core::fmt::{self, Formatter};

    use serde::de::{EnumAccess, VariantAccess as _, Visitor};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::ClockSelection;

    /// Original variant name and ordinal order, including for non-JSON deserializers.
    #[derive(Deserialize)]
    #[serde(variant_identifier, rename_all = "snake_case")]
    enum Tag {
        /// Index zero carries a profile identifier only.
        Named,
        /// Index one carries all three unvalidated request fields.
        Custom,
    }

    impl Serialize for ClockSelection {
        /// Return the original tagged payload emitted by `serializer`.
        ///
        /// Stock encodes as a single `named` key carrying `stock`.
        /// See [`every_named_selection_has_an_exact_serde_roundtrip`][test].
        ///
        /// # Errors
        ///
        /// Propagates a failure to serialize the tag or payload.
        ///
        /// [test]: https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-build-profiles/tests/resolver.rs
        #[inline]
        fn serialize<Encoder>(
            &self,
            serializer: Encoder,
        ) -> Result<Encoder::Ok, Encoder::Error>
        where
            Encoder: Serializer,
        {
            match self.origin {
                Some(id) => serializer.serialize_newtype_variant("ClockSelection", 0, "named", &id),
                None => serializer.serialize_newtype_variant("ClockSelection", 1, "custom", &self.requested()),
            }
        }
    }

    /// Decode exactly one named or custom payload with the original field validation.
    struct SelectionVisitor;

    impl<'de> Visitor<'de> for SelectionVisitor {
        /// An unresolved selection with preserved named or custom provenance.
        type Value = ClockSelection;

        /// Describe the expected wire type to `formatter` and return its write result.
        ///
        /// A bare signed integer fails with the enum expectation.
        /// See [`wire_errors_keep_source_position_and_expected_type`][test].
        ///
        /// # Errors
        ///
        /// Propagates an error writing the expectation.
        ///
        /// [test]: https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-build-profiles/tests/resolver.rs
        fn expecting(
            &self,
            formatter: &mut Formatter<'_>,
        ) -> fmt::Result {
            formatter.write_str("enum ClockSelection")
        }

        /// Return the selection decoded from `data`, without admitting clocks.
        ///
        /// Custom zero Hz survives decoding so resolution can reject it explicitly.
        /// See [`clock_wire_preserves_tags_and_unvalidated_extremes`][test].
        ///
        /// # Errors
        ///
        /// Rejects missing or unknown tags and malformed payloads.
        ///
        /// [test]: https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-build-profiles/tests/resolver.rs
        fn visit_enum<Access>(
            self,
            data: Access,
        ) -> Result<Self::Value, Access::Error>
        where
            Access: EnumAccess<'de>,
        {
            let (tag, payload) = data.variant::<Tag>()?;
            match tag {
                Tag::Named => payload.newtype_variant().map(ClockSelection::named),
                Tag::Custom => payload.newtype_variant().map(ClockSelection::custom),
            }
        }
    }

    impl<'de> Deserialize<'de> for ClockSelection {
        /// Return the original named or custom request read by `deserializer`.
        ///
        /// The named legacy preset and its numeric custom equivalent stay distinct.
        /// See [`clock_wire_preserves_tags_and_unvalidated_extremes`][test].
        ///
        /// # Errors
        ///
        /// Rejects an invalid enum envelope, unknown profile or malformed custom input.
        ///
        /// [test]: https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-build-profiles/tests/resolver.rs
        #[inline]
        fn deserialize<Decoder>(deserializer: Decoder) -> Result<Self, Decoder::Error>
        where
            Decoder: Deserializer<'de>,
        {
            deserializer.deserialize_enum("ClockSelection", &["named", "custom"], SelectionVisitor)
        }
    }
}
