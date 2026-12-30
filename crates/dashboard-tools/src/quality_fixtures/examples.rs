//! Reconcile expanded rustdoc APIs with the code displayed to readers and executed by the pinned toolchain.
use alloc::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::{env, fs};

use serde_json::{Map, Value, json};

use super::{CARGO_CHECKS, GATES, array, field, manifest, one, path_text, resolved, strings, text};
pub(crate) use super::{MAX_BYTES, PIN, read_bounded};
use crate::{event, evidence, files, matrix, sha, suppressions};

mod contracts;
mod discovery;
mod driver;
mod inspect;
mod project;
pub mod receipts;
#[cfg(test)]
mod tests;
mod tools;

pub(super) use self::discovery::discover;
pub(super) use self::inspect::inspect;
pub(crate) use self::receipts::verified_snippets;
use self::tools::Tools;

/// Exact commit required by the pinned documentation and unit graph schemas.
pub(crate) const COMMIT: &str = "087137af9877bea8fb2762d1d50d3930e220acb5";
/// ARM target to compile but never run, even for test listing.
const ARM: &str = "thumbv8m.main-none-eabihf";

/// Expanded local definition, including re-export aliases and generated APIs.
#[derive(Default)]
pub(super) struct Contract {
    /// Definition name.
    pub name: String,
    /// Rustdoc definition kind.
    pub kind: String,
    /// File and item line, or an explicit generated-item ID.
    pub location: String,
    /// Markdown documentation before hidden-line expansion.
    pub docs: String,
    /// Reachable from a public library export.
    pub public: bool,
    /// Sorted re-export names.
    pub aliases: Vec<String>,
    /// Result or Option for a fallible return, empty otherwise.
    pub fallible: String,
    /// Names and aliases of an associated method's type or trait.
    pub owner: Vec<String>,
    /// Defining module path, absent only when expansion cannot associate it.
    pub module: Option<Vec<String>>,
}

/// One documentation example preserving hidden setup and escaped hash characters.
pub(super) struct Block {
    /// Verbatim code before expansion.
    pub source: String,
    /// Complete fence language and attributes.
    pub info: String,
    /// One-based first body line in the documentation.
    pub line: usize,
    /// A fenced block under the level-one Examples heading.
    pub example: bool,
}

impl Block {
    /// Return the display or executable version selected by `display`, preserving internal line breaks.
    ///
    /// An escaped hash is visible in the displayed example while setup lines remain compiler-only. See
    /// [`hidden_setup_and_typed_binding`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests.rs).
    fn expanded(
        &self,
        display: bool,
    ) -> String {
        self.source
            .split('\n')
            .filter_map(|line| {
                let stripped = line.trim();
                if stripped.starts_with("##") {
                    Some(line.replacen("##", "#", 1))
                } else if stripped == "#" || stripped.starts_with("# ") {
                    (!display).then(|| stripped.strip_prefix("# ").unwrap_or_default().to_owned())
                } else {
                    Some(line.to_owned())
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Return the exact source rustdoc must compile, including hidden setup.
    ///
    /// An escaped hash is visible in the displayed example while setup lines remain compiler-only. See
    /// [`hidden_setup_and_typed_binding`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests.rs).
    pub(super) fn compiled(&self) -> String { self.expanded(false) }

    /// Return just the unescaped code visible to a reader.
    ///
    /// An escaped hash is visible in the displayed example while setup lines remain compiler-only. See
    /// [`hidden_setup_and_typed_binding`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests.rs).
    pub(super) fn displayed(&self) -> String { self.expanded(true) }
}

/// Pinned rustdoc extraction record with explicit failure and execution modes.
#[derive(Clone, Default)]
pub(super) struct Doctest {
    /// File, lexical owner and source line.
    pub name: String,
    /// Exact compiled snippet before wrapping.
    pub code: String,
    /// Original fence attributes.
    pub info: String,
    /// Expected to fail for a specific compiler reason.
    pub negative: bool,
    /// Positive compile-only block.
    pub compile_only: bool,
    /// Extraction, lint and suppression problems.
    pub problems: Vec<String>,
    /// Whether rustdoc's wrapper propagates Result errors.
    pub returns_result: bool,
}

/// Return Rust blocks in `docs`, including unlabelled snippets that look like Rust in `external` Markdown.
///
/// A Rust assertion under an unrelated language fence cannot satisfy example coverage. See
/// [`tested_fences`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests.rs).
///
/// # Errors
/// Reject malformed fences, fenced non-Rust assertions or invalid block positions.
pub(super) fn blocks(
    docs: &str,
    external: bool,
) -> Result<Vec<Block>, String> {
    let lines: Vec<_> = docs.lines().collect();
    let mut result = Vec::new();
    let mut examples = false;
    let mut previous = 0_usize;
    for (mut source, info, line) in suppressions::examples(docs, 1)? {
        for before in lines.iter().take(line.saturating_sub(1)).skip(previous) {
            if let Some(heading) = matcher!(r"^ {0,3}#\s+(.+?)(?:\s+#+)?\s*$")?.captures(before) {
                examples = heading.get(1).is_some_and(|title| title.as_str() == "Examples");
            }
        }
        previous = line.saturating_sub(1).saturating_add(source.split('\n').count());
        let fence = matcher!(r"^\s*(?:>\s*)*(`{3,}|~{3,})(.*)$")?;
        let fenced = line
            .checked_sub(2)
            .and_then(|index| lines.get(index))
            .is_some_and(|value| fence.is_match(value));
        if !info.is_empty()
            && !matcher!(
                r"\b(rs|rust|compile_fail|should_panic|no_run|ignore(?:-[\w-]+)?|edition\d+|standalone_crate)\b"
            )?
            .is_match(&info)
        {
            if matcher!(r"(?m)^\s*(?:\w+::)*assert(?:_eq|_ne)?!\s*[\[({]")?.is_match(&source) {
                return Err(format!("Rust assertion in a non-Rust fence at line {line}"));
            }
            continue;
        }
        if !fenced {
            source = source
                .lines()
                .map(|row| {
                    row.strip_prefix("    ")
                        .or_else(|| row.strip_prefix('\t'))
                        .unwrap_or(row)
                })
                .collect::<Vec<_>>()
                .join("\n");
        }
        if external
            && info.is_empty()
            && !matcher!(r"\b(?:fn|let|pub|struct|impl|enum|trait|mod|mut|use)\s+\w|\w+::\w+|\bassert\w*!")?
                .is_match(&source)
        {
            continue;
        }
        result.push(Block {
            source,
            info,
            line,
            example: examples && fenced,
        });
    }
    Ok(result)
}

/// Return the unique tested function referenced by a descriptive link in `docs` and present in `executed`.
///
/// A suffix resolving to two successful tests establishes no unique scenario. See
/// [`discovery_and_private_scenarios`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests.rs).
///
/// # Errors
/// Reject invalid link patterns. Missing or ambiguous test links return no identity.
fn linked_test<'tests>(
    docs: &str,
    executed: &'tests [String],
) -> Result<Option<&'tests str>, String> {
    for link in matcher!(r"\[`?([\w:]+)`?\](?:\([^)]*\))?")?.captures_iter(docs) {
        let prefix = docs
            .get(..link.get(0).ok_or("missing test link")?.start())
            .ok_or("invalid link offset")?;
        if matcher!(r"(?s)\w+\s+\w+.*\w+.*\w+")?.is_match(prefix) {
            let name = link.get(1).ok_or("missing test name")?.as_str();
            let suffix = format!("::{name}");
            let mut matching = executed
                .iter()
                .filter(|item| item.as_str() == name || item.ends_with(&suffix));
            if let Some(test) = matching.next()
                && matching.next().is_none()
            {
                return Ok(Some(test));
            }
        }
    }
    Ok(None)
}

/// Joined item evidence and display identities for one rustdoc target.
struct Inventory {
    /// Per-definition records, including failed examples.
    rows: Vec<Value>,
    /// One matching display block per discovered test.
    matched: BTreeMap<String, Block>,
    /// All coverage failures for this selector.
    errors: Vec<String>,
}

/// Join expanded `items`, discovered `cases`, crate `name` and successfully `executed` unit tests.
/// Return all matched and unmatched observations in original item order.
///
/// An identical displayed assertion cannot substitute for a different hidden import. See
/// [`exact_owner_and_hidden_code`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests.rs).
///
/// # Errors
/// Reject malformed Markdown, lexer failures or duplicate discovery names.
fn reconcile(
    items: &[Contract],
    cases: &[Doctest],
    name: &str,
    executed: &[String],
) -> Result<Inventory, String> {
    let mut unmatched: BTreeMap<(String, String), Vec<&Doctest>> = BTreeMap::new();
    for case in cases {
        unmatched
            .entry((case.code.clone(), case.info.clone()))
            .or_default()
            .push(case);
    }
    let mut inventory = Inventory {
        rows: Vec::new(),
        matched: BTreeMap::new(),
        errors: Vec::new(),
    };
    for item in items {
        let mut problems = Vec::new();
        if !matcher!(r"\w")?.is_match(item.docs.split("# Examples").next().unwrap_or_default()) {
            problems.push("missing documentation".into());
        }
        let mut names = Vec::new();
        let mut positive = false;
        let mut boundary = false;
        let mut negative = false;
        for block in blocks(&item.docs, false)? {
            let compiled = block.compiled();
            let candidates = unmatched.get_mut(&(compiled, block.info.clone()));
            let Some(case) = discovery::take(candidates, item, name)? else {
                problems.push(format!(
                    "undiscovered or changed Rust example at documentation line {}",
                    block.line
                ));
                continue;
            };
            names.push(&case.name);
            problems.extend(case.problems.iter().map(|problem| format!("{}: {problem}", case.name)));
            if case.negative {
                negative = true;
            } else {
                if case.compile_only
                    && !matcher!(r"(?i)\b(?:requires?|needs?|cannot run|only runs?)\b.{3,}")?.is_match(&item.docs)
                {
                    problems.push(format!("{}: no_run without an execution constraint", case.name));
                }
                let issues = inspect(item, &block, name, false)?;
                if block.example && issues.is_empty() {
                    positive = true;
                    if !item.fallible.is_empty() && inspect(item, &block, name, true)?.is_empty() {
                        boundary = true;
                    }
                }
                problems.extend(issues.iter().map(|problem| format!("{}: {problem}", case.name)));
            }
            if inventory.matched.insert(case.name.clone(), block).is_some() {
                return Err("duplicate discovered test identity".into());
            }
        }
        let required = item.public
            && matches!(
                item.kind.as_str(),
                "function"
                    | "macro"
                    | "proc_macro"
                    | "struct"
                    | "enum"
                    | "union"
                    | "trait"
                    | "trait_alias"
                    | "type_alias"
                    | "module"
            );
        if (required || negative) && !positive {
            problems.push("missing working # Examples Rust block".into());
        }
        if required && !item.fallible.is_empty() && !boundary {
            problems.push(format!("missing {} failure or boundary demonstration", item.fallible));
        }
        let mut link = None;
        if !item.public && matches!(item.kind.as_str(), "function" | "macro" | "proc_macro") {
            link = linked_test(&item.docs, executed)?;
            if link.is_none() {
                problems.push("missing documented scenario linked to an executed test".into());
            }
        }
        inventory.rows.push(
            json!({"name":item.name,"kind":item.kind,"location":item.location,"public":item.public,
            "aliases":item.aliases,"owner":item.owner,"module":item.module,"docs_sha256":sha(item.docs.as_bytes()),
            "doctests":names,"linked_test":link,"failures":problems}),
        );
        inventory.errors.extend(
            problems
                .into_iter()
                .map(|problem| format!("{} {}: {problem}", item.location, item.name)),
        );
    }
    for case in unmatched.into_values().flatten() {
        inventory.errors.push(format!(
            "{}: discovered code differs from displayed documentation",
            case.name
        ));
    }
    Ok(inventory)
}

/// Effective target and evidence selection for one documentation command.
#[derive(Default)]
struct Selection {
    /// Exact manifest package name.
    package: String,
    /// Rust target triple, checked against the actual host or supported compile-only targets.
    target: String,
    /// Ordered selector, including target name when applicable.
    selector: Vec<String>,
    /// Normalized profile and feature arguments.
    options: Vec<String>,
    /// Optional JSON evidence destination.
    report: Option<PathBuf>,
    /// Successful report for mandatory coverage comparison.
    baseline: Option<PathBuf>,
    /// Matrix test results for private scenarios.
    tests: Option<PathBuf>,
    /// Successful documentation reports for the final Markdown pass.
    markdown: Option<PathBuf>,
}

/// Return an exact argument selection from `args`.
///
/// A combined library and binary selector must fail before compiling either target. See
/// [`reject_ambiguous_commands`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
///
/// # Errors
/// Reject missing, conflicting, duplicated or unknown options and attempts to overwrite the baseline.
fn selection(args: &[OsString]) -> Result<Selection, String> {
    let mut flags = BTreeSet::new();
    let mut values = BTreeMap::new();
    let mut words = args.iter();
    while let Some(item) = words.next() {
        let token = item.to_str().ok_or("non-UTF8 option")?;
        if matches!(
            token,
            "--markdown" | "--release" | "--all-features" | "--no-default-features" | "--lib"
        ) {
            if !flags.insert(token) {
                return Err("duplicate documentation switch".into());
            }
        } else {
            let (key, value) = if let Some((flag, value)) = token.split_once('=') {
                (flag, OsString::from(value))
            } else {
                (token, words.next().ok_or("missing documentation option")?.clone())
            };
            if !matches!(
                key,
                "--package"
                    | "--target"
                    | "--features"
                    | "--report"
                    | "--baseline-report"
                    | "--test-results"
                    | "--reports-dir"
                    | "--bin"
                    | "--test"
                    | "--example"
                    | "--bench"
            ) || value.is_empty()
                || value.as_encoded_bytes().starts_with(b"-")
                || values.insert(key, value).is_some()
            {
                return Err("invalid or duplicate documentation option".into());
            }
        }
    }
    let mut selected = Selection {
        report: values.remove("--report").map(PathBuf::from),
        baseline: values.remove("--baseline-report").map(PathBuf::from),
        tests: values.remove("--test-results").map(PathBuf::from),
        markdown: values.remove("--reports-dir").map(PathBuf::from),
        ..Selection::default()
    };
    if flags.contains("--markdown") != selected.markdown.is_some() {
        return Err("--markdown requires --reports-dir".into());
    }
    if let Some(baseline) = selected.baseline.as_ref()
        && (selected.markdown.is_some()
            || selected.report.as_deref().is_some_and(|path| {
                path == baseline || (path.exists() && resolved(path).ok() == resolved(baseline).ok())
            }))
    {
        return Err("--baseline-report requires a separate target comparison report".into());
    }
    if selected.markdown.is_some() {
        if !values.is_empty() || flags.len() != 1 || selected.tests.is_some() {
            return Err("unexpected target options in Markdown mode".into());
        }
        return Ok(selected);
    }
    let option = |key: &str| {
        values
            .get(key)
            .and_then(|value| value.to_str())
            .map(str::to_owned)
            .ok_or_else(|| format!("missing {key}"))
    };
    selected.package = option("--package")?;
    selected.target = option("--target")?;
    for key in ["--release", "--no-default-features", "--all-features"] {
        if flags.contains(key) {
            selected.options.push(key.to_owned());
        }
    }
    if values.contains_key("--features") {
        selected.options.extend(["--features".into(), option("--features")?]);
    }
    for key in ["--bin", "--test", "--example", "--bench"] {
        if values.contains_key(key) {
            if flags.contains("--lib") || !selected.selector.is_empty() {
                return Err("conflicting target selectors".into());
            }
            selected.selector.extend([key.to_owned(), option(key)?]);
        }
    }
    if selected.selector.is_empty() {
        selected.selector.push("--lib".into());
    }
    Ok(selected)
}

/// Return a complete per-target or Markdown receipt using `tools` and `selected`.
/// Include command and diagnostic evidence even when a tool or verification step fails.
///
/// A wrong expected value must produce an actual assertion failure, then pass after restoration. See
/// [`discovery_format_execution_and_baseline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
fn audit(
    tools: &mut Tools,
    selected: &Selection,
) -> Value {
    let mut entries = Map::new();
    let mut errors = Vec::new();
    entries.extend([("pin".into(), Value::String(PIN.to_owned()))]);
    let mut operation = || -> Result<(), String> {
        let version = tools.run(vec!["rustdoc".into(), "-Vv".into()], None, None, None, false)?;
        if !version
            .lines()
            .any(|line| line.strip_prefix("commit-hash: ") == Some(COMMIT))
        {
            return Err("unexpected rustdoc version".into());
        }
        let host = one(
            version.lines().filter_map(|line| line.strip_prefix("host: ")),
            "compiler host",
        )?
        .to_owned();
        entries.extend([("rustdoc".into(), Value::String(version))]);
        if let Some(directory) = selected.markdown.as_ref() {
            let matched = matched(directory, &mut errors)?;
            receipts::markdown(tools, &matched, &mut entries, &mut errors)?;
        } else {
            project::audit(tools, selected, &host, &mut entries, &mut errors)?;
        }
        Ok(())
    };
    if let Err(error) = operation() {
        errors.push(format!("coverage unavailable: {error}"));
    }
    entries.extend([
        ("commands".into(), json!(tools.commands)),
        ("errors".into(), json!(errors)),
    ]);
    let mut report = Value::Object(entries);
    if let Some(path) = selected.baseline.as_ref()
        && errors.is_empty()
    {
        let mut compare = || -> Result<Vec<String>, String> {
            let prior = read_bounded(path)?;
            let hash = sha(prior.as_bytes());
            report
                .as_object_mut()
                .ok_or("missing report")?
                .extend([("baseline_sha256".into(), Value::String(hash))]);
            receipts::compare(&evidence::parse(prior.as_bytes(), "baseline report")?, &report)
        };
        match compare() {
            Ok(losses) => errors.extend(losses),
            Err(error) => errors.push(format!("coverage unavailable: {error}")),
        }
        if let Some(slot) = report.get_mut("errors") {
            *slot = json!(errors);
        }
    }
    report
}

/// Audit one selector from native `args` at its workspace directory, returning success only for complete
/// coverage. `root` supplies the formatting and Markdown inventory policy.
///
/// A combined library and binary selector must fail before compiling either target. See
/// [`reject_ambiguous_commands`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
///
/// # Errors
/// Return argument, execution, evidence and output failures. Retain the report for rejected examples.
pub(crate) fn run(
    root: &Path,
    args: &[OsString],
) -> Result<(), String> {
    let selected = selection(args)?;
    let cwd = env::current_dir().map_err(|error| error.to_string())?;
    let mut tools = Tools::new(root, &cwd)?;
    let report = audit(&mut tools, &selected);
    if let Some(path) = selected.report {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        files::json(&path, &report, MAX_BYTES)?;
    }
    let errors = array(&report, "errors")?;
    event(
        "examples",
        "coverage",
        format_args!("commands={} failures={}", tools.commands.len(), errors.len()),
    )?;
    if !errors.is_empty() {
        return Err(format!("Rust documentation coverage: {} failures", errors.len()));
    }
    Ok(())
}

/// Return all matching identities in `directory`, retaining invalid report diagnostics in `errors`.
///
/// Changing just a hidden import invalidates the guide even when its visible assertion is unchanged. See
/// [`discovery_format_execution_and_baseline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
///
/// # Errors
/// Reject directory enumeration errors.
fn matched(
    directory: &Path,
    errors: &mut Vec<String>,
) -> Result<BTreeSet<[String; 3]>, String> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(directory).map_err(|error| error.to_string())? {
        let path = entry.map_err(|error| error.to_string())?.path();
        if path.extension().is_some_and(|extension| extension == "json") {
            paths.push(path);
        }
    }
    paths.sort_unstable();
    let mut identities = BTreeSet::new();
    for path in paths {
        match verified_snippets(&path) {
            Ok(rows) => identities.extend(rows),
            Err(error) => errors.push(error),
        }
    }
    Ok(identities)
}
