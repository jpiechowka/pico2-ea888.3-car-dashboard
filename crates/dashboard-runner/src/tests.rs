//! Disposable child-process fixtures use only this test binary and the system shell.
use core::error::Error as _;
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;
use std::env;
use std::fs::{self, File};
use std::io::{self, Read as _, Write as _};
use std::process::Command;
use std::thread::sleep;
use std::time::Instant;

use super::checks::{Checked as _, check, check_eq};
use super::{Failure, FailureKind, Options, Stream, run_bounded, run_stream};

/// Environment selector for one exact test inside a disposable child. Absent for normal tests.
const MODE: &str = "DASHBOARD_RUNNER_FIXTURE";

/// Return the current executable configured for one exact `test` with `mode` and uncaptured standard streams.
///
/// # Errors
/// Return a current-executable lookup failure.
fn fixture(
    test: &str,
    mode: &str,
) -> Result<Command, String> {
    let mut command = Command::new(env::current_exe().checked()?);
    let _configured = command
        .args(["--exact", test, "--nocapture", "--quiet"])
        .env(MODE, mode);
    Ok(command)
}

/// A file-backed stdin of the maximum size preserves arbitrary bytes followed by EOF.
///
/// # Errors
/// Return child I/O, exact byte, launch or rejection failures.
#[test]
fn stdin_exact_bytes_and_eof() -> Result<(), String> {
    if env::var_os(MODE).is_some() {
        let mut bytes = Vec::new();
        let _read = io::stdin().read_to_end(&mut bytes).checked()?;
        return io::stderr().write_all(&bytes).checked();
    }
    let bytes = [0_u8, 0xFF, 1, 0xCE, 0xA9, 0, 0x0D, 0x0A].repeat(1024 * 1024);
    let mut command = fixture("tests::stdin_exact_bytes_and_eof", "input")?;
    let options = Options {
        input: Some(&bytes),
        ..Options::default()
    };
    let report = run_stream(&mut command, options, &mut |_, _| Ok(())).checked()?;
    check!(report.status.success());
    check!(report.stderr == bytes, "input changed en route to stderr");
    let empty = run_stream(&mut command, Options::default(), &mut |_, _| Ok(())).checked()?;
    check!(empty.status.success() && empty.stderr.is_empty());
    let oversized = vec![0_u8; 8 * 1024 * 1024 + 1];
    let invalid = Options {
        input: Some(&oversized),
        ..Options::default()
    };
    let failure = run_bounded(&mut Command::new("not-a-program"), invalid)
        .err()
        .checked()?;
    check_eq!(failure.kind, FailureKind::InvalidInput);
    check!(failure.to_string().contains("stdin"));
    Ok(())
}

/// Reject nonpositive deadlines, pre-cancelled launches, invalid names and absent executables.
///
/// # Errors
/// Return a missing or misclassified failure.
#[test]
fn invalid_launch_and_pre_cancel() -> Result<(), String> {
    let mut absent = Command::new("dashboard-runner-nonexistent-991853");
    let defaults = Options::default();
    let cancelled = AtomicBool::new(true);
    let invalid = Options {
        timeout: Duration::ZERO,
        ..defaults
    };
    let stopped = Options {
        cancelled: Some(&cancelled),
        ..defaults
    };
    for (options, expected) in [
        (invalid, FailureKind::InvalidInput),
        (stopped, FailureKind::Cancelled),
        (defaults, FailureKind::Spawn),
    ] {
        let failure = run_bounded(&mut absent, options).err().checked()?;
        check_eq!(failure.kind, expected);
        check!(failure.stdout.is_empty() && failure.stderr.is_empty());
        check!(failure.cleanup.is_none());
    }
    let bad_argument = run_bounded(Command::new("rustc").arg("before\0after"), defaults)
        .err()
        .checked()?;
    check_eq!(bad_argument.kind, FailureKind::Spawn);
    Ok(())
}

/// Separate quotas admit exact-size stdout and stderr. The live observer sees each accepted byte once.
///
/// # Errors
/// Return a failed launch, inconsistent raw channel or callback mismatch.
#[test]
fn both_streams_at_their_exact_caps() -> Result<(), String> {
    #[cfg(windows)]
    let (program, args, expected_out, expected_err) = (
        "cmd.exe",
        ["/d", "/q", "/c", "echo output&echo diagnostic 1>&2"],
        "output\r\n",
        "diagnostic \r\n",
    );
    #[cfg(unix)]
    let (program, args, expected_out, expected_err) = (
        "/bin/sh",
        ["-c", "printf output; printf diagnostic >&2"],
        "output",
        "diagnostic",
    );
    let options = Options {
        stdout_limit: expected_out.len(),
        stderr_limit: expected_err.len(),
        ..Options::default()
    };
    let mut out = Vec::new();
    let mut err = Vec::new();
    let report = run_stream(Command::new(program).args(args), options, &mut |stream, bytes| {
        match stream {
            Stream::Stdout => out.extend_from_slice(bytes),
            Stream::Stderr => err.extend_from_slice(bytes),
        }
        Ok(())
    })
    .checked()?;
    check!(report.status.success());
    check_eq!(report.stdout, expected_out.as_bytes());
    check_eq!(report.stderr, expected_err.as_bytes());
    check_eq!(out, report.stdout);
    check_eq!(err, report.stderr);
    Ok(())
}

/// A Unicode working directory, literal arguments, environment clear and removal reach the intended child.
///
/// # Errors
/// Return a path, quoting, environment or launch mismatch.
#[test]
fn command_preserves_arguments_and_environment() -> Result<(), String> {
    let values = ["", "space and slash\\", "a\\\"b", " \t\u{3A9}\"", "end"];
    if let Some(directory) = env::var_os(MODE) {
        check_eq!(
            env::current_dir().checked()?.canonicalize().checked()?,
            fs::canonicalize(directory).checked()?
        );
        check_eq!(env::var("DASHBOARD_SAMPLE").checked()?, "first=second \u{3A9}");
        check!(env::var_os("DASHBOARD_REMOVED").is_none());
        check!(env::var_os("PATH").is_none());
        let received: Vec<_> = env::args().skip(5).collect();
        check_eq!(received, values);
        return io::stderr().write_all(b"verified").checked();
    }
    let directory = tempfile::Builder::new().prefix("runner \u{3A9} ").tempdir().checked()?;
    let mut command = fixture("tests::command_preserves_arguments_and_environment", "cwd")?;
    let _configured = command
        .env_clear()
        .env(MODE, directory.path())
        .env("DASHBOARD_SAMPLE", "first=second \u{3A9}")
        .env("DASHBOARD_REMOVED", "private")
        .env_remove("DASHBOARD_REMOVED")
        .current_dir(directory.path())
        .args(values);
    let report = run_stream(&mut command, Options::default(), &mut |_, _| Ok(())).checked()?;
    check!(
        report.status.success(),
        "child mismatch {} {}",
        String::from_utf8_lossy(&report.stdout),
        String::from_utf8_lossy(&report.stderr)
    );
    check_eq!(report.stderr, b"verified");
    directory.close().checked()
}

/// Return the result of a disposable `mode` exercising an orphaned writer, quota, cancellation or failed observer.
///
/// Each writer appends a byte at a time. Compare lengths across a grace period to detect survivors.
///
/// # Errors
/// Return any fixture startup, timeout, failure classification, cleanup or surviving-writer error.
fn exercise_tree(mode: &str) -> Result<Failure, String> {
    let directory = tempfile::tempdir().checked()?;
    let marker = directory.path().join("heartbeat");
    let mut command = fixture("tests::deadline_after_root_exit", mode)?;
    let _directory = command.current_dir(directory.path());
    let cancelled = AtomicBool::new(false);
    let timeout = if mode == "deadline" {
        Duration::from_secs(2)
    } else {
        Duration::from_secs(8)
    };
    let options = Options {
        cancelled: Some(&cancelled),
        timeout,
        stderr_limit: 5000,
        ..Options::default()
    };
    let mut observed = Vec::new();
    let started = Instant::now();
    let failure = run_stream(&mut command, options, &mut |stream, bytes| {
        if stream == Stream::Stderr {
            observed.extend_from_slice(bytes);
            if mode == "callback" {
                return Err(io::Error::other("private callback message"));
            }
            if mode == "cancel" {
                cancelled.store(true, Ordering::Release);
            }
        }
        Ok(())
    })
    .err()
    .checked()?;
    check!(started.elapsed() < Duration::from_secs(7), "cleanup took too long");
    check!(failure.cleanup.is_none(), "cleanup failure");
    check_eq!(observed, failure.stderr);
    check!(marker.try_exists().checked()?, "descendant never reached its barrier");
    sleep(Duration::from_millis(100));
    let stopped = fs::metadata(&marker).checked()?.len();
    check!(stopped > 0, "heartbeat never started");
    sleep(Duration::from_millis(150));
    check_eq!(
        fs::metadata(marker).checked()?.len(),
        stopped,
        "descendant continued writing"
    );
    directory.close().checked()?;
    Ok(failure)
}

/// The grandchild's inherited pipe must remain observable after its direct parent exits.
///
/// A separate invocation runs a disposable writer for at most 20 seconds, even if supervision fails.
///
/// # Errors
/// Return a missing fixture, process or writer error, or evidence that startup never reached the barrier.
#[test]
fn deadline_after_root_exit() -> Result<(), String> {
    let Some(mode) = env::var_os(MODE) else {
        let report = exercise_tree("deadline")?;
        check_eq!(report.kind, FailureKind::Timeout);
        check_eq!(report.stderr, b"ready");
        check!(String::from_utf8_lossy(&report.stdout).contains("test result: ok"));
        return Ok(());
    };
    if mode == "heartbeat" {
        let mut marker = File::create_new("heartbeat").checked()?;
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(20) {
            marker.write_all(b".").checked()?;
            sleep(Duration::from_millis(10));
        }
        return Err("heartbeat escaped supervisor".into());
    }
    let mut descendant = fixture("tests::deadline_after_root_exit", "heartbeat")?
        .spawn()
        .checked()?;
    let started = Instant::now();
    while !fs::metadata("heartbeat").is_ok_and(|info| info.len() > 0) {
        check!(started.elapsed() < Duration::from_secs(5), "heartbeat startup");
        sleep(Duration::from_millis(5));
    }
    if mode == "deadline" {
        io::stderr().write_all(b"ready").checked()?;
        // Deliberately leave a process with inherited pipes for the outer runner's cleanup regression.
        drop(descendant);
        return Ok(());
    }
    while started.elapsed() < Duration::from_secs(12) {
        io::stderr().write_all(&[b'x'; 4096]).checked()?;
    }
    let status = descendant.wait().checked()?;
    Err(format!("producer escaped supervisor ({status})"))
}

/// Force the quota path while the grandchild is alive, checking the precise prefix and known loss.
///
/// # Errors
/// Return a failed fixture or inconsistent observed count, quota or retained bytes.
#[test]
fn quota_delivers_prefix_before_failure() -> Result<(), String> {
    let failure = exercise_tree("quota")?;
    check_eq!(failure.kind, FailureKind::OutputLimit(Stream::Stderr));
    check_eq!(failure.stderr, vec![b'x'; 5000]);
    check!(failure.known_discarded > 0);
    check_eq!(
        failure.observed(Stream::Stderr).checked_sub(5000),
        Some(failure.known_discarded)
    );
    check_eq!(failure.observed(Stream::Stdout), failure.stdout.len());
    check!(failure.to_string().contains("stderr exceeds process output bound"));
    Ok(())
}

/// A synchronous callback error is propagated after terminating the grandchild.
///
/// # Errors
/// Return a missing cause, disclosed private diagnostic or tree failure.
#[test]
fn callback_failure_stops_descendant() -> Result<(), String> {
    let failure = exercise_tree("callback")?;
    check_eq!(failure.kind, FailureKind::Sink(Stream::Stderr));
    check_eq!(failure.source().checked()?.to_string(), "private callback message");
    check!(!failure.to_string().contains("private"));
    Ok(())
}

/// A cancellation raised during live output closes the producer and its grandchild.
///
/// # Errors
/// Return a failed fixture or a terminal cause other than cancellation.
#[test]
fn cancellation_stops_descendant() -> Result<(), String> {
    let failure = exercise_tree("cancel")?;
    check_eq!(failure.kind, FailureKind::Cancelled);
    check!(!failure.stderr.is_empty());
    Ok(())
}
