//! Terminal forwarding with delayed, strict UTF-8 machine publication and private failures.
use core::time::Duration;
use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::process::{Command, ExitStatus, Output};

use unicode_general_category::get_general_category;

use super::{Failure, FailureKind, Options, Stream, cancellation, run_stream};

#[cfg(test)]
mod tests;

/// Usage printed by the tool without reflecting user-controlled arguments.
const USAGE: &str = "usage: dashboard-tools exec [--cwd DIR] [--timeout SECONDS] [--stdout-limit BYTES] \
                     [--stderr-limit BYTES] [--json] -- COMMAND [ARG ...]\nCapture at most 8 MiB per stream over 120 \
                     seconds by default.\n--json releases UTF-8 stdout only on child success.\n";

/// How to expose captured stdout to a user-facing writer.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Publication {
    /// Retain stdout for typed callers.
    Capture,
    /// Immediately forward accepted bytes.
    Live,
    /// Publish once after a successful exit, cleanup and strict UTF-8 decoding.
    Machine,
}

/// UTF-8 decoder retaining only the trailing incomplete scalar between chunks.
#[derive(Default)]
struct Diagnostics {
    /// Zero to three bytes between calls. A chunk is at most 4096 bytes.
    pending: Vec<u8>,
}

impl Diagnostics {
    /// Decode `bytes` and write sanitized diagnostics to `target`. Set `final_chunk` to replace any trailing fragment.
    /// Return the first write or flush error. See [`split_unicode_and_controls`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/cli/tests.rs).
    ///
    /// # Errors
    /// Propagate broken output and flushing errors.
    fn forward(
        &mut self,
        bytes: &[u8],
        final_chunk: bool,
        target: &mut dyn Write,
    ) -> io::Result<()> {
        self.pending.extend_from_slice(bytes);
        let mut rest = self.pending.as_slice();
        let mut clean = String::new();
        while !rest.is_empty() {
            match str::from_utf8(rest) {
                Ok(valid) => {
                    clean.push_str(valid);
                    rest = &[];
                }
                Err(error) => {
                    let (complete, broken) = rest.split_at(error.valid_up_to());
                    clean.push_str(str::from_utf8(complete).map_err(io::Error::other)?);
                    if let Some(len) = error.error_len() {
                        clean.push(char::REPLACEMENT_CHARACTER);
                        rest = broken.split_at(len).1;
                    } else {
                        rest = broken;
                        break;
                    }
                }
            }
        }
        let tail = rest.len();
        if final_chunk && tail > 0 {
            clean.push(char::REPLACEMENT_CHARACTER);
            self.pending.clear();
        } else {
            let start = self.pending.len().saturating_sub(tail);
            self.pending.copy_within(start.., 0);
            self.pending.truncate(tail);
        }
        clean.retain(|scalar| {
            matches!(scalar, '\n' | '\t') || !get_general_category(scalar).abbreviation().starts_with('C')
        });
        write_chunk(target, clean.as_bytes())
    }
}

/// Write `bytes` to `target` and return any write or flush failure, including a partial write.
/// See [`failed_machine_output_stays_private`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/cli/tests.rs).
///
/// # Errors
/// Propagate partial writes or flush failures.
fn write_chunk(
    target: &mut dyn Write,
    bytes: &[u8],
) -> io::Result<()> {
    target.write_all(bytes)?;
    target.flush()
}

/// Return an output forwarding failure retaining the completed raw `output`, failed `stream` and original `error`.
/// See [`failed_machine_output_stays_private`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/cli/tests.rs).
fn publication_failure(
    output: Output,
    stream: Stream,
    error: io::Error,
) -> Failure {
    Failure {
        stdout: output.stdout,
        stderr: output.stderr,
        ..Failure::new(FailureKind::Sink(stream), Some(error))
    }
}

/// Run `command` with `options`. Return complete captured output after forwarding sanitized `stderr`
/// and applying `policy` to `stdout`. See [`failed_machine_output_stays_private`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/cli/tests.rs).
///
/// # Errors
/// Return launch, supervision, decoding or forwarding failure. Machine output may be partial only on a failed write.
fn forward(
    command: &mut Command,
    options: Options<'_>,
    policy: Publication,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<Output, Failure> {
    let mut diagnostics = Diagnostics::default();
    let output = run_stream(command, options, &mut |stream, bytes| {
        match stream {
            Stream::Stderr => diagnostics.forward(bytes, false, stderr),
            Stream::Stdout if policy == Publication::Live => write_chunk(stdout, bytes),
            Stream::Stdout => Ok(()),
        }
    })?;
    if let Err(error) = diagnostics.forward(&[], true, stderr) {
        return Err(publication_failure(output, Stream::Stderr, error));
    }
    if policy == Publication::Machine && output.status.success() {
        let publication = str::from_utf8(&output.stdout)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
            .and_then(|_| write_chunk(stdout, &output.stdout));
        if let Err(error) = publication {
            return Err(publication_failure(output, Stream::Stdout, error));
        }
    }
    Ok(output)
}

/// Run trusted `command` with `options`, returning raw captured bytes and the original exit status.
///
/// Sanitized UTF-8 stderr is also forwarded live. Use [`run_stream`] to control both raw channels.
/// A nonzero child exit is returned for the caller to handle. Command settings and ownership follow [`run_stream`].
///
/// # Errors
/// Return supervision, pipe or diagnostic forwarding failures. Terminal writes must make progress.
///
/// # Examples
///
/// ```
/// use core::time::Duration;
/// use std::process::Command;
///
/// use dashboard_runner::{FailureKind, Options, run_bounded};
///
/// let limits = Options { timeout: Duration::ZERO, ..Options::default() };
/// let result = run_bounded(&mut Command::new("rustc"), limits);
/// assert!(
///     matches!(result, Err(error) if error.kind == FailureKind::InvalidInput),
///     "validate before launching"
/// );
/// ```
#[inline]
pub fn run_bounded(
    command: &mut Command,
    options: Options<'_>,
) -> Result<Output, Failure> {
    forward(
        command,
        options,
        Publication::Capture,
        &mut io::sink(),
        &mut io::stderr(),
    )
}

/// Return a nonnegative byte count from `value` or a fixed diagnostic without reflecting arguments.
/// See [`invalid_cli_options_never_launch`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/cli/tests.rs).
///
/// # Errors
/// Reject negative, nonintegral and unrepresentable values.
fn byte_limit(value: &OsStr) -> Result<usize, String> {
    value
        .to_str()
        .and_then(|text| text.parse().ok())
        .ok_or_else(|| "expected a nonnegative byte limit".to_owned())
}

/// Return a finite, positive timeout in seconds from `value` or a fixed diagnostic.
/// See [`invalid_cli_options_never_launch`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/cli/tests.rs).
///
/// # Errors
/// Reject nonnumeric values, nonpositive durations and overflow.
fn timeout(value: &OsStr) -> Result<Duration, String> {
    value
        .to_str()
        .and_then(|text| text.parse().ok())
        .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
        .filter(|duration| !duration.is_zero())
        .ok_or_else(|| "expected a positive, finite timeout in seconds".to_owned())
}

/// Parse `args` up to the first program or separator, preserving OS-native arguments. Return the original child status.
///
/// `stdout` carries data, `stderr` carries sanitized child diagnostics. See [`failed_machine_output_stays_private`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/cli/tests.rs).
///
/// # Errors
/// Reject malformed options, missing commands or failed supervision without exposing arguments or machine data.
fn dispatch(
    args: &[OsString],
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<ExitStatus, String> {
    let mut words = args;
    let mut options = Options::default();
    let mut policy = Publication::Live;
    let mut cwd = None;
    while let Some((word, remaining)) = words.split_first() {
        if word == "--" {
            words = remaining;
            break;
        }
        if !word.as_encoded_bytes().starts_with(b"-") {
            break;
        }
        words = remaining;
        let name = word.to_str().ok_or(USAGE)?;
        if matches!(name, "-h" | "--help") {
            write_chunk(stdout, USAGE.as_bytes()).map_err(|error| format!("usage output failed ({})", error.kind()))?;
            return Ok(ExitStatus::default());
        }
        if name == "--json" {
            policy = Publication::Machine;
            continue;
        }
        let (key, value) = if let Some((key, inline)) = name.split_once('=') {
            (key, OsStr::new(inline))
        } else {
            let (next, tail) = words.split_first().ok_or(USAGE)?;
            words = tail;
            (name, next.as_os_str())
        };
        match key {
            "--cwd" => cwd = Some(value),
            "--timeout" => options.timeout = timeout(value)?,
            "--stdout-limit" => options.stdout_limit = byte_limit(value)?,
            "--stderr-limit" => options.stderr_limit = byte_limit(value)?,
            _ => return Err(USAGE.to_owned()),
        }
    }
    let (program, arguments) = words.split_first().ok_or("a child command is required")?;
    let mut command = Command::new(program);
    let _arguments = command.args(arguments);
    if let Some(directory) = cwd {
        let _directory = command.current_dir(directory);
    }
    options.cancelled = Some(cancellation()?);
    forward(&mut command, options, policy, stdout, stderr)
        .map(|output| output.status)
        .map_err(|failure| format!("owned process failed ({failure})"))
}

/// Supervise `args` excluding the wrapper's name, returning the child's original exit status, or success for help.
///
/// Accepts `--cwd`, `--timeout` in seconds, `--stdout-limit` and `--stderr-limit` in bytes and `--json`.
/// The first program (optionally after `--`) starts the literal child argument list. A valid invocation
/// installs [`cancellation`]. `--json` delays all stdout until exit zero and full UTF-8 validation.
/// Diagnostics go to stderr. This layer does not validate JSON syntax.
///
/// # Errors
/// Return a private-data-free diagnostic for bad usage, cancellation, supervision or forwarding failure.
///
/// # Examples
///
/// ```
/// use dashboard_runner::run_cli_status;
///
/// let result = run_cli_status(&["--timeout".into(), "NaN".into(), "--".into(), "rustc".into()]);
/// assert!(
///     matches!(result, Err(error) if error.contains("timeout")),
///     "nonfinite deadlines prevent launch"
/// );
/// ```
#[inline]
pub fn run_cli_status(args: &[OsString]) -> Result<ExitStatus, String> {
    dispatch(args, &mut io::stdout(), &mut io::stderr())
}

/// Return success only for help or a successful child. `args` follow [`run_cli_status`].
///
/// # Errors
/// Return a safe diagnostic on bad usage, failed supervision or a nonzero child exit.
///
/// # Examples
///
/// ```
/// use dashboard_runner::run_cli;
///
/// assert!(
///     matches!(run_cli(&[]), Err(error) if error.contains("required")),
///     "a child command is mandatory"
/// );
/// ```
#[inline]
pub fn run_cli(args: &[OsString]) -> Result<(), String> {
    let status = run_cli_status(args)?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("owned process returned {status}"))
    }
}
