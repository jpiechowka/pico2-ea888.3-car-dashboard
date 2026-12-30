//! Host-only Criterion capture, raw-data validation and controlled comparisons.
use alloc::collections::BTreeMap;
use std::env::current_dir;
use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{event, files, output};

pub mod archive;
mod capture;
mod compare;
pub mod environment;
mod records;
mod restore;
mod selected;
pub mod sources;
#[cfg(test)]
mod tests;

/// CLI contract. The exceptional selected review is only for the historical orientation migration.
const USAGE: &str = "dashboard-tools bench capture NAME --runner-id ID [--filter PATTERN] [--features LIST] \
                     [--no-default-features] [--timeout-seconds SECONDS]\ndashboard-tools bench compare BASELINE \
                     CANDIDATE --budget-percent PERCENT [--gate]\ndashboard-tools bench compare-selected BEFORE \
                     AFTER\ndashboard-tools bench restore NAME";
/// Raw files required by each Criterion measurement.
const RAW: [&str; 4] = ["benchmark.json", "estimates.json", "sample.json", "tukey.json"];
/// Normalized archive path of the primary benchmark target.
const BENCH: &str = "host/benches/dashboard_perf.rs";
/// Host build identities in every policy-2 comparison.
const BUILD: [&str; 3] = ["host/Cargo.toml", "host/Cargo.lock", "host/rust-toolchain.toml"];
/// Producers required only by historical policy-2 archives.
const LEGACY: [&str; 2] = [
    "host/scripts/capture_benchmark.py",
    "host/scripts/benchmark_environment.py",
];
/// Changes in any optional historical helper alter comparison identity.
const OPTIONAL: [&str; 4] = [
    ".cargo/config.toml",
    "host/scripts/source_inventory.py",
    "host/scripts/owned_process.py",
    "host/scripts/benchmark_records.py",
];
/// Native benchmark producer discriminator, independent of legacy Python archives.
const PRODUCER: &str = "dashboard-tools/bench";
/// Inputs required to establish native producer identity. The complete supervisor and benchmark module trees
/// are checked for changes, including files added in future versions.
const NATIVE: [&str; 20] = [
    "Cargo.lock",
    "Cargo.toml",
    "rust-toolchain.toml",
    ".cargo/config.toml",
    "crates/dashboard-tools/Cargo.toml",
    "crates/dashboard-tools/src/main.rs",
    "crates/dashboard-tools/src/files.rs",
    "crates/dashboard-tools/src/log.rs",
    "crates/dashboard-tools/src/evidence.rs",
    "crates/dashboard-tools/src/bench.rs",
    "crates/dashboard-tools/src/bench/archive.rs",
    "crates/dashboard-tools/src/bench/records.rs",
    "crates/dashboard-tools/src/bench/capture.rs",
    "crates/dashboard-tools/src/bench/environment.rs",
    "crates/dashboard-tools/src/bench/sources.rs",
    "crates/dashboard-runner/Cargo.toml",
    "crates/dashboard-runner/src/lib.rs",
    "crates/dashboard-runner/src/cli.rs",
    "crates/dashboard-runner/src/failure.rs",
    "crates/dashboard-runner/src/supervise.rs",
];

/// Identity columns shared by new capture metadata and historical policy-2 records.
#[derive(Clone, Deserialize, Serialize)]
struct Identity {
    /// Schema and admission policy, currently two.
    capture_policy: u8,
    /// Native producer label, absent on historical captures.
    #[serde(skip_serializing_if = "Option::is_none")]
    capture_tool: Option<String>,
    /// Operator's stable physical runner identifier.
    runner_id: String,
    /// Host OS and version descriptor.
    host: String,
    /// Host processor descriptor.
    processor: String,
    /// Exact verbose rustc version.
    rustc: String,
    /// Rustup compiler executable, required for new captures and the selected historical comparison.
    #[serde(skip_serializing_if = "Option::is_none")]
    rustc_path: Option<String>,
    /// Only approved compiler environment names and values.
    environment: BTreeMap<String, String>,
    /// Effective Cargo configuration policy without private values.
    cargo_config: BTreeMap<String, String>,
    /// Repository-relative source paths and exact lowercase digest strings.
    sha256: BTreeMap<String, String>,
    /// Literal argument list, with the Cargo and Criterion options separated by a double dash.
    command: Vec<String>,
}

/// Final measurement index. Capture writes this only after checking every raw record.
#[derive(Default, Deserialize, Serialize)]
struct Index {
    /// Point estimates in nanoseconds per iteration, by fixture.
    median_ns: BTreeMap<String, f64>,
    /// Retained raw samples per fixture, independent of iteration counts.
    sample_counts: BTreeMap<String, usize>,
}

/// Verified median and its 95 percent interval in nanoseconds per iteration.
#[derive(Clone, Copy)]
struct Estimate {
    /// Point median reproduced from the raw values.
    point: f64,
    /// Lower confidence limit.
    lower: f64,
    /// Upper confidence limit.
    upper: f64,
}

/// Complete validated comparison input for one controlled run.
struct Capture {
    /// Operator, compiler and source identities.
    identity: Identity,
    /// Independently checked measurement summaries.
    records: BTreeMap<String, Estimate>,
    /// Selected historical fixture bytes for the exceptional orientation review.
    selected: BTreeMap<String, Vec<u8>>,
}

/// Return the repository containing the invoking shell's current directory, either root or `host/`.
///
/// A restore outside the supported working directories cannot write a baseline. See
/// [`comparison_command_routes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject other working directories and incomplete checkouts before touching any captures.
fn root() -> Result<PathBuf, String> {
    let cwd = current_dir().map_err(|error| format!("benchmark working directory: {error}"))?;
    let repo = if cwd.file_name().is_some_and(|component| component == "host") {
        cwd.parent().ok_or("missing benchmark root")?
    } else {
        &cwd
    };
    files::repo(repo)
}

/// Return success for a portable alphanumeric run `name` with optional interior dashes and underscores.
///
/// Device names such as COM1 cannot become portable run directories. See
/// [`simple_names`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject separators, dot names, empty names or CLI option prefixes.
pub(crate) fn simple(name: &str) -> Result<(), String> {
    if !name.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err("expected a simple alphanumeric name with optional dashes or underscores".into());
    }
    relative(name)
}

/// Return success for a repository or measurement `name` with canonical UTF-8 POSIX components.
///
/// Device names such as COM1 cannot become portable run directories. See
/// [`simple_names`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject absolute paths, traversal, control characters, aliases and Windows drive or stream selectors.
fn relative(name: &str) -> Result<(), String> {
    if name.len() > 4096
        || name.contains(['\\', ':'])
        || name.chars().any(char::is_control)
        || name
            .split('/')
            .any(|part| matches!(part, "" | "." | "..") || part.ends_with([' ', '.']) || reserved(part))
    {
        return Err("invalid benchmark relative path".into());
    }
    Ok(())
}

/// Return true when a component `part` aliases a reserved Windows device on a portable checkout.
///
/// Device names such as COM1 cannot become portable run directories. See
/// [`simple_names`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
fn reserved(part: &str) -> bool {
    let name = part.split_once('.').map_or(part, |(stem, _)| stem).to_ascii_lowercase();
    matches!(name.as_str(), "con" | "nul" | "aux" | "prn")
        || matches!(
            name.as_bytes(),
            [b'c', b'o', b'm', b'0'..=b'9'] | [b'l', b'p', b't', b'0'..=b'9']
        )
}

/// Check the lexical ancestors of `directory` below `root`, returning success for ordinary or absent directories.
///
/// Restoring an existing run preserves its original directory and rejects conflicting samples. See
/// [`fresh_samples_and_repeat_restore`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject links, non-directory collisions or unexpected filesystem errors before any publication.
fn directories(
    root: &Path,
    directory: &Path,
) -> Result<(), String> {
    if !directory.starts_with(root) {
        return Err("benchmark output escapes root".into());
    }
    for ancestor in directory.ancestors().take_while(|path| *path != root) {
        match ancestor.symlink_metadata() {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err("linked or non-directory benchmark destination".into()),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(format!("benchmark directory check: {error}")),
        }
    }
    Ok(())
}

/// Return a bounded file under `directory` with checked relative `name` and directory components.
///
/// A missing Tukey file invalidates the run before comparison. See
/// [`raw_integrity_and_counts`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Refuse path escapes, non-regular files, links and reads over the shared file limit.
pub(crate) fn read(
    directory: &Path,
    name: &str,
) -> Result<Vec<u8>, String> {
    relative(name)?;
    let path = directory.join(name);
    for ancestor in path.ancestors().take_while(|part| *part != directory) {
        let metadata = ancestor
            .symlink_metadata()
            .map_err(|error| format!("inspect benchmark input: {error}"))?;
        if metadata.file_type().is_symlink() {
            return Err("linked benchmark input".into());
        }
    }
    files::read(
        &path,
        usize::try_from(dashboard_provenance::FILE_LIMIT).map_err(|error| error.to_string())?,
        "benchmark input",
    )
}

/// Execute the selected host-only benchmark operation from native `args` and return its outcome.
///
/// A restore outside the supported working directories cannot write a baseline. See
/// [`comparison_command_routes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Propagate argument, evidence, process, gate and output errors. A failed capture retains its initial inputs.
pub(crate) fn run(args: &[OsString]) -> Result<(), String> {
    let (kind, options) = args.split_first().ok_or(USAGE)?;
    let mode = kind.to_str().ok_or(USAGE)?;
    if matches!(mode, "--help" | "-h") || options.iter().eq(["--help"]) {
        return output(USAGE.as_bytes());
    }
    match mode {
        "capture" => capture::run(&root()?, options),
        "restore" => output(restore::run(&root()?, options)?.as_bytes()),
        "compare" => compare::run(options),
        "compare-selected" => selected::run(options, output),
        _ => Err(USAGE.into()),
    }
}
