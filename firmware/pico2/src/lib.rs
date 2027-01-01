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
#![deny(clippy::print_stderr, clippy::print_stdout)]
//! Hardware adapters shared by the dashboard and standalone BLE utilities.
//!
//! Pure state, rendering and protocol models come from `dashboard-core`.
//! The linker defines the core 0 stack bounds. The build-selected clock
//! configuration describes a request and cannot establish the running frequency.
//!
//! # Examples
//!
//! This check needs the RP2350 linker symbols and the current core 0 stack.
//! Run on core 0 after startup, before entering the executor.
//!
//! ```no_run
//! use dashboard_pico2::memory::{core0_stack_bounds, stack_pointer};
//!
//! let (bottom, top) = core0_stack_bounds();
//! assert!(bottom < top, "empty core 0 stack");
//! assert!(
//!     (bottom..=top).contains(&stack_pointer()),
//!     "SP outside the core 0 reservation"
//! );
//! ```
#![no_std]
// A write-condition snapshot must be consumed by one flash operation.
#![feature(negative_impls)]

pub use dashboard_core::*;
pub mod clock_profile;
pub mod flash_guard;
#[path = "drivers/st7789.rs"]
pub mod panel;
#[path = "drivers/watchdog.rs"]
pub mod recovery_watchdog;
pub mod seesaw;
pub mod supervision;

/// Shared hardware timing and stack measurements.
mod profiling {
    pub mod cpu_cycles;
    #[path = "memory.rs"]
    pub mod sram;
}
pub use self::profiling::{cpu_cycles, sram as memory};
