//! Single-reader bounded supervision. One observation per channel keeps a busy pipe from starving its peer.
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;
use std::fs::File;
use std::io::{self, PipeReader, Seek as _, Write as _};
use std::process::{Command, Output, Stdio};
use std::thread::sleep;
use std::time::Instant;

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(test)]
mod tests;

#[cfg(unix)]
use self::unix as platform;
#[cfg(windows)]
use self::windows as platform;
use super::{Failure, FailureKind, Stream};

/// Default bytes retained separately for each channel and the maximum accepted stdin size.
const BYTE_LIMIT: usize = 8 * 1024 * 1024;

/// Maximum delay between idle status observations.
const TICK: Duration = Duration::from_millis(5);

/// Independent upper bound for OS tree termination and reaping.
const CLEANUP_LIMIT: Duration = Duration::from_secs(5);

/// Per-run limits and cancellation state. Each channel defaults to 8 MiB and the deadline to 120 seconds.
///
/// # Examples
///
/// ```
/// use core::time::Duration;
///
/// use dashboard_runner::Options;
///
/// let limits = Options::default();
/// assert_eq!(
///     limits.stdout_limit,
///     8 * 1024 * 1024,
///     "default stdout budget"
/// );
/// assert_eq!(limits.timeout, Duration::from_secs(120), "default deadline");
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Options<'run> {
    /// Positive duration measured from launch through completion of both output pipes.
    pub timeout: Duration,
    /// Maximum stdout bytes, including zero to require an empty stream.
    pub stdout_limit: usize,
    /// Maximum stderr bytes before sanitization, including zero to forbid diagnostics.
    pub stderr_limit: usize,
    /// At most 8 MiB of stdin followed by EOF. `None` uses the null device.
    pub input: Option<&'run [u8]>,
    /// Optional caller-owned flag. A true value cancels the entire tree. The runner never clears it.
    pub cancelled: Option<&'run AtomicBool>,
}

impl Default for Options<'_> {
    /// Return the default limits, null input and no caller cancellation token.
    /// See [`invalid_launch_and_pre_cancel`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
    #[inline]
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(120),
            stdout_limit: BYTE_LIMIT,
            stderr_limit: BYTE_LIMIT,
            input: None,
            cancelled: None,
        }
    }
}

/// A private pipe reader closes exactly once after EOF. The retained prefix survives errors.
struct Channel {
    /// Sole read end, released at EOF.
    pipe: Option<PipeReader>,
    /// Channel identity passed to observers and used in quota diagnostics.
    stream: Stream,
    /// Raw bytes retained before forwarding or sanitization.
    raw: Vec<u8>,
    /// Maximum number of bytes accepted on this channel.
    limit: usize,
}

impl Channel {
    /// Return an open `stream` backed by `pipe` with `limit` bytes of retention, allocated on demand.
    /// See [`both_streams_at_their_exact_caps`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
    const fn new(
        pipe: PipeReader,
        stream: Stream,
        limit: usize,
    ) -> Self {
        Self {
            pipe: Some(pipe),
            stream,
            raw: Vec::new(),
            limit,
        }
    }

    /// Return whether bytes arrived. Forward only a nonempty accepted prefix to `sink`.
    /// Poll the reader once with `receive`.
    /// See [`quota_delivers_prefix_before_failure`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
    ///
    /// # Errors
    /// Return the first pipe, callback or quota failure with the known discarded byte count.
    fn drain(
        &mut self,
        receive: fn(&mut PipeReader, &mut [u8]) -> io::Result<Option<usize>>,
        sink: &mut dyn FnMut(Stream, &[u8]) -> io::Result<()>,
    ) -> Result<bool, Failure> {
        let Some(reader) = self.pipe.as_mut() else {
            return Ok(false);
        };
        let mut buffer = [0_u8; 4096];
        let read_failure = |error| Failure::new(FailureKind::Read(self.stream), Some(error));
        let Some(read) = receive(reader, &mut buffer).map_err(read_failure)? else {
            return Ok(false);
        };
        if read == 0 {
            self.pipe = None;
            return Ok(false);
        }
        let chunk = buffer
            .get(..read)
            .ok_or_else(|| read_failure(io::Error::other("invalid pipe count")))?;
        let accepted = chunk.len().min(self.limit.saturating_sub(self.raw.len()));
        let (prefix, excess) = chunk.split_at(accepted);
        self.raw.extend_from_slice(prefix);
        if !prefix.is_empty()
            && let Err(error) = sink(self.stream, prefix)
        {
            let mut failure = Failure::new(FailureKind::Sink(self.stream), Some(error));
            failure.known_discarded = excess.len();
            return Err(failure);
        }
        if !excess.is_empty() {
            let mut failure = Failure::new(FailureKind::OutputLimit(self.stream), None);
            failure.known_discarded = excess.len();
            return Err(failure);
        }
        Ok(true)
    }
}

/// Return an input file positioned at byte zero, using temporary storage for `payload` and a null device for `None`.
/// No writer can block against a child that ignores stdin. See [`stdin_exact_bytes_and_eof`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
///
/// # Errors
/// Return file creation, write or rewind failure before a process can start.
fn input_file(payload: Option<&[u8]>) -> io::Result<File> {
    if let Some(bytes) = payload {
        let mut file = tempfile::tempfile()?;
        file.write_all(bytes)?;
        file.rewind()?;
        Ok(file)
    } else {
        File::open(platform::NULL_DEVICE)
    }
}

/// Return a cancellation failure when `options` names a raised flag.
/// See [`cancellation_stops_descendant`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
///
/// # Errors
/// Return cancellation for a process-wide or caller-supplied request.
fn check_cancel(options: Options<'_>) -> Result<(), Failure> {
    if super::CANCELLED.load(Ordering::Acquire) || options.cancelled.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Err(Failure::new(FailureKind::Cancelled, None));
    }
    Ok(())
}

/// Poll `tree` until its root exits and `stdout` and `stderr` reach EOF.
///
/// `receive` reads one available chunk without waiting for the peer channel.
/// `sink` runs between checks bounded by `options` and must not block. See [`deadline_after_root_exit`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
///
/// # Errors
/// Return the first observer, pipe, cancellation, status or deadline failure.
fn monitor(
    tree: &platform::ChildTree,
    stdout: &mut Channel,
    stderr: &mut Channel,
    options: Options<'_>,
    receive: fn(&mut PipeReader, &mut [u8]) -> io::Result<Option<usize>>,
    sink: &mut dyn FnMut(Stream, &[u8]) -> io::Result<()>,
) -> Result<(), Failure> {
    let started = Instant::now();
    loop {
        check_cancel(options)?;
        let output = stdout.drain(receive, sink)?;
        let diagnostic = stderr.drain(receive, sink)?;
        check_cancel(options)?;
        if started.elapsed() >= options.timeout {
            return Err(Failure::new(FailureKind::Timeout, None));
        }
        if stdout.pipe.is_none()
            && stderr.pipe.is_none()
            && tree
                .exited()
                .map_err(|error| Failure::new(FailureKind::Status, Some(error)))?
        {
            return Ok(());
        }
        if !output && !diagnostic {
            sleep(TICK.min(options.timeout.saturating_sub(started.elapsed())));
        }
    }
}

/// Capture authorized `command` under `options` and call `sink` for each accepted raw output chunk.
///
/// Returns both complete byte vectors and exit status, including nonzero exits, after tree cleanup.
/// A synchronous `sink` must finish promptly. Per-stream order is preserved. No total order is implied.
/// Only program, regular arguments, working directory and environment are portable command settings.
/// Supply a trusted executable and arguments. The runner owns stdin, stdout, stderr and process grouping.
/// Unix children must remain in their new group and the caller must leave child reaping to the runner.
/// Each spawn attempt resets the command's standard streams to null before monitoring. A Unix command also retains
/// the new-session setting. Use a fresh command when those settings must change.
///
/// # Errors
/// Returns partial evidence on cancellation, deadline, quota or sink failure, and on preparation,
/// launch, pipe, status or cleanup errors. An accepted prefix reaches `sink` before quota failure.
///
/// # Panics
/// A panic in `sink` propagates. During unwinding the Windows Job closes or Unix cleanup runs.
/// Aborting the supervisor on Unix bypasses cleanup.
///
/// # Examples
///
/// ```
/// use std::process::Command;
///
/// use dashboard_runner::{FailureKind, Options, Stream, run_stream};
///
/// let limits = Options { stdout_limit: 2, ..Options::default() };
/// let mut prefix = Vec::new();
/// let result = run_stream(Command::new("rustc").arg("-V"), limits, &mut |stream, bytes| {
///     if stream == Stream::Stdout {
///         prefix.extend_from_slice(bytes);
///     }
///     Ok(())
/// });
/// assert!(
///     matches!(result, Err(error) if error.kind == FailureKind::OutputLimit(Stream::Stdout)),
///     "two bytes cannot hold a compiler version"
/// );
/// assert_eq!(prefix, b"ru", "prefix delivered before failure");
/// ```
#[inline]
pub fn run_stream(
    command: &mut Command,
    options: Options<'_>,
    sink: &mut dyn FnMut(Stream, &[u8]) -> io::Result<()>,
) -> Result<Output, Failure> {
    capture(command, options, platform::read_available, sink)
}

/// Run `command` within `options` using nonblocking `receive` and raw `sink`. Return complete bytes and status.
///
/// The same cleanup path runs on failed pipe reads. See
/// [`read_failure_stops_child`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/supervise/tests.rs).
///
/// # Errors
/// Return original and cleanup failures together with any partial output.
fn capture(
    command: &mut Command,
    options: Options<'_>,
    receive: fn(&mut PipeReader, &mut [u8]) -> io::Result<Option<usize>>,
    sink: &mut dyn FnMut(Stream, &[u8]) -> io::Result<()>,
) -> Result<Output, Failure> {
    if options.timeout.is_zero() || options.input.is_some_and(|bytes| bytes.len() > BYTE_LIMIT) {
        return Err(Failure::new(FailureKind::InvalidInput, None));
    }
    check_cancel(options)?;
    let launch = |error| Failure::new(FailureKind::Spawn, Some(error));
    let input = input_file(options.input).map_err(launch)?;
    let (out, output) = io::pipe().map_err(launch)?;
    let (err, diagnostic) = io::pipe().map_err(launch)?;
    check_cancel(options)?;
    let launch_result = platform::ChildTree::spawn(command, input, output, diagnostic);
    // Unix Command retains its stream descriptors until replaced. Release even on spawn failure so EOF is observable.
    let _released = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let tree = launch_result.map_err(launch)?;
    let mut stdout = Channel::new(out, Stream::Stdout, options.stdout_limit);
    let mut stderr = Channel::new(err, Stream::Stderr, options.stderr_limit);
    let result = monitor(&tree, &mut stdout, &mut stderr, options, receive, sink);
    let cleanup = tree.finish();
    let mut failure = match (result, cleanup) {
        (Ok(()), Ok(status)) => {
            return Ok(Output {
                status,
                stdout: stdout.raw,
                stderr: stderr.raw,
            });
        }
        (Ok(()), Err(error)) => {
            let mut fatal = Failure::new(FailureKind::Cleanup, None);
            fatal.cleanup = Some(error);
            fatal
        }
        (Err(mut problem), cleanup_result) => {
            problem.cleanup = cleanup_result.err();
            problem
        }
    };
    failure.stdout = stdout.raw;
    failure.stderr = stderr.raw;
    Err(failure)
}
