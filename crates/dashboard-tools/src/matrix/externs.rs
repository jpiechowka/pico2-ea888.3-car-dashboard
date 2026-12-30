//! Bind rustdoc selectors and direct dependency graphs to actual Cargo artifacts.
//! All checks operate on recorded events, never on a glob of target-directory contents.
use alloc::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use regex::Regex;
use serde_json::Value;

use crate::evidence;

/// The reviewed compiler used for generated snippet comparisons and the API inventory.
pub(super) const PIN: &str = "nightly-2026-12-27";

/// Direct imports and transitive search paths for a single verified build profile.
pub(crate) struct ArtifactSet {
    /// Sorted dependency directory arguments, including links through transitive crates.
    pub paths: Vec<String>,
    /// Direct import names and paths to the exact crate and procedure macro artifacts.
    pub externs: BTreeMap<String, String>,
    /// Cargo profile of the library supplying the documented item's crate.
    pub profile: Value,
}

/// Require a named `key` in the given JSON `object`.
///
/// Return the borrowed value without converting its JSON type.
///
/// A wrong unit version must fail the dependency graph comparison. See
/// [`matrix::tests::docs::direct_edges`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/docs.rs).
///
/// # Errors
/// Reject a missing field even when two unknown fields would compare equal.
fn field<'data>(
    object: &'data Value,
    key: &str,
) -> Result<&'data Value, String> {
    object.get(key).ok_or_else(|| format!("missing Cargo field {key}"))
}

/// Read a string named `key` from JSON `object`.
///
/// Return its borrowed UTF-8 contents.
///
/// A changed compiler platform invalidates the selected compilation unit. See
/// [`matrix::tests::docs::direct_edges`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/docs.rs).
///
/// # Errors
/// Reject an absent or wrongly typed member.
fn text<'data>(
    object: &'data Value,
    key: &str,
) -> Result<&'data str, String> {
    field(object, key)?
        .as_str()
        .ok_or_else(|| format!("invalid string field {key}"))
}

/// Read an array named `key` from JSON `object`.
///
/// Return the borrowed slice in wire order.
///
/// A changed dependency array can introduce a duplicate alias. See
/// [`matrix::tests::docs::direct_edges`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/docs.rs).
///
/// # Errors
/// Reject absent, null and non-array data.
fn array<'data>(
    object: &'data Value,
    key: &str,
) -> Result<&'data [Value], String> {
    field(object, key)?
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| format!("invalid array field {key}"))
}

/// Return the only element of `rows`, or no value if absent or ambiguous.
///
/// A missing or repeated library artifact cannot establish a unique external crate. See
/// [`matrix::tests::docs::artifacts_and_profiles`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/docs.rs).
fn one<Rows>(mut rows: Rows) -> Option<Rows::Item>
where
    Rows: Iterator,
{
    let first = rows.next()?;
    rows.next().is_none().then_some(first)
}

/// Return the single target kind from `target`, or no kind for compound targets.
///
/// A claimed library must have a matching target kind and non-test profile. See
/// [`matrix::tests::docs::artifacts_and_profiles`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/docs.rs).
fn kind(target: &Value) -> Option<&str> { one(target.get("kind")?.as_array()?.iter())?.as_str() }

/// Parse newline-separated Cargo `output` into complete event objects.
///
/// A successful build marker alone cannot prove compilation of the selected source. See
/// [`matrix::tests::receipts::example_controls`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/receipts.rs).
///
/// # Errors
/// Return a duplicate-key, encoding, syntax or shape failure.
pub(super) fn records(output: &str) -> Result<Vec<Value>, String> {
    output
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let event = evidence::parse(line.as_bytes(), "Cargo event")?;
            if !event.is_object() {
                return Err("invalid Cargo event".into());
            }
            Ok(event)
        })
        .collect()
}

/// Require exactly one successful Cargo completion in `events`.
///
/// Return success only for an unambiguous successful finish.
///
/// A failed Cargo completion cannot yield usable dependency paths. See
/// [`matrix::tests::docs::artifacts_and_profiles`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/docs.rs).
///
/// # Errors
/// Reject absent, contradictory or non-boolean receipts.
pub(crate) fn require_completion(events: &[Value]) -> Result<(), String> {
    let finished = events
        .iter()
        .filter(|event| event.get("reason").and_then(Value::as_str) == Some("build-finished"));
    if one(finished)
        .and_then(|event| event.get("success"))
        .and_then(Value::as_bool)
        != Some(true)
    {
        return Err("missing successful Cargo completion".into());
    }
    Ok(())
}

/// Verify the observed `actual` and `planned` settings for `alias`, including
/// the exact `test` flag as a JSON boolean.
///
/// Return success only for a matching dependency profile.
///
/// A different profile invalidates an otherwise matching artifact. See
/// [`matrix::tests::docs::artifacts_and_profiles`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/docs.rs).
///
/// # Errors
/// Reject missing, mistyped or mismatched settings.
pub(crate) fn check_profile(
    actual: &Value,
    planned: &Value,
    alias: &str,
    test: bool,
) -> Result<(), String> {
    if field(actual, "test")?.as_bool() != Some(test)
        || field(actual, "opt_level")? != field(planned, "opt_level")?
        || field(actual, "debuginfo")? != field(planned, "debuginfo")?
    {
        return Err(format!("mismatched build profile for {alias}"));
    }
    for key in ["debug_assertions", "overflow_checks"] {
        if !field(actual, key)?.is_boolean() || field(actual, key)? != field(planned, key)? {
            return Err(format!("mismatched {key} for {alias}"));
        }
    }
    Ok(())
}

/// Require a real `path` inside the canonical `root` and return whether the first
/// relative component equals the dependency `target`.
///
/// A dependency path must belong to the selected target tree. See
/// [`matrix::tests::docs::artifacts_and_profiles`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/docs.rs).
///
/// # Errors
/// Reject missing, unreadable or escaping artifacts.
fn target_path(
    path: &Path,
    root: &Path,
    target: &str,
) -> Result<bool, String> {
    let actual = path
        .canonicalize()
        .map_err(|error| format!("resolve Cargo artifact: {error}"))?;
    if !actual.is_file() {
        return Err("non-file Cargo artifact".into());
    }
    let relative = actual
        .strip_prefix(root)
        .map_err(|_escape| "artifact outside selected target directory")?;
    Ok(relative.iter().next().is_some_and(|first| first == target))
}

/// Match `events` to the selector's `direct` graph for `owner` on `target`.
/// Only files under `build_dir` are eligible. Host procedural macros remain separate.
///
/// Return the observed library artifact set for the selected dependencies.
///
/// Missing files or mismatched compiler outputs invalidate extern selection. See
/// [`matrix::tests::docs::artifacts_and_profiles`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/docs.rs).
///
/// # Errors
/// Reject unmatched aliases, ambiguous artifacts and mismatched profiles or feature lists.
pub(crate) fn dependencies(
    events: &[Value],
    direct: &BTreeMap<String, Value>,
    owner: &str,
    target: &str,
    build_dir: &Path,
) -> Result<ArtifactSet, String> {
    require_completion(events)?;
    let root = build_dir
        .canonicalize()
        .map_err(|error| format!("resolve build directory: {error}"))?;
    let mut directories = BTreeSet::new();
    let mut externs = BTreeMap::new();
    let mut profile = None;
    for event in events
        .iter()
        .filter(|event| event.get("reason").and_then(Value::as_str) == Some("compiler-artifact"))
    {
        let entry = field(event, "target")?;
        let host = kind(entry) == Some("proc-macro");
        if !host && !matches!(kind(entry), Some("lib" | "rlib")) {
            continue;
        }
        for item in array(event, "filenames")? {
            let value = item.as_str().ok_or("invalid Cargo artifact name")?;
            let path = Path::new(value);
            let extension = path.extension().and_then(|suffix| suffix.to_str());
            let usable = if host {
                matches!(extension, Some("dll" | "so" | "dylib"))
            } else {
                extension == Some("rmeta")
            };
            if !usable || target_path(path, &root, target)? == host {
                continue;
            }
            let parent = path
                .parent()
                .and_then(|dir| dir.to_str())
                .ok_or("non-UTF-8 dependency path")?;
            let _new = directories.insert(format!("-Ldependency={parent}"));
            for (alias, unit) in direct {
                if field(unit, "pkg_id")? != field(event, "package_id")?
                    || field(unit, "target")? != entry
                    || field(unit, "features")? != field(event, "features")?
                {
                    continue;
                }
                let actual = field(event, "profile")?;
                if alias != owner {
                    check_profile(actual, field(unit, "profile")?, alias, false)?;
                }
                if externs.insert(alias.clone(), value.to_owned()).is_some() {
                    return Err(format!("ambiguous dependency artifact for {alias}"));
                }
                if alias == owner {
                    profile = Some(actual.clone());
                }
            }
        }
    }
    if externs.len() != direct.len() {
        return Err(format!("missing compiled artifacts for {owner} on {target}"));
    }
    let artifacts = ArtifactSet {
        paths: directories.into_iter().collect(),
        externs,
        profile: profile.ok_or("missing crate profile")?,
    };
    let own = direct.get(owner).ok_or("missing library graph unit")?;
    check_profile(&artifacts.profile, field(own, "profile")?, owner, false)?;
    Ok(artifacts)
}

/// Resolve the only non-test library matching `manifest` in the captured `output`.
///
/// Return its `name=absolute_path` binding for the compiler.
///
/// Duplicating an otherwise valid library artifact makes its identity ambiguous. See
/// [`matrix::tests::docs::artifacts_and_profiles`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/docs.rs).
///
/// # Errors
/// Reject missing, ambiguous or incorrectly typed artifacts.
pub(super) fn library(
    output: &str,
    manifest: &Path,
) -> Result<String, String> {
    let mut libraries = Vec::new();
    for line in output.lines().filter(|line| line.starts_with('{')) {
        let event = evidence::parse(line.as_bytes(), "rustdoc dependency")?;
        if event.get("reason").and_then(Value::as_str) != Some("compiler-artifact") {
            continue;
        }
        let package = Path::new(text(&event, "manifest_path")?);
        let target = field(&event, "target")?;
        let profile = field(&event, "profile")?;
        if !matches!(kind(target), Some("lib" | "proc-macro")) || field(profile, "test")?.as_bool() != Some(false) {
            continue;
        }
        let name = text(target, "name")?;
        for file in array(&event, "filenames")? {
            let path = Path::new(file.as_str().ok_or("invalid library artifact")?);
            if path.extension().is_some_and(|extension| extension == "rmeta")
                && path.is_absolute()
                && path.is_file()
                && package == manifest
            {
                libraries.push(format!("{name}={}", path.display()));
            }
        }
    }
    one(libraries.into_iter()).ok_or_else(|| "expected exactly one checked library for manifest".into())
}

/// Selected unit and its direct, named imports, excluding build-script units.
struct Graph {
    /// Exact selected test or benchmark unit.
    root: Value,
    /// Full unit identity for each direct dependency alias.
    direct: BTreeMap<String, Value>,
}

/// Validate the `raw` Cargo graph for `mode`, `target` and `source`.
///
/// Return the selected root unit and direct dependency aliases.
///
/// An invalid dependency index or repeated alias prevents graph resolution. See
/// [`matrix::tests::docs::direct_edges`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/docs.rs).
///
/// # Errors
/// Reject wrong roots, malformed edges, duplicate aliases and unreviewed kinds.
fn edges(
    raw: &str,
    mode: &str,
    target: &str,
    source: &Path,
) -> Result<Graph, String> {
    let graph = evidence::parse(raw.as_bytes(), "unit graph")?;
    if field(&graph, "version")?.as_u64() != Some(1) {
        return Err("unsupported Cargo graph version".into());
    }
    let units = array(&graph, "units")?;
    let unit = |index: &Value| {
        index
            .as_u64()
            .and_then(|number| usize::try_from(number).ok())
            .and_then(|at| units.get(at))
            .ok_or("invalid Cargo unit index")
    };
    let index = one(array(&graph, "roots")?.iter()).ok_or("expected a single graph root")?;
    let root = unit(index)?;
    let selected = field(root, "target")?;
    if text(root, "mode")? != mode
        || text(root, "platform")? != target
        || !matches!(kind(selected), Some("test" | "bench"))
        || Path::new(text(selected, "src_path")?) != source
    {
        return Err("mismatched documentation selector".into());
    }
    let mut direct = BTreeMap::new();
    for edge in array(root, "dependencies")? {
        let dep = unit(field(edge, "index")?)?;
        let item = field(dep, "target")?;
        let action = text(dep, "mode")?;
        if kind(item) == Some("custom-build") && action == "run-custom-build" {
            continue;
        }
        let alias = text(edge, "extern_crate_name")?;
        let host = kind(item) == Some("proc-macro");
        let valid = alias.starts_with(|first: char| first.is_ascii_alphabetic() || first == '_')
            && alias.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
        let platform = field(dep, "platform")?;
        let matches = if host {
            action == "build" && platform.is_null()
        } else {
            action == "check" && platform.as_str() == Some(target)
        };
        if !matches!(kind(item), Some("lib" | "rlib" | "proc-macro"))
            || !matches
            || field(edge, "noprelude")?.as_bool() != Some(false)
            || !valid
            || direct.insert(alias.to_owned(), dep.clone()).is_some()
        {
            return Err("unreviewed or duplicate documentation edge".into());
        }
    }
    Ok(Graph {
        root: root.clone(),
        direct,
    })
}

/// Require the same selector and supplied dependencies in the `doc` and `check`
/// graphs. Return the sole direct alias of the selected package's own library.
///
/// The documentation and check graphs must agree on direct dependency aliases. See
/// [`matrix::tests::docs::direct_edges`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/docs.rs).
///
/// # Errors
/// Reject mismatched profiles, options, targets or aliases.
fn compare(
    doc: &Graph,
    check: &Graph,
) -> Result<String, String> {
    for key in ["pkg_id", "features", "profile", "target"] {
        if field(&doc.root, key)? != field(&check.root, key)? {
            return Err("rustdoc and check disagree on the selected unit".into());
        }
    }
    for (alias, unit) in &doc.direct {
        let entry = check
            .direct
            .get(alias)
            .ok_or("missing direct documentation dependency")?;
        for key in ["pkg_id", "platform", "features", "profile", "target", "mode"] {
            if field(entry, key)? != field(unit, key)? {
                return Err(format!("mismatched direct documentation dependency {alias}"));
            }
        }
    }
    let package = field(&check.root, "pkg_id")?;
    let own = one(check
        .direct
        .iter()
        .filter(|entry| entry.1.get("pkg_id") == Some(package)))
    .ok_or("expected one local documentation dependency")?;
    if doc.direct.contains_key(own.0) || field(own.1, "features")? != field(&check.root, "features")? {
        return Err("unexpected local extern or feature selection".into());
    }
    Ok(own.0.clone())
}

/// Verify selected metadata in `events` using the `graph`, `manifest`, `source`
/// and `target` within `build_dir`.
///
/// Return success only for the selected compilation unit.
///
/// A selector from another package cannot supply the documented library. See
/// [`matrix::tests::docs::direct_edges`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/docs.rs).
///
/// # Errors
/// Reject warnings, duplicates, wrong profiles and missing or escaped metadata stubs.
fn selector(
    events: &[Value],
    graph: &Graph,
    manifest: &Path,
    source: &Path,
    target: &str,
    build_dir: &Path,
) -> Result<(), String> {
    let package = field(&graph.root, "pkg_id")?;
    let selected = field(&graph.root, "target")?;
    let mut matches = events.iter().filter(|row| {
        row.get("reason").and_then(Value::as_str) == Some("compiler-artifact")
            && row.get("package_id") == Some(package)
            && row.get("target") == Some(selected)
    });
    let event = matches.next().ok_or("missing selected artifact")?;
    if matches.next().is_some()
        || field(event, "features")? != field(&graph.root, "features")?
        || Path::new(text(event, "manifest_path")?) != manifest
    {
        return Err("wrong selector features, manifest or artifact count".into());
    }
    if events.iter().any(|row| {
        row.get("reason").and_then(Value::as_str) == Some("compiler-message")
            && matches!(
                row.pointer("/message/level").and_then(Value::as_str),
                Some("warning" | "error" | "failure-note" | "error: internal compiler error")
            )
    }) {
        return Err("unexpected selector diagnostic".into());
    }
    check_profile(
        field(event, "profile")?,
        field(&graph.root, "profile")?,
        &source.display().to_string(),
        true,
    )?;
    let filename = one(array(event, "filenames")?.iter()).ok_or("ambiguous selector metadata")?;
    let stub = Path::new(filename.as_str().ok_or("invalid selector metadata file")?);
    let root = build_dir.canonicalize().map_err(|error| error.to_string())?;
    if !stub.is_absolute()
        || stub.extension().is_none_or(|extension| extension != "rmeta")
        || !target_path(stub, &root, target)?
    {
        return Err("invalid test or benchmark metadata".into());
    }
    Ok(())
}

/// Invoke `run` for rustdoc and metadata checks with the exact `common` flags.
/// Resolve direct imports of `manifest` and `source` for `target` inside `build_dir`.
///
/// Return the validated compiler argument vector for the direct imports.
///
/// Resolved aliases are explicit while transitive dependencies contribute search paths only. See
/// [`matrix::tests::docs::direct_edges`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/docs.rs).
///
/// # Errors
/// Reject conflicting graphs, failed commands, unmatched artifacts or indirect imports.
pub(crate) fn documentation_externs<Query>(
    mut run: Query,
    common: &[String],
    manifest: &Path,
    source: &Path,
    target: &str,
    build_dir: &Path,
) -> Result<Vec<String>, String>
where
    Query: FnMut(&[String]) -> Result<String, String>,
{
    let mut command = vec!["rustdoc".to_owned()];
    command.extend_from_slice(common);
    let graph = |flags: &[String]| {
        let mut query = flags.to_vec();
        query.extend(["-Zunstable-options".to_owned(), "--unit-graph".to_owned()]);
        query
    };
    let documented = edges(&run(&graph(&command))?, "doc", target, source)?;
    let mut check = vec!["check".to_owned()];
    check.extend_from_slice(common);
    match text(field(&documented.root, "profile")?, "panic")? {
        "abort" => check.push("-Zpanic-abort-tests".into()),
        "unwind" => {}
        _ => return Err("unreviewed rustdoc panic strategy".into()),
    }
    let checked = edges(&run(&graph(&check))?, "check", target, source)?;
    let own = compare(&documented, &checked)?;
    let output = run(&check)?;
    let events = records(&output)?;
    selector(&events, &checked, manifest, source, target, build_dir)?;
    let artifacts = dependencies(&events, &checked.direct, &own, target, build_dir)?;
    let unique = library(&output, manifest)?;
    let resolved = artifacts.externs.get(&own).ok_or("unresolved package library")?;
    if unique != format!("{own}={resolved}") {
        return Err("package manifest disagrees with checked documentation edge".into());
    }
    let mut args = vec!["--extern".to_owned(), unique];
    for (name, path) in artifacts.externs {
        if name != own && !documented.direct.contains_key(&name) {
            args.push(format!("--extern={name}={path}"));
        }
    }
    args.extend(artifacts.paths);
    Ok(args)
}

/// Add `amount` to the count for a unique `key` in `totals`.
///
/// Return success after updating the total with checked arithmetic.
///
/// The coverage inventory counts each required entry under its exact identity. See
/// [`matrix::tests::docs::coverage_contracts`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/docs.rs).
///
/// # Errors
/// Reject overflow in a coverage receipt.
fn count(
    totals: &mut BTreeMap<Vec<String>, u64>,
    key: Vec<String>,
    amount: u64,
) -> Result<(), String> {
    let value = totals.entry(key).or_default();
    *value = value.checked_add(amount).ok_or("example count overflow")?;
    Ok(())
}

/// Recover execution and owner counts from a pinned, successful example `document`.
/// Preserve API owners and aliases while ignoring harmless source line movement.
///
/// Return checked totals grouped by the report’s coverage keys.
///
/// Line movement preserves the counts, but a missing Clippy check invalidates coverage. See
/// [`matrix::tests::docs::coverage_contracts`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/docs.rs).
///
/// # Errors
/// Reject malformed, empty, unverified or non-pinned records.
pub(crate) fn coverage(document: &Value) -> Result<BTreeMap<Vec<String>, u64>, String> {
    let items = array(document, "items")?;
    if items.is_empty() || text(document, "pin")? != PIN || !array(document, "errors")?.is_empty() {
        return Err("coverage requires a successful pinned report".into());
    }
    let mut totals = BTreeMap::new();
    for item in items {
        let kind = text(item, "kind")?;
        let name = text(item, "name")?;
        let location = text(item, "location")?;
        let file = location
            .rsplit_once(':')
            .map_or(location, |pair| pair.0)
            .replace('\\', "/");
        let mut scope = Vec::new();
        for key in ["module", "owner"] {
            if let Some(value) = item.get(key).filter(|value| !value.is_null()) {
                for part in value.as_array().ok_or("invalid owner segments")? {
                    scope.push(part.as_str().ok_or("invalid owner path")?);
                }
            }
        }
        let key = |group: &str, identifier: &str| {
            let mut fields = vec![group.to_owned(), file.clone()];
            fields.extend(scope.iter().copied().map(String::from));
            fields.extend([kind.to_owned(), identifier.to_owned()]);
            fields
        };
        if field(item, "public")?.as_bool() == Some(true) {
            count(&mut totals, key("api", name), 1)?;
            for alias in array(item, "aliases")? {
                count(&mut totals, key("alias", alias.as_str().ok_or("missing alias")?), 1)?;
            }
        }
        let linked = field(item, "linked_test")?;
        if !linked.is_null() && linked.as_str() != Some("") {
            let mut scenario = key("scenario", name);
            scenario.push(linked.as_str().ok_or("invalid scenario identity")?.to_owned());
            count(&mut totals, scenario, 1)?;
        }
    }
    let line = Regex::new(r"\s*\(line \d+\)$").map_err(|error| error.to_string())?;
    for test in array(document, "tests")? {
        let name = text(test, "name")?.replace('\\', "/");
        let owner = line.replace(&name, "");
        let mode = text(test, "result")?;
        if !matches!(mode, "executed" | "compiled" | "compile_fail") || field(test, "clippy")?.as_bool() != Some(true) {
            return Err("unverified baseline example".into());
        }
        let assertions = field(test, "assertions")?.as_u64().ok_or("missing assertion count")?;
        for (label, total) in [("doctest", 1), ("assertions", assertions)] {
            count(
                &mut totals,
                vec![label.to_owned(), owner.to_string(), mode.to_owned()],
                total,
            )?;
        }
    }
    Ok(totals)
}
