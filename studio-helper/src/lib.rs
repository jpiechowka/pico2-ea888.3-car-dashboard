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
#![cfg_attr(windows, feature(windows_process_extensions_raw_attribute))]
//! Studio jobs, immutable builds and explicit device operations.
extern crate alloc;

#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
mod fixture_checks;

/// Bounded immutable project snapshots and firmware build recipe admission.
pub mod build_input;
/// BOOTSEL identity enumeration and explicit device selection.
pub mod devices;
/// Authenticated bounded browser diagnostic ingress.
mod diagnostics;
/// Platform-owned tool process execution and output disposition.
mod host;
pub mod jobs;
/// Installed-tool discovery with bounded native probes.
pub mod prerequisites;
mod process;
/// Loopback HTTP framing, capability admission and operation dispatch.
pub mod server;

/// Bounded terminal relay of browser diagnostics.
pub mod relay;
/// Console formatting and diagnostic presentation.
mod terminal;

/// Validated local ELF/UF2 publication and retained artifact selection.
mod artifacts;

/// Windows file sharing, stable handles and delete-by-handle ownership.
mod file_locks;

mod device_inspection;

pub mod flash_output;

/// Durable attempt intent and restart recovery without automatic retry.
mod flash_intent;

/// Explicit admitted-image/device transfer, verification and reboot stages.
mod flash;

/// Bounded build-attempt inventory and safe explicit cleanup.
mod build_storage;
/// Preflighted removal of selected local attempt records.
mod flash_cleanup;
