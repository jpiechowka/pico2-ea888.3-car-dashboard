//! Owned native command supervisor for probes, capture and explicit Flash.
//! Callers supply fixed executable/argument contracts, never browser command text.
//!
//! All targets check cancellation and executable paths. Only Windows binds the
//! launch arguments, working directory and output sink. Other hosts refuse dispatch.
use core::cell::{Cell, RefCell};
use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::jobs::OutputClosure;
/// Process-wide cancellation latch for the helper's single admitted native operation.
static CANCEL: AtomicBool = AtomicBool::new(false);
/// Requests cancellation; active transfer defers observation until its owned command boundary.
///
/// The transfer test injects the same cancellation signal locally to avoid affecting other tests. See
/// [`transfer_defers_cancel_to_owned_process_boundary`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/process.rs).
pub(super) fn request_cancel() { CANCEL.store(true, Ordering::SeqCst); }
/// Clears cancellation before an exclusively admitted new operation; callers must not overlap operations.
///
/// The isolated test resets only its local signal before the first launch. See
/// [`transfer_defers_cancel_to_owned_process_boundary`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/process.rs).
pub(super) fn reset_cancel() { CANCEL.store(false, Ordering::SeqCst); }
/// Returns global cancellation, or thread-local injected cancellation in tests.
///
/// A stderr line triggers cancellation on the test thread. See
/// [`cancellation_finishes_both_streams_and_accounts_loss`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/process/windows.rs).
pub(super) fn cancelled() -> bool {
    #[cfg(test)]
    if TEST_CANCEL.get() {
        return true;
    }
    CANCEL.load(Ordering::SeqCst)
}
#[cfg(test)]
thread_local! {
    /// Test-thread cancellation injection, independent of parallel supervisor tests.
    static TEST_CANCEL: Cell<bool> = const { Cell::new(false) };
}
/// Permanent process-wide quarantine after a supervised tree could not be confirmed closed.
static CLEANUP_FAILED: AtomicBool = AtomicBool::new(false);
/// Returns whether cleanup quarantine forbids any further native command launch.
///
/// After successful cleanup the output remains incomplete without a quarantine. See
/// [`deadline_retains_sanitized_partial_line`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/process/windows.rs).
pub(super) fn cleanup_failed() -> bool { CLEANUP_FAILED.load(Ordering::SeqCst) }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Supervisor failure independent of a child's ordinary nonzero exit status.
pub(super) enum FailureKind {
    /// Cancellation observed before launch or outside protected transfer.
    Cancelled,
    /// Per-command or enclosing inspection deadline expired.
    Deadline,
    #[cfg(windows)]
    /// Raw stdout or stderr exceeded its independent byte allowance.
    OutputLimit,
    /// Executable/path/spawn/pipe/wait operation failed or native host is unsupported.
    Io,
    #[cfg(windows)]
    /// Owned build-attempt scratch accounting failed or exceeded its budget.
    Scratch,
    /// Owned tree termination/reaping failed; further native operations are quarantined.
    Cleanup,
}

#[derive(Debug)]
/// Supervisor error with bounded sanitized diagnostic tails and explicit incomplete-output accounting.
pub(super) struct Failure {
    /// Typed cause; cleanup failure supersedes the original operation failure.
    kind: FailureKind,
    /// Supervisor diagnostic, without machine stdout when masked by `ProcessContext`.
    message: String,
    /// Pipe output may be incomplete after abnormal supervision or bounded recovery.
    output_incomplete: bool,
    /// Known raw bytes discarded after a stream's quota; not a count of unknowable unobserved output.
    discarded_bytes: u64,
    /// Last at-most-2048 UTF-8 bytes of sanitized stdout on failure.
    stdout_tail: String,
    /// Last at-most-2048 UTF-8 bytes of sanitized stderr on failure.
    stderr_tail: String,
}
impl Failure {
    /// Returns `kind`/`message` failure with no observed loss or captured tail; runner fills those facts after cleanup.
    ///
    /// A deadline starts with a typed cause, then receives the retained line. See
    /// [`deadline_retains_sanitized_partial_line`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/process/windows.rs).
    fn new(
        kind: FailureKind,
        message: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            message: message.into(),
            output_incomplete: false,
            discarded_bytes: 0,
            stdout_tail: String::new(),
            stderr_tail: String::new(),
        }
    }
}
impl fmt::Display for Failure {
    /// Write the message and nonempty sanitized tails to `f`. Return the formatter result.
    ///
    /// # Errors
    /// Propagate the first formatter error.
    ///
    /// A timed out probe retains the sanitized partial diagnostic in the formatted error. See
    /// [`deadline_retains_sanitized_partial_line`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/process/windows.rs).
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        self.message.fmt(f)?;
        for (name, tail) in [("stdout", &self.stdout_tail), ("stderr", &self.stderr_tail)] {
            if !tail.is_empty() {
                write!(f, "; {name} tail: {tail}")?;
            }
        }
        Ok(())
    }
}
/// Explicit owner of all child output facts for one operation, including probes
/// whose failures become report rows instead of aborting the operation.
#[derive(Default)]
pub(super) struct ProcessContext {
    /// Sticky incomplete-output evidence from any failed child in this operation.
    incomplete: bool,
    /// Saturating sum of known discarded raw bytes across failed children.
    discarded_bytes: u64,
    /// Most recent supervisor failure; ordinary child exit codes do not populate it.
    last_failure: Option<FailureKind>,
}
impl ProcessContext {
    /// Returns the most recently recorded supervisor failure or None before any failure.
    ///
    /// The nested probe records the deadline cause. See
    /// [`large_probe_budget_keeps_nested_deadline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/process.rs).
    pub(super) const fn last_failure(&self) -> Option<FailureKind> { self.last_failure }

    /// Records cancellation between commands without fabricating a child exit or lost output.
    ///
    /// Cancellation after transfer preserves the completed output. See
    /// [`transfer_defers_cancel_to_owned_process_boundary`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/process.rs).
    pub(super) const fn record_cancellation(&mut self) { self.last_failure = Some(FailureKind::Cancelled); }

    /// Returns successful `result` unchanged; on failure accumulates loss, records cause and returns display text.
    ///
    /// # Errors
    /// Return the diagnostic on any supervisor failure. Cleanup failures latch global quarantine
    /// even when the operation later converts them into report rows.
    ///
    /// A timeout affects only its own operation. See
    /// [`deadline_retains_sanitized_partial_line`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/process/windows.rs).
    fn record(
        &mut self,
        result: Result<Output, Failure>,
    ) -> Result<Output, String> {
        result.map_err(|failure| {
            self.incomplete |= failure.output_incomplete;
            self.discarded_bytes = self.discarded_bytes.saturating_add(failure.discarded_bytes);
            self.last_failure = Some(failure.kind);
            if failure.kind == FailureKind::Cleanup {
                CLEANUP_FAILED.store(true, Ordering::SeqCst);
            }
            failure.to_string()
        })
    }

    /// Returns synchronous-worker closure evidence including additional ingress-loss `bytes` and `chunks`.
    /// Tree emptiness is false after any global cleanup failure; loss totals saturate and never imply complete output.
    ///
    /// Fresh operations must not inherit another operation's output loss. See
    /// [`deadline_retains_sanitized_partial_line`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/process/windows.rs).
    pub(super) fn closure(
        &self,
        bytes: u64,
        chunks: u64,
    ) -> OutputClosure {
        OutputClosure {
            workers_joined: true,
            tree_empty: !cleanup_failed(),
            output_incomplete: self.incomplete || bytes > 0 || chunks > 0,
            discarded_bytes: self.discarded_bytes.saturating_add(bytes),
            discarded_chunks: chunks,
        }
    }

    /// Runs fixed absolute `path` with `args` in `cwd`; returns captured output even for nonzero exit.
    ///
    /// # Errors
    /// Short-probe deadline/output/cancellation/native failures accumulate in this operation and return sanitized text.
    ///
    /// An exhausted budget rejects even a missing executable before launch. See
    /// [`large_probe_budget_keeps_nested_deadline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/process.rs).
    pub(super) fn run(
        &mut self,
        path: &Path,
        args: &[&str],
        cwd: &Path,
    ) -> Result<Output, String> {
        self.record(run(path, args, cwd))
    }

    /// Runs fixed absolute `path` with `args` in `cwd`, delivering sanitized `(stderr, text)` chunks to `sink`.
    /// `machine_stdout` removes stdout failure tails, but callers must also filter the sink when stdout is private.
    /// Returns complete captured output even for a nonzero exit. The sink must not panic or block.
    ///
    /// # Errors
    /// Record launch, cancellation, timeout, output, scratch and cleanup failures in this operation.
    ///
    /// A missing converter cannot produce a machine response. See
    /// [`missing_executable`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/process/windows.rs).
    pub(super) fn capture(
        &mut self,
        path: &Path,
        args: &[&str],
        cwd: &Path,
        machine_stdout: bool,
        sink: &mut dyn FnMut(bool, &str),
    ) -> Result<Output, String> {
        self.record_capture(run_capture_stream(path, args, cwd, sink), machine_stdout)
    }

    /// Returns recorded `result`, stripping stdout failure tails when `machine_stdout` contains private machine data.
    ///
    /// # Errors
    /// Record loss and return the sanitized failure message when the command did not complete.
    ///
    /// The diagnostic must omit private stdout and preserve stderr. See
    /// [`failed_machine_report_retains_only_public_stderr_tail`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/process/windows.rs).
    fn record_capture(
        &mut self,
        result: Result<Output, Failure>,
        machine_stdout: bool,
    ) -> Result<Output, String> {
        self.record(result.map_err(|mut failure| {
            if machine_stdout {
                failure.stdout_tail.clear();
            }
            failure
        }))
    }

    /// Runs fixed absolute `path`/`args` in `cwd` under flash policy; `transfer` defers ordinary cancellation,
    /// `reboot` selects the shorter deadline, and `sink` receives sanitized stream text and must not panic/block.
    /// Returns captured exit/output. The caller separately verifies exact tool semantics.
    ///
    /// # Errors
    /// Return the recorded supervision error. A failed transfer can leave flash partially written.
    ///
    /// Transfer can finish even after the caller requests cancellation. See
    /// [`transfer_defers_cancel_to_owned_process_boundary`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/process.rs).
    pub(super) fn flash(
        &mut self,
        path: &Path,
        args: &[&str],
        cwd: &Path,
        transfer: bool,
        reboot: bool,
        sink: &mut dyn FnMut(bool, &str),
    ) -> Result<Output, String> {
        self.record(run_flash(path, args, cwd, transfer, reboot, sink))
    }
}
#[derive(Debug)]
/// Complete supervised child result; success here means closed process tree/pipes, not successful command semantics.
pub(super) struct Output {
    /// Raw interpreted child exit code, or `None` when the platform supplies none.
    pub code: Option<i32>,
    /// Sanitized bounded stdout records joined with newlines.
    pub stdout: String,
    /// Exact bounded stdout bytes for strict machine admission; never directly relayed as text.
    pub raw_stdout: Vec<u8>,
    /// Sanitized bounded stderr records joined with newlines.
    pub stderr: String,
    /// Exact bounded stderr bytes for strict command admission.
    pub raw_stderr: Vec<u8>,
}
#[cfg(windows)]
mod windows;
thread_local! {
    /// Optional enclosing deadline for sequential short probes on this worker thread.
    static PROBE_DEADLINE: Cell<Option<(Instant, Duration)>> = const { Cell::new(None) };
}
/// Runs synchronous `work` with a thread-local probe budget of `duration`, returning its result.
///
/// Nested scopes replace then restore the prior deadline, including unwinding; work itself is not preempted.
/// Measuring elapsed time avoids overflowing the platform clock for long budgets.
///
/// A zero inner budget still expires under the maximum outer budget. See
/// [`large_probe_budget_keeps_nested_deadline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/process.rs).
pub(super) fn with_probe_deadline<T>(
    duration: Duration,
    work: impl FnOnce() -> T,
) -> T {
    /// Restores the enclosing deadline when this synchronous scope exits.
    struct Reset(
        /// Prior thread-local deadline, or no enclosing scope.
        Option<(Instant, Duration)>,
    );
    impl Drop for Reset {
        /// Restores the previous deadline, including during unwinding.
        fn drop(&mut self) { PROBE_DEADLINE.set(self.0); }
    }
    let previous = PROBE_DEADLINE.replace(Some((Instant::now(), duration)));
    let _reset = Reset(previous);
    work()
}
/// Maximum raw bytes per stream for short probes.
#[cfg(windows)]
const PROBE_LIMIT: usize = 0x0001_0000;

/// Runs fixed absolute executable `path` with `args` in `cwd`, returning complete output for any child exit code.
///
/// Windows limits each stream to 65,536 raw bytes and time to min(15 seconds, remaining probe budget).
///
/// # Errors
/// Cancellation, cleanup quarantine, relative paths, unsupported host or supervision failures return typed errors.
///
/// An expired budget prevents a child launch. See
/// [`large_probe_budget_keeps_nested_deadline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/process.rs).
pub(super) fn run(
    path: &Path,
    #[cfg(windows)] args: &[&str],
    #[cfg(not(windows))] _: &[&str],
    #[cfg(windows)] cwd: &Path,
    #[cfg(not(windows))] _: &Path,
) -> Result<Output, Failure> {
    if cancelled() {
        return Err(Failure::new(FailureKind::Cancelled, "cancelled: probe check cancelled"));
    }
    if cleanup_failed() {
        return Err(Failure::new(
            FailureKind::Cleanup,
            "cleanup fatal: no further probes permitted",
        ));
    }
    if !path.is_absolute() {
        return Err(Failure::new(FailureKind::Io, "probe executable must be absolute"));
    }
    #[cfg(windows)]
    {
        let timeout = PROBE_DEADLINE.get().map_or(Duration::from_secs(15), |(start, budget)| {
            budget.saturating_sub(start.elapsed()).min(Duration::from_secs(15))
        });
        if timeout.is_zero() {
            return Err(Failure::new(
                FailureKind::Deadline,
                "deadline: inspection budget exhausted",
            ));
        }
        let result = windows::run(path, args, cwd, timeout, PROBE_LIMIT);
        if result
            .as_ref()
            .is_err_and(|failure| failure.kind == FailureKind::Cleanup)
        {
            CLEANUP_FAILED.store(true, Ordering::SeqCst);
        }
        result
    }
    #[cfg(not(windows))]
    {
        Err(Failure::new(FailureKind::Io, "native checks require Windows 10/11 x64"))
    }
}

/// Fixed capture command only. Build output is bounded independently of short probes.
///
/// Runs absolute `python` (also used for the pinned converter) with fixed `args` in `cwd` and sanitized `sink`
/// delivery. Returns complete captured output for any exit, or typed cancellation/host/process error; Windows allows
/// 1800 seconds and 8 MiB per raw stream. `sink` must not panic or block; caller owns machine-stdout visibility
/// filtering.
///
/// # Errors
/// Return the cancellation, quarantine, host, path, scratch, deadline, stream or cleanup failure.
///
/// An absent converter produces no child records. See
/// [`missing_executable`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/process/windows.rs).
pub(super) fn run_capture_stream(
    python: &Path,
    #[cfg(windows)] args: &[&str],
    #[cfg(not(windows))] _: &[&str],
    #[cfg(windows)] cwd: &Path,
    #[cfg(not(windows))] _: &Path,
    #[cfg(windows)] sink: &mut dyn FnMut(bool, &str),
    #[cfg(not(windows))] _: &mut dyn FnMut(bool, &str),
) -> Result<Output, Failure> {
    if cancelled() || cleanup_failed() {
        return Err(Failure::new(
            if cleanup_failed() {
                FailureKind::Cleanup
            } else {
                FailureKind::Cancelled
            },
            "Capture unavailable after cancellation or cleanup failure",
        ));
    }
    if !python.is_absolute() {
        return Err(Failure::new(FailureKind::Io, "Python executable must be absolute"));
    }
    #[cfg(windows)]
    {
        let result = windows::run_stream(python, args, cwd, Duration::from_mins(30), 8 * 1024 * 1024, sink);
        if result
            .as_ref()
            .is_err_and(|failure| failure.kind == FailureKind::Cleanup)
        {
            CLEANUP_FAILED.store(true, Ordering::SeqCst);
        }
        result
    }
    #[cfg(not(windows))]
    {
        Err(Failure::new(FailureKind::Io, "Windows native host required"))
    }
}

thread_local! {
    /// True only while this worker owns a non-cancellable ordinary transfer command.
    static TRANSFER_ACTIVE: Cell<bool> = const { Cell::new(false) };
}
#[cfg(windows)]
/// Returns whether this thread's active fixed load command defers ordinary cancellation.
///
/// The deferral must end before the next launch. See
/// [`transfer_defers_cancel_to_owned_process_boundary`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/process.rs).
pub(super) fn transfer_active() -> bool { TRANSFER_ACTIVE.get() }
/// Ordinary cancellation is deferred only while the fixed load command is owned.
/// Deadlines and fatal cleanup still apply; no retry is performed.
///
/// Runs absolute `path` with fixed `args` in `cwd`; `transfer` controls cancellation deferral and `reboot`
/// selects 15 seconds instead of 120. Each raw stream is capped at 16 MiB; `sink` must not panic/block.
/// Returns closed-child output for any exit.
///
/// # Errors
/// Cancellation, quarantine or a relative path prevents dispatch. A failed child supervisor may
/// leave the device partially written. No subsequent command is launched automatically.
///
/// A cancelled transfer finishes before the next command is rejected. See
/// [`transfer_defers_cancel_to_owned_process_boundary`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/process.rs).
pub(super) fn run_flash(
    path: &Path,
    #[cfg(windows)] args: &[&str],
    #[cfg(not(windows))] _: &[&str],
    #[cfg(windows)] cwd: &Path,
    #[cfg(not(windows))] _: &Path,
    transfer: bool,
    #[cfg(windows)] reboot: bool,
    #[cfg(not(windows))] _: bool,
    #[cfg(windows)] sink: &mut dyn FnMut(bool, &str),
    #[cfg(not(windows))] _: &mut dyn FnMut(bool, &str),
) -> Result<Output, Failure> {
    /// Clears transfer deferral when the owned command scope exits.
    struct Reset;
    impl Drop for Reset {
        /// Restores ordinary cancellation on success, failure or unwind.
        fn drop(&mut self) { TRANSFER_ACTIVE.set(false); }
    }
    if cancelled() || cleanup_failed() || !path.is_absolute() {
        return Err(Failure::new(
            if cleanup_failed() {
                FailureKind::Cleanup
            } else {
                FailureKind::Cancelled
            },
            "cancelled: flash command not launched",
        ));
    }
    TRANSFER_ACTIVE.set(transfer);
    let _reset = Reset;
    #[cfg(windows)]
    {
        let result = windows::run_stream(
            path,
            args,
            cwd,
            Duration::from_secs(if reboot { 15 } else { 120 }),
            16 * 1024 * 1024,
            sink,
        );
        if result
            .as_ref()
            .is_err_and(|failure| failure.kind == FailureKind::Cleanup)
        {
            CLEANUP_FAILED.store(true, Ordering::SeqCst);
        }
        result
    }
    #[cfg(not(windows))]
    {
        Err(Failure::new(FailureKind::Io, "Windows native host required"))
    }
}

#[cfg(windows)]
#[cfg(test)]
mod flash_tests {
    //! Harmless child-process regression for transfer cancellation policy; no device command is invoked.
    use std::env::{current_dir, var_os};

    use super::{
        Duration,
        FailureKind,
        PROBE_DEADLINE,
        Path,
        PathBuf,
        ProcessContext,
        TEST_CANCEL,
        cancelled,
        run_flash,
        transfer_active,
        with_probe_deadline,
    };
    use crate::fixture_checks::{Checked as _, check, check_eq};
    /// Return success if the next tick rejects an absent attempt and dropping the
    /// scope stops polling without trying to remove anything.
    ///
    /// # Errors
    /// Report an invalid clock, missing scope, missed failure or leaked scope.
    #[test]
    fn scratch_scope_stops_polling_after_drop() -> Result<(), String> {
        use super::{Instant, SCRATCH, ScratchBudget, check_scratch};
        // An empty path cannot identify a Windows attempt directory.
        check!(SCRATCH.with_borrow(Option::is_none));
        let guard = ScratchBudget::new(Path::new(""));
        let due = Instant::now().checked_sub(Duration::from_secs(2)).checked()?;
        SCRATCH.with_borrow_mut(|state| -> Result<(), String> {
            let active = state.as_mut().checked()?;
            check_eq!(active.0, Path::new(""));
            active.1 = due;
            Ok(())
        })?;
        check!(check_scratch().is_err());
        drop(guard);
        check!(SCRATCH.with_borrow(Option::is_none));
        check_scratch()
    }

    /// Oversized enclosing budgets must not panic or erase a nested immediate timeout.
    ///
    /// # Errors
    /// Return a fixture mismatch if the zero-duration inner budget dispatches the nonexistent child.
    #[test]
    fn large_probe_budget_keeps_nested_deadline() -> Result<(), String> {
        let mut operation = ProcessContext::default();
        let expired = with_probe_deadline(Duration::MAX, || {
            with_probe_deadline(Duration::ZERO, || {
                operation.run(Path::new("C:/does-not-exist.exe"), &[], Path::new("C:/"))
            })
        });
        check!(expired.is_err(), "zero budget must fail before launch");
        check_eq!(operation.last_failure(), Some(FailureKind::Deadline));
        check!(PROBE_DEADLINE.get().is_none(), "restore outer worker state");
        Ok(())
    }

    #[test]
    /// Cancellation raised during transfer waits for child closure and blocks the next command.
    ///
    /// # Errors
    /// Return a fixture error if the child fails, the transfer is interrupted or a later launch succeeds.
    fn transfer_defers_cancel_to_owned_process_boundary() -> Result<(), String> {
        /// Restore thread-local test cancellation on all return paths.
        struct Reset;
        impl Drop for Reset {
            /// Restore normal cancellation observation after this test.
            fn drop(&mut self) { TEST_CANCEL.set(false); }
        }
        let _reset = Reset;
        TEST_CANCEL.set(false);
        let powershell =
            PathBuf::from(var_os("SystemRoot").checked()?).join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let mut seen = false;
        let mut operation = ProcessContext::default();
        let output = operation
            .flash(
                &powershell,
                &[
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "Write-Output 'ready'; [Console]::Out.Flush(); Start-Sleep -Milliseconds 150; Write-Output \
                     'finished'",
                ],
                &current_dir().checked()?,
                true,
                false,
                &mut |_, text| {
                    if text == "ready" {
                        seen = true;
                        TEST_CANCEL.set(true);
                    }
                },
            )
            .checked()?;
        check!(seen);
        check!(cancelled());
        check_eq!(output.code, Some(0_i32));
        check!(output.stdout.contains("finished"));
        check!(!transfer_active());
        check_eq!(operation.last_failure(), None);
        operation.record_cancellation();
        check_eq!(operation.last_failure(), Some(FailureKind::Cancelled));
        check!(
            !operation.closure(0, 0).output_incomplete,
            "completed transfer captured its full output"
        );
        check!(run_flash(&powershell, &[], &current_dir().checked()?, true, false, &mut |_, _| {}).is_err());
        Ok(())
    }
}

thread_local! {
    /// Optional owned attempt path and last scratch-accounting instant for this worker.
    static SCRATCH: RefCell<Option<(PathBuf, Instant)>> = const { RefCell::new(None) };
}
/// Synchronous non-nested scope enabling periodic accounting of one owned build-attempt directory.
pub(super) struct ScratchBudget;
impl ScratchBudget {
    /// Returns a guard monitoring owned attempt `path`; replaces any previous scope, so callers must not nest guards.
    ///
    /// An absent monitored path causes a failed accounting tick. See
    /// [`scratch_scope_stops_polling_after_drop`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/process.rs).
    pub(super) fn new(path: &Path) -> Self {
        SCRATCH.with_borrow_mut(|scope| *scope = Some((path.to_path_buf(), Instant::now())));
        Self
    }
}
impl Drop for ScratchBudget {
    /// Disables this thread's scratch monitoring without deleting files or changing retained attempt ownership.
    ///
    /// After guard release no further check touches the missing directory. See
    /// [`scratch_scope_stops_polling_after_drop`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/process.rs).
    fn drop(&mut self) { SCRATCH.with_borrow_mut(|scope| *scope = None); }
}
#[cfg(windows)]
/// Returns success without an active scope or before one second has elapsed; otherwise rechecks owned scratch bounds.
///
/// # Errors
/// Filesystem/accounting/budget errors stop the supervised command; the next-check timestamp advances even on failure.
///
/// Without a monitored attempt the child can reach its output barrier. See
/// [`sanitized_output_is_delivered_before_child_exit`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/process/windows.rs).
pub(super) fn check_scratch() -> Result<(), String> {
    SCRATCH.with_borrow_mut(|scope| {
        if let Some(active) = scope.as_mut()
            && active.1.elapsed() >= Duration::from_secs(1)
        {
            active.1 = Instant::now();
            super::build_storage::check_scratch(&active.0)?;
        }
        Ok(())
    })
}

#[cfg(not(windows))]
#[cfg(test)]
mod portable_tests {
    //! Unsupported hosts must never launch tools or claim process output.
    use super::{FailureKind, Path, ProcessContext, TRANSFER_ACTIVE};
    use crate::fixture_checks::{check, check_eq};

    /// Returns unit when probes, capture and either flash policy refuse a portable launch.
    ///
    /// # Errors
    /// Return an unexpected launch, sink delivery or lingering transfer state.
    #[test]
    fn unsupported_commands_never_emit() -> Result<(), String> {
        let mut process = ProcessContext::default();
        let executable = Path::new("/unavailable/studio-tool");
        let cwd = Path::new("/");
        let mut delivered = false;
        let mut sink = |_: bool, _: &str| {
            delivered = true;
        };
        check_eq!(
            process.run(executable, &[], cwd).err().as_deref(),
            Some("native checks require Windows 10/11 x64")
        );
        check_eq!(process.last_failure(), Some(FailureKind::Io));
        check_eq!(
            process.capture(executable, &[], cwd, true, &mut sink).err().as_deref(),
            Some("Windows native host required")
        );
        for (transfer, reboot) in [(true, false), (false, false), (false, true)] {
            check_eq!(
                process
                    .flash(executable, &[], cwd, transfer, reboot, &mut sink)
                    .err()
                    .as_deref(),
                Some("Windows native host required")
            );
            check_eq!(process.last_failure(), Some(FailureKind::Io));
            check!(!TRANSFER_ACTIVE.get());
        }
        check!(!delivered);
        check!(!process.closure(0, 0).output_incomplete);
        Ok(())
    }
}
