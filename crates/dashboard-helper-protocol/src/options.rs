//! Closed Studio build options and canonical Cargo-feature derivation.
//! Normalization checks representability and Expert acknowledgement, not electrical stability.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_build_profiles::{ClockSelection, ProfileId};
//! use dashboard_helper_protocol::{BuildOptions, Error, normalize};
//! let mut request = BuildOptions::default();
//! assert_eq!(
//!     normalize(&request).map(|build| build.clock.actual_spi_hz),
//!     Ok(37_500_000),
//!     "stock SPI divider"
//! );
//! request.clock = ClockSelection::named(ProfileId::Cpu280Spi70);
//! assert_eq!(
//!     normalize(&request),
//!     Err(Error::ExpertRequired),
//!     "expert acknowledgment required"
//! );
//! ```

use serde::{Deserialize, Serialize};

use crate::{BoundedVec, Error, Wire};

/// Acquisition implementation selected for the dashboard image; the standalone probe is separate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::Mode;
///
/// let json = serde_json::to_string(&Mode::Vehicle);
/// assert!(matches!(json, Ok(text) if text == r#""vehicle""#), "wire spelling for Vehicle");
/// ```
pub enum Mode {
    /// Shared synthetic signal generator; no real vehicle samples.
    Demo,
    /// Optional BLE adapter prototype; qualification rules still gate ECU traffic.
    Vehicle,
}
/// Cargo release optimization override, serialized by stable symbolic name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::Optimization;
/// assert_eq!(
///     Optimization::SizeZ.cargo_value(),
///     "z",
///     "minimum-size Cargo level"
/// );
/// ```
pub enum Optimization {
    /// Rust `opt-level=3`; favor execution speed.
    Speed3,
    /// Rust `opt-level=2`; use Cargo's level-two optimization setting.
    Speed2,
    /// Rust `opt-level=s`; favor code size.
    SizeS,
    /// Rust `opt-level=z`; prioritize size, including disabling loop vectorization.
    SizeZ,
}
/// Widget outline rendering selected by the `simple_outline` build option.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::OutlineStyle;
/// assert_eq!(
///     OutlineStyle::from(false),
///     OutlineStyle::Detailed,
///     "legacy false"
/// );
/// assert!(bool::from(OutlineStyle::Simple), "legacy true");
/// assert_eq!(
///     OutlineStyle::default(),
///     OutlineStyle::Simple,
///     "default policy"
/// );
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "bool", into = "bool")]
pub enum OutlineStyle {
    /// Use the detailed widget outlines.
    Detailed,
    /// Enable the simplified outline renderer.
    #[default]
    Simple,
}

impl From<bool> for OutlineStyle {
    /// Return the `OutlineStyle` variant for wire flag `value`.
    /// Both flag values decode to the same variants as Serde in
    /// [`typed_policy_wire_is_strictly_boolean`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-helper-protocol/tests/wire.rs).
    #[inline]
    fn from(value: bool) -> Self { if value { Self::Simple } else { Self::Detailed } }
}

impl From<OutlineStyle> for bool {
    /// Return the wire boolean for `value`.
    /// Both variants round-trip without changing their JSON spelling in
    /// [`typed_policy_wire_is_strictly_boolean`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-helper-protocol/tests/wire.rs).
    #[inline]
    fn from(value: OutlineStyle) -> Self { matches!(value, OutlineStyle::Simple) }
}

/// Display pipeline selection encoded by `serial_display`.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::DisplayTransfer;
/// assert_eq!(
///     DisplayTransfer::from(false),
///     DisplayTransfer::Pipelined,
///     "legacy false"
/// );
/// assert!(bool::from(DisplayTransfer::Serial), "legacy true");
/// assert_eq!(
///     DisplayTransfer::default(),
///     DisplayTransfer::Pipelined,
///     "default policy"
/// );
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "bool", into = "bool")]
pub enum DisplayTransfer {
    /// Allow rendering to overlap a pending transfer.
    #[default]
    Pipelined,
    /// Wait for the previous transfer before rendering the next frame.
    Serial,
}

impl From<bool> for DisplayTransfer {
    /// Return the `DisplayTransfer` variant for wire flag `value`.
    /// Both flag values decode to the same variants as Serde in
    /// [`typed_policy_wire_is_strictly_boolean`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-helper-protocol/tests/wire.rs).
    #[inline]
    fn from(value: bool) -> Self { if value { Self::Serial } else { Self::Pipelined } }
}

impl From<DisplayTransfer> for bool {
    /// Return the wire boolean for `value`.
    /// Both variants round-trip without changing their JSON spelling in
    /// [`typed_policy_wire_is_strictly_boolean`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-helper-protocol/tests/wire.rs).
    #[inline]
    fn from(value: DisplayTransfer) -> Self { matches!(value, DisplayTransfer::Serial) }
}

/// Display damage policy encoded by `full_frame`.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::RepaintPolicy;
/// assert_eq!(
///     RepaintPolicy::from(false),
///     RepaintPolicy::PartialAllowed,
///     "legacy false"
/// );
/// assert!(bool::from(RepaintPolicy::FullFrame), "legacy true");
/// assert_eq!(
///     RepaintPolicy::default(),
///     RepaintPolicy::PartialAllowed,
///     "default policy"
/// );
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "bool", into = "bool")]
pub enum RepaintPolicy {
    /// Permit partial updates when the completed base and orientation match.
    #[default]
    PartialAllowed,
    /// Require a full-frame transfer even when a partial update is eligible.
    FullFrame,
}

impl From<bool> for RepaintPolicy {
    /// Return the `RepaintPolicy` variant for wire flag `value`.
    /// Both flag values decode to the same variants as Serde in
    /// [`typed_policy_wire_is_strictly_boolean`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-helper-protocol/tests/wire.rs).
    #[inline]
    fn from(value: bool) -> Self { if value { Self::FullFrame } else { Self::PartialAllowed } }
}

impl From<RepaintPolicy> for bool {
    /// Return the wire boolean for `value`.
    /// Both variants round-trip without changing their JSON spelling in
    /// [`typed_policy_wire_is_strictly_boolean`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-helper-protocol/tests/wire.rs).
    #[inline]
    fn from(value: RepaintPolicy) -> Self { matches!(value, RepaintPolicy::FullFrame) }
}

mod recipe {
    //! Requested settings and their canonical build metadata.
    use dashboard_build_profiles::{ClockSelection, ProfileId, ResolvedClock};
    use serde::{Deserialize, Serialize};

    use super::{DisplayTransfer, Feature, Mode, Optimization, OutlineStyle, RepaintPolicy};
    use crate::BoundedVec;
    /// Requested dashboard build configuration; decoding alone does not normalize or admit clocks.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_build_profiles::{ClockSelection, ProfileId};
    /// use dashboard_helper_protocol::{BuildOptions, Error, normalize};
    /// let mut request = BuildOptions::default();
    /// assert_eq!(
    ///     normalize(&request).map(|build| build.clock.actual_spi_hz),
    ///     Ok(37_500_000),
    ///     "stock SPI divider"
    /// );
    /// request.clock = ClockSelection::named(ProfileId::Cpu280Spi70);
    /// assert_eq!(
    ///     normalize(&request),
    ///     Err(Error::ExpertRequired),
    ///     "expert acknowledgment required"
    /// );
    /// ```
    pub struct BuildOptions {
        /// Synthetic or BLE acquisition route; exactly one is emitted as a feature.
        pub mode: Mode,
        /// Named profile or custom requested CPU/SPI frequency and voltage tuple.
        pub clock: ClockSelection,
        /// Release optimization override, applied outside Cargo's feature list.
        pub optimization: Optimization,
        /// Use the simplified display outline implementation.
        pub simple_outline: OutlineStyle,
        /// Serialize display work through the optional display feature path.
        pub serial_display: DisplayTransfer,
        /// Force full-frame transfers instead of eligible partial updates.
        pub full_frame: RepaintPolicy,
        /// Enable bounded frame/pipeline trace instrumentation.
        pub frame_trace: bool,
        /// Enable tearing-effect signal trace instrumentation; no scanout guarantee follows.
        pub te_trace: bool,
        /// Explicit acknowledgement permitting Expert/custom clock selection.
        pub expert: bool,
    }
    impl Default for BuildOptions {
        /// Return Demo/stock/level-3 with simple outlines and both traces enabled; Expert is off.
        #[inline]
        /// Stock defaults retain the named profile and omit disabled features in
        /// [`normalized_defaults_and_false_features_are_exact`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/tests/wire.rs).
        fn default() -> Self {
            Self {
                mode: Mode::Demo,
                clock: ClockSelection::named(ProfileId::Stock),
                optimization: Optimization::Speed3,
                simple_outline: OutlineStyle::Simple,
                serial_display: DisplayTransfer::Pipelined,
                full_frame: RepaintPolicy::PartialAllowed,
                frame_trace: true,
                te_trace: true,
                expert: false,
            }
        }
    }
    /// Canonical request plus resolved physical clock metadata and sorted, closed Cargo features.
    /// [`crate::Wire::validate`] rejects any supplied derived value that differs from recomputation.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::{BuildOptions, NormalizedBuildOptions, normalize};
    /// let recipe = normalize(&BuildOptions::default());
    /// let names = recipe
    ///     .as_ref()
    ///     .map(|record| NormalizedBuildOptions::feature_names(record));
    /// assert_eq!(
    ///     names,
    ///     Ok(vec![
    ///         "cpu150-spi62-1v10",
    ///         "demo",
    ///         "frame-trace",
    ///         "simple-outline",
    ///         "te-trace"
    ///     ]),
    ///     "sorted stock recipe"
    /// );
    /// ```
    pub struct NormalizedBuildOptions {
        /// Canonical format revision; currently exactly 1.
        pub schema_version: u16,
        /// Original requested settings, including explicit Expert acknowledgement.
        pub requested: BuildOptions,
        /// Resolved PLL, actual peripheral rates and voltage; not measured device observations.
        pub clock: ResolvedClock,
        /// At most sixteen features, sorted lexicographically with no caller-defined strings.
        pub features: BoundedVec<Feature, 16>,
    }
    impl NormalizedBuildOptions {
        /// Return feature spellings in stored order; canonical instances are lexicographically sorted.
        #[inline]
        #[must_use = "Use the resolved feature list for Cargo arguments"]
        /// # Examples
        ///
        /// ```rust
        /// use dashboard_helper_protocol::{BuildOptions, NormalizedBuildOptions, normalize};
        /// let recipe = normalize(&BuildOptions::default());
        /// let names = recipe
        ///     .as_ref()
        ///     .map(|record| NormalizedBuildOptions::feature_names(record));
        /// assert_eq!(
        ///     names,
        ///     Ok(vec![
        ///         "cpu150-spi62-1v10",
        ///         "demo",
        ///         "frame-trace",
        ///         "simple-outline",
        ///         "te-trace"
        ///     ]),
        ///     "sorted stock recipe"
        /// );
        /// ```
        pub fn feature_names(&self) -> Vec<&'static str> {
            self.features.iter().map(|feature| feature.as_str()).collect()
        }
    }
}
pub use self::recipe::*;
/// Define the closed feature enum and exact case-sensitive Cargo spelling from `$v`, `$s`, `$doc` entries.
///
/// Stock defaults retain the named profile and omit disabled features in
/// [`normalized_defaults_and_false_features_are_exact`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/tests/wire.rs).
macro_rules! features {
    ($($v:ident => $s:literal, $doc:literal);+ $(;)?) => {
        /// Admitted Cargo features; profile labels are requests, not guaranteed achieved SPI frequencies.
        #[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
        ///
        /// # Examples
        ///
        /// ```rust
        /// use dashboard_helper_protocol::Feature;
        /// assert_eq!(Feature::Vehicle.as_str(), "ble-obd", "BLE option");
        /// ```
        pub enum Feature { $(#[doc=$doc] #[serde(rename=$s)] $v),+ }
        impl Feature {
            /// Return the exact static Cargo feature spelling.
            #[inline]
            ///
            /// # Examples
            ///
            /// ```rust
            /// use dashboard_helper_protocol::Feature;
            /// assert_eq!(Feature::Vehicle.as_str(), "ble-obd", "BLE option");
            /// ```
            pub const fn as_str(self)->&'static str {match self {$(Self::$v=>$s),+}}
        }
        /// Parse exact feature spelling `name`; return its closed variant or [`Error::Schema`].
        ///
        /// # Errors
        ///
        /// Rejects spellings outside the closed Cargo feature set.
        ///
        /// Stock defaults retain the named profile and omit disabled features in
        /// [`normalized_defaults_and_false_features_are_exact`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/tests/wire.rs).
        fn from_feature(name:&str)->Result<Feature,Error> {match name {$($s=>Ok(Feature::$v),)+ _=>Err(Error::Schema)}}
    }
}
features! {
    Stock=>"cpu150-spi62-1v10", "Stock CPU profile; actual SPI divisor is resolved separately.";
    Cpu132=>"cpu132-spi66-1v10", "Expert 132/66 MHz profile at 1.10 V.";
    Cpu140=>"cpu140-spi70-1v10", "Expert 140/70 MHz profile at 1.10 V.";
    Timing150=>"cpu150-spi15-1v10", "Slow-SPI 150/15 MHz timing profile at 1.10 V; no Expert gate.";
    Cpu250=>"cpu250-spi62-1v10", "Expert 250/62.5 MHz requested profile at 1.10 V.";
    Cpu280=>"cpu280-spi70-1v30", "Expert 280/70 MHz profile at 1.30 V; device observations are not electrical qualification.";
    Legacy290=>"cpu290-spi72-1v30", "Legacy Expert 290/72.5 MHz request with historical PLL rounding; retained for compatibility.";
    Cpu300=>"cpu300-spi75-1v30", "Expert 300/75 MHz profile at 1.30 V.";
    Demo=>"demo", "Synthetic acquisition implementation.";
    Vehicle=>"ble-obd", "BLE adapter prototype acquisition implementation.";
    SimpleOutline=>"simple-outline", "Simplified widget outline rendering.";
    SerialDisplay=>"serial-display", "Serialized display execution mode.";
    FullFrame=>"full-frame", "Full-frame transfer override.";
    FrameTrace=>"frame-trace", "Frame ownership/timing trace instrumentation.";
    TeTrace=>"te-trace", "Display tearing-effect signal trace instrumentation."
}
impl Optimization {
    /// Return the Cargo `opt-level` value: `3`, `2`, `s`, or `z`.
    #[inline]
    #[must_use = "Use the selected opt-level when constructing the recipe"]
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::Optimization;
    /// assert_eq!(
    ///     Optimization::SizeZ.cargo_value(),
    ///     "z",
    ///     "minimum-size Cargo level"
    /// );
    /// ```
    pub const fn cargo_value(self) -> &'static str {
        match self {
            Self::Speed3 => "3",
            Self::Speed2 => "2",
            Self::SizeS => "s",
            Self::SizeZ => "z",
        }
    }
}
/// Resolve `options` into a canonical request/clock/features record and return it.
///
/// Reject unacknowledged Expert/custom profiles before clock resolution, then reject unrepresentable
/// clocks. Custom clocks emit no named-profile feature; mode is always included. No build is launched.
///
/// # Errors
///
/// Rejects unacknowledged Expert clocks, invalid rates or voltage, unknown profile features and oversized feature
/// lists.
#[inline]
/// # Examples
///
/// ```rust
/// use dashboard_build_profiles::{ClockSelection, ProfileId};
/// use dashboard_helper_protocol::{BuildOptions, Error, normalize};
/// let mut request = BuildOptions::default();
/// assert_eq!(
///     normalize(&request).map(|build| build.clock.actual_spi_hz),
///     Ok(37_500_000),
///     "stock SPI divider"
/// );
/// request.clock = ClockSelection::named(ProfileId::Cpu280Spi70);
/// assert_eq!(
///     normalize(&request),
///     Err(Error::ExpertRequired),
///     "expert acknowledgment required"
/// );
/// ```
pub fn normalize(options: &BuildOptions) -> Result<NormalizedBuildOptions, Error> {
    let mut features = Vec::new();
    match options.clock.profile_id() {
        Some(id) => {
            let profile = dashboard_build_profiles::catalogue()
                .iter()
                .find(|candidate| candidate.id == id)
                .ok_or(Error::Schema)?;
            if profile.requires_expert && !options.expert {
                return Err(Error::ExpertRequired);
            }
            features.push(from_feature(profile.feature)?);
        }
        None if !options.expert => return Err(Error::ExpertRequired),
        None => {}
    }
    features.push(match options.mode {
        Mode::Demo => Feature::Demo,
        Mode::Vehicle => Feature::Vehicle,
    });
    for (enabled, feature) in [
        (bool::from(options.simple_outline), Feature::SimpleOutline),
        (bool::from(options.serial_display), Feature::SerialDisplay),
        (bool::from(options.full_frame), Feature::FullFrame),
        (options.frame_trace, Feature::FrameTrace),
        (options.te_trace, Feature::TeTrace),
    ] {
        if enabled {
            features.push(feature);
        }
    }
    features.sort_by_key(|feature| feature.as_str());
    Ok(NormalizedBuildOptions {
        schema_version: 1,
        requested: *options,
        clock: dashboard_build_profiles::resolve(options.clock).map_err(|_invalid| Error::Clock)?,
        features: BoundedVec::new(features)?,
    })
}
impl Wire for NormalizedBuildOptions {
    /// Maximum JSON envelope size in bytes, including received whitespace.
    const MAX_BYTES: usize = 4096;

    /// Return success only when complete normalization matches every stored field and revision.
    #[inline]
    /// Modified clock metadata fails canonical admission in
    /// [`session_cap_and_normalized_tampering_are_enforced`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/tests/wire.rs).
    fn validate(&self) -> Result<(), Error> {
        if normalize(&self.requested)? == *self {
            Ok(())
        } else {
            Err(Error::Schema)
        }
    }
}
