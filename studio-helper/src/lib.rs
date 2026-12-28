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
//!
//! # Examples
//!
//! A new session has no pending operations. This does not start the HTTP server.
//!
//! ```
//! use dashboard_helper_protocol::SessionId;
//! use studio_helper::jobs::store::JobStore;
//! let session = SessionId::new("a".repeat(32));
//! assert!(
//!     session.is_ok_and(|id| JobStore::new(id).summaries().is_empty()),
//!     "no jobs before admission"
//! );
//! ```
extern crate alloc;

#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

pub mod flash_output;
pub mod jobs;
mod native;

pub use self::native::{build_input, devices, prerequisites, relay, server};
