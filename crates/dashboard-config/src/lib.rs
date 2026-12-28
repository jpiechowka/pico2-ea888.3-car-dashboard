#![feature(
    marked_unchecked_type_aliases,
    multiple_supertrait_upcastable,
    must_not_suspend,
    non_exhaustive_omitted_patterns_lint,
    strict_provenance_lints,
    supertrait_item_shadowing,
    unqualified_local_imports
)]
#![cfg_attr(doc, feature(rustdoc_missing_doc_code_examples))]
#![cfg_attr(doc, deny(rustdoc::missing_doc_code_examples))]
#![doc(test(attr(deny(warnings))))]
#![deny(clippy::print_stderr, clippy::print_stdout, unsafe_code, unused_crate_dependencies)]
//! Bounded dashboard settings, validation, migration and startup assets.
//!
//! Edit a [`Config`] and pass it to [`validate()`] before export. Importing an EAV1
//! file through [`decode`] returns a [`ValidatedConfig`] ready for publication.
//! The `json` feature also enables JSON editing and historical schema migration.
//!
//! # Examples
//!
//! ```
//! use dashboard_config::{ConfigError, MAX_FILE_BYTES, decode, default_config, encode, validate};
//!
//! let mut draft = default_config();
//! draft.reduced_motion = true;
//! let mut storage = [0_u8; MAX_FILE_BYTES];
//! let restored = validate(draft)
//!     .map_err(ConfigError::Validation)
//!     .and_then(|accepted| encode(&accepted, &mut storage))
//!     .and_then(decode);
//! assert_eq!(
//!     restored.map(|accepted| accepted.config().reduced_motion),
//!     Ok(true),
//!     "the saved motion preference must survive import"
//! );
//! ```
#![no_std]

#[cfg(feature = "json")]
extern crate alloc;

mod advanced;
mod ble;
pub use self::ble::{
    BLE_CONNECT_TIMEOUT_MAX_MS,
    BLE_CONNECT_TIMEOUT_MIN_MS,
    BLE_POLL_GAP_MAX_MS,
    BLE_POLL_GAP_MIN_MS,
    BLE_RESPONSE_TIMEOUT_MAX_MS,
    BLE_RESPONSE_TIMEOUT_MIN_MS,
    BleAddressKind,
    BlePeer,
    BleProfile,
    BleSettings,
};
mod appearance;
mod cache_identity;
mod catalog;
pub use self::cache_identity::{CacheIdentityStatus, ConfigCacheIdentity};
pub mod codec;
pub mod controls;
mod defaults;
mod fuel_wire;
mod led;
/// Historical schema-three binary and editable-form migration checks.
#[cfg(feature = "json")]
#[cfg(test)]
mod legacy_v3 {
    mod tests;
}
/// Frozen scalar-widget checks across schema versions four through six.
#[cfg(feature = "json")]
#[cfg(test)]
mod legacy_widget_v6 {
    mod tests;
}
mod model;
mod orientation;
pub mod startup;
pub mod startup_asset;
mod validate;

pub use self::advanced::{
    AdvancedDisplay,
    AdvancedWarning,
    Band,
    BandLabel,
    BandSet,
    IgnitionWarningPresentation,
    PeakSelection,
    Priority,
    Readout,
    ReferenceMode,
    Secondary,
};
pub use self::appearance::{
    Color,
    ColorRole,
    Gauge,
    GaugeDecoration,
    GaugeKind,
    WarningColors,
    WidgetCapabilities,
    WidgetColors,
};
pub use self::catalog::{
    DEFINITIONS,
    DSG_REFERENCE,
    Definition,
    OBD_COMMANDS_REFERENCE,
    OBD_REFERENCE,
    OBD_SCALING_REFERENCE,
    OBD_TABLE_REFERENCE,
    SIMOS_DEFINITIONS_REFERENCE,
    SIMOS_REFERENCE,
    SourceResolution,
    UnavailableReason,
    definition,
    minimum_period,
    resolve_source,
};
pub use self::codec::*;
pub use self::controls::*;
pub use self::defaults::{default_config, default_ignition_widget, default_widget, default_widget_for_channel};
pub use self::led::{LedPattern, LedPatternKind, LedSettings};
pub use self::model::{
    Access,
    Applicability,
    Blend,
    BlendBasis,
    BlendInputs,
    CATALOGUE_VERSION,
    Channel,
    ChannelSource,
    CompositionOrigin,
    Config,
    Decoder,
    DefinitionId,
    DensityReference,
    DisplayOptions,
    DisplayToggle,
    Evidence,
    Fuel,
    GraphRange,
    LimitMode,
    MAX_FILE_BYTES,
    MAX_JSON_BYTES,
    MAX_VIEW_NAME_BYTES,
    MAX_VIEWS,
    MAX_WARNING_MESSAGE_BYTES,
    MAX_WIDGET_LABEL_BYTES,
    MAX_WIDGETS,
    PixelRect,
    Placement,
    Poll,
    Route,
    Span,
    VERSION,
    View,
    WarningMode,
    WarningPresentation,
    WarningScope,
    WarningSettings,
    Widget,
    WidgetChannel,
};
pub use self::orientation::{Geometry, Orientation};
pub use self::validate::{
    ConfigSlot,
    ErrorCode,
    Field,
    ValidatedConfig,
    ValidationError,
    ValidationIssue,
    ValidationLocation,
    validate,
    visit_validation,
};

/// Startup owns this result before publishing an immutable configuration to
/// either executor. The fault survives even though a complete default loads.
///
/// # Examples
///
/// ```
/// use dashboard_config::{BootConfig, ConfigError, load_at_boot};
/// let boot: BootConfig = load_at_boot(&[]);
/// assert_eq!(boot.fault, Some(ConfigError::Length), "missing file");
/// assert!(
///     !boot.config.config().ble.enabled,
///     "fallback keeps BLE disabled"
/// );
/// ```
#[derive(Debug)]
pub struct BootConfig {
    /// Admitted input or the complete reviewed default after decode/validation failure.
    pub config: ValidatedConfig,
    /// Original input failure; `None` means the supplied bytes were admitted.
    pub fault: Option<ConfigError>,
}

// Config storage plus proof/fault metadata; whole-image checks run separately.
#[cfg(target_pointer_width = "32")]
/// Compile-time 32-bit storage ceiling; excludes call-stack and executor allocations.
const _: () = assert!(
    size_of::<BootConfig>() <= 14_620,
    "boot state must fit in reserved storage"
);

/// Decode `bytes` and return boot-owned configuration plus the retained input fault.
///
/// Malformed, unsupported or invalid input selects the entire default; no partial
/// configuration is published.
///
/// # Panics
/// Panics only if the reviewed default fails validation.
///
/// # Examples
///
/// ```
/// use dashboard_config::{ConfigError, default_config, load_at_boot};
/// let boot = load_at_boot(b"bad");
/// assert_eq!(boot.fault, Some(ConfigError::Length), "truncated header");
/// assert_eq!(
///     boot.config.config(),
///     &default_config(),
///     "replace the whole draft"
/// );
/// ```
#[inline(never)]
#[must_use = "check both the boot fault and the admitted settings"]
pub fn load_at_boot(bytes: &[u8]) -> BootConfig {
    match decode(bytes) {
        Ok(config) => BootConfig { config, fault: None },
        Err(fault) => ConfigSlot::new().into_default(fault),
    }
}

#[cfg(test)]
/// Native regression for stable diagnostic labels and non-payload summaries.
mod diagnostic_tests {
    use core::fmt::Write as _;

    use heapless::String;

    use super::startup_asset::Validator;
    use super::{ButtonId, ConfigSlot, Fuel};

    /// Checks the button and fuel spellings plus the fault and progress fields.
    ///
    /// # Panics
    /// Panics if diagnostic formatting fails, changes labels or drops progress fields.
    #[test]
    fn diagnostic_identifiers_and_decoder_progress_remain_visible() {
        let mut text = String::<320>::new();
        let slot = ConfigSlot::default();
        assert_eq!(
            write!(text, "{:?} {:?} {slot:?}", ButtonId::YGp15, Fuel::EquivalentGasoline),
            Ok(())
        );
        assert!(
            text.starts_with("Y EquivalentGasoline ConfigSlot { fault: None"),
            "preserve original labels and initial fault state"
        );
        let bytes = include_bytes!("../tests/fixtures/red-landscape-v1.easa");
        let result = Validator::new(bytes).map(|mut validator| {
            text.clear();
            assert_eq!(write!(text, "{validator:?}"), Ok(()));
            assert!(text.contains("done: false"), "no early admission");
            while matches!(validator.step(), Ok(false)) {}
            let summary = validator.finish().map(|asset| {
                let rows = asset.frame_at(0, false, false).rows();
                text.clear();
                assert_eq!(write!(text, "{rows:?}"), Ok(()));
                assert!(text.contains("row: 0"), "new row cursor");
            });
            assert_eq!(summary, Ok(()));
        });
        assert_eq!(result, Ok(()));
    }
}
