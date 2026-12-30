//! CLI failure privacy, output forwarding, decoding and validation regressions.
use std::env;
use std::ffi::OsString;
use std::io::{self, Write as _};
use std::process::Command;

use super::{Diagnostics, Options, Publication, dispatch, forward};
use crate::checks::{Checked as _, check, check_eq};
use crate::{FailureKind, Stream};

/// An otherwise successful child that emits a malformed UTF-8 suffix must not publish a prefix.
///
/// # Errors
/// Return an unexpected publication, missing raw bytes or incorrect failure cause.
#[test]
fn malformed_machine_output_is_withheld() -> Result<(), String> {
    /// Present only in the nested producer with binary stdout.
    const CHILD: &str = "DASHBOARD_RUNNER_MALFORMED";
    if env::var_os(CHILD).is_some() {
        return io::stdout().write_all(b"private\xFF").checked();
    }
    let mut command = Command::new(env::current_exe().checked()?);
    let _configured = command.env(CHILD, "1").args([
        "--exact",
        "cli::tests::malformed_machine_output_is_withheld",
        "--nocapture",
    ]);
    let mut published = Vec::new();
    let failure = forward(
        &mut command,
        Options::default(),
        Publication::Machine,
        &mut published,
        &mut io::sink(),
    )
    .err()
    .checked()?;
    check!(published.is_empty());
    check!(failure.stdout.contains(&0xFF));
    check_eq!(failure.kind, FailureKind::Sink(Stream::Stdout));
    check_eq!(failure.cause.as_ref().checked()?.kind(), io::ErrorKind::InvalidData);
    check!(!failure.to_string().contains("private"));
    Ok(())
}

/// Return OS-native arguments for `words` without invoking an intermediary command parser.
fn arguments(words: &[&str]) -> Vec<OsString> { words.iter().map(OsString::from).collect() }

/// Invalid limits must fail before invoking the program. User input must never enter a usage error.
///
/// # Errors
/// Return a missing failure, argument disclosure or leaked machine bytes.
#[test]
fn invalid_cli_options_never_launch() -> Result<(), String> {
    for option in [
        "--timeout=NaN",
        "--timeout=0",
        "--timeout=inf",
        "--stdout-limit=-1",
        "--stderr-limit=XYZ",
        "--unknown",
    ] {
        let args = arguments(&[option, "--", "private-argument"]);
        let mut output = Vec::new();
        let problem = dispatch(&args, &mut output, &mut io::sink()).err().checked()?;
        check!(!problem.contains("private-argument") && !problem.contains("failed to prepare"));
        check!(output.is_empty());
    }
    let mut usage = Vec::new();
    let status = dispatch(&arguments(&["--help"]), &mut usage, &mut io::sink()).checked()?;
    check!(status.success());
    check!(String::from_utf8(usage).checked()?.contains("--json"));
    Ok(())
}

/// A failed producer's machine payload must remain private. Plain streaming still forwards its bytes.
///
/// # Errors
/// Return unexpected child status, errors, payload leakage or missing live bytes.
#[test]
fn failed_machine_output_stays_private() -> Result<(), String> {
    #[cfg(windows)]
    let args = arguments(&[
        "--json",
        "--",
        "cmd.exe",
        "/d",
        "/q",
        "/c",
        "echo PRIVATE_SENTINEL&exit 7",
    ]);
    #[cfg(unix)]
    let args = arguments(&["--json", "--", "/bin/sh", "-c", "echo PRIVATE_SENTINEL; exit 7"]);
    let mut output = Vec::new();
    let mut errors = Vec::new();
    let status = dispatch(&args, &mut output, &mut errors).checked()?;
    check_eq!(status.code(), Some(7_i32));
    check!(output.is_empty() && errors.is_empty());
    let live = dispatch(args.get(1..).checked()?, &mut output, &mut errors).checked()?;
    check_eq!(live.code(), Some(7_i32));
    check!(String::from_utf8(output).checked()?.contains("PRIVATE_SENTINEL"));
    check!(errors.is_empty());
    Ok(())
}

/// Successful machine data is released once, after validation. A broken writer remains an error.
///
/// # Errors
/// Return invalid status, publication, quota or sink behavior.
#[test]
fn success_releases_only_validated_output() -> Result<(), String> {
    let args = arguments(&["--json", "--timeout", "8", "--", "rustc", "-V"]);
    let mut output = Vec::new();
    let status = dispatch(&args, &mut output, &mut io::sink()).checked()?;
    check!(status.success() && output.starts_with(b"rustc "));
    let mut empty: &mut [u8] = &mut [];
    let failure = dispatch(&args, &mut empty, &mut io::sink()).err().checked()?;
    check!(failure.contains("failed to deliver child stdout"));
    let limited = arguments(&["--json", "--stdout-limit=0", "--", "rustc", "-V"]);
    let mut withheld = Vec::new();
    let quota = dispatch(&limited, &mut withheld, &mut io::sink()).err().checked()?;
    check!(quota.contains("stdout exceeds process output bound") && withheld.is_empty());
    Ok(())
}

/// Split scalar boundaries, malformed sequences, private use and directional controls are handled incrementally.
///
/// # Errors
/// Return an unexpected text value or failed write.
#[test]
fn split_unicode_and_controls() -> Result<(), String> {
    let mut terminal = Diagnostics::default();
    let mut output = Vec::new();
    terminal.forward(b"ok\x1B\t\xCE", false, &mut output).checked()?;
    check_eq!(output, b"ok\t");
    terminal
        .forward(b"\xA9\n\xE2\x80\xAE\xEE\x80\x80\xFF\xE2", false, &mut output)
        .checked()?;
    terminal.forward(&[], true, &mut output).checked()?;
    check_eq!(String::from_utf8(output).checked()?, "ok\t\u{3A9}\n\u{FFFD}\u{FFFD}");
    Ok(())
}
