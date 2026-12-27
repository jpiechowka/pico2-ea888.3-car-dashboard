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
//! let accepted = validate(draft).map_err(ConfigError::Validation)?;
//! let mut storage = [0_u8; MAX_FILE_BYTES];
//! let file = encode(&accepted, &mut storage)?;
//! let restored = decode(file)?;
//! assert!(
//!     restored.config().reduced_motion,
//!     "the saved motion preference must survive import"
//! );
//! # Ok::<(), ConfigError>(())
//! ```
#![no_std]

#[cfg(feature = "json")]
extern crate alloc;

mod advanced;
mod ble;
pub use self::ble::*;
mod appearance;
mod cache_identity;
mod catalog;
mod led;
#[cfg(feature = "json")]
mod legacy_v5;
#[cfg(feature = "json")]
mod legacy_v6;
#[cfg(feature = "json")]
mod legacy_widget_v6;
pub use self::cache_identity::{CacheIdentityStatus, ConfigCacheIdentity};
pub(crate) mod codec;
pub mod controls;
mod decode_in_place;
mod defaults;
mod fuel;
mod fuel_wire;
#[cfg(feature = "json")]
mod legacy;
#[cfg(feature = "json")]
mod legacy_v3;
#[cfg(feature = "json")]
mod legacy_v4;
mod model;
mod orientation;
pub mod startup;
pub mod startup_asset;
mod validate;

pub use self::advanced::*;
pub use self::appearance::*;
pub use self::catalog::*;
pub use self::codec::*;
pub use self::controls::*;
pub use self::defaults::{default_config, default_ignition_widget, default_widget, default_widget_for_channel};
pub use self::led::*;
pub use self::model::*;
pub use self::orientation::*;
pub use self::validate::*;

/// Startup owns this result before publishing an immutable configuration to
/// either executor. The fault survives even though a complete default loads.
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
const _: () = assert!(size_of::<BootConfig>() <= 14_620);

/// Decode `bytes` and return boot-owned configuration plus the retained input fault.
/// Malformed, unsupported or invalid input selects the entire default; no partial
/// configuration is published. Panics only if the reviewed default fails validation.
#[inline(never)]
pub fn load_at_boot(bytes: &[u8]) -> BootConfig {
    match decode(bytes) {
        Ok(config) => BootConfig { config, fault: None },
        Err(fault) => {
            BootConfig {
                config: validate(default_config()).expect("reviewed default configuration"),
                fault: Some(fault),
            }
        }
    }
}
