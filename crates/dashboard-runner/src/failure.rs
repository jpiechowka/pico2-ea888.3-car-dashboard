//! Bounded failure evidence. Neither formatting mode prints child data or arbitrary sink messages.
use core::error::Error;
use core::fmt;
use std::io;

/// Raw child output channel. Ordering is maintained within each stream.
///
/// # Examples
///
/// ```
/// use dashboard_runner::Stream;
///
/// assert_ne!(
///     Stream::Stdout,
///     Stream::Stderr,
///     "streams have separate quotas"
/// );
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stream {
    /// Standard output, potentially containing a machine payload.
    Stdout,
    /// Standard error, potentially containing diagnostic text.
    Stderr,
}

impl fmt::Display for Stream {
    /// Return the result of writing a stable channel name to `f`, including for a zero-byte quota.
    /// See [`quota_delivers_prefix_before_failure`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.write_str(match *self {
            Self::Stdout => "stdout",
            Self::Stderr => "stderr",
        })
    }
}

/// Earliest failure of a supervised invocation. Cleanup failures are also recorded separately.
///
/// # Examples
///
/// ```
/// use dashboard_runner::{FailureKind, Stream};
///
/// let quota = FailureKind::OutputLimit(Stream::Stdout);
/// assert_ne!(
///     quota,
///     FailureKind::Timeout,
///     "quota and deadline need different remedies"
/// );
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FailureKind {
    /// A zero timeout or an input larger than 8 MiB prevented launch.
    InvalidInput,
    /// Creating the input file, pipes, process, or ownership boundary failed.
    Spawn,
    /// A raw stream could not be read.
    Read(
        /// Pipe reporting the error.
        Stream,
    ),
    /// A synchronous callback or terminal write failed.
    Sink(
        /// Channel being forwarded.
        Stream,
    ),
    /// At least one raw byte exceeded its channel's quota.
    OutputLimit(
        /// First channel with observed loss.
        Stream,
    ),
    /// A positive wall-clock budget expired.
    Timeout,
    /// Cancellation was observed before launch or while supervising.
    Cancelled,
    /// The operating system could not report the direct child's status.
    Status,
    /// Tree cleanup or final direct-child status failed after capture.
    Cleanup,
}

/// Partial, private evidence for a failed run. Never assume that unobserved bytes are absent.
///
/// # Examples
///
/// ```
/// use std::process::Command;
///
/// use dashboard_runner::{Failure, FailureKind, Options, run_bounded};
///
/// let result = run_bounded(&mut Command::new(""), Options::default());
/// assert!(
///     matches!(
///         result,
///         Err(Failure {
///             kind: FailureKind::Spawn,
///             stdout: _,
///             stderr: _,
///             known_discarded: _,
///             cause: _,
///             cleanup: _,
///         })
///     ),
///     "an absent executable fails before output"
/// );
/// ```
pub struct Failure {
    /// Primary problem. A nonzero child exit by itself produces a successful capture.
    pub kind: FailureKind,
    /// Private prefix retained from stdout, up to the configured quota.
    pub stdout: Vec<u8>,
    /// Private prefix retained from stderr, up to the configured quota.
    pub stderr: Vec<u8>,
    /// Number of bytes read beyond the quota. Additional unread output is unknown.
    pub known_discarded: usize,
    /// Original launch, pipe, status or callback error when available. May contain private data.
    pub cause: Option<io::Error>,
    /// Fatal cleanup failure, preserved even if an earlier error triggered cleanup.
    pub cleanup: Option<io::Error>,
}

impl Failure {
    /// Return an empty failure for `kind` and optional private `cause`, before attaching captured prefixes.
    /// See [`invalid_launch_and_pre_cancel`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
    pub(super) const fn new(
        kind: FailureKind,
        cause: Option<io::Error>,
    ) -> Self {
        Self {
            kind,
            cause,
            stdout: Vec::new(),
            stderr: Vec::new(),
            known_discarded: 0,
            cleanup: None,
        }
    }

    /// Return the observed lower bound for `stream`, saturating at the maximum host byte count.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_runner::{Failure, FailureKind, Stream};
    ///
    /// let failure = Failure {
    ///     kind: FailureKind::OutputLimit(Stream::Stdout),
    ///     stdout: vec![1, 2],
    ///     stderr: vec![3],
    ///     known_discarded: 4,
    ///     cause: None,
    ///     cleanup: None,
    /// };
    /// assert_eq!(
    ///     failure.observed(Stream::Stdout),
    ///     6,
    ///     "include known loss on the affected stream"
    /// );
    /// assert_eq!(
    ///     failure.observed(Stream::Stderr),
    ///     1,
    ///     "loss belongs to stdout only"
    /// );
    /// ```
    #[inline]
    #[must_use = "observations distinguish retained bytes from known loss"]
    pub fn observed(
        &self,
        stream: Stream,
    ) -> usize {
        let retained = match stream {
            Stream::Stdout => self.stdout.len(),
            Stream::Stderr => self.stderr.len(),
        };
        if self.kind == FailureKind::OutputLimit(stream) || self.kind == FailureKind::Sink(stream) {
            retained.saturating_add(self.known_discarded)
        } else {
            retained
        }
    }
}

impl fmt::Display for Failure {
    /// Return the result of writing public failure context to `f`, omitting raw output and callback messages.
    /// See [`callback_failure_stops_descendant`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        match self.kind {
            FailureKind::InvalidInput => f.write_str("expected positive timeout and stdin of at most 8 MiB"),
            FailureKind::Spawn => f.write_str("failed to prepare or launch child"),
            FailureKind::Read(stream) => write!(f, "failed to read child {stream}"),
            FailureKind::Sink(stream) => write!(f, "failed to deliver child {stream}"),
            FailureKind::OutputLimit(stream) => {
                write!(
                    f,
                    "{stream} exceeds process output bound ({} observed, {} discarded)",
                    self.observed(stream),
                    self.known_discarded
                )
            }
            FailureKind::Timeout => f.write_str("child deadline expired"),
            FailureKind::Cancelled => f.write_str("child execution cancelled"),
            FailureKind::Status => f.write_str("failed to query child exit"),
            FailureKind::Cleanup => f.write_str("failed to finish child tree"),
        }?;
        if let Some(error) = self.cause.as_ref() {
            write!(f, " ({})", error.kind())?;
        }
        if let Some(error) = self.cleanup.as_ref() {
            write!(f, ", cleanup failed ({})", error.kind())?;
        }
        write!(
            f,
            ", output incomplete ({} stdout and {} stderr bytes retained)",
            self.stdout.len(),
            self.stderr.len()
        )
    }
}

impl fmt::Debug for Failure {
    /// Return the same private-data-free diagnostic for `f` as normal display.
    /// See [`callback_failure_stops_descendant`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl Error for Failure {
    /// Return the original private I/O error, or cleanup error when that was the only failure.
    /// See [`callback_failure_stops_descendant`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
    #[inline]
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.cause
            .as_ref()
            .or(self.cleanup.as_ref())
            .map(|error| -> &(dyn Error + 'static) { error })
    }
}
