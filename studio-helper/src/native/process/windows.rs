//! Hidden Windows children assigned to a kill-on-close Job at process creation, with bounded pipe capture.
//! Ownership follows [Job Objects](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects)
//! and the [Rust attribute-list API](https://doc.rust-lang.org/std/os/windows/process/struct.ProcThreadAttributeList.html).
//!
//! [Job accounting](https://learn.microsoft.com/en-us/windows/win32/api/jobapi2/nf-jobapi2-queryinformationjobobject)
//! establishes process closure separately from each
//! [pipe observation](https://learn.microsoft.com/en-us/windows/win32/api/namedpipeapi/nf-namedpipeapi-peeknamedpipe).
//! Only the supervisor reads each child pipe.
use core::mem;
use core::ptr::{null, null_mut};
use core::sync::atomic::Ordering;
use core::time::Duration;
use std::io::{self, Read};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::{CommandExt as _, ProcThreadAttributeList};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::Instant;

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_BROKEN_PIPE, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicAccountingInformation,
    JobObjectExtendedLimitInformation,
    QueryInformationJobObject,
    SetInformationJobObject,
    TerminateJobObject,
};
use windows_sys::Win32::System::Pipes::PeekNamedPipe;
use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, PROC_THREAD_ATTRIBUTE_JOB_LIST};

use super::{Failure, FailureKind, Output};
use crate::jobs::logs::StreamFramer;
/// Owned non-inheritable kill-on-close Job handle; default child inheritance keeps ordinary descendants inside it.
struct Job(
    /// Valid handle returned by `CreateJobObjectW`, closed exactly once.
    HANDLE,
);
impl Drop for Job {
    /// Closes the Job handle, requesting termination of remaining associated processes; explicit join is separate.
    ///
    /// The job leaves scope after the supervised child returns exit code 7. See
    /// [`successful_and_failed_exit`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/process/windows.rs).
    fn drop(&mut self) {
        // SAFETY: Job exclusively owns a non-null handle created by CreateJobObjectW.
        if unsafe { CloseHandle(self.0) } == 0_i32 {
            super::CLEANUP_FAILED.store(true, Ordering::SeqCst);
        }
    }
}
impl Job {
    /// Return the child for `command` in this kill-on-close Job. The child cannot run before assignment.
    ///
    /// # Errors
    /// Report attribute or process creation failure. No fallback to unowned execution.
    /// See [`descendant_is_observed_and_joined`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/process/windows.rs).
    fn spawn(
        &self,
        command: &mut Command,
    ) -> io::Result<Child> {
        let attribute = usize::try_from(PROC_THREAD_ATTRIBUTE_JOB_LIST).map_err(io::Error::other)?;
        // The non-inheritable Job handle and array outlive attribute list and spawn.
        // JOB_LIST assigns ownership during CreateProcess, before any child code executes.
        let jobs = [self.0];
        let attributes = ProcThreadAttributeList::build().attribute(attribute, &jobs).finish()?;
        command.spawn_with_attributes(&attributes)
    }

    /// Stop the tree and reap `child` once the active count reaches zero.
    ///
    /// # Errors
    /// Return cleanup failure if termination, accounting or reaping is unproven.
    /// See [`descendant_is_observed_and_joined`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/process/windows.rs).
    fn finish(
        &self,
        child: &mut Child,
    ) -> Result<(), Failure> {
        self.terminate_and_join()?;
        child
            .wait()
            .map(|_| ())
            .map_err(|error| Failure::new(FailureKind::Cleanup, format!("cleanup fatal: {error}")))
    }

    /// Returns a new unnamed kill-on-close Job.
    ///
    /// # Errors
    /// Release any acquired handle on a creation, structure-size or configuration failure.
    ///
    /// The overflow test relies on descendants joining the same job. See
    /// [`descendant_is_observed_and_joined`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/process/windows.rs).
    fn new() -> io::Result<Self> {
        // SAFETY: CreateJobObjectW permits both arguments to be null, requesting
        // a non-inheritable handle with default security and no shared name.
        let handle = unsafe { CreateJobObjectW(null(), null()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = Self(handle);
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        let size = u32::try_from(size_of_val(&info)).map_err(io::Error::other)?;
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: live owned handle; info and its matching size remain valid for this synchronous call.
        if unsafe {
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                size,
            )
        } == 0_i32
        {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }

    /// Returns the current number of active associated processes.
    ///
    /// # Errors
    /// Return the Win32 accounting failure or an unrepresentable structure size.
    ///
    /// The retained process handle independently confirms termination. See
    /// [`descendant_is_observed_and_joined`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/process/windows.rs).
    fn active(&self) -> io::Result<u32> {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        let size = u32::try_from(size_of_val(&info)).map_err(io::Error::other)?;
        // SAFETY: the Job remains open and the exclusive, aligned buffer has the
        // accounting class's C layout and byte count. The returned length is optional.
        if unsafe {
            QueryInformationJobObject(
                self.0,
                JobObjectBasicAccountingInformation,
                (&raw mut info).cast(),
                size,
                null_mut(),
            )
        } == 0_i32
        {
            return Err(io::Error::last_os_error());
        }
        Ok(info.ActiveProcesses)
    }

    /// Terminates all associated processes and polls accounting for at most five seconds.
    /// Returns success only after zero active processes.
    ///
    /// # Errors
    /// Termination, accounting or deadline errors become fatal cleanup failures.
    ///
    /// A live descendant must be stopped before returning a quota error. See
    /// [`descendant_is_observed_and_joined`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/process/windows.rs).
    fn terminate_and_join(&self) -> Result<(), Failure> {
        // SAFETY: the live Job handle is exclusively owned; exit code 1 is an ordinary termination status.
        if unsafe { TerminateJobObject(self.0, 1) } == 0_i32 {
            return Err(Failure::new(
                FailureKind::Cleanup,
                format!("cleanup fatal: {}", io::Error::last_os_error()),
            ));
        }
        let started = Instant::now();
        loop {
            if self
                .active()
                .map_err(|error| Failure::new(FailureKind::Cleanup, format!("cleanup fatal: {error}")))?
                == 0
            {
                return Ok(());
            }
            if started.elapsed() >= Duration::from_secs(5) {
                return Err(Failure::new(
                    FailureKind::Cleanup,
                    "cleanup fatal: job processes did not terminate",
                ));
            }
            sleep(Duration::from_millis(5));
        }
    }
}
/// One pipe's raw quota, sanitized framing, closure and known-loss accounting.
struct Pipe {
    /// Incremental UTF-8/control-sequence sanitizer with no secret patterns in this supervisor layer.
    frame: StreamFramer,
    /// Complete sanitized chunks, each followed by a newline.
    text: String,
    /// Exact accepted raw bytes up to the caller's per-stream quota.
    raw: Vec<u8>,
    /// True for stderr, false for stdout. Kept with the decoder across EOF and error recovery.
    stderr: bool,
    /// Broken-pipe EOF or explicit finish already flushed decoder state.
    closed: bool,
    /// Raw bytes read but omitted after quota exhaustion.
    discarded: u64,
}
impl Pipe {
    /// Returns an open empty stream tagged as `stderr` or stdout.
    ///
    /// # Errors
    /// Report a framer configuration error before any child can be spawned.
    ///
    /// Separate decoders preserve the partial stdout and the complete stderr line. See
    /// [`cancellation_finishes_both_streams_and_accounts_loss`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/process/windows.rs).
    fn new(stderr: bool) -> Result<Self, Failure> {
        Ok(Self {
            frame: StreamFramer::new(&[]).map_err(|error| Failure::new(FailureKind::Io, error.to_string()))?,
            text: String::new(),
            raw: Vec::new(),
            stderr,
            closed: false,
            discarded: 0,
        })
    }

    /// Read at most one available 4096-byte chunk from the sole reader of `pipe`.
    ///
    /// Retain the prefix up to `limit` raw bytes. Deliver sanitized lines to `sink`,
    /// including the final partial line at broken-pipe EOF.
    ///
    /// # Errors
    /// Return missing-handle, pipe, framing or quota errors. Count each known discarded byte.
    ///
    /// The child cannot exit until its first message reaches the observer. See
    /// [`sanitized_output_is_delivered_before_child_exit`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/process/windows.rs).
    fn drain_to(
        &mut self,
        pipe: Option<&mut (impl Read + AsRawHandle)>,
        limit: usize,
        sink: &mut dyn FnMut(bool, &str),
    ) -> Result<(), Failure> {
        if self.closed {
            return Ok(());
        }
        let reader = pipe.ok_or_else(|| Failure::new(FailureKind::Io, "missing child output pipe"))?;
        let mut available = 0;
        // SAFETY: the exclusively borrowed child pipe stays open throughout PeekNamedPipe.
        // No buffer is requested. Only the aligned u32 total-byte count is written.
        if unsafe {
            PeekNamedPipe(
                reader.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                &raw mut available,
                null_mut(),
            )
        } == 0_i32
        {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(ERROR_BROKEN_PIPE.cast_signed()) {
                return self.finish(sink);
            }
            return Err(Failure::new(FailureKind::Io, error.to_string()));
        }
        if available == 0 {
            return Ok(());
        }
        let mut buffer = [0; 4096];
        let count = usize::try_from(available)
            .map_err(|error| Failure::new(FailureKind::Io, error.to_string()))?
            .min(buffer.len());
        let target = buffer
            .get_mut(..count)
            .ok_or_else(|| Failure::new(FailureKind::Io, "invalid pipe read length"))?;
        let read = reader
            .read(target)
            .map_err(|error| Failure::new(FailureKind::Io, error.to_string()))?;
        let chunk = target
            .get(..read)
            .ok_or_else(|| Failure::new(FailureKind::Io, "invalid child byte count"))?;
        let accepted = read.min(limit.saturating_sub(self.raw.len()));
        let (prefix, excess) = chunk.split_at(accepted);
        let dropped = u64::try_from(excess.len()).map_err(|error| Failure::new(FailureKind::Io, error.to_string()))?;
        self.discarded = self.discarded.saturating_add(dropped);
        self.raw.extend_from_slice(prefix);
        self.frame
            .push(prefix, |line, _| {
                self.text.push_str(&line);
                self.text.push('\n');
                sink(self.stderr, &line);
            })
            .map_err(|error| Failure::new(FailureKind::Io, error.to_string()))?;
        if !excess.is_empty() {
            return Err(Failure::new(
                FailureKind::OutputLimit,
                format!("output_limit: process exceeded {limit} bytes per stream"),
            ));
        }
        Ok(())
    }

    /// Flush incomplete UTF-8/line state to `sink` once. The framer discards unfinished escape strings.
    ///
    /// # Errors
    /// Return a framing error if the decoder has already closed unexpectedly.
    ///
    /// A truncated scalar becomes a replacement character at timeout. See
    /// [`deadline_retains_sanitized_partial_line`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/process/windows.rs).
    fn finish(
        &mut self,
        sink: &mut dyn FnMut(bool, &str),
    ) -> Result<(), Failure> {
        if !self.closed {
            self.frame
                .finish(|line, _| {
                    self.text.push_str(&line);
                    self.text.push('\n');
                    sink(self.stderr, &line);
                })
                .map_err(|error| Failure::new(FailureKind::Io, error.to_string()))?;
            self.closed = true;
        }
        Ok(())
    }
}
/// Returns supervised output for fixed executable `path`, `args`, `cwd`, `timeout` and per-stream raw-byte `limit`.
///
/// # Errors
/// Return launch, stream, deadline, quota, cancellation or cleanup errors with bounded diagnostic tails.
///
/// Exit 7 still yields both streams. See
/// [`successful_and_failed_exit`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/process/windows.rs).
pub(super) fn run(
    path: &Path,
    args: &[&str],
    cwd: &Path,
    timeout: Duration,
    limit: usize,
) -> Result<Output, Failure> {
    run_stream(path, args, cwd, timeout, limit, &mut |_, _| {})
}
/// Run the preflighted Trunk server under a separate owned Job for the lifetime of `serve`.
///
/// The launcher chooses `repo`. Arguments and loopback address are fixed. Inherited
/// output avoids a pipe, reader or unbounded buffer. No device process joins this Job.
///
/// # Errors
/// Return launch, service or cleanup errors. Unwinding closes the Job without a join.
/// See [Windows Job Objects](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects).
pub(in super::super) fn with_editor(
    repo: &Path,
    serve: impl FnOnce(&mut Child) -> Result<(), String>,
) -> Result<(), String> {
    let job = Job::new().map_err(|error| format!("Editor process ownership unavailable: {error}"))?;
    let mut command = Command::new(repo.join("target/configurator-tools/bin/trunk.exe"));
    let child = job.spawn(
        command
            .current_dir(repo.join("configurator"))
            .args([
                "serve",
                "--release",
                "--locked",
                "--offline",
                "--address",
                "127.0.0.1",
                "--port",
                "8080",
            ])
            .env("RUSTUP_AUTO_INSTALL", "0")
            .stdin(Stdio::null())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit()),
    );
    let mut editor = child.map_err(|error| format!("Trunk launch failed: {error}"))?;
    let outcome = serve(&mut editor);
    if let Err(failure) = job.finish(&mut editor) {
        return Err(format!(
            "cleanup fatal: editor process ownership unconfirmed ({failure}). Helper result: {outcome:?}"
        ));
    }
    outcome
}

/// Launches fixed `path`/`args` in `cwd` hidden, with null stdin and owned piped output under `timeout` and raw `limit`
/// per stream.
///
/// `sink` receives sanitized `(stderr, line)` chunks and must not panic/block; callers authorize the
/// command. Returns output (including nonzero exit) only after direct-child exit, closed pipes and zero associated
/// processes.
///
/// # Errors
/// Cancellation outside transfer, scratch, timeout, quota or I/O failures terminate/join the Job; cleanup
/// failure supersedes the cause. Error recovery drains at most 64 rounds, flags incomplete output and retains 2048-byte
/// tails.
///
/// # Panics
/// A panic in `sink` unwinds through kill-on-close but bypasses explicit join and accounting.
///
/// A child with a sleeping descendant exceeds its output budget. See
/// [`descendant_is_observed_and_joined`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/process/windows.rs).
pub(super) fn run_stream(
    path: &Path,
    args: &[&str],
    cwd: &Path,
    timeout: Duration,
    limit: usize,
    sink: &mut dyn FnMut(bool, &str),
) -> Result<Output, Failure> {
    let io_failure = |error: io::Error| Failure::new(FailureKind::Io, error.to_string());
    let mut out = Pipe::new(false)?;
    let mut err = Pipe::new(true)?;
    let job = Job::new().map_err(io_failure)?;
    let mut command = Command::new(path);
    let mut child = job
        .spawn(
            command
                .args(args)
                .current_dir(cwd)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .creation_flags(CREATE_NO_WINDOW)
                .env("RUSTUP_AUTO_INSTALL", "0")
                .env("NO_COLOR", "true")
                .env("CARGO_NET_OFFLINE", "true"),
        )
        .map_err(io_failure)?;
    let start = Instant::now();
    let supervised = (|| {
        loop {
            super::check_scratch().map_err(|error| Failure::new(FailureKind::Scratch, error))?;
            out.drain_to(child.stdout.as_mut(), limit, sink)?;
            err.drain_to(child.stderr.as_mut(), limit, sink)?;
            if let Some(status) = child.try_wait().map_err(io_failure)?
                && out.closed
                && err.closed
                && job.active().map_err(io_failure)? == 0
            {
                return Ok(Output {
                    code: status.code(),
                    stdout: mem::take(&mut out.text),
                    raw_stdout: mem::take(&mut out.raw),
                    stderr: mem::take(&mut err.text),
                    raw_stderr: mem::take(&mut err.raw),
                });
            }
            if super::cancelled() && !super::transfer_active() {
                return Err(Failure::new(FailureKind::Cancelled, "cancelled: probe check cancelled"));
            }
            if start.elapsed() >= timeout {
                return Err(Failure::new(
                    FailureKind::Deadline,
                    "deadline: probe exceeded its deadline",
                ));
            }
            if out.raw.is_empty() && err.raw.is_empty() {
                sleep(Duration::from_millis(5));
            } else {
                sleep(Duration::from_millis(1));
            }
        }
    })();
    // Always close the entire tree and reap the direct child, including pipe errors.
    let cleanup = job.finish(&mut child);
    let result = match cleanup {
        Ok(()) => supervised,
        Err(failure) => Err(failure),
    };
    result.map_err(|mut failure| {
        recover(&mut child, &mut out, &mut err, limit, sink, &mut failure);
        failure
    })
}

/// Drain `child` into `out` and `err` for at most 64 rounds after an error.
///
/// Respect each raw `limit`, emit final lines through `sink` and retain bounded tails and known losses
/// on `failure`. Secondary errors supplement but never replace the first cause or a fatal cleanup failure.
///
/// A partial line at timeout reaches both the sink and the failure tail. See
/// [`deadline_retains_sanitized_partial_line`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/process/windows.rs).
fn recover(
    child: &mut Child,
    out: &mut Pipe,
    err: &mut Pipe,
    limit: usize,
    sink: &mut dyn FnMut(bool, &str),
    failure: &mut Failure,
) {
    failure.output_incomplete = true;
    for _ in 0_u8..64 {
        let before = (out.raw.len(), err.raw.len());
        let stdout = out.drain_to(child.stdout.as_mut(), limit, sink);
        let stderr = err.drain_to(child.stderr.as_mut(), limit, sink);
        let mut stop = before == (out.raw.len(), err.raw.len());
        for attempt in [stdout, stderr] {
            if let Err(error) = attempt {
                failure.message.push_str("; recovery: ");
                failure.message.push_str(&error.message);
                stop = true;
            }
        }
        if stop {
            break;
        }
    }
    failure.discarded_bytes = out.discarded.saturating_add(err.discarded);
    for (tail, pipe) in [(&mut failure.stdout_tail, out), (&mut failure.stderr_tail, err)] {
        if let Err(error) = pipe.finish(sink) {
            failure.message.push_str("; finalization: ");
            failure.message.push_str(&error.message);
        }
        let text = &pipe.text;
        let offset = text.ceil_char_boundary(text.len().saturating_sub(2048));
        let (_, suffix) = text.split_at(offset);
        suffix.clone_into(tail);
    }
}
#[cfg(test)]
mod tests {
    //! Disposable native subprocess fixtures for stream delivery, limits, cancellation and descendant ownership.
    use std::env::{args, current_dir, current_exe, temp_dir, var_os};
    use std::fs::{File, remove_file};
    use std::io::Write as _;
    use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, IntoRawHandle as _, OwnedHandle};
    use std::path::PathBuf;
    use std::process::{Command, Stdio, id};
    use std::thread::sleep;
    use std::time::{Instant, SystemTime, UNIX_EPOCH};

    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    use super::super::{PROBE_LIMIT, ProcessContext, TEST_CANCEL};
    use super::{CloseHandle, Duration, FailureKind, Path, io, run, run_stream};
    use crate::fixture_checks::{Checked as _, check, check_eq};

    /// Exact libtest selector for the disposable child.
    const CHILD: &str = "native::process::windows::tests::owned_child";

    /// Return the current executable's test arguments for `mode` and an optional acknowledgement `marker`.
    fn fixture<'case>(
        mode: &'case str,
        marker: Option<&'case str>,
    ) -> Vec<&'case str> {
        let mut words = vec!["--quiet", "--nocapture", "--exact", CHILD, "dashboard-child", mode];
        words.extend(marker);
        words
    }

    /// Wait up to five seconds for `marker`. Return an error if no observer acknowledges live output.
    ///
    /// # Errors
    /// Return I/O failure or an expired barrier.
    fn await_observer(marker: &Path) -> Result<(), String> {
        let started = Instant::now();
        while !marker.try_exists().checked()? {
            check!(
                started.elapsed() < Duration::from_secs(5),
                "observer missed live output"
            );
            sleep(Duration::from_millis(5));
        }
        Ok(())
    }

    /// Re-enter the test executable with fixed modes. Ordinary runs verify a successful supervised child.
    ///
    /// # Errors
    /// Return unexpected mode, startup, byte delivery, barrier or terminal status errors.
    #[test]
    fn owned_child() -> Result<(), String> {
        let mut words = args().skip_while(|word| word != "dashboard-child").skip(1);
        let Some(mode) = words.next() else {
            let success = run(
                &current_exe().checked()?,
                &fixture("success", None),
                &current_dir().checked()?,
                Duration::from_secs(5),
                PROBE_LIMIT,
            )
            .checked()?;
            check_eq!(success.code, Some(0_i32));
            check!(success.stdout.lines().any(|line| line == "hello"));
            check_eq!(success.stderr, "diagnostic\n");
            return Ok(());
        };
        let mut output = io::stdout().lock();
        let mut error = io::stderr().lock();
        match mode.as_str() {
            "success" => {
                writeln!(output, "hello").checked()?;
                writeln!(error, "diagnostic").checked()?;
                return Ok(());
            }
            "early" => {
                writeln!(output, "early").checked()?;
                await_observer(Path::new(&words.next().checked()?))?;
                return writeln!(output, "acknowledged").checked();
            }
            "partial" => output.write_all(b"important diagnostic\x1B[31m\xE2").checked()?,
            "cancel" => {
                output.write_all(b"partial").checked()?;
                output.flush().checked()?;
                writeln!(error, "ready").checked()?;
            }
            "private" => {
                writeln!(output, "private-machine-report").checked()?;
                writeln!(error, "public-diagnostic").checked()?;
            }
            "overflow" => return output.write_all(&vec![b'x'; 100_000]).checked(),
            "sleep" => {}
            "observe" | "tree" => {
                let mut child = Command::new(current_exe().checked()?)
                    .args(fixture("sleep", None))
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .checked()?;
                if mode == "observe" {
                    writeln!(output, "{}", child.id()).checked()?;
                    await_observer(Path::new(&words.next().checked()?))?;
                    output.write_all(&vec![b'x'; 100_000]).checked()?;
                    output.flush().checked()?;
                }
                let status = child.wait().checked()?;
                return Err(format!("descendant remained alive until {status}"));
            }
            _ => return Err("unrecognized child mode".into()),
        }
        output.flush().checked()?;
        error.flush().checked()?;
        sleep(Duration::from_secs(30));
        Err("child survived its supervisor deadline".into())
    }
    /// Return a unique temporary acknowledgement path for `name` without creating the file.
    ///
    /// # Errors
    /// Report a clock before the Unix epoch or an existing path before spawning the child.
    ///
    /// The barrier must not open before the live process observation. See
    /// [`descendant_is_observed_and_joined`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/process/windows.rs).
    fn marker_path(name: &str) -> Result<PathBuf, String> {
        let marker = temp_dir().join(format!(
            "studio-{name}-{}-{}",
            id(),
            SystemTime::now().duration_since(UNIX_EPOCH).checked()?.as_nanos()
        ));
        check!(!marker.exists(), "marker must be absent until the observation");
        Ok(marker)
    }

    /// Live stdout reaches the sink before the child can proceed past its acknowledgment barrier.
    ///
    /// # Errors
    /// Return a failure for missing, duplicated, misrouted or late output, child failure or marker cleanup.
    #[test]
    fn sanitized_output_is_delivered_before_child_exit() -> Result<(), String> {
        let flag = marker_path("stream")?;
        let mut observed = None;
        let mut duplicate = false;
        let output = run_stream(
            &current_exe().checked()?,
            &fixture("early", Some(flag.to_str().checked()?)),
            &current_dir().checked()?,
            Duration::from_secs(5),
            PROBE_LIMIT,
            &mut |stderr, text| {
                if text == "early" {
                    if observed.is_some() {
                        duplicate = true;
                    } else {
                        observed = Some((stderr, File::create_new(&flag)));
                    }
                }
            },
        );
        let (stderr, created) = observed.checked()?;
        drop(created.checked()?);
        check!(flag.exists());
        remove_file(flag).checked()?;
        check!(!stderr && !duplicate, "early stdout must appear once");
        let captured = output.checked()?;
        check_eq!(captured.code, Some(0_i32));
        check!(captured.stdout.contains("acknowledged"));
        Ok(())
    }
    /// Nonzero child exit is retained as Output rather than being confused with supervisor failure.
    ///
    /// # Errors
    /// Return an error on launch failure or a mismatch in the output or exit status.
    #[test]
    fn successful_and_failed_exit() -> Result<(), String> {
        let cwd = current_dir().checked()?;
        let output = run(
            &PathBuf::from(var_os("ComSpec").checked()?),
            &["/d", "/q", "/c", "echo hello&echo error 1>&2&exit 7"],
            &cwd,
            Duration::from_secs(2),
            PROBE_LIMIT,
        )
        .checked()?;
        check_eq!(output.code, Some(7_i32));
        check!(output.stdout.contains("hello"));
        check!(output.stderr.contains("error"));
        Ok(())
    }
    /// A nonexistent executable is rejected without producing a successful child result.
    ///
    /// # Errors
    /// Return an error if launch succeeds or the fixture directory is missing.
    #[test]
    fn missing_executable() -> Result<(), String> {
        let path = Path::new("C:/does-not-exist.exe");
        let cwd = current_dir().checked()?;
        let missing = run(path, &[], &cwd, Duration::from_secs(1), PROBE_LIMIT);
        check_eq!(missing.err().map(|failure| failure.kind), Some(FailureKind::Io));
        let mut operation = ProcessContext::default();
        let mut messages = Vec::new();
        let captured = operation.capture(path, &[], &cwd, true, &mut |_, text| messages.push(text.to_owned()));
        check!(captured.is_err(), "a missing converter cannot yield a capture");
        check_eq!(operation.last_failure(), Some(FailureKind::Io));
        check!(messages.is_empty(), "a failed launch produces no process output");
        Ok(())
    }
    /// Deadline cleanup flushes a sanitized incomplete UTF-8 line and keeps loss evidence scoped to its operation.
    ///
    /// # Errors
    /// Return a failure for missing timeout, lost partial text, false drop count or leaked failure state.
    #[test]
    fn deadline_retains_sanitized_partial_line() -> Result<(), String> {
        let mut lines = Vec::new();
        let result = run_stream(
            &current_exe().checked()?,
            &fixture("partial", None),
            &current_dir().checked()?,
            Duration::from_secs(1),
            PROBE_LIMIT,
            &mut |stderr, text| lines.push((stderr, text.to_owned())),
        );
        let failure = result.err().checked()?;
        check_eq!(failure.kind, FailureKind::Deadline);
        check!(failure.output_incomplete);
        check_eq!(failure.discarded_bytes, 0);
        check!(failure.to_string().contains("important diagnostic\u{fffd}"));
        check_eq!(
            lines,
            [
                (false, "running 1 test".to_owned()),
                (false, "important diagnostic\u{fffd}".to_owned())
            ]
        );
        let mut operation = ProcessContext::default();
        check!(operation.record(Err(failure)).is_err());
        check!(operation.closure(0, 0).output_incomplete);
        check!(!ProcessContext::default().closure(0, 0).output_incomplete);
        Ok(())
    }
    /// Cancellation flushes both stream tails and distinguishes incomplete output from known discarded bytes.
    ///
    /// # Errors
    /// Return an error for any missing or reordered line, wrong cause or incorrect loss count.
    #[test]
    fn cancellation_finishes_both_streams_and_accounts_loss() -> Result<(), String> {
        /// Restores thread-local injected cancellation even when an assertion panics.
        struct Reset;
        impl Drop for Reset {
            /// Clears only this test thread's cancellation injection.
            fn drop(&mut self) { TEST_CANCEL.set(false); }
        }
        let _reset = Reset;
        let mut lines = Vec::new();
        let failure = run_stream(
            &current_exe().checked()?,
            &fixture("cancel", None),
            &current_dir().checked()?,
            Duration::from_secs(5),
            PROBE_LIMIT,
            &mut |stderr, text| {
                lines.push((stderr, text.to_owned()));
                if stderr && text == "ready" {
                    TEST_CANCEL.set(true);
                }
            },
        )
        .err()
        .checked()?;
        check_eq!(failure.kind, FailureKind::Cancelled);
        check!(failure.output_incomplete);
        check_eq!(failure.discarded_bytes, 0);
        check_eq!(
            lines,
            [
                (false, "running 1 test".into()),
                (true, "ready".into()),
                (false, "partial".into())
            ]
        );
        Ok(())
    }
    /// Machine-stdout failure tails stay private while stderr remains available in the operation diagnostic.
    ///
    /// # Errors
    /// Return an error if private data leaks or the public diagnostic is lost.
    #[test]
    fn failed_machine_report_retains_only_public_stderr_tail() -> Result<(), String> {
        let result = run_stream(
            &current_exe().checked()?,
            &fixture("private", None),
            &current_dir().checked()?,
            Duration::from_secs(1),
            PROBE_LIMIT,
            &mut |_, _| {},
        );
        let mut operation = ProcessContext::default();
        let message = operation.record_capture(result, true).err().checked()?;
        check!(message.contains("public-diagnostic"));
        check!(!message.contains("private-machine-report"));
        check!(operation.closure(0, 0).output_incomplete);
        Ok(())
    }
    /// Deadline termination covers a spawned descendant as well as its direct parent.
    ///
    /// # Errors
    /// Return an error if the child exits normally or the deadline failure has a different cause.
    #[test]
    fn deadline_closes_descendant_tree() -> Result<(), String> {
        let error = run(
            &current_exe().checked()?,
            &fixture("tree", None),
            &current_dir().checked()?,
            Duration::from_millis(100),
            PROBE_LIMIT,
        )
        .err()
        .checked()?;
        check_eq!(error.kind, FailureKind::Deadline);
        Ok(())
    }
    /// Return a non-inheritable process-query handle for a test descendant's `pid`.
    ///
    /// # Errors
    /// Return the Win32 failure if no such process can be observed.
    ///
    /// Keep the same process handle across the forced termination. See
    /// [`descendant_is_observed_and_joined`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/process/windows.rs).
    fn observe(pid: u32) -> io::Result<OwnedHandle> {
        // SAFETY: OpenProcess accepts a numeric PID. Request only limited query
        // access, with inheritance disabled. No pointers are passed.
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0_i32, pid) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a successful OpenProcess supplies a fresh, owned, non-null handle
        // that is valid for CloseHandle. Transfer its sole ownership to Rust.
        Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
    }

    /// Return the raw exit status from a live query `handle`.
    ///
    /// # Errors
    /// Return the last system error on a failed status query.
    ///
    /// The sleeping Rust child changes from active to exited. See
    /// [`descendant_is_observed_and_joined`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/process/windows.rs).
    fn exit_code(handle: &OwnedHandle) -> io::Result<u32> {
        let mut code = 0;
        // SAFETY: observe requested PROCESS_QUERY_LIMITED_INFORMATION. The borrow keeps
        // the handle open while the synchronous call initializes its DWORD output.
        if unsafe { GetExitCodeProcess(handle.as_raw_handle(), &raw mut code) } == 0_i32 {
            return Err(io::Error::last_os_error());
        }
        Ok(code)
    }

    /// A descendant observed alive before output overflow is no longer active when the runner returns.
    ///
    /// # Errors
    /// Return a failed live query, missing quota failure, surviving process or fixture cleanup failure.
    #[test]
    fn descendant_is_observed_and_joined() -> Result<(), String> {
        let marker = marker_path("probe-ready")?;
        // The parent waits for this acknowledgement before triggering the quota failure.
        let mut witness = None;
        let result = run_stream(
            &current_exe().checked()?,
            &fixture("observe", Some(marker.to_str().checked()?)),
            &current_dir().checked()?,
            Duration::from_secs(10),
            1024,
            &mut |stderr, text| {
                if !stderr
                    && witness.is_none()
                    && let Ok(pid) = text.parse::<u32>()
                {
                    let live = observe(pid).and_then(|handle| {
                        let status = exit_code(&handle)?;
                        Ok((handle, status))
                    });
                    witness = Some((live, File::create_new(&marker)));
                }
            },
        );
        let (observed, created) = witness.checked()?;
        drop(created.checked()?);
        remove_file(marker).checked()?;
        let (handle, status) = observed.checked()?;
        let after = exit_code(&handle);
        // SAFETY: relinquish the single OwnedHandle only after the final query,
        // closing the process handle exactly once and checking success.
        let closed = unsafe { CloseHandle(handle.into_raw_handle()) };
        check!(closed != 0_i32, "query handle must close successfully");
        // This Rust fixture sleeps and never exits with STILL_ACTIVE (259).
        check_eq!(status, 259, "descendant was not live at the barrier");
        check!(
            after.checked()? != 259,
            "descendant remains active after runner returned"
        );
        let error = result.err().checked()?;
        check_eq!(error.kind, FailureKind::OutputLimit);
        check!(error.output_incomplete);
        check!(error.discarded_bytes > 0);
        Ok(())
    }
    /// Output exceeding the per-stream quota terminates the owned job and marks capture incomplete.
    ///
    /// # Errors
    /// Return an error if the quota or incomplete-output evidence is lost.
    #[test]
    fn excessive_output_is_rejected() -> Result<(), String> {
        let error = run(
            &current_exe().checked()?,
            &fixture("overflow", None),
            &current_dir().checked()?,
            Duration::from_secs(3),
            1024,
        )
        .err()
        .checked()?;
        check_eq!(error.kind, FailureKind::OutputLimit);
        check!(error.output_incomplete);
        Ok(())
    }
}
