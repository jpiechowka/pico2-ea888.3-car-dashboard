//! Browser invocation and process-ownership contracts. No browser binary or user server is required.
use core::time::Duration;
use std::env;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::Path;
use std::process::Command;
use std::thread::sleep;
use std::time::Instant;

use super::owned::{self, Control, Program};
use super::{Launch, run};
use crate::checks::{Checked as _, check, check_eq};

/// Require a single program, an isolated profile, bounded time and an explicit numeric viewport.
///
/// # Errors
/// Return malformed command admission or missing isolation flags.
#[test]
fn arguments() -> Result<(), String> {
    for invalid in [
        "",
        "--browser",
        "--browser one --browser two",
        "--browser one --unknown x",
        "--browser one --timeout 0",
        "--browser one --timeout -1",
        "--browser one --window-size 1,0",
        "--browser one --window-size 100,500,700",
    ] {
        let arguments = invalid.split_whitespace().map(OsString::from).collect::<Vec<_>>();
        check!(Launch::parse(&arguments).is_err());
    }
    let args = ["--browser", "headless.exe", "--window-size", "760,1000"].map(OsString::from);
    let launch = Launch::parse(&args)?;
    check_eq!(launch.timeout, Duration::from_secs(90));
    let command = launch.command(Path::new("temporary profile"), 2000);
    for expected in [
        "--disable-extensions",
        "--window-size=760,1000",
        "--user-data-dir=temporary profile",
        "http://127.0.0.1:2000/?browser-tests=1",
    ] {
        check!(command.get_args().any(|arg| arg == expected));
    }
    Ok(())
}

/// A private environment setting on disposable copies of this test binary.
const FIXTURE: &str = "DASHBOARD_BROWSER_TEST_CHILD";

/// Return a bounded child command for `mode`, operating exclusively in `directory`.
///
/// # Errors
/// Return a missing test executable.
fn child(
    mode: &str,
    directory: &Path,
) -> Result<Command, String> {
    let mut command = Command::new(env::current_exe().checked()?);
    let _prepared = command
        .args([
            "--exact",
            "browser::tests::owned_tree",
            "--nocapture",
            "--test-threads=1",
        ])
        .current_dir(directory)
        .env(FIXTURE, mode);
    Ok(command)
}

/// Write private heartbeat evidence for at most 20 seconds. Never use a PID to infer liveness.
///
/// # Errors
/// Return file failures or an escaped heartbeat.
fn writer() -> Result<(), String> {
    let mut file = File::create_new("heartbeat").checked()?;
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(20) {
        file.write_all(b".").checked()?;
        sleep(Duration::from_millis(10));
    }
    Err("heartbeat escaped browser cleanup".into())
}

/// Run a disposable direct child in `mode`. The parent test verifies descendant cleanup after direct exit.
///
/// # Errors
/// Return any process creation, output, timeout or join error.
fn fixture(mode: &str) -> Result<(), String> {
    match mode {
        "writer" => return writer(),
        "wrong" | "long" => {
            let mut log = io::stderr().lock();
            if mode == "wrong" {
                log.write_all(b"Studio helper listening at http://127.0.0.1:87650;\n")
                    .checked()?;
            } else {
                log.write_all(&[b'x'; 4097]).checked()?;
            }
            return Ok(());
        }
        "exit" | "alive" => {}
        _ => return Err("unknown process test fixture".into()),
    }
    let mut descendant = child("writer", Path::new("."))?.spawn().checked()?;
    let started = Instant::now();
    while !fs::metadata("heartbeat").is_ok_and(|state| state.len() > 0) {
        check!(started.elapsed() < Duration::from_secs(5), "descendant did not start");
        sleep(Duration::from_millis(10));
    }
    if mode == "exit" {
        // Deliberately leave a real descendant holding the output pipes across direct child exit.
        drop(descendant);
        return fs::write("exiting", []).checked();
    }
    let status = descendant.wait().checked()?;
    Err(format!("descendant escaped deadline ({status})"))
}

/// Return after `directory` has the requested `marker` and `control` remains live.
///
/// # Errors
/// Return failure if the private child cannot produce evidence within the test deadline.
fn wait_for(
    control: &Control,
    directory: &Path,
    marker: &str,
) -> Result<(), String> {
    while !directory.join(marker).is_file() {
        control.live()?;
        sleep(Duration::from_millis(10));
    }
    control.live()
}

/// Return the verified heartbeat length within `directory`.
///
/// # Errors
/// Return missing or empty evidence.
fn pulse(directory: &Path) -> Result<u64, String> {
    let count = fs::metadata(directory.join("heartbeat")).checked()?.len();
    check!(count > 0);
    Ok(count)
}

/// Return after observing that `directory` contains a stopped writer's heartbeat over a 200 ms interval.
///
/// # Errors
/// Return unexpected growth, missing output or read errors.
fn stopped(directory: &Path) -> Result<(), String> {
    sleep(Duration::from_millis(100));
    let before = pulse(directory)?;
    sleep(Duration::from_millis(200));
    check_eq!(pulse(directory)?, before);
    Ok(())
}

/// Stop only the selected browser tree even when its immediate parent exits and another tree is active.
///
/// # Errors
/// Return process failures, crossed ownership, surviving descendants or missing evidence.
#[test]
fn owned_tree() -> Result<(), String> {
    if let Ok(mode) = env::var(FIXTURE) {
        return fixture(&mode);
    }
    let first = tempfile::tempdir().checked()?;
    let second = tempfile::tempdir().checked()?;
    owned::exercise(
        Program::Browser,
        &mut child("alive", first.path())?,
        Duration::from_secs(12),
        |outer| {
            wait_for(outer, first.path(), "heartbeat")?;
            owned::exercise(
                Program::Browser,
                &mut child("exit", second.path())?,
                Duration::from_secs(6),
                |inner| {
                    wait_for(inner, second.path(), "exiting")?;
                    sleep(Duration::from_millis(200));
                    inner.live()
                },
            )?;
            let initial = pulse(first.path())?;
            stopped(second.path())?;
            check!(
                pulse(first.path())? > initial,
                "another tree's cleanup crossed ownership"
            );
            outer.live()
        },
    )?;
    stopped(first.path())?;
    first.close().checked()?;
    second.close().checked()
}

/// Check hard timeout against an actual live root and grandchild tree rather than a process mock.
///
/// # Errors
/// Return missing evidence, premature failure, an accepted timeout or surviving descendant.
#[test]
fn timeout_cleanup() -> Result<(), String> {
    let directory = tempfile::tempdir().checked()?;
    let limit = Duration::from_secs(3);
    let started = Instant::now();
    let result = owned::exercise(
        Program::Browser,
        &mut child("alive", directory.path())?,
        limit,
        |control| {
            wait_for(control, directory.path(), "heartbeat")?;
            loop {
                control.live()?;
                sleep(Duration::from_millis(20));
            }
        },
    );
    check!(result.is_err() && started.elapsed() >= limit);
    stopped(directory.path())?;
    directory.close().checked()
}

/// A missing executable, malformed first line or wrong authority must prevent every HTTP request.
///
/// # Errors
/// Return admitted startup, any attempt to access a listener or a process error while arranging the fixture.
#[test]
fn no_contact_after_failed_startup() -> Result<(), String> {
    let directory = tempfile::tempdir().checked()?;
    fs::write(directory.path().join("index.html"), "fixture").checked()?;
    fs::write(directory.path().join("fixture.wasm"), b"\0asm").checked()?;
    let launch = run(&[
        "--browser".into(),
        directory.path().join("no-such-browser").into_os_string(),
        "--dist".into(),
        directory.path().as_os_str().to_owned(),
        "--timeout".into(),
        "5".into(),
    ]);
    check!(launch.err().checked()?.contains("owned process"));
    for mut command in [
        Command::new(directory.path().join("no-such-helper")),
        child("wrong", directory.path())?,
        child("long", directory.path())?,
    ] {
        let mut contacted = false;
        let result = owned::exercise(Program::Helper, &mut command, Duration::from_secs(6), |_control| {
            contacted = true;
            Ok(())
        });
        check!(result.is_err() && !contacted);
    }
    directory.close().checked()
}
