//! Regression for a failed pipe reader while a child owns live output handles.
use core::time::Duration;
use std::io;
use std::process::Command;

use super::{FailureKind, Options, Stream, capture};
use crate::checks::{Checked as _, check, check_eq};

/// A read error must reach the caller even when the child still needs cleanup.
///
/// # Errors
/// Return a missing cause, unexpected cleanup failure or wrong stream identity.
#[test]
fn read_failure_stops_child() -> Result<(), String> {
    let limits = Options {
        timeout: Duration::from_secs(8),
        ..Options::default()
    };
    let failure = capture(
        Command::new("rustc").arg("-V"),
        limits,
        |_, _| Err(io::Error::other("reader failed")),
        &mut |_, _| Ok(()),
    )
    .err()
    .checked()?;
    check_eq!(failure.kind, FailureKind::Read(Stream::Stdout));
    check_eq!(failure.cause.checked()?.to_string(), "reader failed");
    check!(failure.cleanup.is_none());
    check!(failure.stdout.is_empty() && failure.stderr.is_empty());
    Ok(())
}
