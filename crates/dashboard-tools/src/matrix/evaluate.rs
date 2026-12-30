//! Reconcile build artifacts, warnings, generator output and actual native test launches.
use alloc::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Error as IoError;
use std::path::{Path, PathBuf};

use regex::Regex;
use serde::Serialize;
use serde_json::{Value, json};

use super::{Capture, Job, PROBE, warning};
use crate::{evidence, files, sha, suppressions};

/// Harness-free Criterion targets that require explicit smoke evidence.
pub(crate) const CRITERION: [&str; 3] = [
    "host/benches/dashboard_perf.rs",
    "host/benches/ble_protocol.rs",
    "configurator/benches/artwork_readiness.rs",
];
/// Required generated Rust output per firmware build script.
const GENERATORS: [(&str, &str); 2] = [
    ("firmware/pico2/build.rs", "clock_profile.rs"),
    ("firmware/ble-probe/build.rs", "probe_identity.rs"),
];
/// Windows minimum passing counts by source, frozen independently of the current test run.
const ROOT_SUITES: &[(&str, &[(&str, u64)])] = &[
    ("dashboard-build-profiles", &[("lib", 2), ("resolver", 14)]),
    (
        "dashboard-config",
        &[
            ("lib", 5),
            ("advanced_config", 13),
            ("ble", 3),
            ("boot", 1),
            ("codec", 8),
            ("codec_stack", 2),
            ("collect_validation", 10),
            ("colours", 5),
            ("contracts", 9),
            ("control_config", 6),
            ("controls", 7),
            ("gauges", 4),
            ("generated_formats", 4),
            ("ignition_widget", 13),
            ("legacy_v6", 3),
            ("orientation", 7),
            ("slot", 9),
            ("startup_asset", 9),
            ("startup_profile", 8),
            ("v4_capacity", 2),
            ("validation", 9),
        ],
    ),
    (
        "dashboard-config-tools",
        &[
            ("lib", 0),
            ("main", 2),
            ("clocks", 3),
            ("generated_formats", 2),
            ("profiles", 9),
            ("project", 15),
            ("snapshot", 10),
        ],
    ),
    (
        "dashboard-core",
        &[
            ("lib", 159),
            ("canyonero", 26),
            ("diagnostic_labels", 3),
            ("discovery", 22),
            ("discovery_evidence", 7),
            ("discovery_failures", 12),
            ("discovery_identity", 9),
            ("discovery_render", 10),
            ("history_timing", 3),
            ("ignition", 11),
            ("ignition_warnings", 12),
            ("probe_metrics", 6),
            ("startup", 13),
        ],
    ),
    (
        "dashboard-helper-protocol",
        &[("lib", 0), ("diagnostics", 3), ("setup", 12), ("wire", 10)],
    ),
    ("dashboard-runner", &[("lib", 16)]),
    ("dashboard-tools", &[("main", 230)]),
    (
        "dashboard-provenance",
        &[("lib", 4), ("main", 0), ("cli", 1), ("verification", 13)],
    ),
    (
        "dashboard-startup-tools",
        &[("lib", 1), ("conversion", 26), ("generated_formats", 1), ("gif_lzw", 1)],
    ),
];
/// Standalone configuration builds without JSON retain the same suites but distinct minima.
const WITHOUT_JSON: &[(&str, u64)] = &[
    ("lib", 3),
    ("advanced_config", 0),
    ("ble", 2),
    ("boot", 1),
    ("codec", 6),
    ("codec_stack", 2),
    ("collect_validation", 10),
    ("colours", 6),
    ("contracts", 5),
    ("control_config", 3),
    ("controls", 6),
    ("gauges", 0),
    ("generated_formats", 3),
    ("ignition_widget", 0),
    ("legacy_v6", 0),
    ("orientation", 4),
    ("slot", 9),
    ("startup_asset", 8),
    ("startup_profile", 8),
    ("v4_capacity", 0),
    ("validation", 9),
];

/// Single complete or incomplete libtest result.
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub(super) struct Counts {
    /// Passing tests for this executable.
    pub passed: u64,
    /// Failed tests.
    pub failed: u64,
    /// Explicitly ignored cases.
    pub ignored: u64,
    /// Benchmark measurements outside ordinary tests.
    pub measured: u64,
    /// Filtered cases, which cannot constitute full verification.
    pub filtered: u64,
}
/// Evidence from an actual child execution, including problems on exit zero.
#[derive(Default)]
pub(super) struct Evidence {
    /// Structured warning and error messages with original primary source locations.
    pub diagnostics: Vec<Value>,
    /// Compiled repository-relative source files.
    pub targets: BTreeSet<String>,
    /// Executables by binary name, including linked ARM images.
    pub binaries: BTreeMap<String, PathBuf>,
    /// Libtest summaries in execution order.
    pub tests: Vec<Counts>,
    /// Failed checks, including invalid or missing observations.
    pub problems: Vec<String>,
    /// First-party generator source names paired with actual Cargo output directories.
    pub generators: BTreeMap<String, PathBuf>,
}
/// Package and test program observations before final reconciliation.
#[derive(Default)]
struct Artifacts {
    /// Cargo build script package IDs and source names.
    scripts: BTreeMap<String, String>,
    /// Build script output directories by actual package ID.
    outputs: BTreeMap<String, PathBuf>,
    /// Native test binaries by source path.
    programs: BTreeMap<String, PathBuf>,
}

/// Convert Windows canonicalized verbatim `path` to Cargo's ordinary drive spelling.
///
/// Return a borrowed path, unchanged when no supported prefix is present.
///
/// Workspace-relative source names survive comparison against the canonical checkout. See
/// [`matrix::tests::metadata_inventory`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
pub(crate) fn plain(path: &Path) -> &Path {
    if cfg!(windows)
        && let Some(suffix) = path.to_str().and_then(|value| value.strip_prefix(r"\\?\"))
    {
        return Path::new(suffix);
    }
    path
}

/// Return the required string `key` in a Cargo `record`.
///
/// A complete artifact identifies its source before the job can pass. See
/// [`matrix::tests::receipts::diagnostics`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/receipts.rs).
///
/// # Errors
/// Reject missing or mistyped strings.
fn field<'row>(
    record: &'row Value,
    key: &str,
) -> Result<&'row str, String> {
    record
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing Cargo {key}"))
}

/// Extract a high-severity diagnostic from `record`, preserving only primary locations.
///
/// Return the diagnostic object, or `None` for lower-severity messages.
///
/// The primary source span and lint code survive diagnostic normalization. See
/// [`matrix::tests::receipts::diagnostics`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/receipts.rs).
///
/// # Errors
/// Reject missing compiler levels or message objects.
fn diagnostic(record: &Value) -> Result<Option<Value>, String> {
    let message = record.get("message").ok_or("missing compiler message")?;
    let level = field(message, "level")?;
    if !matches!(
        level,
        "warning" | "error" | "failure-note" | "error: internal compiler error"
    ) {
        return Ok(None);
    }
    let spans: Vec<_> = message
        .get("spans")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|span| span.get("is_primary").and_then(Value::as_bool) == Some(true))
        .map(|span| {
            json!({
                "file_name": span.get("file_name"),
                "line_start": span.get("line_start"),
                "column_start": span.get("column_start"),
            })
        })
        .collect();

    Ok(Some(
        json!({"level":level,"message":message.get("message"),"lint":message.pointer("/code/code"),"spans":spans,"package":record.get("package_id")}),
    ))
}

/// Record the Cargo artifact `record` for `job` under `root` into `evidence` and
/// `observations`. Only actual HTML indexes satisfy documentation jobs.
///
/// Return success for out-of-scope records too. Inspect recorded failures separately.
///
/// An emitted custom build script must match its generated output. See
/// [`matrix::tests::receipts::generated_bindings`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/receipts.rs).
///
/// # Errors
/// Reject malformed target and executable records.
fn artifact(
    root: &Path,
    job: &Job,
    record: &Value,
    evidence: &mut Evidence,
    observations: &mut Artifacts,
) -> Result<(), String> {
    let target = record.get("target").ok_or("invalid Cargo artifact")?;
    let path = Path::new(field(target, "src_path")?);
    let Ok(relative) = plain(path).strip_prefix(plain(root)) else {
        return Ok(());
    };
    let source = relative.to_str().ok_or("non-UTF-8 source name")?.replace('\\', "/");
    if target.get("kind") == Some(&json!(["custom-build"])) && !source.starts_with("firmware/vendor/") {
        let _prior = observations
            .scripts
            .insert(field(record, "package_id")?.into(), source.clone());
    }
    if !job.expected.contains(&source) {
        return Ok(());
    }
    if job.action.starts_with("doc-")
        && !record.get("filenames").and_then(Value::as_array).is_some_and(|paths| {
            paths.iter().filter_map(Value::as_str).any(|name| {
                let file = Path::new(name);
                file.file_name().is_some_and(|leaf| leaf == "index.html") && file.is_file()
            })
        })
    {
        return Ok(());
    }
    let _observed = evidence.targets.insert(source.clone());
    if let Some(executable) = record.get("executable").and_then(Value::as_str) {
        let _binary = evidence
            .binaries
            .insert(field(target, "name")?.into(), PathBuf::from(executable));
        if job.action == "test" {
            let profile = record
                .get("profile")
                .and_then(Value::as_object)
                .ok_or("invalid Cargo profile")?;
            if profile.get("test").and_then(Value::as_bool) == Some(true)
                && observations
                    .programs
                    .insert(source.clone(), PathBuf::from(executable))
                    .is_some()
            {
                evidence
                    .problems
                    .push(format!("duplicate test executable for {source}"));
            }
        }
    }
    Ok(())
}

/// Inspect `output` before Cargo's build completion for `job` under `root`, recording
/// `evidence` and returning launched test program candidates by source.
///
/// A compiler warning still fails a job with a successful Cargo exit. See
/// [`matrix::tests::receipts::diagnostics`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/receipts.rs).
///
/// # Errors
/// Reject malformed structured Cargo messages. Missing evidence is recorded as problems.
fn cargo(
    root: &Path,
    job: &Job,
    output: &str,
    evidence: &mut Evidence,
) -> Result<BTreeMap<String, PathBuf>, String> {
    let mut observations = Artifacts::default();
    let mut finished = false;
    for line in output.lines().filter(|line| line.starts_with('{')) {
        let record = evidence::parse(line.as_bytes(), "Cargo JSON")?;
        match field(&record, "reason")? {
            "build-finished" => {
                finished = record.get("success").and_then(Value::as_bool) == Some(true);
                break;
            }
            "build-script-executed" => {
                let _directory = observations.outputs.insert(
                    field(&record, "package_id")?.into(),
                    PathBuf::from(field(&record, "out_dir")?),
                );
            }
            "compiler-message" => evidence.diagnostics.extend(diagnostic(&record)?),
            "compiler-artifact" => artifact(root, job, &record, evidence, &mut observations)?,
            _ => {}
        }
    }
    if !finished {
        evidence
            .problems
            .push("missing successful Cargo build-finished message".into());
    }
    for path in &job.expected {
        if !evidence.targets.contains(path) {
            evidence.problems.push(format!("missing compiler artifact for {path}"));
        }
    }
    if job.cwd == "firmware" {
        for (required, _) in GENERATORS {
            if (job.package == PROBE || required == "firmware/pico2/build.rs")
                && !observations.scripts.values().any(|label| label == required)
            {
                evidence.problems.push(format!("missing build script {required}"));
            }
        }
    }
    for (id, source) in observations.scripts {
        if let Some(path) = observations.outputs.remove(&id) {
            let _output = evidence.generators.insert(source, path);
        } else {
            evidence.problems.push(format!("missing build output for {source}"));
        }
    }
    Ok(observations.programs)
}

/// Return the file basename of the selected `path` when available as UTF-8.
///
/// The reviewed native suite must match the launched executable by basename. See
/// [`matrix::tests::receipts::native_minima`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/receipts.rs).
fn leaf(path: &Path) -> Option<&str> { path.file_name()?.to_str() }

/// Compare actual `runs` and `results` in launch order with the `programs` expected by
/// Windows root `job`. Return every missing, ambiguous or undercounted test program.
///
/// Missing or undersized native test suites invalidate the receipt. See
/// [`matrix::tests::receipts::native_minima`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/receipts.rs).
pub(super) fn suites(
    job: &Job,
    programs: &BTreeMap<String, PathBuf>,
    runs: &[String],
    results: &[Counts],
) -> Vec<String> {
    if job.cwd != "." || job.target != "x86_64-pc-windows-msvc" {
        return Vec::new();
    }
    let launched: BTreeMap<_, _> = runs.iter().map(String::as_str).zip(results).collect();
    if launched.len() != runs.len() || runs.len() != results.len() {
        return vec!["ambiguous test execution order".into()];
    }
    let mut problems = Vec::new();
    for &(package, expected) in ROOT_SUITES {
        if job.package != "workspace" && job.package != package {
            continue;
        }
        let inventory = if package == "dashboard-config" && job.package == package && job.variant == "default" {
            WITHOUT_JSON
        } else {
            expected
        };
        for &(name, minimum) in inventory {
            let folder = if matches!(name, "lib" | "main") { "src" } else { "tests" };
            let source = format!("crates/{package}/{folder}/{name}.rs");
            let run = programs
                .get(&source)
                .and_then(|path| leaf(path))
                .and_then(|program| launched.get(program));
            match run {
                None => problems.push(format!("missing reviewed suite {source}")),
                Some(count) if count.passed < minimum => {
                    problems.push(format!("{source}: fewer than {minimum} tests passed"));
                }
                Some(_verified) => {}
            }
        }
    }
    problems
}

/// Parse `stdout` and `stderr` for `job`, reconciling all native `programs` with
/// completed suites, named tests and smoke evidence in `evidence`.
///
/// Return success after parsing. Inspect recorded violations before accepting the job.
///
/// A missing executable launch fails even when another test passes. See
/// [`matrix::tests::receipts::harness_observations`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/receipts.rs).
///
/// # Errors
/// Reject malformed counts, overflow and invalid internal regular expressions.
fn tests(
    job: &Job,
    programs: &BTreeMap<String, PathBuf>,
    stdout: &str,
    stderr: &str,
    evidence: &mut Evidence,
) -> Result<(), String> {
    let compile = |source: &str| Regex::new(source).map_err(|error| error.to_string());
    let pattern = compile(
        r"(?m)^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out",
    )?;
    let mut passed = 0_u64;
    for row in pattern.captures_iter(stdout) {
        let count = |index| {
            row.get(index)
                .ok_or("missing test count")?
                .as_str()
                .parse::<u64>()
                .map_err(|error| error.to_string())
        };
        let result = Counts {
            passed: count(2)?,
            failed: count(3)?,
            ignored: count(4)?,
            measured: count(5)?,
            filtered: count(6)?,
        };
        passed = passed.checked_add(result.passed).ok_or("test count overflow")?;
        evidence.tests.push(result);
        if row.get(1).is_none_or(|status| status.as_str() != "ok")
            || [result.failed, result.ignored, result.measured, result.filtered]
                .iter()
                .any(|&value| value != 0)
        {
            evidence
                .problems
                .push(format!("incomplete test suite {}", evidence.tests.len()));
        }
    }
    if passed == 0 {
        evidence
            .problems
            .push(format!("no passing tests reported by {}", job.action));
    }
    if job.action == "test" {
        let runs: Vec<_> = compile(r"(?m)^\s*Running .*?\((.+)\)\r?$")?
            .captures_iter(stderr)
            .filter_map(|row| leaf(Path::new(row.get(1)?.as_str())).map(String::from))
            .collect();
        let sources: BTreeSet<_> = job.expected.iter().map(String::as_str).collect();
        for path in &sources {
            let executable = programs.get(*path).and_then(|program| leaf(program));
            if executable.is_none_or(|name| runs.iter().filter(|item| item.as_str() == name).count() != 1) {
                evidence
                    .problems
                    .push(format!("missing unique test invocation for {path}"));
            }
        }
        let benches = CRITERION.iter().filter(|name| sources.contains(**name)).count();
        if evidence.tests.len() != sources.len().checked_sub(benches).ok_or("invalid benchmark count")? {
            evidence
                .problems
                .push("test suite count does not match Cargo selection".into());
        }
        evidence.problems.extend(suites(job, programs, &runs, &evidence.tests));
        let named = compile(r"(?m)^test .+ \.\.\. ok\r?$")?.find_iter(stdout).count();
        if u64::try_from(named) != Ok(passed) {
            evidence.problems.push("named tests do not match suite totals".into());
        }
        if benches > 0
            && compile(r"(?m)^Testing [^\r\n]+\r?\nSuccess\r?$")?
                .find_iter(stdout)
                .count()
                < benches
        {
            evidence.problems.push("missing Criterion smoke results".into());
        }
    }
    Ok(())
}

/// Reconcile an executed `job` and its bounded `result` against repository `root`.
///
/// An independent linker warning fails an otherwise clean compile. See
/// [`matrix::tests::receipts::diagnostics`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/receipts.rs).
///
/// # Errors
/// Return malformed evidence errors. Successful decoding can still return explicit failures.
pub(super) fn evaluate(
    root: &Path,
    job: &Job,
    result: &Capture,
) -> Result<Evidence, String> {
    let stdout = String::from_utf8_lossy(&result.stdout);
    let stderr = String::from_utf8_lossy(&result.stderr);
    let mut evidence = Evidence::default();
    if result.code != Some(0_i32) {
        evidence.problems.push(result.error.clone().unwrap_or_else(|| {
            result
                .code
                .map_or_else(|| "missing exit code".to_owned(), |code| format!("exit {code}"))
        }));
    }
    for line in stderr.lines().chain(stdout.lines()) {
        if warning(line)? {
            evidence.diagnostics.push(json!({"message":line,"tool":"process"}));
        }
    }
    let programs = if job.argv.first().is_some_and(|item| item == "cargo") && job.action != "fmt" {
        cargo(root, job, &stdout, &mut evidence)?
    } else {
        BTreeMap::new()
    };
    if !evidence.diagnostics.is_empty() {
        evidence
            .problems
            .push(format!("{} warning/error diagnostics", evidence.diagnostics.len()));
    }
    if matches!(job.action.as_str(), "test" | "doctest") {
        tests(job, &programs, &stdout, &stderr, &mut evidence)?;
    }
    Ok(evidence)
}

/// Audit all generated Rust in `evidence` against the fresh `target_dir`.
/// Return content digests by script and path. Suppression findings remain explicit problems.
///
/// Files outside the fresh pool or with malformed source must fail inspection. See
/// [`matrix::tests::receipts::generated_bindings`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/receipts.rs).
///
/// # Errors
/// Reject path escapes, links, oversized or non-UTF-8 sources and failed source inspection.
pub(super) fn generated(
    evidence: &mut Evidence,
    target_dir: &Path,
) -> Result<BTreeMap<String, String>, String> {
    let mut digests = BTreeMap::new();
    let failure = |error: IoError| format!("generated source: {error}");
    for (source, directory) in &evidence.generators {
        let folder = directory.canonicalize().map_err(failure)?;
        if !folder.starts_with(target_dir.canonicalize().map_err(failure)?) || !folder.is_dir() {
            return Err(format!("{source} emitted outside this Cargo target directory"));
        }
        let mut pending = vec![folder.clone()];
        while let Some(path) = pending.pop() {
            for item in fs::read_dir(path).map_err(failure)? {
                let entry = item.map_err(failure)?;
                let kind = entry.file_type().map_err(failure)?;
                let file = entry.path();
                if kind.is_symlink() || !file.canonicalize().map_err(failure)?.starts_with(&folder) {
                    return Err("generated source escaped its output directory".into());
                }
                if kind.is_dir() {
                    pending.push(file);
                    continue;
                }
                if file.extension().is_none_or(|suffix| suffix != "rs") {
                    continue;
                }
                let raw = files::read(&file, suppressions::SOURCE_LIMIT, "generated source")?;
                let relative = file.strip_prefix(&folder).map_err(|error| error.to_string())?;
                let name = format!(
                    "{source}/{}",
                    relative.to_str().ok_or("invalid generated path")?.replace('\\', "/")
                );
                let _hash = digests.insert(name.clone(), sha(&raw));
                for issue in suppressions::inspect(&file, str::from_utf8(&raw).map_err(|error| error.to_string())?)? {
                    evidence
                        .problems
                        .push(format!("{name}:{}: {}", issue.line, issue.message));
                }
            }
        }
        for (script, filename) in GENERATORS {
            if source == script && !digests.contains_key(&format!("{source}/{filename}")) {
                evidence.problems.push(format!("missing generated Rust {filename}"));
            }
        }
    }
    Ok(digests)
}
