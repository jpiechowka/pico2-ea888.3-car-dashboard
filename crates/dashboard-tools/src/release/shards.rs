//! Partition receipts and self-contained replay. Raw process logs stay with the
//! original runner. Uploaded records carry verified digests and complete examples.
use alloc::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::{env, fs};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::reports::{self, Stage};
use super::rows::{array, command, field, results, shape, text};
use super::{Job, digest, hexadecimal, identity, owner};
use crate::matrix::{ARM, OUTPUT_LIMIT, WASM, json_line};
use crate::{evidence, files, sha};

/// Runner-specific binary identity. A receipt may name a different runner path
/// but must use this same executable throughout all its recorded example invocations.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Producer {
    /// Original absolute path, evidence only. Never executed on a receiving runner.
    pub path: String,
    /// Lowercase executable SHA-256, deliberately independent of the shared workflow identity.
    pub sha256: String,
}
impl Producer {
    /// Read and hash the current package executable for this workflow phase.
    ///
    /// Return its recorded path and SHA-256 digest.
    ///
    /// The producer digest is independently compared with the running executable bytes. See
    /// [`release::tests::trigger_guards`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
    ///
    /// # Errors
    /// Report read failures or a path not representable in a JSON command.
    pub(super) fn current() -> Result<Self, String> {
        let executable = env::current_exe().map_err(|error| error.to_string())?;
        let path = executable.to_str().ok_or("invalid release tool path")?.to_owned();
        let data = files::read(&executable, 256 * 1024 * 1024, "verification executable")?;
        Ok(Self {
            path,
            sha256: sha(&data),
        })
    }

    /// Check the producer path and digest without opening any uploaded path.
    ///
    /// Return success for a structurally valid producer identity.
    ///
    /// A malformed producer digest must fail even with a matching outer checksum. See
    /// [`release::tests::independent_merge`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
    ///
    /// # Errors
    /// Reject invalid paths, a changed executable filename or malformed identity.
    fn validate(&self) -> Result<(), String> {
        let path = Path::new(&self.path);
        let current = env::current_exe().map_err(|error| error.to_string())?;
        if !path.is_absolute() || path.file_name() != current.file_name() || !hexadecimal(&self.sha256, 64) {
            return Err("invalid verification tool identity".into());
        }
        Ok(())
    }
}

/// Validate `rows` against all ordered `jobs`, reconstructing command paths inside
/// `original` for the specified `producer`. Only a preceding validated native test can
/// supply another target's scenario evidence.
///
/// With `stage`, restore original example reports into a local Markdown input directory.
/// Otherwise verify every local log and return the exact packed rows to publish.
///
/// Changed commands or missing rows prevent the complete shard from being accepted. See
/// [`release::tests::local_failures`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Reject changed jobs, counts, command fields, process records, logs or examples.
pub(super) fn validate(
    jobs: &[Job],
    rows: &[Value],
    original: &Path,
    producer: &Producer,
    mut stage: Option<(&Path, &mut Stage)>,
) -> Result<Vec<Value>, String> {
    if !original.is_absolute() || rows.len() != jobs.len() || jobs.is_empty() {
        return Err("invalid shard output path or job count".into());
    }
    producer.validate()?;
    let planned: BTreeSet<_> = jobs.iter().filter(|job| job.action == "test").map(owner).collect();
    let mut tests = BTreeMap::new();
    let mut records = Vec::new();
    let mut seen = BTreeSet::new();
    for (index, (wire, job)) in (1_usize..).zip(rows.iter().zip(jobs)) {
        let example = job.action.starts_with("examples-");
        let hash = digest(job)?;
        let row = if stage.is_some() {
            let keys: &[&str] = if example {
                &["job", "result", "report"]
            } else {
                &["job", "result"]
            };
            if !shape(wire, keys) || text(wire, "job")? != hash {
                return Err("unplanned release row".into());
            }
            field(wire, "result")?
        } else {
            wire
        };
        results(job, row, index)?;
        let key = owner(job);
        let native = tests.get(&key).copied();
        command(job, row, original, index, native, &producer.path)?;
        if stage.is_none() {
            reports::logs(row, original, &mut seen)?;
        }
        if job.action == "test"
            && (matches!(job.target.as_str(), ARM | WASM) || tests.insert(key, text(row, "stdout")?).is_some())
        {
            return Err("ambiguous native test".into());
        }
        if example && planned.contains(&key) && native.is_none() {
            return Err("native test did not precede examples".into());
        }
        if let Some(active) = stage.as_mut() {
            if example {
                active.1.accept(active.0, job, row, text(wire, "report")?)?;
            }
        } else {
            let mut record = json!({"job":hash,"result":row});
            if example {
                let path = original.join("examples").join(format!("{index}.json"));
                let packed = reports::pack(job, &path, row)?;
                let _report = record
                    .as_object_mut()
                    .ok_or("invalid packed record")?
                    .insert("report".into(), packed.into());
            }
            records.push(record);
        }
    }
    Ok(records)
}

/// Publish one fresh receipt beneath `folder` for one-based `index`, ordered `jobs`,
/// `commit` and workflow `run` after validating local `out` and its `producer`.
///
/// Return success once the shard receipt has been written.
///
/// An existing local receipt cannot be overwritten by a second publication. See
/// [`release::tests::complete_replay`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Reject invalid output, oversized receipts and any pre-existing receipt directory.
/// A persistence failure may leave a partial receipt, unusable by the merger.
pub(super) fn publish(
    folder: &Path,
    index: usize,
    jobs: &[Job],
    commit: &str,
    run: &str,
    out: &Path,
    producer: &Producer,
) -> Result<(), String> {
    let raw = files::read(&out.join("results.jsonl"), OUTPUT_LIMIT, "matrix results")?;
    let records = str::from_utf8(&raw)
        .map_err(|error| error.to_string())?
        .lines()
        .map(|line| evidence::parse(line.as_bytes(), "matrix result"))
        .collect::<Result<Vec<_>, _>>()?;
    let rows = validate(jobs, &records, out, producer, None)?;
    let receipt = json!({"run":run,"identity":identity(jobs,commit,index)?,"out":out,"producer":producer,"rows":rows});
    let content = json_line(&json!({"receipt":receipt,"sha256":digest(&receipt)?}))?;
    if content.len() > OUTPUT_LIMIT {
        return Err("release receipt exceeds reader limit".into());
    }
    fs::DirBuilder::new()
        .create(folder)
        .map_err(|error| format!("reserve release receipt directory: {error}"))?;
    files::create(&folder.join(format!("{index}.json")), content.as_bytes())
}

/// Revalidate `receipts` against the locally regenerated `partitions` for `commit` and
/// workflow `run`. Stage only distinct native Markdown examples inside fresh `out`.
///
/// Return success after reconciling every partition and the combined Markdown.
///
/// Extra files, stale invocation IDs and changed test claims are rejected independently. See
/// [`release::tests::independent_merge`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Reject stale workflow identity, duplicate or incomplete evidence, malformed compressed data
/// or any filesystem failure. Incomplete staging cannot pass the final Markdown check.
pub(super) fn merge(
    receipts: &Path,
    partitions: &[Vec<Job>],
    commit: &str,
    run: &str,
    out: &Path,
) -> Result<(), String> {
    if partitions.is_empty() || partitions.iter().any(Vec::is_empty) {
        return Err("missing release partitions".into());
    }
    let names = (1..=partitions.len()).map(|index| format!("{index}.json")).collect();
    reports::inventory(receipts, &names)?;
    let mut stage = Stage::default();
    fs::DirBuilder::new()
        .create(out.join("examples"))
        .map_err(|error| format!("reserve Markdown stage: {error}"))?;
    for (index, jobs) in (1_usize..).zip(partitions) {
        let document = reports::read_json(&receipts.join(format!("{index}.json")))?;
        let receipt = field(&document, "receipt")?;
        let checksum = digest(receipt)?;
        let planned = identity(jobs, commit, index)?;
        if !shape(&document, &["receipt", "sha256"])
            || !shape(receipt, &["run", "identity", "out", "producer", "rows"])
            || text(&document, "sha256")? != checksum
            || text(receipt, "run")? != run
            || text(receipt, "identity")? != planned
        {
            return Err(format!("wrong release receipt {index}"));
        }
        let producer: Producer =
            serde_json::from_value(field(receipt, "producer")?.clone()).map_err(|_shape| "invalid shard producer")?;
        let original = Path::new(text(receipt, "out")?);
        let _verified = validate(
            jobs,
            array(receipt, "rows")?,
            original,
            &producer,
            Some((out, &mut stage)),
        )?;
    }
    if stage.matched.is_empty() {
        return Err("no executed Markdown candidates".into());
    }
    files::create(&out.join("markdown-inputs.json"), json_line(&stage.files)?.as_bytes())
}
