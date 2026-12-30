//! Use one process tree per test. A successful interaction still requires joined, clean cancellation.
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;
use std::io;
use std::process::Command;
use std::thread::{self, sleep};
use std::time::Instant;

use dashboard_runner::{FailureKind, Options, Stream, cancellation, run_stream};

use crate::event;

/// Command-specific output handling. Never echo helper output or capabilities.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Program {
    /// Browser stdout and stderr may contribute bounded test-console lines on failure.
    Browser,
    /// The helper must identify a successful loopback bind on its first stderr line.
    Helper,
}

impl Program {
    /// Return the fixed event correlation label for this process.
    ///
    /// The concurrent browser fixtures log under the same stage without sharing cancellation state.
    /// See [`browser::tests::owned_tree`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/tests.rs).
    const fn tool(self) -> &'static str {
        match self {
            Self::Browser => "browser-tests",
            Self::Helper => "helper-http",
        }
    }
}

/// Coordination only. The supervisor owns the process tree and handles.
pub(super) struct Control {
    /// Deadline includes process startup, work and reporting.
    deadline: Instant,
    /// Sticky process interruption shared with the runner.
    interrupted: &'static AtomicBool,
    /// Raised when the supervisor returns, including premature exits and quota violations.
    finished: AtomicBool,
    /// Set only after validating the exact helper's bind announcement.
    ready: AtomicBool,
}

impl Control {
    /// Subscribe to cancellation and return a shared deadline for a new run under `timeout`.
    ///
    /// A zero-duration check must fail before invoking the connector.
    /// See [`browser::helper::tests::response_transport`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/helper/tests.rs).
    ///
    /// # Errors
    /// Return a timer overflow or interruption handler conflict.
    pub(super) fn new(timeout: Duration) -> Result<Self, String> {
        Ok(Self {
            deadline: Instant::now()
                .checked_add(timeout)
                .ok_or("integration deadline overflow")?,
            interrupted: cancellation()?,
            finished: AtomicBool::new(false),
            ready: AtomicBool::new(false),
        })
    }

    /// Return the shared monotonic deadline for this invocation.
    ///
    /// An idle preconnect cannot block the next browser report until the deadline.
    /// See [`browser::server::tests::speculative_socket`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/server/tests.rs).
    pub(super) const fn deadline(&self) -> Instant { self.deadline }

    /// Check elapsed time and cancellation before contacting an owned listener.
    ///
    /// Running a heartbeat until expiry forces tree cleanup.
    /// See [`browser::tests::timeout_cleanup`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/tests.rs).
    ///
    /// # Errors
    /// Return a cancellation, process loss or deadline error.
    pub(super) fn live(&self) -> Result<(), String> {
        if self.interrupted.load(Ordering::Acquire) {
            return Err("interrupted during integration checks".into());
        }
        if self.finished.load(Ordering::Acquire) {
            return Err("owned process exited during integration checks".into());
        }
        if Instant::now() >= self.deadline {
            return Err("integration deadline expired".into());
        }
        Ok(())
    }

    /// Wait at most five seconds for the owned helper to bind. No fallback to an existing listener.
    ///
    /// An absent executable cannot authorize a request to an existing listener.
    /// See [`browser::tests::no_contact_after_failed_startup`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/tests.rs).
    ///
    /// # Errors
    /// Return startup, cancellation or deadline failures before any client connection.
    fn wait_ready(&self) -> Result<(), String> {
        let start = Instant::now();
        while !self.ready.load(Ordering::Acquire) {
            self.live()?;
            if start.elapsed() >= Duration::from_secs(5) {
                return Err("owned helper did not announce a bind within five seconds".into());
            }
            sleep(Duration::from_millis(5));
        }
        self.live()
    }

    /// Append `bytes` to the helper's first stderr `line` until a bounded bind announcement arrives.
    ///
    /// Neither an oversized line nor a different port can authorize a connection.
    /// See [`browser::tests::no_contact_after_failed_startup`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/tests.rs).
    ///
    /// # Errors
    /// Return an error for a wrong authority, failed bind, invalid first line or more than 4096 bytes including the
    /// line ending.
    fn announcement(
        &self,
        line: &mut Vec<u8>,
        bytes: &[u8],
    ) -> io::Result<()> {
        if self.ready.load(Ordering::Acquire) {
            return Ok(());
        }
        for &byte in bytes {
            if line.len() >= 4096 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            line.push(byte);
            if byte == b'\n' {
                if !line.starts_with(b"Studio helper listening at http://127.0.0.1:8765;") {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                self.ready.store(true, Ordering::Release);
                break;
            }
        }
        Ok(())
    }
}

/// Log only test-console lines from the last 64 KiB of `bytes` with at most 12,000 bytes emitted per channel.
///
/// A timed-out disposable browser reaches the bounded failure reporting path.
/// See [`browser::tests::timeout_cleanup`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/tests.rs).
///
/// # Errors
/// Return failures publishing a bounded diagnostic.
fn console(bytes: &[u8]) -> Result<(), String> {
    let tail = bytes.get(bytes.len().saturating_sub(0x0001_0000)..).unwrap_or_default();
    let decoded = String::from_utf8_lossy(tail);
    let diagnostics = decoded
        .lines()
        .filter(|line| line.contains("CONSOLE") || line.contains("browser test"))
        .collect::<Vec<_>>()
        .join("\n");
    let start = diagnostics.ceil_char_boundary(diagnostics.len().saturating_sub(12_000));
    for line in diagnostics.get(start..).unwrap_or_default().lines() {
        event("browser-tests", "console", format_args!("{line}"))?;
    }
    Ok(())
}

/// Run `command` for `program` under `timeout`, checking `work` against the owned process.
/// The cancellation flag and process supervisor remain alive until the tree has stopped.
///
/// A surviving grandchild is stopped while a second tree keeps writing.
/// See [`browser::tests::owned_tree`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/tests.rs).
///
/// # Errors
/// Return command, startup, deadline, stream, test, cancellation, reporting or cleanup failures.
pub(super) fn exercise<Work>(
    program: Program,
    command: &mut Command,
    timeout: Duration,
    work: Work,
) -> Result<(), String>
where
    Work: FnOnce(&Control) -> Result<(), String>,
{
    let control = Control::new(timeout)?;
    let stop = AtomicBool::new(false);
    let options = Options {
        timeout,
        cancelled: Some(&stop),
        ..Options::default()
    };
    event(
        program.tool(),
        "launch",
        format_args!(
            "owned tree timeout_s={} stream_limit={}",
            timeout.as_secs(),
            options.stdout_limit
        ),
    )?;
    let (observed, termination) = thread::scope(|scope| {
        let worker = thread::Builder::new()
            .name("integration-owner".into())
            .spawn_scoped(scope, || {
                let mut first = Vec::new();
                let result = run_stream(command, options, &mut |stream, bytes| {
                    if program == Program::Helper && stream == Stream::Stderr {
                        control.announcement(&mut first, bytes)?;
                    }
                    Ok(())
                });
                control.finished.store(true, Ordering::Release);
                result
            })
            .map_err(|error| error.to_string())?;
        let initial = if program == Program::Helper {
            control.wait_ready()
        } else {
            control.live()
        };
        let result = initial.and_then(|()| work(&control)).and_then(|()| control.live());
        stop.store(true, Ordering::Release);
        let joined = worker.join().map_err(|_panic| "process supervisor panicked")?;
        Ok::<_, String>((result, joined))
    })?;
    event(program.tool(), "joined", format_args!("owned supervisor stopped"))?;
    if program == Program::Browser && observed.is_err() {
        let (stdout, stderr) = match termination.as_ref() {
            Ok(output) => (&output.stdout, &output.stderr),
            Err(failure) => (&failure.stdout, &failure.stderr),
        };
        console(stdout)?;
        console(stderr)?;
    }
    match termination {
        Err(failure)
            if failure.kind == FailureKind::Cancelled
                && failure.cleanup.is_none()
                && !control.interrupted.load(Ordering::Acquire) =>
        {
            observed
        }
        Err(failure) => Err(format!("owned process: {failure}")),
        Ok(output) => Err(format!("owned process stopped unexpectedly ({})", output.status)),
    }
}
