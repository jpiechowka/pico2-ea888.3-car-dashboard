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
//! Validate Studio and helper messages on the host or in Wasm.
//!
//! [`normalize`] derives the clock recipe and build features from a request.
//! [`encode`] and [`decode`] enforce message bounds and semantic consistency.
//! These operations do not start a build, connect to a helper or access a device.
//!
//! # Examples
//!
//! Round-trip stock settings and reject a message that claims the requested
//! SPI ceiling as its actual divider rate.
//!
//! ```rust
//! use dashboard_helper_protocol::{
//!     BuildOptions,
//!     Error,
//!     NormalizedBuildOptions,
//!     decode,
//!     encode,
//!     normalize,
//! };
//!
//! let stock = normalize(&BuildOptions::default());
//! let wire = stock.and_then(|recipe| encode(&recipe));
//! let restored = wire.and_then(|bytes| decode::<NormalizedBuildOptions>(&bytes));
//! let actual = restored.as_ref().map(|recipe| recipe.clock.actual_spi_hz);
//! assert_eq!(
//!     actual,
//!     Ok(37_500_000_u32),
//!     "stock SPI uses the resolved divider"
//! );
//!
//! let inconsistent = restored.and_then(|mut recipe| {
//!     recipe.clock.actual_spi_hz = recipe.clock.requested_spi_hz;
//!     encode(&recipe)
//! });
//! assert_eq!(
//!     inconsistent,
//!     Err(Error::Schema),
//!     "reject a mismatched derived clock"
//! );
//! ```
pub mod options;
pub use self::options::*;
pub mod bounds;
pub use self::bounds::*;
pub mod jobs;
pub use self::jobs::*;
pub mod requests;
pub use self::requests::*;
pub mod devices;
pub mod setup;
pub use self::devices::*;

pub mod diagnostics;

pub mod flash_history;
pub use self::flash_history::*;
pub mod build_storage;
pub use self::build_storage::*;
