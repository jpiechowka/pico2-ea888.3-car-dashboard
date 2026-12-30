//! Disposable benchmark producers exercise the same live callback and deadline as a real capture.
use core::time::Duration;
use std::env;
use std::fs::{self, File};
use std::io::{self, Write as _};
use std::process::Command;
use std::thread::sleep;
use std::time::Instant;

use dashboard_runner::Stream;
use tempfile::tempdir;

use super::capture;
use crate::checks::{Checked as _, check, check_eq};

/// Child-only mode selected by the parent test invocation.
const CHILD: &str = "DASHBOARD_BENCHMARK_TEST_MODE";

/// Return a disposable nested test producer in `mode`, with stdout and stderr uncaptured by libtest.
///
/// # Errors
/// Return current executable lookup failures.
fn fixture(mode: &str) -> Result<Command, String> {
    let mut command = Command::new(env::current_exe().checked()?);
    let _fixture = command
        .args([
            "--exact",
            "bench::tests::process::owned_benchmark_deadline",
            "--nocapture",
            "--quiet",
        ])
        .env(CHILD, mode);
    Ok(command)
}

/// Check retained diagnostics and ensure a timed-out benchmark cannot leave a heartbeat writer running.
///
/// # Errors
/// Return a setup, stream, cleanup, status or deadline mismatch.
#[test]
fn owned_benchmark_deadline() -> Result<(), String> {
    if let Some(mode) = env::var_os(CHILD) {
        if mode == "writer" {
            let mut heartbeat = File::create_new("heartbeat").checked()?;
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(15) {
                heartbeat.write_all(b".").checked()?;
                sleep(Duration::from_millis(15));
            }
            return Err("benchmark writer outlived its supervisor".into());
        }
        if mode == "excess" {
            return io::stdout().write_all(&vec![b'x'; 9 * 1024 * 1024]).checked();
        }
        let mut writer = fixture("writer")?.spawn().checked()?;
        let start = Instant::now();
        while !fs::metadata("heartbeat").is_ok_and(|meta| meta.len() > 0) {
            check!(start.elapsed() < Duration::from_secs(4));
            sleep(Duration::from_millis(10));
        }
        io::stdout().write_all(b"benchmark-stage-ready\n").checked()?;
        io::stdout().flush().checked()?;
        let status = writer.wait().checked()?;
        return Err(format!("unexpected writer termination {status}"));
    }
    let directory = tempdir().checked()?;
    let marker = directory.path().join("heartbeat");
    let mut visible = Vec::new();
    let failure = capture::execute(
        fixture("parent")?.current_dir(directory.path()),
        Duration::from_secs(2),
        &mut |stream, bytes| {
            if stream == Stream::Stdout {
                visible.extend_from_slice(bytes);
            }
            Ok(())
        },
    )
    .err()
    .checked()?;
    check!(failure.contains("deadline"));
    check!(String::from_utf8_lossy(&visible).contains("benchmark-stage-ready"));
    sleep(Duration::from_millis(100));
    let stopped = fs::read(&marker).checked()?;
    check!(!stopped.is_empty());
    sleep(Duration::from_millis(150));
    check_eq!(fs::read(&marker).checked()?, stopped);
    directory.close().checked()
}

/// Capture must retain the exact 8 MiB stdout prefix on quota failure and report a failing child exit.
///
/// # Errors
/// Return an unexpected exit, lost output prefix or survivor.
#[test]
fn output_quota_and_nonzero_status() -> Result<(), String> {
    #[cfg(windows)]
    let (program, arguments) = ("cmd.exe", ["/d", "/c", "echo compile failed & exit /b 7"]);
    #[cfg(not(windows))]
    let (program, arguments) = ("sh", ["-c", "echo compile failed; exit 7"]);
    let mut visible = Vec::new();
    let status = capture::execute(
        Command::new(program).args(arguments),
        Duration::from_secs(10),
        &mut |stream, bytes| {
            if stream == Stream::Stdout {
                visible.extend_from_slice(bytes);
            }
            Ok(())
        },
    )
    .err()
    .checked()?;
    check!(status.contains('7'));
    check!(String::from_utf8_lossy(&visible).contains("compile failed"));
    let mut count = 0_usize;
    let error = capture::execute(
        &mut fixture("excess")?,
        Duration::from_secs(10),
        &mut |stream, bytes| {
            if stream == Stream::Stdout {
                count = count.saturating_add(bytes.len());
            }
            Ok(())
        },
    )
    .err()
    .checked()?;
    check!(error.contains("exceeds process output bound"));
    check_eq!(count, 8_usize * 1024 * 1024);
    Ok(())
}
