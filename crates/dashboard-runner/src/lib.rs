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
#![cfg_attr(unix, feature(process_setsid))]
#![cfg_attr(windows, feature(command_resolved_envs))]
//! Host-only process supervision for dashboard builds and checks.
//!
//! Use a trusted program. The runner bounds stdin, both output streams and elapsed time.
//! Cleanup covers a Windows Job or a new Unix process group, including after the direct child exits.
//! Unix descendants that deliberately leave the group are outside the guarantee.
//!
//! # Examples
//!
//! ```
//! use std::process::Command;
//!
//! use dashboard_runner::{Options, run_bounded};
//!
//! let output = run_bounded(Command::new("rustc").arg("-V"), Options::default());
//! assert!(
//!     output.is_ok_and(|report| report.status.success() && report.stdout.starts_with(b"rustc ")),
//!     "read the active compiler's version"
//! );
//! ```

#[cfg(test)]
#[path = "../../dashboard-config/tests/support/checks.rs"]
pub mod checks;
mod cli;
mod failure;
mod supervise;
#[cfg(test)]
mod tests;

use core::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

pub use self::cli::{run_bounded, run_cli, run_cli_status};
pub use self::failure::{Failure, FailureKind, Stream};
pub use self::supervise::{Options, run_stream};

/// Raised once for all supervised commands by the optional process-wide cancellation handler.
static CANCELLED: AtomicBool = AtomicBool::new(false);

/// Install the shared interrupt handler once and return the same sticky cancellation flag for all callers.
///
/// Every runner checks this flag even with a separate caller token. Leave it set after an interruption.
/// CLI invocations subscribe automatically. Library callers may opt in before starting work.
/// Unix also subscribes to termination and hangup signals. The handler remains for the process lifetime.
///
/// # Errors
/// Return the cached registration error if another handler is present or registration fails.
///
/// # Examples
///
/// ```
/// use core::ptr;
///
/// use dashboard_runner::cancellation;
///
/// let first = cancellation();
/// let second = cancellation();
/// assert!(
///     matches!((first, second), (Ok(left), Ok(right)) if ptr::eq(left, right)),
///     "repeated subscriptions share a flag"
/// );
/// ```
///
/// An existing handler in a separate process prevents registration.
///
/// ```
/// use dashboard_runner::cancellation;
///
/// let installed = ctrlc::try_set_handler(|| {});
/// assert!(matches!(installed, Ok(())), "install competing handler");
/// assert!(
///     matches!(cancellation(), Err(error) if error.contains("handler")),
///     "keep the existing owner"
/// );
/// ```
#[inline]
pub fn cancellation() -> Result<&'static AtomicBool, String> {
    /// One installation attempt shared by every caller, including registration failures.
    static HANDLER: OnceLock<Result<(), String>> = OnceLock::new();
    HANDLER
        .get_or_init(|| {
            ctrlc::try_set_handler(|| CANCELLED.store(true, Ordering::Release))
                .map_err(|error| format!("interrupt handler unavailable ({error})"))
        })
        .as_ref()
        .map(|&()| &CANCELLED)
        .map_err(Clone::clone)
}
