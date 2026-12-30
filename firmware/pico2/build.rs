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
#![deny(unsafe_code, unused_crate_dependencies)]
//! Build-time admission and immutable snapshots for clocks, configuration and artwork.
//! Cargo environment paths are read on the host; this script never flashes hardware.

use std::{env, io};

pub mod build_support;
pub mod defmt_checks;

/// Return the result of the bounded worker shared with host build admission tests.
///
/// # Errors
///
/// A rejected input, worker launch failure or failed write stops Cargo. Discard
/// any partial files and rerun after fixing the reported error.
///
/// # Panics
///
/// Resume an unexpected worker panic after joining the worker thread.
fn main() -> io::Result<()> {
    defmt_checks::configure(io::stdout(), &["pico2"], &env::var("DEFMT_LOG").unwrap_or_default())?;
    build_support::admit()
}
