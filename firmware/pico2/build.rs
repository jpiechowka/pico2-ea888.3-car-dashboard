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

mod build_support;

/// Run the same bounded worker used by the build admission tests.
///
/// # Panics
///
/// Propagates failure to start or complete the build worker so Cargo cannot
/// publish an image with missing or rejected inputs.
fn main() { build_support::main(); }
