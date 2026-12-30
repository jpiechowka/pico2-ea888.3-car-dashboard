//! Validate libtest discovery, completion, linked unit tests, prior coverage and external Markdown.

use super::{
    BTreeSet,
    PIN,
    Path,
    Tools,
    Value,
    array,
    blocks,
    evidence,
    field,
    json,
    matrix,
    read_bounded,
    resolved,
    sha,
    text,
};

/// Return the unique completed doctests from `events` matching `expected` exactly, in `discovery` or execution mode.
///
/// A duplicate result cannot compensate for an unreported test. See
/// [`exact_execution_receipts`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests.rs).
///
/// # Errors
/// Reject missing, extra, repeated, filtered, ignored, unstarted or failed results and contradictory suite summaries.
pub(super) fn results(
    expected: &[String],
    events: &[Value],
    discovery: bool,
) -> Result<BTreeSet<String>, String> {
    let mut pending = BTreeSet::new();
    let mut finished = BTreeSet::new();
    let mut active = false;
    let mut count = 0_u64;
    let mut completed = 0_u64;
    let mut closed = false;
    let begin = if discovery { "discovery" } else { "started" };
    let terminal = if discovery { "completed" } else { "ok" };
    for event in events.iter().filter(|row| row.get("type").is_some()) {
        let kind = text(event, "type")?;
        if kind == "report" && !active {
            continue;
        }
        let state = text(event, "event")?;
        let number = |key: &str| event.get(key).and_then(Value::as_u64);
        if kind == "suite" && state == begin && !active {
            active = true;
            count = if discovery {
                0
            } else {
                number("test_count").ok_or("missing test count")?
            };
            completed = 0;
        } else if kind == "suite" && state == terminal && active {
            let valid = if discovery {
                number("tests") == Some(completed)
                    && number("total") == Some(completed)
                    && number("benchmarks") == Some(0)
            } else {
                count == completed
                    && number("passed") == Some(completed)
                    && ["filtered_out", "failed", "measured"]
                        .iter()
                        .all(|key| number(key) == Some(0))
            };
            if !valid || number("ignored") != Some(0) || !pending.is_empty() {
                return Err("incomplete, skipped or filtered doctest suite".into());
            }
            active = false;
            closed = true;
        } else if kind == "test" && active {
            let name = text(event, "name")?;
            if finished.contains(name) {
                return Err(format!("duplicate doctest result: {name}"));
            }
            if discovery && state == "discovered" && field(event, "ignore")?.as_bool() == Some(false) {
                finished.extend([name.to_owned()]);
                completed = completed.saturating_add(1);
            } else if !discovery && state == "started" {
                if !pending.insert(name.to_owned()) {
                    return Err("duplicate doctest start".into());
                }
            } else if !discovery && state == "ok" && pending.remove(name) {
                finished.extend([name.to_owned()]);
                completed = completed.saturating_add(1);
            } else {
                return Err("ignored, failed or unexpected doctest event".into());
            }
        } else {
            return Err("unrecognized doctest event".into());
        }
    }
    let required: BTreeSet<_> = expected.iter().cloned().collect();
    if active || !closed || finished.is_empty() || finished.len() != expected.len() || finished != required {
        return Err(format!(
            "missing or extra doctests: expected {}, saw {}",
            expected.len(),
            finished.len()
        ));
    }
    Ok(finished)
}

/// Return successful named test executions in a plain or gzip `path`, or no names for an absent receipt.
///
/// Plain and compressed receipts count only named successes and reject duplicate JSON fields. See
/// [`verified_unit_names`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
///
/// # Errors
/// Reject unreadable or malformed results and explicit suite failures.
pub(super) fn test_names(path: Option<&Path>) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    if let Some(file) = path {
        for line in read_bounded(file)?.lines() {
            if let Some(captures) = matcher!(r"^test ([\w:]+) \.\.\. ok$")?.captures(line) {
                names.push(captures.get(1).ok_or("missing test name")?.as_str().to_owned());
                continue;
            }
            if line.starts_with('{') {
                let event = evidence::parse(line.as_bytes(), "unit test receipt")?;
                if event.get("type").and_then(Value::as_str) == Some("test")
                    && event.get("event").and_then(Value::as_str) == Some("ok")
                {
                    names.push(text(&event, "name")?.to_owned());
                }
                continue;
            }
            if line.starts_with("test result: FAILED") {
                return Err("unsuccessful unit test receipt".into());
            }
        }
    }
    Ok(names)
}

/// Return any losses in API, execution mode or assertion coverage from `prior` to `current`.
///
/// Moving a definition by two lines preserves coverage, unlike downgrading an executed case to compilation alone.
/// See
/// [`baseline_binds_runtime_and_identity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests.rs).
///
/// # Errors
/// Reject unmatched configuration, features or edition and unverified evidence on either side.
pub(super) fn compare(
    prior: &Value,
    current: &Value,
) -> Result<Vec<String>, String> {
    for key in ["configuration", "features", "edition"] {
        if field(prior, key)? != field(current, key)? {
            return Err(format!("baseline {key} mismatch"));
        }
    }
    let before = matrix::coverage(prior)?;
    let after = matrix::coverage(current)?;
    let mut losses = Vec::new();
    for (key, count) in before {
        let remaining = after.get(&key).copied().unwrap_or_default();
        if count > remaining {
            losses.push(format!(
                "reduced coverage for {} by {}",
                key.join(" "),
                count.saturating_sub(remaining)
            ));
        }
    }
    Ok(losses)
}

/// Return source, display and fence identities in a checked library report `path`.
///
/// A tested example must match its Markdown copy in both compiler input and visible code. See
/// [`discovery_format_execution_and_baseline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
///
/// # Errors
/// Reject wrong toolchains, errors or malformed evidence. Only executed or compile-fail tests qualify.
pub(crate) fn verified_snippets(path: &Path) -> Result<BTreeSet<[String; 3]>, String> {
    let document = evidence::parse(read_bounded(path)?.as_bytes(), "coverage report")?;
    if text(&document, "pin")? != PIN
        || !array(&document, "errors")?.is_empty()
        || text(&document, "edition")? != "2024"
    {
        return Err("incomplete or mismatched example report".into());
    }
    let mut matched = BTreeSet::new();
    for test in array(&document, "tests")? {
        if field(test, "clippy")?.as_bool() == Some(true)
            && field(test, "discovered")?.as_bool() == Some(true)
            && matches!(text(test, "result")?, "executed" | "compile_fail")
        {
            matched.extend([[
                text(test, "compiled_sha256")?.to_owned(),
                text(test, "displayed_sha256")?.to_owned(),
                text(test, "info")?.to_owned(),
            ]]);
        }
    }
    Ok(matched)
}

/// Validate the Git Markdown inventory under `tools` against `matched`, returning format status after recording
/// snippet locations in `report` and unresolved blocks in `errors`.
///
/// A tested example must match its Markdown copy in both compiler input and visible code. See
/// [`discovery_format_execution_and_baseline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
///
/// # Errors
/// Reject inventory, path, parsing and rustfmt failures.
pub(super) fn markdown(
    tools: &mut Tools,
    matched: &BTreeSet<[String; 3]>,
    report: &mut serde_json::Map<String, Value>,
    errors: &mut Vec<String>,
) -> Result<(), String> {
    if matched.is_empty() {
        errors.push("no successful example receipts available for Markdown".into());
    }
    let args = [
        "git",
        "ls-files",
        "-z",
        "--cached",
        "--others",
        "--exclude-standard",
        "--",
        "*.md",
    ]
    .map(str::to_owned)
    .to_vec();
    let root = tools.root.clone();
    let files = tools.run(args, None, Some(&root), None, false)?;
    let mut snippets = Vec::new();
    for name in files
        .strip_suffix('\0')
        .ok_or("invalid or empty Git Markdown inventory")?
        .split('\0')
    {
        let source = root.join(name);
        if source.is_symlink() || !resolved(&source)?.starts_with(&root) {
            return Err("unsafe Markdown path".into());
        }
        for block in blocks(&read_bounded(&source)?, true)? {
            let location = format!("{name}:{}", block.line);
            let code = block.compiled();
            if !matched.contains(&[sha(code.as_bytes()), sha(block.displayed().as_bytes()), block.info]) {
                errors.push(format!("{location}: Markdown snippet lacks matching tested source"));
            }
            snippets.push((location, code));
        }
    }
    report.extend([(
        "markdown".into(),
        json!(snippets.iter().map(|entry| &entry.0).collect::<Vec<_>>()),
    )]);
    tools.formatting(&snippets, "2024")
}
