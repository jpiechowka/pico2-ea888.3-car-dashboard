//! Freeze the physical runner, compiler, sources and workload before starting Criterion.
use core::time::Duration;
use std::ffi::OsString;
use std::path::Path;
use std::process::Command;
use std::time::SystemTime;
use std::{env, fs, io};

use dashboard_provenance::MANIFEST_LIMIT;
use dashboard_runner::{Options, Stream, cancellation, run_stream};
use humantime::format_rfc3339_micros;
use serde::Serialize;

use super::{Identity, Index, PRODUCER, USAGE, archive, environment, event, files, output, records, simple, sources};

/// Capture parameters in validated CLI form.
pub(super) struct Request {
    /// Fresh single-component capture name.
    baseline: String,
    /// Mandatory operator-assigned runner ID.
    runner_id: String,
    /// Complete Cargo and Criterion argv, with the filter as one argument.
    command: Vec<String>,
    /// Full child execution and pipe drain budget.
    timeout: Duration,
}

/// Immutable record saved with the source archive before running a benchmark.
#[derive(Serialize)]
struct Inputs {
    /// Measured host, compiler and complete source identity.
    #[serde(flatten)]
    identity: Identity,
    /// Checkout commit, alongside actual bytes including any working copy edits.
    head: String,
    /// Positive supervisor timeout in seconds.
    timeout_seconds: f64,
    /// Always false for desktop benchmarks.
    hardware_validation: bool,
    /// Identity verification method.
    provenance: &'static str,
    /// UTC capture start with microsecond precision.
    started_utc: String,
}

/// Completion metadata is published only after revalidating all capture inputs and observations.
#[derive(Serialize)]
struct Complete {
    /// Identical pre-run evidence.
    #[serde(flatten)]
    inputs: Inputs,
    /// Derived median and count for every admitted fixture.
    #[serde(flatten)]
    index: Index,
    /// UTC capture finish with microsecond precision.
    finished_utc: String,
}

/// Parse `args` and return the validated request without allowing option-like filter or feature values.
///
/// A filter starting with an option cannot change Criterion sampling. See
/// [`capture_rejects_argument_injection_and_invalid_deadlines`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject unsafe names, missing values, repeated options, unknown flags or invalid timeouts.
pub(super) fn request(args: &[OsString]) -> Result<Request, String> {
    let mut words = args
        .iter()
        .map(|word| word.to_str().ok_or("benchmark arguments must be UTF-8"));
    let mut baseline = None;
    let mut runner = None;
    let mut filter = None;
    let mut features = None;
    let mut seconds = None;
    let mut no_default = false;
    while let Some(item) = words.next() {
        let word = item?;
        if word == "--no-default-features" && !no_default {
            no_default = true;
        } else if word.starts_with('-') {
            let (flag, value) = if let Some(pair) = word.split_once('=') {
                pair
            } else {
                (word, words.next().ok_or(USAGE)??)
            };
            if value.starts_with('-') {
                return Err("option-like benchmark argument rejected".into());
            }
            match flag {
                "--runner-id" if runner.is_none() => runner = Some(value),
                "--filter" if filter.is_none() => filter = Some(value),
                "--features" if features.is_none() => features = Some(value),
                "--timeout-seconds" if seconds.is_none() => seconds = Some(value),
                _ => return Err(USAGE.into()),
            }
        } else if baseline.replace(word).is_some() {
            return Err(USAGE.into());
        } else {
            simple(word)?;
        }
    }
    let name = baseline.ok_or(USAGE)?;
    let runner_id = runner.ok_or(USAGE)?;
    simple(runner_id)?;
    let limit = seconds
        .unwrap_or("3600")
        .parse()
        .map_err(|error| format!("invalid timeout: {error}"))?;
    let timeout = Duration::try_from_secs_f64(limit).map_err(|error| format!("invalid timeout: {error}"))?;
    if timeout.is_zero() {
        return Err("timeout must be finite and positive".into());
    }
    let mut command = vec!["cargo", "bench", "--locked", "--bench", "dashboard_perf"];
    if let Some(value) = features.filter(|text| !text.is_empty()) {
        command.extend(["--features", value]);
    }
    if no_default {
        command.push("--no-default-features");
    }
    command.extend(["--", filter.unwrap_or(""), "--save-baseline", name]);
    Ok(Request {
        baseline: name.to_owned(),
        runner_id: runner_id.to_owned(),
        command: command.into_iter().map(str::to_owned).collect(),
        timeout,
    })
}

/// Run a trusted benchmark `command` with a finite `timeout`, emitting quota-bounded chunks through `sink`.
///
/// A deadline must reclaim the benchmark and its lingering descendants. See
/// [`owned_benchmark_deadline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests/process.rs).
///
/// # Errors
/// Return launch, stream, cancellation, deadline, cleanup and nonzero exit failures.
pub(super) fn execute(
    command: &mut Command,
    timeout: Duration,
    sink: &mut dyn FnMut(Stream, &[u8]) -> io::Result<()>,
) -> Result<(), String> {
    let report = run_stream(
        command,
        Options {
            timeout,
            ..Options::default()
        },
        sink,
    )
    .map_err(|error| format!("benchmark process: {error}"))?;
    if !report.status.success() {
        return Err(format!("benchmark process {}", report.status));
    }
    Ok(())
}

/// Forward trusted benchmark `bytes` from `stream` and return the escaped event sink's status.
///
/// A split message and a partial UTF-8 sequence can both reach the terminal. See
/// [`criterion_stream_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/capture.rs).
///
/// # Errors
/// Propagate sink failures immediately to the owner so descendants are reclaimed.
fn diagnostic(
    stream: Stream,
    bytes: &[u8],
) -> io::Result<()> {
    for chunk in bytes.chunks(512) {
        event(
            "bench",
            "criterion",
            format_args!("stream={stream} {}", String::from_utf8_lossy(chunk)),
        )
        .map_err(io::Error::other)?;
    }
    Ok(())
}

/// Validate raw `baseline` outputs under `criterion` and copy them to `destination`, returning a complete index.
///
/// Reusing an existing capture name must preserve every prior measurement. See
/// [`fresh_samples_and_repeat_restore`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject missing, partial, duplicated or invalid measurements. Earlier raw copies may already exist on failure.
pub(super) fn collect(
    criterion: &Path,
    baseline: &str,
    destination: &Path,
) -> Result<Index, String> {
    let suffix = format!("/{baseline}/sample.json");
    let mut index = Index::default();
    for path in sources::matching(criterion, &suffix)? {
        let name = path.strip_suffix(&suffix).ok_or("invalid Criterion sample path")?;
        let (estimate, count) =
            records::measurement(criterion, &format!("{name}/{baseline}"), Some(&destination.join(name)))?;
        if index.median_ns.insert(name.to_owned(), estimate.point).is_some()
            || index.sample_counts.insert(name.to_owned(), count).is_some()
        {
            return Err("duplicate Criterion output".into());
        }
    }
    if index.median_ns.is_empty() {
        return Err("no raw samples produced".into());
    }
    Ok(index)
}

/// Execute a fresh capture under repository `root` according to `args`, returning publication status.
///
/// Reusing an existing capture name must preserve every prior measurement. See
/// [`fresh_samples_and_repeat_restore`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Fail on existing names, changed sources or settings, process, data, validation and publication failures.
/// A failed run preserves its source record and any available raw data for inspection.
pub(super) fn run(
    root: &Path,
    args: &[OsString],
) -> Result<(), String> {
    let request = request(args)?;
    let host = root.join("host");
    let destination = host.join("baselines").join(&request.baseline);
    let criterion = host.join("target/criterion");
    super::directories(root, &destination)?;
    super::directories(root, &criterion)?;
    let suffix = format!("/{}/sample.json", request.baseline);
    if destination.try_exists().map_err(|error| error.to_string())?
        || (criterion.try_exists().map_err(|error| error.to_string())?
            && !sources::matching(&criterion, &suffix)?.is_empty())
    {
        return Err("refusing to reuse an existing run name or raw results".into());
    }
    let _cancelled = cancellation()?;
    event(
        "bench",
        "preflight",
        format_args!("policy=2 deadline_seconds={}", request.timeout.as_secs_f64()),
    )?;
    let (path, version) = environment::compiler(&host)?;
    let (platform, processor) = environment::platform()?;
    let before = sources::snapshot(root)?;
    let inputs = Inputs {
        identity: Identity {
            capture_policy: 2,
            capture_tool: Some(PRODUCER.to_owned()),
            runner_id: request.runner_id,
            host: platform,
            processor,
            rustc: version,
            rustc_path: Some(path.clone()),
            environment: environment::checked_env(env::vars_os())?,
            cargo_config: environment::configuration(&host)?,
            sha256: archive::hashes(&before),
            command: request.command,
        },
        head: environment::revision(root)?,
        timeout_seconds: request.timeout.as_secs_f64(),
        hardware_validation: false,
        provenance: "Pre-run source archive, hashes checked unchanged after execution",
        started_utc: format_rfc3339_micros(SystemTime::now()).to_string(),
    };
    fs::create_dir_all(&destination).map_err(|error| format!("create benchmark directory: {error}"))?;
    archive::save(&destination, &before, &inputs.identity.sha256)?;
    files::json(&destination.join("run-inputs.json"), &inputs, MANIFEST_LIMIT)?;
    event(
        "bench",
        "capture",
        format_args!("source_files={} target=dashboard_perf", before.len()),
    )?;
    let (program, options) = inputs.identity.command.split_first().ok_or("empty benchmark command")?;
    execute(
        Command::new(program)
            .args(options)
            .current_dir(&host)
            .env("RUSTC", &path),
        request.timeout,
        &mut diagnostic,
    )?;
    let (current_path, current_version) = environment::compiler(&host)?;
    if sources::snapshot(root)? != before
        || current_path != path
        || current_version != inputs.identity.rustc
        || environment::configuration(&host)? != inputs.identity.cargo_config
        || environment::revision(root)? != inputs.head
    {
        return Err("benchmark source or compiler changed during execution, inputs retained".into());
    }
    archive::verify(&destination, &inputs.identity.sha256).map(drop)?;
    let complete = Complete {
        index: collect(&criterion, &request.baseline, &destination)?,
        inputs,
        finished_utc: format_rfc3339_micros(SystemTime::now()).to_string(),
    };
    files::json(&destination.join("metadata.json"), &complete, MANIFEST_LIMIT)?;
    event(
        "bench",
        "complete",
        format_args!("fixtures={} hardware_validation=false", complete.index.median_ns.len()),
    )?;
    output(&serde_json::to_vec_pretty(&complete.index.median_ns).map_err(|error| error.to_string())?)
}

#[cfg(test)]
mod tests {
    //! The terminal relay accepts binary and split benchmark streams.
    use dashboard_runner::Stream;

    use super::diagnostic;
    use crate::checks::Checked as _;

    /// Exercise both stream labels across a chunk boundary, including invalid UTF-8 bytes.
    ///
    /// # Errors
    /// Return any actual logging failure.
    #[test]
    fn criterion_stream_boundaries() -> Result<(), String> {
        diagnostic(Stream::Stdout, &[b'.'; 513]).checked()?;
        diagnostic(Stream::Stderr, b"partial \xff\n").checked()
    }
}
