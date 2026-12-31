//! Verify approved lint inventories and toolchain identities independently of the candidate's manifests.
//! No target code, generated scripts or device runners are executed by these checks.
use alloc::collections::{BTreeMap, BTreeSet};
use core::time::Duration;
use std::path::Path;
use std::process::Command;

use dashboard_config_tools::hex_bytes;
use dashboard_runner::{Options, run_bounded};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::{evidence, files, matrix, quality_fixtures, sha, suppressions};
mod live;
#[cfg(test)]
mod tests;
pub mod verify;

pub(crate) use self::verify::run;

/// Fixed inventory and documented decisions, independent of regenerated manifest data.
const INVENTORY: &str = "docs/validation/rust-lint-inventory.json";
/// Exact heading identifying the governed portion of the repository guide.
const STANDING: &str = "## Standing rule for every change";
/// Auxiliary compile-only root, deliberately outside Cargo.
const FIXTURE: &str = "host/tests/fixtures/rp2040_di_abi.rs";
/// Workflow dispatch is part of the checked contract.
const WORKFLOW: &str = ".github/workflows/ci.yml";
/// Release and ordinary CI must invoke the same verifier.
const COMMAND: &str = r#""$verifier" verify"#;
/// Only the original historical migration parent predates the policy.
const MIGRATION_BASE: &str = "c1a546d5de90587d35e45785bd261b241568a4eb";
/// Approved instructions, updated only for the native verification command.
const RULES: &str = "fd1e464ab426bd7662b0b634ba94103a2e2a16228e1dee522fa7c3ef772ecae2";
/// Target flags, feature edges, edition, package and source selection.
const TARGETS: &str = "c07dc6b110ce6c886d711ac1075c7ffe2c026f5f88d74f279e7f84726f4c4aa7";
/// Custom harness and profile selections absent from Cargo metadata.
const MANIFESTS: &str = "12edc880d61e267d1ac84b2eaa5a07863b43ee12ce3c430b80c7a66acbe040e0";
/// Only the build command comment changed in the ARM file. Its CPU and flags remain fixed.
const FROZEN: [(&str, &str); 3] = [
    (
        "firmware/.cargo/config.toml",
        "30cba9a01ef470798105392770034b61fbe60d3efee5b9303eab7d59848516be",
    ),
    (
        "rustfmt.toml",
        "9ac522f266c714dc5d2d8a1b8f977fe6b46c4d4ace8bc5ef50853fe58bc72df7",
    ),
    (
        INVENTORY,
        "4ce33324615ec1fbbc57e6edc354b8e0a9879af9886a513bb28a919b4cbfb94a",
    ),
];
/// All explicit workspace pins. Other contexts inherit their ancestor.
const PINS: [&str; 3] = [
    "rust-toolchain.toml",
    "host/rust-toolchain.toml",
    "firmware/rust-toolchain.toml",
];

/// Return bounded stdout from non-interactive Git `args` in `root`.
///
/// New untracked files change candidate identity and invalidate stale plans. See
/// [`policy::tests::inventory_scope`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/tests.rs).
///
/// # Errors
/// Return a supervision, timeout, output quota or Git failure.
pub(crate) fn git(
    root: &Path,
    args: &[&str],
) -> Result<Vec<u8>, String> {
    let output = run_bounded(
        Command::new("git").current_dir(root).args(args),
        Options {
            timeout: Duration::from_secs(60),
            stdout_limit: 16 * 1024 * 1024,
            ..Options::default()
        },
    )
    .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(format!("Git {} failed", args.first().copied().unwrap_or("query")));
    }
    Ok(output.stdout)
}

/// Return Git's sorted, distinct visible file names under `root`, including new files.
///
/// New untracked files change candidate identity and invalidate stale plans. See
/// [`policy::tests::inventory_scope`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/tests.rs).
///
/// # Errors
/// Reject non-UTF-8 paths, conflicted entries, empty inventory and partial listings.
fn visible(root: &Path) -> Result<BTreeSet<String>, String> {
    let raw = git(root, &["ls-files", "-z", "--cached", "--others", "--exclude-standard"])?;
    listing(&raw)
}

/// Return sorted visible paths from a NUL-delimited Git `listing`.
///
/// New untracked files change candidate identity and invalidate stale plans. See
/// [`policy::tests::inventory_scope`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/tests.rs).
///
/// # Errors
/// Reject incomplete, ambiguous or non-UTF-8 lists.
fn listing(listing: &[u8]) -> Result<BTreeSet<String>, String> {
    let names = str::from_utf8(listing)
        .map_err(|error| error.to_string())?
        .strip_suffix('\0')
        .ok_or("truncated source list")?;
    let mut files = BTreeSet::new();
    for name in names.split('\0') {
        if name.is_empty() || !files.insert(name.to_owned()) {
            return Err("duplicate or empty source path".into());
        }
    }
    Ok(files)
}

/// Return the regular current bytes under canonical `root` for repository-relative `name`.
///
/// Rewriting approval inputs must not authorize the changed verifier. See
/// [`policy::tests::prior_controls`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/tests.rs).
///
/// # Errors
/// Reject linked or escaping paths, missing entries, special files and excessive input.
fn bytes(
    root: &Path,
    name: &str,
) -> Result<Vec<u8>, String> {
    let path = root.join(name);
    let absolute = path.canonicalize().map_err(|error| format!("{name}: {error}"))?;
    if !absolute.starts_with(root) || !path.symlink_metadata().is_ok_and(|info| info.is_file()) {
        return Err(format!("unsafe policy path {name}"));
    }
    files::read(&path, matrix::OUTPUT_LIMIT, name)
}

/// Return normalized source text for `name` in `root`.
///
/// Rewriting approval inputs must not authorize the changed verifier. See
/// [`policy::tests::prior_controls`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/tests.rs).
///
/// # Errors
/// Reject malformed text or untrusted paths.
fn read(
    root: &Path,
    name: &str,
) -> Result<String, String> {
    let canonical = root.canonicalize().map_err(|error| error.to_string())?;
    String::from_utf8(bytes(&canonical, name)?)
        .map(|text| text.replace("\r\n", "\n"))
        .map_err(|error| error.to_string())
}

/// Return a digest over ordered file names and raw SHA-256 values for every visible file in `root`.
///
/// New untracked files change candidate identity and invalidate stale plans. See
/// [`policy::tests::inventory_scope`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/tests.rs).
///
/// # Errors
/// Fail rather than excluding any unreadable or missing input.
pub(crate) fn snapshot(root: &Path) -> Result<String, String> {
    let canonical = root.canonicalize().map_err(|error| error.to_string())?;
    let mut digest = Sha256::new();
    for name in visible(root)? {
        digest.update(name.as_bytes());
        digest.update([0_u8]);
        digest.update(Sha256::digest(bytes(&canonical, &name)?));
    }
    Ok(hex_bytes(&digest.finalize()))
}

/// Return the single mandatory section from `text`, ending at the next level-two heading.
///
/// Removing any required lint from a disposable checkout must fail. See
/// [`policy::tests::candidate`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/tests.rs).
///
/// # Errors
/// Reject missing and duplicate headings.
fn standing(text: &str) -> Result<&str, String> {
    let (_, suffix) = text.split_once(STANDING).ok_or("missing standing instructions")?;
    if suffix.contains(STANDING) {
        return Err("duplicate standing instructions".into());
    }
    let start = text
        .len()
        .checked_sub(suffix.len())
        .and_then(|offset| offset.checked_sub(STANDING.len()))
        .ok_or("standing heading offset")?;
    text.get(start..)
        .and_then(|section| section.split("\n## ").next())
        .map(str::trim_end)
        .ok_or_else(|| "missing standing section".into())
}

/// Return whether the first module component of `relative` implements a gate.
///
/// Compare whole components, including new child modules and embedded fixtures.
/// Gallery and telemetry reports are ordinary tool clients. The browser runner decides CI status.
fn enforcement(relative: &str) -> bool {
    let first = relative.split('/').next().unwrap_or_default();
    matches!(
        first.strip_suffix(".rs").unwrap_or(first),
        "main"
            | "bench"
            | "browser"
            | "build_tools"
            | "check_python"
            | "contracts"
            | "dashboard"
            | "dashboard_stack"
            | "evidence"
            | "files"
            | "frames"
            | "image"
            | "log"
            | "matrix"
            | "policy"
            | "practical"
            | "probe"
            | "quality_fixtures"
            | "release"
            | "source_context"
            | "suppressions"
    )
}

/// Return whether Git path `name` supplies an enforcement rule, its execution or critical evidence.
///
/// Manifest lint tables, root headers, targets and profiles also receive independent semantic checks.
/// Retired Python entry points remain protected against reintroduction.
///
/// See [`policy::tests::prior_controls`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/tests.rs).
fn protected(name: &str) -> bool {
    name.strip_prefix("crates/dashboard-tools/src/")
        .is_some_and(enforcement)
        || name.starts_with("crates/dashboard-runner/src/")
        || name.starts_with("crates/dashboard-provenance/src/")
        || name.starts_with("crates/dashboard-config/tests/support/")
        || name.starts_with("host/examples/rustdoc_inventory/")
        || name.starts_with("firmware/scripts/fixtures/")
        || name.starts_with("host/scripts/test_rust_")
        || name.starts_with("host/scripts/rust_")
        || matches!(
            name,
            WORKFLOW
                | INVENTORY
                | FIXTURE
                | "AGENTS.md"
                | "LINT_POLICY.md"
                | "clippy.toml"
                | "rustfmt.toml"
                | ".cargo/config.toml"
                | ".cargo/config"
                | "firmware/.cargo/config"
                | "firmware/.cargo/config.toml"
                | "Cargo.lock"
                | "crates/dashboard-tools/Cargo.toml"
                | "crates/dashboard-tools/build.rs"
                | "crates/dashboard-runner/Cargo.toml"
                | "crates/dashboard-runner/build.rs"
                | "crates/dashboard-provenance/Cargo.toml"
                | "crates/dashboard-provenance/build.rs"
                | "firmware/ble-probe/memory.x"
                | "firmware/pico2/memory.x"
                | "host/examples/rustdoc_inventory.rs"
                | "host/scripts/owned_process.py"
                | "host/scripts/verify_rust.py"
                | "host/scripts/benchmark_environment.py"
                | "firmware/scripts/script_values.py"
                | "firmware/research/owned_process.py"
                | "firmware/research/script_values.py"
        )
        || PINS.contains(&name)
}

/// Return success if the candidate `root` preserves the enforcement rules of `base`.
/// Include untracked controls and independently verify refreshed suppression evidence.
///
/// Rewriting approval inputs must not authorize the changed verifier. See
/// [`policy::tests::prior_controls`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/tests.rs).
///
/// # Errors
/// Reject a missing parent, malformed revision, changed file set or changed reviewed content.
fn trusted(
    root: &Path,
    base: &str,
) -> Result<(), String> {
    compare(root, base, |args| git(root, args))
}

/// Return the verified control comparison for `root` and `base` using read-only `query` responses.
///
/// Rewriting approval inputs must not authorize the changed verifier. See
/// [`policy::tests::prior_controls`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/tests.rs).
///
/// # Errors
/// Return any missing, changed or unverifiable control.
fn compare<Query>(
    root: &Path,
    base: &str,
    query: Query,
) -> Result<(), String>
where
    Query: Fn(&[&str]) -> Result<Vec<u8>, String>,
{
    if base.len() != 40
        || !base
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    {
        return Err("expected full trusted base commit ID".into());
    }
    let raw = query(&["ls-tree", "-r", "--name-only", "-z", base])?;
    let tree = listing(&raw)?;
    let prior = tree
        .iter()
        .map(String::as_str)
        .filter(|name| protected(name))
        .collect::<BTreeSet<_>>();
    if !prior.contains(INVENTORY) {
        if base != MIGRATION_BASE || prior.contains("LINT_POLICY.md") || prior.contains("host/scripts/verify_rust.py") {
            return Err("only original migration parent may bootstrap".into());
        }
        return Ok(());
    }
    let all = listing(&query(&[
        "ls-files",
        "-z",
        "--cached",
        "--others",
        "--exclude-standard",
    ])?)?;
    let current = all
        .iter()
        .map(String::as_str)
        .filter(|name| protected(name))
        .collect::<BTreeSet<_>>();
    // Report related edits together. A new fixture must not obscure a changed
    // lint rule or prevent an independent review of a refreshed owner digest.
    let mut changes = prior.symmetric_difference(&current).copied().collect::<BTreeSet<_>>();
    let previous = |name: &str| {
        String::from_utf8(query(&["show", &format!("{base}:{name}")])?)
            .map(|text| text.replace("\r\n", "\n"))
            .map_err(|error| error.to_string())
    };
    for &name in prior.intersection(&current) {
        let original = previous(name)?;
        let candidate = read(root, name)?;
        let same = match name {
            "AGENTS.md" => standing(&original)? == standing(&candidate)?,
            "LINT_POLICY.md" => {
                suppressions::continuity(&original, &candidate, |owner| {
                    if !tree.contains(owner) || !all.contains(owner) {
                        return Err(format!("{owner}: missing reviewed owner"));
                    }
                    Ok((previous(owner)?, read(root, owner)?))
                })
                .map_err(|error| format!("{name}: trusted Rust controls changed, {error}"))?;
                true
            }
            _ => original == candidate,
        };
        if !same {
            let _added = changes.insert(name);
        }
    }
    if !changes.is_empty() {
        let count = changes.len();
        let paths = changes.into_iter().take(20).collect::<Vec<_>>().join(", ");
        return Err(format!(
            "{count} trusted Rust controls changed, independent review required (up to 20 shown): {paths}"
        ));
    }
    Ok(())
}

/// Return the decoded immutable inventory for `root` after checking all frozen controls.
///
/// Removing any required lint from a disposable checkout must fail. See
/// [`policy::tests::candidate`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/tests.rs).
///
/// # Errors
/// Reject unknown hashes or malformed inventory JSON.
fn inventory(root: &Path) -> Result<Value, String> {
    for (name, digest) in FROZEN {
        if sha(read(root, name)?.as_bytes()) != digest {
            return Err(format!("{name}: unreviewed policy change"));
        }
    }
    evidence::parse(read(root, INVENTORY)?.as_bytes(), "lint inventory")
}

/// Return a named string list for `value` at `role` without coercion.
///
/// Removing any required lint from a disposable checkout must fail. See
/// [`policy::tests::candidate`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/tests.rs).
///
/// # Errors
/// Return missing, non-array or non-string values.
fn names<'input>(
    value: Option<&'input Value>,
    role: &str,
) -> Result<Vec<&'input str>, String> {
    value
        .and_then(Value::as_array)
        .ok_or_else(|| format!("missing {role}"))?
        .iter()
        .map(|item| item.as_str().ok_or_else(|| format!("expected text in {role}")))
        .collect()
}

/// Return the nonempty string at `key` in the checked `row`.
///
/// Removing any required lint from a disposable checkout must fail. See
/// [`policy::tests::candidate`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/tests.rs).
///
/// # Errors
/// Return a missing, empty or mistyped field.
fn text<'row>(
    row: &'row Value,
    key: &str,
) -> Result<&'row str, String> {
    row.get(key)
        .and_then(Value::as_str)
        .filter(|body| !body.is_empty())
        .ok_or_else(|| format!("invalid policy field {key}"))
}

/// Return Cargo lint tables for `registry`, preserving the historical `host` binary name.
///
/// Removing any required lint from a disposable checkout must fail. See
/// [`policy::tests::candidate`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/tests.rs).
///
/// # Errors
/// Reject extra namespaces, implicit omissions, missing group membership or any downgrade.
fn tables(
    registry: &Value,
    host: bool,
) -> Result<Value, String> {
    let mut expected = BTreeMap::new();
    if registry.as_object().map(serde_json::Map::len) != Some(4) {
        return Err("wrong lint namespace count".into());
    }
    for (tool, groups) in [
        ("rustc", &["warnings"][..]),
        ("rustdoc", &["all"]),
        ("clippy", &["all", "pedantic", "nursery"]),
        ("cargo", &["default"]),
    ] {
        let rows = registry
            .get(tool)
            .and_then(Value::as_object)
            .ok_or("missing lint namespace")?;
        let mut table = groups
            .iter()
            .map(|&name| (name, json!({"level":"deny","priority":-1_i8})))
            .collect::<BTreeMap<_, _>>();
        for (name, row) in rows {
            let via = text(row, "via")?;
            let level = text(row, "level")?;
            let default = text(row, "default")?;
            if via == "incompatible" || via == "owner-policy" {
                let _reason = text(row, "evidence")?;
                if via == "owner-policy"
                    && (tool != "clippy"
                        || name != "multiple_crate_versions"
                        || level != "unselected"
                        || default != "allow")
                {
                    return Err("unreviewed policy exclusion".into());
                }
                continue;
            }
            if level != "deny" {
                return Err(format!("{tool}::{name} must be denied"));
            }
            if via == "default-deny" {
                if default != "deny" {
                    return Err(format!("{tool}::{name} missing default denial"));
                }
                continue;
            }
            if via == name && !table.contains_key(name.as_str()) {
                if text(row, "scope")? == "all" || (name == "non_kebab_case_bins" && !host) {
                    let _replaced = table.insert(name.as_str(), Value::from("deny"));
                }
                continue;
            }
            let group = if tool == "clippy" && via == "all" {
                "default"
            } else {
                via
            };
            if !table.contains_key(via) || (via != name && !names(row.get("groups"), "groups")?.contains(&group)) {
                return Err(format!("{tool}::{name} not covered by {via}"));
            }
        }
        if host && tool == "rustc" {
            let _old = table.insert(
                "unexpected_cfgs",
                json!({"level":"deny","check-cfg":["cfg(feature, values(\"ngm-collector\"))"]}),
            );
        }
        let _old = expected.insert(if tool == "rustc" { "rust" } else { tool }, table);
    }
    serde_json::to_value(expected).map_err(|error| error.to_string())
}

/// Return the expected leading attributes for `levels` using the pinned `registry`.
/// `fixture` also needs explicit rustc opt-ins because it compiles outside Cargo.
///
/// Removing any required lint from a disposable checkout must fail. See
/// [`policy::tests::candidate`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/tests.rs).
///
/// # Errors
/// Reject malformed registry rows.
fn header(
    levels: &[&str],
    registry: &Value,
    fixture: bool,
) -> Result<String, String> {
    let mut gates = quality_fixtures::GATES.map(|(gate, _)| gate);
    gates.sort_unstable();
    let result = format!(
        "#![feature({})]#![cfg_attr(doc,feature(rustdoc_missing_doc_code_examples))]#![cfg_attr(doc,\
         deny(rustdoc::missing_doc_code_examples))]#![doc(test(attr(deny(warnings))))]",
        gates.join(",")
    );
    if fixture {
        let mut extra = Vec::new();
        for (name, row) in registry
            .get("rustc")
            .and_then(Value::as_object)
            .ok_or("missing rustc")?
        {
            if name != "unsafe_code"
                && text(row, "default")? == "allow"
                && text(row, "level")? == "deny"
                && !levels.contains(&name.as_str())
            {
                extra.push(name.as_str());
            }
        }
        extra.sort_unstable();
        let mut owned = levels.iter().map(|name| (*name).to_owned()).collect::<Vec<_>>();
        owned.extend(extra.into_iter().map(str::to_owned));
        return Ok(format!("{result}#![deny({})]", owned.join(",")));
    }
    if !levels.is_empty() {
        return Ok(format!("{result}#![deny({})]", levels.join(",")));
    }
    Ok(result)
}

/// Reproduce the frozen JSON hash for `record` including historical separator whitespace.
/// Iterate encoded JSON, preserving punctuation inside strings and UTF-16 escape sequences.
///
/// Removing any required lint from a disposable checkout must fail. See
/// [`policy::tests::candidate`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/tests.rs).
///
/// # Errors
/// Return serialization errors or unsupported wire shapes.
fn digest<T>(record: &T) -> Result<String, String>
where
    T: Serialize + ?Sized,
{
    let line = matrix::json_line(record)?;
    let mut spaced = String::with_capacity(line.len());
    let mut quoted = false;
    let mut escape = false;
    for ch in line.trim_end().chars() {
        spaced.push(ch);
        if escape {
            escape = false;
            continue;
        }
        if quoted && ch == '\\' {
            escape = true;
            continue;
        }
        if ch == '"' {
            quoted = !quoted;
        }
        if !quoted && matches!(ch, ',' | ':') {
            spaced.push(' ');
        }
    }
    if quoted || escape {
        return Err("invalid policy JSON string".into());
    }
    Ok(sha(spaced.as_bytes()))
}

/// Return the TOML document at `name` under `root` as a JSON-compatible tree.
///
/// Removing any required lint from a disposable checkout must fail. See
/// [`policy::tests::candidate`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/tests.rs).
///
/// # Errors
/// Reject syntax, duplicate key and read failures.
fn manifest(
    root: &Path,
    name: &str,
) -> Result<Value, String> {
    toml::from_str(&read(root, name)?).map_err(|_syntax| format!("invalid TOML in {name}"))
}

/// Return success for exact lint tables, harnesses and approved roots in `data` under `root`.
///
/// Removing any required lint from a disposable checkout must fail. See
/// [`policy::tests::candidate`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/tests.rs).
///
/// # Errors
/// Reject unreviewed manifest and root differences, including deleted deny entries.
fn manifests(
    root: &Path,
    data: &Value,
) -> Result<(), String> {
    let registry = data.get("tools").ok_or("missing inventory tools")?;
    let shared = tables(registry, false)?;
    let host = tables(registry, true)?;
    let mut plans = BTreeMap::new();
    for (key, workspace) in [("workspaces", true), ("members", false)] {
        for path in names(data.get(key), key)? {
            let raw = manifest(root, path)?;
            if workspace {
                let expected = if path == "host/Cargo.toml" { &host } else { &shared };
                if raw.pointer("/workspace/lints") != Some(expected) {
                    return Err(format!("{path}: changed lint levels or groups"));
                }
            }
            if !workspace && raw.get("lints") != Some(&json!({"workspace":true})) {
                return Err(format!("{path}: missing workspace inheritance"));
            }
            let mut selected = raw.as_object().ok_or("invalid manifest")?.clone();
            selected.retain(|name, _| {
                matches!(
                    name.as_str(),
                    "profile" | "package" | "lib" | "bin" | "example" | "bench" | "test"
                )
            });
            let _prior = plans.insert(path, selected);
        }
    }
    if digest(&plans)? != MANIFESTS {
        return Err("unreviewed Cargo profile, package or harness selection".into());
    }
    for (path, levels) in data.get("roots").and_then(Value::as_object).ok_or("missing roots")? {
        let source = read(root, path)?;
        let prefix = header(&names(Some(levels), "root levels")?, registry, path == FIXTURE)?;
        if !source
            .chars()
            .take(4096)
            .filter(|ch| !ch.is_whitespace())
            .collect::<String>()
            .starts_with(&prefix)
        {
            return Err(format!("{path}: missing or changed lint gates"));
        }
    }
    Ok(())
}

/// Return success only for a complete match to the frozen Rust policy under `root`.
///
/// Removing any required lint from a disposable checkout must fail. See
/// [`policy::tests::candidate`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/tests.rs).
///
/// # Errors
/// Return a changed rule, incompatible pin, missing command or manifest drift.
pub(crate) fn policy(root: &Path) -> Result<(), String> {
    if sha(standing(&read(root, "AGENTS.md")?)?.as_bytes()) != RULES {
        return Err("standing rules changed".into());
    }
    let data = inventory(root)?;
    if manifest(root, "clippy.toml")?
        != json!({"check-private-items":true,"missing-docs-in-crate-items":false,"missing-docs-allow-unused":false})
    {
        return Err("unreviewed Clippy settings".into());
    }
    if manifest(root, ".cargo/config.toml")? != json!({"build":{"warnings":"deny"}}) {
        return Err("Cargo warnings or build inputs changed".into());
    }
    let channel = data
        .pointer("/pin/channel")
        .and_then(Value::as_str)
        .ok_or("missing pin")?;
    for path in PINS {
        let pin = manifest(root, path)?;
        let components = names(pin.pointer("/toolchain/components"), "components")?;
        let firmware = path.starts_with("firmware/");
        if pin.pointer("/toolchain/channel").and_then(Value::as_str) != Some(channel)
            || !components.contains(&"clippy")
            || !components.contains(&"rustfmt")
            || (firmware
                && (!components.contains(&"llvm-tools-preview")
                    || pin.pointer("/toolchain/targets") != Some(&json!([matrix::ARM]))))
        {
            return Err(format!("{path}: wrong toolchain"));
        }
    }
    let ci = read(root, WORKFLOW)?;
    let pins = ci
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("toolchain:"))
        .map(str::trim)
        .collect::<BTreeSet<_>>();
    if pins != BTreeSet::from([channel])
        || ["--quick", "--preflight"].iter().any(|mode| {
            let expected = format!("            {COMMAND} {mode}");
            ci.lines().filter(|&line| line == expected).count() != 1
        })
    {
        return Err("CI command or toolchain changed".into());
    }
    manifests(root, &data)
}

/// Verify `members` from live Cargo metadata against every reviewed manifest and root in `root`.
/// Return success only for the complete target and settings inventories.
///
/// New untracked files change candidate identity and invalidate stale plans. See
/// [`policy::tests::inventory_scope`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/tests.rs).
///
/// # Errors
/// Reject new or missing files, unapproved features, targets, editions or source paths.
pub(crate) fn coverage(
    root: &Path,
    members: &[matrix::Package],
) -> Result<(), String> {
    let data = inventory(root)?;
    let mut roots = members
        .iter()
        .flat_map(|package| package.targets.iter().map(|target| target.path.as_str()))
        .collect::<BTreeSet<_>>();
    let _fixture = roots.insert(FIXTURE);
    let expected = data
        .get("roots")
        .and_then(Value::as_object)
        .ok_or("missing roots")?
        .keys()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    if roots != expected || digest(members)? != TARGETS {
        return Err("unreviewed Cargo package, target or feature graph".into());
    }
    let mut manifests = names(data.get("workspaces"), "workspaces")?
        .into_iter()
        .chain(names(data.get("members"), "members")?)
        .map(str::to_owned)
        .collect::<BTreeSet<_>>();
    for (name, _) in suppressions::inventory::VENDOR_DIGESTS {
        let _added = manifests.insert(format!("firmware/vendor/{name}/Cargo.toml"));
    }
    let mut settings = BTreeSet::new();
    let mut actual = BTreeSet::new();
    for name in visible(root)? {
        let file = name.rsplit('/').next().ok_or("invalid source path")?;
        if file == "Cargo.toml" {
            let _added = actual.insert(name);
            continue;
        }
        if matches!(
            file,
            "clippy.toml"
                | ".clippy.toml"
                | "rustfmt.toml"
                | ".rustfmt.toml"
                | "rust-toolchain.toml"
                | "rust-toolchain"
        ) || name.ends_with(".cargo/config")
            || name.ends_with(".cargo/config.toml")
        {
            let _added = settings.insert(name);
        }
    }
    let allowed = PINS
        .into_iter()
        .chain([
            "rustfmt.toml",
            "clippy.toml",
            ".cargo/config.toml",
            "firmware/.cargo/config.toml",
            "firmware/vendor/cyw43/rustfmt.toml",
            "firmware/vendor/trouble-host/rustfmt.toml",
        ])
        .map(str::to_owned)
        .collect::<BTreeSet<_>>();
    if actual != manifests || allowed != settings {
        return Err("unreviewed Cargo manifest or Rust configuration".into());
    }
    Ok(())
}
