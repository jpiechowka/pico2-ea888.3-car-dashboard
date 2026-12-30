//! A live child must not keep an unrelated inheritable pipe writer open.
use core::time::Duration;
use std::env;
use std::io::{self, Write as _};
use std::os::windows::io::AsHandle as _;
use std::process::Command;
use std::thread::sleep;

use super::super::read_available;
use super::inheritable;
use crate::checks::{Checked as _, check, check_eq};
use crate::{FailureKind, Options, Stream, run_stream};

/// A shell's drive metadata must survive a nested launch, while an explicit invalid name still fails.
///
/// # Errors
/// Return an unexpected launch, inherited environment or status result.
#[test]
fn inherited_drive_metadata_is_accepted() -> Result<(), String> {
    /// Marks the nested test entered after cmd.exe updates its drive directory.
    const CHILD: &str = "DASHBOARD_RUNNER_DRIVE_PROBE";
    if env::var_os(CHILD).is_some() {
        check!(env::vars_os().any(|(name, _)| name.as_encoded_bytes().starts_with(b"=")));
        let report = run_stream(
            Command::new("cmd.exe").args(["/d", "/c", "exit", "0"]),
            Options::default(),
            &mut |_, _| Ok(()),
        )
        .checked()?;
        check!(report.status.success());
        return io::stderr().write_all(b"verified").checked();
    }
    let mut command = Command::new("cmd.exe");
    let _configured = command
        .env(CHILD, "1")
        .args(["/d", "/q", "/c", "cd", "/d", "%SystemRoot%", "&&"])
        .arg(env::current_exe().checked()?)
        .args([
            "--exact",
            "supervise::windows::launch::tests::inherited_drive_metadata_is_accepted",
            "--nocapture",
        ]);
    let output = run_stream(&mut command, Options::default(), &mut |_, _| Ok(())).checked()?;
    check!(
        output.status.success(),
        "shell probe {} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    check_eq!(output.stderr, b"verified");
    let invalid = run_stream(command.env("bad=name", "value"), Options::default(), &mut |_, _| Ok(()))
        .err()
        .checked()?;
    check_eq!(invalid.kind, FailureKind::Spawn);
    Ok(())
}

/// Hold an unrelated writer across creation. After the child reports ready, closing the local copy should give EOF.
///
/// # Errors
/// Return a missing child, leaked handle or failed pipe observation.
#[test]
fn excludes_unrelated_inheritable_handles() -> Result<(), String> {
    /// Set only for the disposable child in this test.
    const CHILD: &str = "DASHBOARD_RUNNER_HANDLE_PROBE";
    if env::var_os(CHILD).is_some() {
        io::stderr().write_all(b"ready").checked()?;
        sleep(Duration::from_secs(8));
        return Err("supervisor failed to stop the probe".into());
    }
    let (mut reader, writer) = io::pipe().checked()?;
    let mut sentinel = Some(inheritable(writer.as_handle()).checked()?);
    drop(writer);
    check_eq!(read_available(&mut reader, &mut [0]).checked()?, None);
    let mut command = Command::new(env::current_exe().checked()?);
    let _configured = command.env(CHILD, "1").args([
        "--exact",
        "supervise::windows::launch::tests::excludes_unrelated_inheritable_handles",
        "--nocapture",
    ]);
    let mut observed = None;
    let failure = run_stream(&mut command, Options::default(), &mut |stream, _| {
        if stream == Stream::Stderr {
            drop(sentinel.take());
            observed = read_available(&mut reader, &mut [0])?;
            return Err(io::Error::other("probe finished"));
        }
        Ok(())
    })
    .err()
    .checked()?;
    check!(failure.cleanup.is_none());
    check_eq!(failure.kind, FailureKind::Sink(Stream::Stderr));
    check_eq!(failure.stderr, b"ready");
    check_eq!(observed, Some(0), "unrelated handle reached child");
    Ok(())
}
