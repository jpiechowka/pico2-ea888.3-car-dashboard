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
#![deny(clippy::print_stderr, clippy::print_stdout, unsafe_code)]
//! Execute the vendored HAL's production arithmetic/admission helpers on the host.
//!
//! These regressions cover bounds and callback ordering; they do not execute registers,
//! assembly, core launch or flash/XIP maintenance on physical hardware.

#[path = "../../firmware/vendor/embassy-rp/src/executor_start.rs"]
pub mod executor_start;
#[path = "../../firmware/vendor/embassy-rp/src/flash_read.rs"]
pub mod flash_read;
#[path = "../../firmware/vendor/embassy-rp/src/multicore_stack.rs"]
pub mod multicore_stack;
#[path = "../../firmware/vendor/embassy-rp/src/pio/batch.rs"]
pub mod pio_batch;
#[path = "../../firmware/vendor/embassy-rp/src/spi_divider.rs"]
pub mod spi_divider;
