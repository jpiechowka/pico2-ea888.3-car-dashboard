//! Distinguish the exact expected compiler failure from a broken toolchain or skipped control.
use serde_json::Value;

use super::{GROUPS, Probe, field, text};
use crate::quality_fixtures::{array, examples, json_lines, one};

/// Name of the local library in Cargo compiler events.
const CRATE: &str = "dashboard_lint_probe";

/// Complete private evidence from one program invocation.
pub(super) struct ResultRow {
    /// Process exit code. A missing code fails capture.
    pub code: i32,
    /// Strictly decoded UTF-8 output.
    pub stdout: String,
    /// Strictly decoded UTF-8 diagnostics.
    pub stderr: String,
}

/// Add `value` under `name` in a new receipt `row`, returning success without overwriting existing evidence.
///
/// The malformed example retains its actual nonzero exit while both clean phases record success. See
/// [`hosted_format_probe`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/probes/tests.rs).
///
/// # Errors
/// Reject non-object receipts or repeated fields.
pub(super) fn insert(
    row: &mut Value,
    name: &str,
    value: Value,
) -> Result<(), String> {
    let object = row.as_object_mut().ok_or("invalid probe receipt")?;
    if object.insert(name.to_owned(), value).is_some() {
        return Err("duplicate probe receipt field".into());
    }
    Ok(())
}

/// Return success for exactly the required `expected` compiler errors in `stdout`, or a clean artifact.
///
/// A warning or repeated diagnostic cannot replace the expected single primary error. See
/// [`diagnostic_identity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/probes/tests.rs).
///
/// # Errors
/// Reject unrelated diagnostics, missing primary spans, changed groups and absent or ambiguous completion.
pub(super) fn diagnostics(
    stdout: &str,
    expected: &[String],
) -> Result<(), String> {
    let mut actual = Vec::new();
    let mut completed = Vec::new();
    let mut artifact = false;
    for event in json_lines(stdout)? {
        match text(&event, "reason")? {
            "build-finished" => completed.push(field(&event, "success")?.as_bool().ok_or("invalid build completion")?),
            "compiler-artifact" => artifact |= text(field(&event, "target")?, "name")? == CRATE,
            "compiler-message" => {
                let message = field(&event, "message")?;
                let level = text(message, "level")?;
                if matches!(level, "error" | "warning" | "failure-note") {
                    if level != "error" || text(field(&event, "target")?, "name")? != CRATE {
                        return Err("unrelated probe diagnostic".into());
                    }
                    let code = text(field(message, "code")?, "code")?;
                    if code.is_empty()
                        || !array(message, "spans")?
                            .iter()
                            .any(|span| span.get("is_primary").and_then(Value::as_bool) == Some(true))
                    {
                        return Err("diagnostic lacks primary span".into());
                    }
                    for (member, group) in GROUPS {
                        if code == member
                            && !text(message, "rendered")?.contains(&format!("implied by `-D clippy::{group}`"))
                        {
                            return Err(format!("{code} was not denied by its group"));
                        }
                    }
                    actual.push(code.to_owned());
                }
            }
            _ => {}
        }
    }
    actual.sort_unstable();
    let mut required = expected.to_vec();
    required.sort_unstable();
    if actual != required || completed != [expected.is_empty()] || (expected.is_empty() && !artifact) {
        return Err(format!(
            "expected {}, got {}, artifact={artifact}",
            required.join(","),
            actual.join(",")
        ));
    }
    Ok(())
}

/// Return independent visible-example diagnostics for the count function in `source`.
///
/// Native warning denial and a visible example assertion are independent requirements. See
/// [`warning_denial_and_visible_examples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/probes/tests.rs).
///
/// # Errors
/// Reject missing, ambiguous or relocated example blocks.
pub(super) fn example_errors(source: &str) -> Result<Vec<String>, String> {
    let docs = source
        .lines()
        .filter_map(|line| line.strip_prefix("///"))
        .map(|row| row.strip_prefix(' ').unwrap_or(row))
        .collect::<Vec<_>>()
        .join("\n");
    let item = examples::Contract {
        name: "count".into(),
        kind: "function".into(),
        location: "fixture/src/lib.rs".into(),
        docs,
        public: true,
        ..examples::Contract::default()
    };
    let block = one(examples::blocks(&item.docs, false)?, "count example")?;
    if !block.example {
        return Err("example is no longer under # Examples".into());
    }
    examples::inspect(&item, &block, CRATE, false)
}

/// Return success only when Cargo's inherited lint warning in `output` also triggers the build policy.
///
/// Native warning denial and a visible example assertion are independent requirements. See
/// [`warning_denial_and_visible_examples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/probes/tests.rs).
///
/// # Errors
/// Reject warning-only success, an unrelated command failure or incidental compiler diagnostics.
fn inheritance(output: &ResultRow) -> Result<(), String> {
    let stderr = &output.stderr;
    if output.code != 101_i32
        || !stderr.contains("warning: missing `[lints]` to inherit `[workspace.lints]`")
        || !stderr.contains("`cargo::missing_lints_inheritance` is set to `warn` by default")
        || !stderr.contains("error: warnings are denied by `build.warnings` configuration")
        || !matcher!(r"fixture[/\\]Cargo\.toml")?.is_match(stderr)
    {
        return Err("missing native inheritance warning or build.warnings failure".into());
    }
    for event in json_lines(&output.stdout)? {
        if text(&event, "reason")? == "compiler-message" {
            let message = field(&event, "message")?;
            if text(message, "level")? != "warning" || text(field(message, "code")?, "code")? != "unused_features" {
                return Err("unexpected compiler diagnostic during manifest probe".into());
            }
        }
    }
    Ok(())
}

/// Verify that the one arithmetic doctest in `output` executed successfully, or failed at the expected assertion
/// when `changed` is true. Return the exact outcome.
///
/// A skipped or uncompilable test cannot stand in for the expected assertion failure. See
/// [`exact_runtime_and_format`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/probes/tests.rs).
///
/// # Errors
/// Reject compile failures, skipped tests or an unrelated runtime error.
fn runtime(
    changed: bool,
    output: &ResultRow,
) -> Result<(), String> {
    let stdout = &output.stdout;
    let (exit, summary) = if changed {
        (101_i32, "FAILED. 0 passed; 1 failed")
    } else {
        (0_i32, "ok. 1 passed; 0 failed")
    };
    if output.code != exit
        || !stdout.contains(&format!(
            "test result: {summary}; 0 ignored; 0 measured; 0 filtered out"
        ))
        || !matcher!(r"src[/\\]lib\.rs - count \(line \d+\)")?.is_match(stdout)
        || (changed
            && (!stdout.contains("assertion `left == right` failed")
                || !stdout.contains("left: 2")
                || !stdout.contains("right: 1")))
    {
        return Err("unexpected doctest result or assertion".into());
    }
    Ok(())
}

/// Match `output` against the `probe` route and its `source`, returning success for the exact `changed` state.
///
/// A skipped or uncompilable test cannot stand in for the expected assertion failure. See
/// [`exact_runtime_and_format`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/probes/tests.rs).
///
/// # Errors
/// Reject unexpected diagnostics, status, output or documentation behavior.
pub(super) fn verify(
    probe: &Probe,
    changed: bool,
    output: &ResultRow,
    source: &str,
) -> Result<(), String> {
    let expected = if changed { probe.expected.as_slice() } else { &[] };
    let stderr = &output.stderr;
    if expected.iter().eq(["cargo::missing_lints_inheritance"]) {
        return inheritance(output);
    }
    if matcher!(r"(?m)^\s*warning(?:\[|:)")?.is_match(stderr) {
        return Err("unexpected probe warning".into());
    }
    match probe.route.as_str() {
        "example" => {
            diagnostics(&output.stdout, &[])?;
            if output.code != 0_i32 || example_errors(source)? != expected {
                return Err("example guard did not verify expected behavior".into());
            }
        }
        "test" => runtime(changed, output)?,
        "fmt" => {
            let delta = output
                .stdout
                .lines()
                .filter(|line| line.starts_with(['+', '-']))
                .collect::<Vec<_>>();
            let diff = [
                "-/// assert_eq!  (dashboard_lint_probe::count(3), 2);",
                "+/// assert_eq!(dashboard_lint_probe::count(3), 2);",
            ];
            if output.code != i32::from(changed) || (changed && delta != diff) || (!changed && !delta.is_empty()) {
                return Err("unexpected formatting changes".into());
            }
        }
        _ if expected.iter().eq(["cargo::manual_readme"]) => {
            if output.code != 101_i32
                || !stderr.contains("error: explicit `package.readme` can be inferred")
                || !stderr.contains("`cargo::manual_readme` is set to `deny`")
                || !matcher!(r"fixture[/\\]Cargo\.toml:\d+:\d+")?.is_match(stderr)
                || !stderr.contains("due to 1 previous error")
            {
                return Err("expected native cargo::manual_readme manifest rejection".into());
            }
        }
        _ => {
            let required = if changed { 101_i32 } else { 0_i32 };
            if output.code != required {
                return Err(format!("unexpected command exit {}", output.code));
            }
            diagnostics(&output.stdout, expected)?;
        }
    }
    Ok(())
}

/// Add status and both streams of `output` to `row`, returning the verification result for `probe`,
/// the requested `changed` state and exact `source`.
///
/// The malformed example retains its actual nonzero exit while both clean phases record success. See
/// [`hosted_format_probe`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/probes/tests.rs).
///
/// # Errors
/// Return diagnostic and receipt failures, preserving captured output even for unexpected compiler errors.
pub(super) fn record(
    row: &mut Value,
    probe: &Probe,
    changed: bool,
    source: &str,
    output: ResultRow,
) -> Result<(), String> {
    let checked = verify(probe, changed, &output, source);
    insert(row, "exit", Value::from(output.code))?;
    insert(row, "stdout", Value::String(output.stdout))?;
    insert(row, "stderr", Value::String(output.stderr))?;
    checked
}
