//! Execute only generated jobs and bind each result to its own working directory,
//! isolated target pool, input bytes, compiler diagnostics and preceding test receipts.
use alloc::collections::{BTreeMap, BTreeSet};
use core::sync::atomic::Ordering;
use std::env;
use std::fs::{self, File};
use std::io::{BufWriter, Error as IoError, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use dashboard_runner::cancellation;
use flate2::Compression;
use flate2::write::GzEncoder;
use serde_json::{Value, json};
use tempfile::Builder;

use super::evaluate::{Evidence, evaluate, generated, plain};
use super::externs::{PIN, records};
use super::plan::strings;
use super::{
    ARM,
    Capture,
    Job,
    OUTPUT_LIMIT,
    PICO,
    WASM,
    coverage,
    documentation_externs,
    execute,
    json_line,
    require_completion,
    save_log,
    warning,
};
use crate::image::{self, Elf};
use crate::source_context::{PATHS, SourceContext};
use crate::{event, evidence, files, practical, probe, sha};

/// Required compiled dashboard configuration, captured before and compared after linking.
const CONFIG: &str = "configs/default.eav";

/// Audit a standalone Cargo `output` from the exact `command`, validating `package`,
/// `target`, selected `source` and generated files under `target_dir` for `root`.
///
/// An incomplete metadata check cannot establish a documented source artifact. See
/// [`matrix::tests::receipts::example_controls`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/receipts.rs).
///
/// # Errors
/// Return malformed completion, artifact mismatches, diagnostics and generated-source problems.
pub(crate) fn audit_check_output(
    root: &Path,
    output: &str,
    target_dir: &Path,
    command: &[String],
    package: &str,
    target: &str,
    source: &Path,
) -> Result<(), String> {
    require_completion(&records(output)?)?;
    if command.first().is_none_or(|action| action != "check") {
        return Err("expected metadata check".into());
    }
    let profile = if command.iter().any(|token| token == "--release") {
        "release"
    } else {
        "dev"
    };
    let mut job = Job::new(".", package, target, "selector", profile, "check-extern");
    job.argv.push("cargo".into());
    job.argv.extend_from_slice(command);
    if let Ok(path) = plain(source).strip_prefix(plain(root)) {
        job.expected
            .push(path.to_str().ok_or("invalid example source")?.replace('\\', "/"));
    }
    let result = Capture {
        code: Some(0_i32),
        stdout: output.as_bytes().to_vec(),
        stderr: Vec::new(),
        error: None,
    };
    let mut evidence = evaluate(root, &job, &result)?;
    let _digests = generated(&mut evidence, target_dir)?;
    if !evidence.problems.is_empty() {
        return Err(format!(
            "invalid example metadata check: {}",
            evidence.problems.join(", ")
        ));
    }
    Ok(())
}

/// Recompute the exact successful example report identity at `path` for `job`.
/// The CLI arguments, compiler, edition and all reported execution modes must agree.
///
/// Return the SHA-256 digest of the original report bytes.
///
/// A different selector invalidates the supplied example report. See
/// [`matrix::tests::receipts::example_controls`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/receipts.rs).
///
/// # Errors
/// Reject stale, incomplete, unverified, oversized and mismatched reports.
pub(crate) fn example_receipt(
    job: &Job,
    path: &Path,
) -> Result<String, String> {
    let bytes = files::read(path, OUTPUT_LIMIT, "example receipt")?;
    let report = evidence::parse(&bytes, "example receipt")?;
    if report.get("pin").and_then(Value::as_str) != Some(PIN)
        || !report
            .get("errors")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
        || report
            .get("commands")
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty)
    {
        return Err("unverified examples".into());
    }
    if job.action == "markdown" {
        if !report.get("markdown").is_some_and(Value::is_array) {
            return Err("missing Markdown inventory".into());
        }
    } else {
        let mut expected = vec!["--locked".to_owned()];
        expected.extend_from_slice(job.argv.get(2..6).ok_or("missing example selector")?);
        expected.push("--message-format=json-render-diagnostics".into());
        if job.profile == "release" {
            expected.push("--release".into());
        }
        expected.extend(
            job.argv
                .iter()
                .skip(6)
                .filter(|token| token.as_str() != "--release")
                .cloned(),
        );
        if report.get("configuration") != Some(&json!(expected))
            || report.get("edition").and_then(Value::as_str) != Some("2024")
        {
            return Err("example configuration mismatch".into());
        }
        if coverage(&report)?.is_empty() {
            return Err("no verified example contracts".into());
        }
    }
    Ok(sha(&bytes))
}

/// Snapshot both boot modules and the default EAV under `root` in their original byte order.
///
/// Return the bytes indexed by their input paths.
///
/// An incomplete source tree cannot seed an image receipt. See
/// [`matrix::run::tests::image_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/run/tests.rs).
///
/// # Errors
/// Reject missing, unreadable and oversized sources.
fn inputs(root: &Path) -> Result<BTreeMap<String, Vec<u8>>, String> {
    PATHS
        .into_iter()
        .chain([CONFIG])
        .map(|name| {
            Ok((
                name.to_owned(),
                files::read(&root.join(name), 64 * 1024, "matrix image input")?,
            ))
        })
        .collect()
}

/// Return software evidence for `image` inside the fresh `target` pool, requiring
/// unchanged `before` sources in `root` and preserving job `index` under `out`.
///
/// An escaped executable and a truncated in-pool ELF are rejected separately. See
/// [`matrix::run::tests::image_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/run/tests.rs).
///
/// # Errors
/// Reject missing executables, path escapes, stale inputs, invalid layout or failed
/// release admission for the selected `job`. Never execute a target binary.
fn inspect(
    root: &Path,
    job: &Job,
    image: &Path,
    target: &Path,
    before: &BTreeMap<String, Vec<u8>>,
    out: &Path,
    index: usize,
) -> Result<Value, String> {
    let file = image.canonicalize().map_err(|error| error.to_string())?;
    if !file.starts_with(target.canonicalize().map_err(|error| error.to_string())?) {
        return Err("executable outside fresh Cargo output".into());
    }
    let elf = Elf::read(&file)?;
    let (map, program) = image::inspect_program(&elf)?;
    let (usage, headroom) = image::geometry(&elf)?;
    let flash = map.payload_ranges.iter().try_fold(0_u32, |total, range| {
        range
            .1
            .checked_sub(range.0)
            .and_then(|bytes| total.checked_add(bytes))
            .ok_or("physical byte count overflow")
    })?;
    let mut receipt = json!({"elf_bytes":elf.data.len(),"flash_bytes":flash,"static_ram_bytes":usage,"headroom":headroom,
        "program":program,"hardware_qualified":false,"profile":job.profile});
    let fields = receipt.as_object_mut().ok_or("missing image fields")?;
    if job.package == PICO {
        if *before != inputs(root)? {
            return Err("firmware inputs changed during link".into());
        }
        let config = before.get(CONFIG).ok_or("missing frozen EAV")?;
        let _configuration = fields.insert(
            "configuration".into(),
            json!(image::linked_configuration(&elf, config)?),
        );
        if job.profile == "release" {
            let context = SourceContext::capture(&elf, &format!("matrix-{index}"), json_line(job)?.as_bytes(), before)?;
            files::create(&out.join(format!("source-{index}.json")), &context.bytes()?)?;
            let _admission = fields.insert(
                "admission".into(),
                practical::check(&elf, &context, Some(config))?.memory,
            );
        }
    } else {
        let name = job
            .images
            .first()
            .filter(|_| job.images.len() == 1)
            .ok_or("missing unique utility discriminator")?;
        let _tool = fields.insert("tool".into(), json!(probe::layout::tool(&elf, Some(name))?));
        let _capture = fields.insert("reservation".into(), probe::layout::reservation(&elf, &map)?);
        if job.profile == "release" {
            let _admission = fields.insert("admission".into(), probe::inspect(&elf, (Some(name), None))?.1);
        }
    }
    Ok(receipt)
}

/// Evidence carried forward only after successful native tests or all-target checks.
#[derive(Default)]
struct Receipts {
    /// Native test stdout by exact configuration.
    tests: BTreeMap<String, PathBuf>,
    /// Configurations that passed all-target checks.
    checks: BTreeSet<String>,
    /// Native stdout available for an identical cross-target package, variant and profile.
    native: BTreeMap<[String; 3], PathBuf>,
}

/// Target and output locations for an actual generated job.
struct JobRun<'run> {
    /// Repository root.
    root: &'run Path,
    /// Planned immutable command.
    job: &'run Job,
    /// One-based row in the selected execution.
    index: usize,
    /// Sanitized child variables plus job and directory bindings.
    env: BTreeMap<String, String>,
    /// Fresh target subdirectory for this action.
    target: &'run Path,
    /// Evidence directory for this execution.
    out: &'run Path,
}

/// Append `evidence` diagnostics for row `index` to `writer`, identifying subsidiary
/// selector checks with `prerequisite`.
///
/// An invalid compiler query retains its diagnostic count in the failed row. See
/// [`matrix::run::tests::observed_statuses`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/run/tests.rs).
///
/// # Errors
/// Return malformed diagnostic or output failures.
fn diagnostics(
    writer: &mut dyn Write,
    evidence: &Evidence,
    index: usize,
    prerequisite: bool,
) -> Result<(), String> {
    for item in &evidence.diagnostics {
        let mut entry = item.clone();
        let fields = entry.as_object_mut().ok_or("malformed compiler diagnostic")?;
        let _index = fields.insert("index".into(), index.into());
        if prerequisite {
            let _step = fields.insert("step".into(), "check-extern".into());
        }
        writer
            .write_all(json_line(&entry)?.as_bytes())
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

impl JobRun<'_> {
    /// Execute the exact rustdoc graph and metadata prerequisites, appending observations
    /// to `commands` and per-step diagnostics to `writer`. Return supplemental flags.
    ///
    /// An ambiguous documentation source prevents any prerequisite command. See
    /// [`matrix::run::tests::prerequisite_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/run/tests.rs).
    ///
    /// # Errors
    /// Return missing selector, mismatched command, compiler failure or incomplete evidence.
    /// Persist the attempted prerequisite list even if a dependency lookup fails.
    fn requirements(
        &self,
        commands: &mut Vec<Value>,
        writer: &mut dyn Write,
    ) -> Result<Vec<String>, String> {
        let job = self.job;
        let source = job
            .expected
            .first()
            .filter(|_| job.expected.len() == 1)
            .ok_or("missing unique documented source")?;
        let end = job
            .argv
            .iter()
            .position(|arg| arg == "--")
            .ok_or("missing rustdoc argument boundary")?;
        let common = job.argv.get(3..end).ok_or("missing documentation flags")?;
        let run = |args: &[String]| -> Result<String, String> {
            let mut command = job.argv.get(..2).ok_or("missing Cargo toolchain selector")?.to_vec();
            command.extend_from_slice(args);
            let result = execute(self.root, &command, &job.cwd, &self.env);
            commands.push(json!({"argv":command,"exit":result.code,"error":result.error,
                "stdout":save_log(self.out,&result.stdout)?,"stderr":save_log(self.out,&result.stderr)?}));
            let failed = if args.iter().any(|arg| arg == "--unit-graph") {
                warning(&String::from_utf8_lossy(&result.stderr))?
            } else {
                let mut selector = job.clone();
                "check-extern".clone_into(&mut selector.action);
                selector.argv = command;
                let mut evidence = evaluate(self.root, &selector, &result)?;
                diagnostics(writer, &evidence, self.index, true)?;
                let generated = generated(&mut evidence, self.target)?;
                let record = commands
                    .last_mut()
                    .and_then(Value::as_object_mut)
                    .ok_or("missing prerequisite row")?;
                let _files = record.insert("generated".into(), json!(generated));
                !evidence.problems.is_empty()
            };
            if failed || result.code != Some(0_i32) {
                return Err("failed documentation prerequisite".into());
            }
            String::from_utf8(result.stdout).map_err(|error| error.to_string())
        };
        let resolved = documentation_externs(
            run,
            common,
            &self.root.join(&job.extern_manifest),
            &self.root.join(source),
            &job.target,
            self.target,
        );
        files::create(
            &self.out.join(format!("extern-{}.json", self.index)),
            json_line(commands)?.as_bytes(),
        )?;
        resolved
    }

    /// Evaluate `result`, attach evidence to `record` and publish diagnostics to `writer`.
    /// An actual `report` or linked binary must be revalidated before the row can pass.
    /// `before` binds source snapshots and `native` identifies borrowed host test evidence.
    ///
    /// Compiler failure yields diagnostics even though the suite cannot pass. See
    /// [`matrix::run::tests::observed_statuses`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/run/tests.rs).
    ///
    /// # Errors
    /// Return invalid evidence, receipt or output errors. Partial observations stay in the row.
    fn evaluate(
        &self,
        result: &Capture,
        record: &mut Value,
        writer: &mut dyn Write,
        report: Option<&Path>,
        before: &BTreeMap<String, Vec<u8>>,
        native: bool,
    ) -> Result<Vec<String>, String> {
        let mut evidence = evaluate(self.root, self.job, result)?;
        diagnostics(writer, &evidence, self.index, false)?;
        let digests = generated(&mut evidence, self.target)?;
        let fields = record.as_object_mut().ok_or("invalid result row")?;
        let _tests = fields.insert("tests".into(), json!(evidence.tests));
        let _compiled = fields.insert("compiled".into(), json!(evidence.targets));
        let _count = fields.insert("diagnostics".into(), evidence.diagnostics.len().into());
        let _sources = fields.insert("generated".into(), json!(digests));
        if result.code == Some(0_i32) {
            if let Some(path) = report {
                let _digest = fields.insert("example_sha256".into(), example_receipt(self.job, path)?.into());
                let _native = fields.insert("host_scenarios_for_cross_build".into(), native.into());
            }
            for name in &self.job.images {
                let binary = evidence.binaries.get(name).ok_or("missing firmware executable")?;
                let admission = inspect(self.root, self.job, binary, self.target, before, self.out, self.index)?;
                let _image = fields.insert("image".into(), admission);
            }
        }
        Ok(evidence.problems)
    }

    /// Run one trusted command after resolving metadata and native `receipts`.
    /// Record every diagnostic in `writer` and return a row with an independent status.
    ///
    /// No extern command can run before successful all-target evidence is available. See
    /// [`matrix::run::tests::prerequisite_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/run/tests.rs).
    ///
    /// # Errors
    /// Return setup, receipt or storage failures. Nonzero compiler exits are failed rows.
    fn perform(
        &self,
        writer: &mut dyn Write,
        receipts: &mut Receipts,
    ) -> Result<Value, String> {
        let job = self.job;
        let key = job.configuration();
        let native_key = [job.package.clone(), job.variant.clone(), job.profile.clone()];
        let mut argv = job.argv.clone();
        let mut prerequisites = Vec::new();
        if !job.extern_manifest.is_empty() {
            if !receipts.checks.contains(key) {
                return Err("missing successful all-target receipt".into());
            }
            argv.extend(self.requirements(&mut prerequisites, writer)?);
        }
        let mut report = None;
        let mut native = false;
        if argv.first().is_some_and(|program| program == "dashboard-tools") {
            let executable = env::current_exe().map_err(|error| error.to_string())?;
            *argv.first_mut().ok_or("missing example program")? = path_text(&executable)?;
            let path = if job.action == "markdown" {
                argv.extend(["--reports-dir".into(), path_text(&self.out.join("examples"))?]);
                self.out.join("markdown.json")
            } else {
                let mut tests = receipts.tests.get(key);
                if tests.is_none() && matches!(job.target.as_str(), ARM | WASM) {
                    tests = receipts.native.get(&native_key);
                    native = tests.is_some();
                }
                if let Some(file) = tests {
                    argv.extend(["--test-results".into(), path_text(file)?]);
                }
                self.out.join("examples").join(format!("{}.json", self.index))
            };
            if path.try_exists().map_err(|error| error.to_string())? || path.is_symlink() {
                return Err("stale example receipt".into());
            }
            argv.extend(["--report".into(), path_text(&path)?]);
            report = Some(path);
        }
        let before = if job.package == PICO && !job.images.is_empty() {
            inputs(self.root)?
        } else {
            BTreeMap::new()
        };
        let started = Instant::now();
        let result = execute(self.root, &argv, &job.cwd, &self.env);
        let stdout = save_log(self.out, &result.stdout)?;
        let mut record = json!({"label":job.label,"index":self.index,"exit":result.code,"stdout":stdout,
            "stderr":save_log(self.out,&result.stderr)?,"seconds":started.elapsed().as_secs_f64(),"argv":argv,"target_dir":self.target});
        if !job.extern_manifest.is_empty() {
            let _prerequisites = record
                .as_object_mut()
                .ok_or("invalid row")?
                .insert("documentation_inputs".into(), json!(prerequisites));
        }
        let problems = match self.evaluate(&result, &mut record, writer, report.as_deref(), &before, native) {
            Ok(issues) => issues,
            Err(error) => vec![format!("invalid or missing evidence: {error}")],
        };
        let status = if result.code.is_none() {
            "blocked"
        } else if problems.is_empty() {
            "passed"
        } else {
            "failed"
        };
        if status == "passed" {
            if job.action == "check-all" {
                let _seen = receipts.checks.insert(key.to_owned());
            }
            if job.action == "test" {
                let _exact = receipts.tests.insert(key.to_owned(), self.out.join(&stdout));
                let _matching = receipts.native.insert(native_key, self.out.join(stdout));
            }
        }
        let fields = record.as_object_mut().ok_or("invalid execution row")?;
        let _issues = fields.insert("problems".into(), json!(problems));
        let _state = fields.insert("status".into(), status.into());
        Ok(record)
    }
}

/// Convert a command or evidence `path` to a lossless string.
///
/// Return an owned copy of the exact UTF-8 spelling.
///
/// A real compiler query receives a fresh target path for this run. See
/// [`matrix::run::tests::observed_statuses`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/run/tests.rs).
///
/// # Errors
/// Reject non-UTF-8 paths rather than changing the effective command.
fn path_text(path: &Path) -> Result<String, String> {
    path.to_str()
        .map(String::from)
        .ok_or_else(|| "non-UTF-8 matrix path".into())
}

/// Prepare a job-specific child `env` from `job` and the selected fresh `target` directory.
///
/// Return the new environment without changing the parent process.
///
/// Each command uses the selected build pool and sanitized child environment. See
/// [`matrix::run::tests::observed_statuses`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/run/tests.rs).
///
/// # Errors
/// Reject an invalid target path.
fn child(
    env: &BTreeMap<String, String>,
    job: &Job,
    target: &Path,
) -> Result<BTreeMap<String, String>, String> {
    let mut result = env.clone();
    result.extend(job.env.clone());
    let _path = result.insert("CARGO_TARGET_DIR".into(), path_text(target)?);
    Ok(result)
}

/// Execute the final Markdown `job` under `root` using revalidated reports under
/// `out` and sanitized `env`. Preserve the exact diagnostics and result row.
///
/// Return the result row after its evidence file is written.
///
/// An unexpected final command fails before creating a Markdown result. See
/// [`matrix::run::tests::prerequisite_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/run/tests.rs).
///
/// # Errors
/// Reject a different command, execution failure or receipt persistence failure.
pub(crate) fn markdown(
    root: &Path,
    job: &Job,
    out: &Path,
    env: &BTreeMap<String, String>,
) -> Result<Value, String> {
    if job.action != "markdown" || job.argv != strings(&["dashboard-tools", "examples", "--markdown"]) {
        return Err("unexpected final command".into());
    }
    let target = out.join("markdown-target");
    let worker = JobRun {
        root,
        job,
        index: 1,
        env: child(env, job, &target)?,
        target: &target,
        out,
    };
    let mut diagnostics =
        File::create_new(out.join("markdown-diagnostics.jsonl")).map_err(|error| error.to_string())?;
    let row = worker.perform(&mut diagnostics, &mut Receipts::default())?;
    files::create(&out.join("markdown-result.json"), json_line(&row)?.as_bytes())?;
    Ok(row)
}

/// Execute ordered `jobs` under `root` with sanitized `env`. Keep separate fresh targets
/// and retain results in `out`, including `partial` and `mode` scope.
///
/// Success, failure and a blocked launch remain distinct in the persisted summary. See
/// [`matrix::run::tests::observed_statuses`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/run/tests.rs).
///
/// # Errors
/// Return evidence failures, cancellation, blocked or failed jobs. The summary distinguishes all outcomes.
pub(crate) fn verify(
    root: &Path,
    out: &Path,
    env: &BTreeMap<String, String>,
    jobs: &[Job],
    partial: bool,
    mode: &str,
) -> Result<(), String> {
    let failure = |error: IoError| format!("matrix output: {error}");
    let target = root.join("target");
    fs::create_dir_all(&target).map_err(failure)?;
    let directory = Builder::new()
        .prefix("matrix-")
        .tempdir_in(&target)
        .map_err(failure)?
        .keep();
    if out.join("examples").try_exists().map_err(failure)? {
        return Err("existing matrix examples directory".into());
    }
    fs::create_dir_all(out.join("examples")).map_err(failure)?;
    let mut receipts = Receipts::default();
    let mut results = BufWriter::new(File::create_new(out.join("results.jsonl")).map_err(failure)?);
    let diagnostics = File::create_new(out.join("diagnostics.jsonl.gz")).map_err(failure)?;
    let mut writer = GzEncoder::new(BufWriter::new(diagnostics), Compression::default());
    let (mut passed, mut failed, mut blocked) = (0_usize, 0_usize, 0_usize);
    let cancel = cancellation()?;
    for (index, job) in (1_usize..).zip(jobs) {
        if cancel.load(Ordering::Acquire) {
            return Err("matrix execution cancelled".into());
        }
        let pool = directory.join(&job.cwd).join(&job.pool);
        let worker = JobRun {
            root,
            job,
            index,
            env: child(env, job, &pool)?,
            target: &pool,
            out,
        };
        let row = worker.perform(&mut writer, &mut receipts).unwrap_or_else(|error| {
            json!({
                "label":job.label,"index":index,"status":"blocked","exit":null,"problems":[error],
            })
        });
        results
            .write_all(json_line(&row)?.as_bytes())
            .and_then(|()| results.flush())
            .map_err(failure)?;
        let status = row
            .get("status")
            .and_then(Value::as_str)
            .ok_or("missing matrix status")?;
        let counter = match status {
            "passed" => &mut passed,
            "failed" => &mut failed,
            "blocked" => &mut blocked,
            _ => return Err("invalid matrix status".into()),
        };
        *counter = counter.checked_add(1).ok_or("matrix count overflow")?;
        event(
            "matrix",
            "job",
            format_args!("[{index}/{}] {status} {}", jobs.len(), job.label),
        )?;
    }
    writer.finish().and_then(|mut stream| stream.flush()).map_err(failure)?;
    let summary = json!({"mode":mode,"partial":partial,"jobs":jobs.len(),"target_dir":directory,"passed":passed,"failed":failed,"blocked":blocked});
    files::create(&out.join("summary.json"), json_line(&summary)?.as_bytes())?;
    event(
        "matrix",
        "summary",
        format_args!(
            "jobs={} passed={passed} failed={failed} blocked={blocked} partial={partial}",
            jobs.len()
        ),
    )?;
    if passed != jobs.len() || jobs.is_empty() {
        return Err("Rust verification is incomplete".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
