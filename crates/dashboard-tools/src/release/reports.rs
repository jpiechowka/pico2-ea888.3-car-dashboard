//! Exact harness receipts, bounded transport of example bytes and independently
//! verified Markdown inputs. No archive member controls a destination path.
use alloc::collections::{BTreeMap, BTreeSet};
use core::iter::once;
use std::io::{Error as IoError, Read as _, Write as _};
use std::path::Path;
use std::{env, fs};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use flate2::read::MultiGzDecoder;
use flate2::write::ZlibEncoder;
use flate2::{Compression, Decompress, FlushDecompress, Status};
use serde_json::{Value, json};
use tempfile::NamedTempFile;

use super::rows::{array, field, log_name, results, text};
use super::{Job, hexadecimal};
use crate::matrix::run::{example_receipt, markdown as run_markdown};
use crate::matrix::{ARM, OUTPUT_LIMIT, WASM};
use crate::quality_fixtures::examples;
use crate::{evidence, files, sha};

/// Return the exact `path` contents as a unique-key evidence object.
///
/// A changed receipt is read back and checked against the exact plan. See
/// [`release::tests::independent_merge`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Reject non-files, excessive size, invalid JSON and unexpected root types.
pub(super) fn read_json(path: &Path) -> Result<Value, String> {
    let bytes = files::read(path, OUTPUT_LIMIT, "release evidence")?;
    let value = evidence::parse(&bytes, "release evidence")?;
    if !value.is_object() {
        return Err("expected JSON record".into());
    }
    Ok(value)
}

/// Require regular, unlinked `path` contents with no directory indirection outside `folder`.
///
/// An extra report must not displace a required staged file. See
/// [`release::tests::complete_replay`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Return a missing, linked, nonregular or escaped file error.
pub(super) fn regular(
    path: &Path,
    folder: &Path,
) -> Result<(), String> {
    let failure = |error: IoError| format!("resolve release file: {error}");
    if !path.symlink_metadata().map_err(failure)?.is_file()
        || !folder.symlink_metadata().map_err(failure)?.is_dir()
        || path.canonicalize().map_err(failure)?.parent() != Some(folder.canonicalize().map_err(failure)?.as_path())
    {
        return Err("invalid or escaped release file".into());
    }
    Ok(())
}

/// Verify and decompress a bounded log by `name` below the shard `original`.
///
/// A damaged compressed stdout log prevents local publication. See
/// [`release::tests::local_failures`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Return missing, malformed, oversized, changed or escaped log evidence.
fn log(
    original: &Path,
    name: &str,
) -> Result<(), String> {
    if !log_name(name) {
        return Err("invalid log path".into());
    }
    let path = original.join(name);
    regular(&path, &original.join("logs"))?;
    let file = fs::File::open(&path).map_err(|error| error.to_string())?;
    let cap = u64::try_from(OUTPUT_LIMIT)
        .map_err(|error| error.to_string())?
        .checked_add(1)
        .ok_or("log bound")?;
    let mut raw = Vec::new();
    let count = MultiGzDecoder::new(file)
        .take(cap)
        .read_to_end(&mut raw)
        .map_err(|error| error.to_string())?;
    if count > OUTPUT_LIMIT || path.file_stem().and_then(|part| part.to_str()) != Some(sha(&raw).as_str()) {
        return Err("missing or changed matrix output".into());
    }
    Ok(())
}

/// Check all streams from `row` and its prerequisite commands under `original`.
/// `seen` caches only successfully verified stream identities from this shard.
///
/// Return success after checking the referenced logs.
///
/// The shard cannot publish rows referencing a damaged log. See
/// [`release::tests::local_failures`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Propagate invalid stream identities and content mismatches.
pub(super) fn logs(
    row: &Value,
    original: &Path,
    seen: &mut BTreeSet<String>,
) -> Result<(), String> {
    let inputs = if row.get("documentation_inputs").is_some() {
        array(row, "documentation_inputs")?
    } else {
        &[]
    };
    for command in once(row).chain(inputs) {
        for key in ["stdout", "stderr"] {
            let name = text(command, key)?;
            if seen.insert(name.to_owned()) {
                log(original, name)?;
            }
        }
    }
    Ok(())
}

/// Return the verified pinned harness record at `path`.
///
/// A changed compiler identity invalidates the harness even with a recomputed digest. See
/// [`release::tests::snippet_identity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Reject a different compiler commit, missing version query or nonzero status.
fn harness(path: &Path) -> Result<Value, String> {
    let document = read_json(path)?;
    if !text(&document, "rustdoc")?.contains(&format!("commit-hash: {}\n", examples::COMMIT)) {
        return Err("wrong rustdoc commit".into());
    }
    let first = array(&document, "commands")?
        .first()
        .ok_or("empty harness command list")?;
    if field(first, "args")? != &json!(["rustdoc", format!("+{}", examples::PIN), "-Vv"])
        || field(first, "status")?.as_u64() != Some(0)
    {
        return Err("missing version probe".into());
    }
    Ok(document)
}

/// Validate the `job` example report at `path` against `row`, returning only
/// discovered, verified native snippets with source, display and fence identities.
///
/// A cross-target report cannot claim execution as a native test. See
/// [`release::tests::snippet_identity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Reject changed reports, malformed hashes, incorrect discovery mode or cross-target execution.
fn checked(
    job: &Job,
    path: &Path,
    row: &Value,
) -> Result<BTreeSet<[String; 3]>, String> {
    let document = harness(path)?;
    if text(row, "example_sha256")? != example_receipt(job, path)? {
        return Err("changed example evidence".into());
    }
    let native = !matches!(job.target.as_str(), ARM | WASM);
    for case in array(&document, "tests")? {
        if field(case, "discovered")?.as_bool() != Some(native) || (!native && text(case, "result")? == "executed") {
            return Err("wrong test execution mode".into());
        }
        for key in ["compiled_sha256", "displayed_sha256"] {
            if !hexadecimal(text(case, key)?, 64) {
                return Err("malformed example hash".into());
            }
        }
    }
    let matched = examples::verified_snippets(path)?;
    if !native && !matched.is_empty() {
        return Err("non-native execution receipt".into());
    }
    for item in &matched {
        let [compiled, displayed, _] = item.each_ref();
        if !hexadecimal(compiled, 64) || !hexadecimal(displayed, 64) {
            return Err("invalid snippet digest".into());
        }
    }
    Ok(matched)
}

/// Revalidate the `job` report at `path` for `row` and return its exact
/// original bytes as a zlib-compressed Base64 string.
///
/// Packing then restoring the original report preserves its exact bytes. See
/// [`release::tests::compressed_limits`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Return missing, linked, invalid, oversized, unstable or unencodable report errors.
pub(super) fn pack(
    job: &Job,
    path: &Path,
    row: &Value,
) -> Result<String, String> {
    regular(path, path.parent().ok_or("report parent missing")?)?;
    let _matched = checked(job, path, row)?;
    let raw = files::read(path, OUTPUT_LIMIT, "example report")?;
    if text(row, "example_sha256")? != sha(&raw) {
        return Err("report changed while reading".into());
    }
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&raw).map_err(|error| error.to_string())?;
    Ok(STANDARD.encode(encoder.finish().map_err(|error| error.to_string())?))
}

/// Return the single complete zlib stream in Base64 `encoded`, at most `limit` bytes.
///
/// Truncation, trailing bytes and oversized output invalidate a compressed report. See
/// [`release::tests::compressed_limits`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Reject invalid Base64, truncated streams, trailers, concatenation and excessive output.
pub(super) fn restore(
    encoded: &str,
    limit: usize,
) -> Result<Vec<u8>, String> {
    let compressed = STANDARD
        .decode(encoded)
        .map_err(|error| format!("invalid Base64 report: {error}"))?;
    let mut decoder = Decompress::new(true);
    let mut raw = Vec::with_capacity(limit.checked_add(1).ok_or("report size overflow")?);
    let status = decoder
        .decompress_vec(&compressed, &mut raw, FlushDecompress::Finish)
        .map_err(|error| format!("invalid zlib report: {error}"))?;
    if status != Status::StreamEnd || raw.len() > limit || usize::try_from(decoder.total_in()) != Ok(compressed.len()) {
        return Err("invalid compressed example size or trailer".into());
    }
    Ok(raw)
}

/// Distinct verified Markdown evidence staged across all received shards.
#[derive(Default)]
pub(super) struct Stage {
    /// Native snippet identities that already have a saved report.
    pub matched: BTreeSet<[String; 3]>,
    /// Locally assigned report filenames bound to original SHA-256 values.
    pub files: BTreeMap<String, String>,
}

impl Stage {
    /// Restore and verify `encoded` evidence for `job` and `row` in the fresh `out`
    /// directory. Only a report adding a new native snippet becomes a Markdown input.
    ///
    /// Return success after applying the verified report to the aggregate.
    ///
    /// The merge restores the original example bytes before Markdown review. See
    /// [`release::tests::complete_replay`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
    ///
    /// # Errors
    /// Reject malformed records, new file conflicts, changed bytes and failed cleanup.
    pub(super) fn accept(
        &mut self,
        out: &Path,
        job: &Job,
        row: &Value,
        encoded: &str,
    ) -> Result<(), String> {
        let raw = restore(encoded, OUTPUT_LIMIT)?;
        let failure = |error: IoError| format!("stage Markdown report: {error}");
        let mut temporary = NamedTempFile::new_in(out).map_err(failure)?;
        temporary
            .write_all(&raw)
            .and_then(|()| temporary.as_file().sync_all())
            .map_err(failure)?;
        let snippets = checked(job, temporary.path(), row)?;
        if snippets.is_subset(&self.matched) {
            return temporary.close().map_err(failure);
        }
        let filename = format!("{}.json", self.matched.len());
        let target = out.join("examples").join(&filename);
        drop(
            temporary
                .persist_noclobber(&target)
                .map_err(|error| failure(error.error))?,
        );
        let _prior = self.files.insert(filename, text(row, "example_sha256")?.to_owned());
        self.matched.extend(snippets);
        Ok(())
    }
}

/// Compare the complete directory `folder` with expected single-component `names`.
///
/// Return success only for the exact expected inventory.
///
/// Missing or extra staged reports invalidate the exact file set. See
/// [`release::tests::complete_replay`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Reject a linked or missing directory, duplicate expectations and surplus or missing files.
pub(super) fn inventory(
    folder: &Path,
    names: &BTreeSet<String>,
) -> Result<(), String> {
    let failure = |error: IoError| format!("release inventory: {error}");
    if names.is_empty() || !folder.symlink_metadata().map_err(failure)?.is_dir() {
        return Err("missing release inventory directory".into());
    }
    let mut expected = names.clone();
    for item in fs::read_dir(folder).map_err(failure)? {
        let entry = item.map_err(failure)?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_encoding| "invalid release filename")?;
        if !expected.remove(&name) {
            return Err("unexpected release file".into());
        }
        regular(&entry.path(), folder)?;
    }
    if !expected.is_empty() {
        return Err("incomplete release file set".into());
    }
    Ok(())
}

/// Recompute the exact staged Markdown inventory in `out` from `expected` hashes.
///
/// A changed staged example is rejected before Markdown verification. See
/// [`release::tests::complete_replay`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Return an unexpected filename, missing report or changed digest.
pub(super) fn verify_stage(
    out: &Path,
    expected: &BTreeMap<String, String>,
) -> Result<(), String> {
    let folder = out.join("examples");
    inventory(&folder, &expected.keys().cloned().collect())?;
    for (name, digest) in expected {
        if sha(&files::read(&folder.join(name), OUTPUT_LIMIT, "staged example")?) != *digest {
            return Err("changed Markdown example receipt".into());
        }
    }
    Ok(())
}

/// Run the final locally planned Markdown `job` under `root` with `env`.
/// Verify staged evidence under `out` both before and after the harness runs.
///
/// Return success only for an accepted Markdown receipt.
///
/// A changed final selector prevents Markdown execution and leaves no result file. See
/// [`release::tests::trigger_guards`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Reject changed inputs, a failed command, unplanned arguments and invalid reports.
pub(super) fn markdown(
    root: &Path,
    job: &Job,
    out: &Path,
    env: &BTreeMap<String, String>,
) -> Result<(), String> {
    let expected: BTreeMap<String, String> = serde_json::from_value(read_json(&out.join("markdown-inputs.json"))?)
        .map_err(|_invalid| "invalid Markdown evidence map")?;
    verify_stage(out, &expected)?;
    let row = run_markdown(root, job, out, env)?;
    results(job, &row, 1)?;
    verify_stage(out, &expected)?;
    let report = out.join("markdown.json");
    let _document = harness(&report)?;
    let executable = env::current_exe().map_err(|error| error.to_string())?;
    let planned = json!([
        executable,
        "examples",
        "--markdown",
        "--reports-dir",
        out.join("examples"),
        "--report",
        report
    ]);
    if field(&row, "argv")? != &planned
        || text(&row, "example_sha256")? != example_receipt(job, &report)?
        || field(&row, "host_scenarios_for_cross_build")?.as_bool() != Some(false)
    {
        return Err("unverified Markdown harness".into());
    }
    Ok(())
}
