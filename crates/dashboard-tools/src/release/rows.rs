//! Independent verification of each stored result and command against the local plan.
use alloc::collections::BTreeSet;
use std::path::Path;

use serde_json::{Value, json};

use super::{Job, hexadecimal};
use crate::matrix::evaluate::CRITERION;
use crate::matrix::{ARM, PICO, PROBE, WASM};

/// Return a required JSON field `key` inside `record`.
///
/// A nonzero exit invalidates an otherwise passing result. See
/// [`release::tests::local_failures`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Distinguish an absent field from an explicit null value.
pub(super) fn field<'row>(
    record: &'row Value,
    key: &str,
) -> Result<&'row Value, String> {
    record.get(key).ok_or_else(|| format!("missing evidence field {key}"))
}

/// Resolve the non-null string `key` from `record`.
///
/// Return the borrowed text without coercion.
///
/// A selector log must identify a recorded stream inside the log directory. See
/// [`release::tests::selector_commands`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Reject a missing or mistyped field.
pub(super) fn text<'row>(
    record: &'row Value,
    key: &str,
) -> Result<&'row str, String> {
    field(record, key)?
        .as_str()
        .ok_or_else(|| format!("expected evidence string {key}"))
}

/// Resolve the required array `key` from `record`.
///
/// Return the borrowed elements in original order.
///
/// Each documentation selector must carry exactly the planned argument sequence. See
/// [`release::tests::selector_commands`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Reject missing, null and non-array data.
pub(super) fn array<'row>(
    record: &'row Value,
    key: &str,
) -> Result<&'row [Value], String> {
    field(record, key)?
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| format!("expected evidence array {key}"))
}

/// Return whether the `record` object has exactly the named `fields`.
///
/// The received evidence must retain a complete set of job and report fields. See
/// [`release::tests::independent_merge`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
pub(super) fn shape(
    record: &Value,
    fields: &[&str],
) -> bool {
    record
        .as_object()
        .is_some_and(|map| map.len() == fields.len() && fields.iter().all(|key| map.contains_key(*key)))
}

/// Return whether `name` identifies one lowercase SHA-256 gzip stream.
///
/// A path outside the logs directory cannot stand in for compiler diagnostics. See
/// [`release::tests::selector_commands`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
pub(super) fn log_name(name: &str) -> bool {
    name.strip_prefix("logs/")
        .and_then(|leaf| leaf.strip_suffix(".gz"))
        .is_some_and(|digest| hexadecimal(digest, 64))
}

/// Validate test `suites` against the configuration and action of `job`.
///
/// Return success after reconciling executable and test counts.
///
/// An uploaded failed test is rejected even under a freshly computed wrapper digest. See
/// [`release::tests::independent_merge`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Reject missing harnesses, filtered, failed, ignored or measured tests, booleans and overflows.
fn tests(
    job: &Job,
    suites: &[Value],
) -> Result<(), String> {
    let expected = matches!(job.action.as_str(), "test" | "doctest");
    if suites.is_empty() == expected {
        return Err("missing or unexpected test evidence".into());
    }
    let mut total = 0_u64;
    for suite in suites {
        if !shape(suite, &["passed", "failed", "ignored", "measured", "filtered"]) {
            return Err("invalid suite fields".into());
        }
        let passed = field(suite, "passed")?.as_u64().ok_or("invalid passed count")?;
        for key in ["failed", "ignored", "measured", "filtered"] {
            if field(suite, key)?.as_u64() != Some(0) {
                return Err("incomplete test suite".into());
            }
        }
        total = total.checked_add(passed).ok_or("test total overflow")?;
    }
    if expected && total == 0 {
        return Err("empty test evidence".into());
    }
    if job.action == "test" {
        let harnesses = job
            .expected
            .iter()
            .map(String::as_str)
            .filter(|name| !CRITERION.contains(name))
            .collect::<BTreeSet<_>>();
        if suites.len() != harnesses.len() {
            return Err("test target count mismatch".into());
        }
    }
    Ok(())
}

/// Require the linked `image` selected by `job`, keeping the software-only scope explicit.
///
/// Return success when the linked evidence matches the planned image check.
///
/// A changed ELF identity or an unsupported hardware claim invalidates image evidence. See
/// [`release::tests::linked_evidence`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Reject wrong tool identity, missing layout fields, program mismatch or incomplete release admission.
pub(super) fn image(
    job: &Job,
    image: &Value,
) -> Result<(), String> {
    let program = field(image, "program")?;
    let elf = text(program, "elf_sha256")?;
    let release = job.profile == "release";
    if text(image, "profile")? != job.profile
        || field(image, "hardware_qualified")?.as_bool() != Some(false)
        || !hexadecimal(elf, 64)
        || image.get("admission").is_some() != release
    {
        return Err("invalid image receipt".into());
    }
    for key in ["headroom", "static_ram_bytes", "elf_bytes", "flash_bytes"] {
        if field(image, key)?.as_u64().is_none_or(|value| value == 0) {
            return Err(format!("invalid image {key}"));
        }
    }
    let has = |object: &Value, key: &str| {
        object
            .get(key)
            .and_then(Value::as_object)
            .is_some_and(|items| !items.is_empty())
    };
    let (schema, gate, status) = match job.package.as_str() {
        PICO if job.images == ["pico2"] && has(image, "configuration") => {
            (3_u64, "practical_image", "STATIC_IMAGE_CHECKS_PASS")
        }
        PROBE if job.images == [text(image, "tool")?] && has(image, "reservation") => {
            (1, "ble_probe_elf_layout_only", "ELF_LAYOUT_CHECKS_PASS")
        }
        _ => return Err("wrong dashboard or probe image".into()),
    };
    if release {
        let admission = field(image, "admission")?;
        if field(admission, "schema")?.as_u64() != Some(schema)
            || text(admission, "gate")? != gate
            || text(admission, "status")? != status
            || field(admission, "hardware_qualified")?.as_bool() != Some(false)
            || field(admission, "complete_instruction_proof")?.as_bool() != Some(false)
            || field(admission, "headroom")? != field(image, "headroom")?
            || field(admission, "static_ram_bytes")? != field(image, "static_ram_bytes")?
            || text(admission, "elf_sha256")? != elf
            || !has(admission, "stack")
        {
            return Err("mismatched release admission".into());
        }
        if job.package == PROBE
            && (field(admission, "tool")? != field(image, "tool")?
                || field(admission, "capture_reservation")? != field(image, "reservation")?
                || field(admission, "program")? != program)
        {
            return Err("probe evidence mismatch".into());
        }
    }
    Ok(())
}

/// Check `row` as the result of `job` at one-based `index`.
///
/// Return success only for a complete row matching the plan.
///
/// A blocked status or an empty test inventory cannot count as success. See
/// [`release::tests::local_failures`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Reject changed keys, incomplete status or artifact coverage, invalid duration and failed evidence.
pub(super) fn results(
    job: &Job,
    row: &Value,
    index: usize,
) -> Result<(), String> {
    let expected: BTreeSet<_> = job.expected.iter().collect();
    if text(row, "label")? != job.label
        || field(row, "index")? != &Value::from(index)
        || text(row, "status")? != "passed"
        || field(row, "exit")?.as_u64() != Some(0)
        || !array(row, "problems")?.is_empty()
        || field(row, "diagnostics")?.as_u64() != Some(0)
        || field(row, "compiled")? != &json!(expected)
    {
        return Err(format!("failed or mismatched job {}", job.label));
    }
    let mut required = vec![
        "index",
        "label",
        "exit",
        "stdout",
        "stderr",
        "seconds",
        "argv",
        "target_dir",
        "tests",
        "compiled",
        "diagnostics",
        "generated",
        "problems",
        "status",
    ];
    if !job.images.is_empty() {
        required.push("image");
    }
    if !job.extern_manifest.is_empty() {
        required.push("documentation_inputs");
    }
    if job.action.starts_with("examples-") || job.action == "markdown" {
        required.extend(["example_sha256", "host_scenarios_for_cross_build"]);
    }
    if !shape(row, &required) || !Path::new(text(row, "target_dir")?).is_absolute() {
        return Err("malformed result fields".into());
    }
    if field(row, "seconds")?
        .as_f64()
        .is_none_or(|time| !time.is_finite() || time < 0.0_f64)
    {
        return Err("invalid job duration".into());
    }
    for key in ["stdout", "stderr"] {
        if !log_name(text(row, key)?) {
            return Err("invalid log digest".into());
        }
    }
    for (name, value) in field(row, "generated")?
        .as_object()
        .ok_or("invalid generated evidence")?
    {
        if name.is_empty() || value.as_str().is_none_or(|hash| !hexadecimal(hash, 64)) {
            return Err("bad generated digest".into());
        }
    }
    tests(job, array(row, "tests")?)?;
    if !job.images.is_empty() {
        image(job, field(row, "image")?)?;
    }
    Ok(())
}

/// Reconstruct the two ordered graph queries and metadata check for `job` from
/// the recorded selector `steps`. Return no success for partial evidence.
///
/// A successful metadata check cannot replace the preceding documentation graph. See
/// [`release::tests::selector_commands`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Reject altered selectors, false success, incomplete commands and unrelated flags.
fn selectors(
    job: &Job,
    steps: &[Value],
) -> Result<(), String> {
    let last = steps
        .last()
        .filter(|_| steps.len() == 3)
        .ok_or("incomplete selector commands")?;
    let end = job
        .argv
        .iter()
        .position(|arg| arg == "--")
        .ok_or("missing rustdoc argument boundary")?;
    let flags = job.argv.get(3..end).ok_or("invalid selector flags")?;
    let base = job.argv.get(..2).ok_or("missing compiler invocation")?;
    let graph = ["-Zunstable-options".to_owned(), "--unit-graph".to_owned()];
    let mut documented = base.to_vec();
    documented.push("rustdoc".into());
    documented.extend_from_slice(flags);
    documented.extend_from_slice(&graph);
    let mut check = base.to_vec();
    check.push("check".into());
    check.extend_from_slice(flags);
    if array(last, "argv")?.last().and_then(Value::as_str) == Some("-Zpanic-abort-tests") {
        check.push("-Zpanic-abort-tests".into());
    }
    let mut checked = check.clone();
    checked.extend(graph);
    for (step, planned) in steps.iter().zip([documented, checked, check]) {
        if field(step, "exit")?.as_u64() != Some(0)
            || !field(step, "error")?.is_null()
            || field(step, "argv")? != &json!(planned)
        {
            return Err("failed selector command".into());
        }
        for key in ["stdout", "stderr"] {
            if !log_name(text(step, key)?) {
                return Err("invalid selector log reference".into());
            }
        }
    }
    Ok(())
}

/// Reconstruct `job` at `index` from plan flags, the issuing `executable` and paths
/// beneath `out`. A `native` log is permitted only from the same owner.
///
/// Return success after matching the full recorded invocation.
///
/// Altering a single prerequisite invocation invalidates the entire documentation row. See
/// [`release::tests::selector_commands`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Reject any `row` with altered arguments, wrong host provenance or malformed extern evidence.
/// No command supplied by an uploaded receipt is ever executed.
pub(super) fn command(
    job: &Job,
    row: &Value,
    out: &Path,
    index: usize,
    native: Option<&str>,
    executable: &str,
) -> Result<(), String> {
    let actual = array(row, "argv")?
        .iter()
        .map(|value| value.as_str().map(String::from).ok_or("invalid argument"))
        .collect::<Result<Vec<_>, _>>()?;
    let mut expected = job.argv.clone();
    if job.action.starts_with("examples-") {
        executable.clone_into(expected.first_mut().ok_or("missing example command")?);
        if let Some(log) = native {
            expected.extend(["--test-results".into(), out.join(log).display().to_string()]);
        }
        let cross = native.is_some() && matches!(job.target.as_str(), ARM | WASM);
        if field(row, "host_scenarios_for_cross_build")?.as_bool() != Some(cross) {
            return Err("wrong native scenario provenance".into());
        }
        expected.extend([
            "--report".into(),
            out.join("examples").join(format!("{index}.json")).display().to_string(),
        ]);
    }
    if !job.extern_manifest.is_empty() {
        let extra = actual.get(expected.len()..).ok_or("missing supplemental metadata")?;
        if extra.first().is_none_or(|value| value != "--extern")
            || extra.get(1).is_none_or(|value| !value.as_bytes().ends_with(b".rmeta"))
            || !extra
                .iter()
                .skip(2)
                .all(|value| value.starts_with("--extern=") || value.starts_with("-Ldependency="))
        {
            return Err("invalid supplemental documentation edges".into());
        }
        expected.extend_from_slice(extra);
        selectors(job, array(row, "documentation_inputs")?)?;
    }
    if actual != expected {
        return Err(format!("changed invocation for {}", job.label));
    }
    Ok(())
}
