//! Run each independent negative under the live lint tables in a disposable, offline workspace.
use alloc::collections::BTreeMap;
use core::array::from_fn;
use core::time::Duration;
use std::ffi::OsString;
use std::fs;
use std::path::Path;

use dashboard_runner::Options;
use serde::Deserialize;
use serde_json::{Value, json};
use tempfile::Builder;

use super::{CARGO_CHECKS, GATES, MAX_BYTES, PIN, execute, field, inherited, manifest, path_text, strings, text};
use crate::{event, evidence, files, matrix, sha, suppressions};

mod diagnostics;
#[cfg(test)]
mod tests;

/// Real host crate supplying the reviewed feature and lint attributes.
const HEADER: &str = "crates/dashboard-provenance/src/lib.rs";
/// Frozen registry of required groups, individual lints and compiler channel.
const INVENTORY: &str = "docs/validation/rust-lint-inventory.json";
/// Workspace configuration carried verbatim into the disposable fixture.
const CONFIGS: [&str; 4] = [
    "rust-toolchain.toml",
    ".cargo/config.toml",
    "rustfmt.toml",
    "clippy.toml",
];
/// Implicit group-only checks must report the owning Clippy group rather than an individual deny.
const GROUPS: [(&str, &str); 3] = [
    ("clippy::let_and_return", "all"),
    ("clippy::unreadable_literal", "pedantic"),
    ("clippy::missing_const_for_fn", "nursery"),
];
/// Stable order for every compiler and source probe.
const PHASES: [&str; 3] = ["control", "mutation", "restored"];
/// The only executable positive example is the frozen count-of-three assertion.
const DOCUMENTED_SHA: &str = "b26eb2d07d086f5971960a6491f805d7ab23d7f062382d055b96b64ca92c0073";

/// Exact input data ported from the previous quality controls, including inert source-only examples.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Controls {
    /// Member manifest with native lint inheritance.
    package: String,
    /// Positive example allowed to execute in a host-only test.
    documented: String,
    /// All 29 tool mutations in their reviewed order.
    probes: Vec<Probe>,
    /// Seven inert source-guard negatives. These are never passed to a compiler.
    source_cases: Vec<SourceCase>,
}

/// A disposable source-only mutation for the production suppression scanner.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceCase {
    /// Stable receipt label.
    label: String,
    /// Bad source scanned only as text.
    body: String,
}

/// One single-site source or manifest edit and the exact expected diagnoses.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Probe {
    /// Closed command route, including the separate example guard.
    route: String,
    /// Required diagnostic names with multiplicity.
    expected: Vec<String>,
    /// Source segment present exactly once.
    original: String,
    /// Mutation to substitute for the original.
    replacement: String,
    /// Complete control body or member manifest.
    control: String,
}

impl Probe {
    /// Return a mutation only if it changes exactly one matching site.
    ///
    /// Every mutation has one unique site, and unsafe examples stay on compile-only routes. See
    /// [`mutation_scope`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/probes/tests.rs).
    ///
    /// # Errors
    /// Reject ambiguous, absent or ineffective edits.
    fn changed(&self) -> Result<String, String> {
        if self.control.matches(&self.original).count() != 1 || self.original == self.replacement {
            return Err("mutation must change one unique site".into());
        }
        Ok(self.control.replacen(&self.original, &self.replacement, 1))
    }
}

/// Return the checked set of static probe inputs.
///
/// Every mutation has one unique site, and unsafe examples stay on compile-only routes. See
/// [`mutation_scope`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/probes/tests.rs).
///
/// # Errors
/// Reject missing cases, altered executable bodies, unknown routes, ambiguous edits and unsafe runtime fixtures.
fn controls() -> Result<Controls, String> {
    let data = evidence::parse(include_bytes!("probes/controls.json"), "quality controls")?;
    let suite: Controls = serde_json::from_value(data).map_err(|error| error.to_string())?;
    if suite.probes.len() != 29 || suite.source_cases.len() != 7 || sha(suite.documented.as_bytes()) != DOCUMENTED_SHA {
        return Err("unexpected probe inventory or executable example".into());
    }
    for probe in &suite.probes {
        let changed = probe.changed()?;
        let route = &probe.route;
        if probe.expected.is_empty()
            || ((probe.control.contains("unsafe") || changed.contains("unsafe"))
                && !matches!(route.as_str(), "check" | "clippy"))
            || (route == "test"
                && (probe.control != suite.documented
                    || changed != suite.documented.replace("count(3), 2", "count(3), 1")))
        {
            return Err("invalid or unreviewed runtime probe".into());
        }
        command(route).map(drop)?;
    }
    Ok(suite)
}

/// Return exact policy bytes at `root` for pre/post-run consistency checks.
///
/// The disposable workspace inherits the live policy but rejects injected code or environment settings. See
/// [`policy_projection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/probes/tests.rs).
///
/// # Errors
/// Reject missing, oversized or unreadable policy inputs.
fn policies(root: &Path) -> Result<BTreeMap<&'static str, Vec<u8>>, String> {
    CONFIGS
        .into_iter()
        .chain(["Cargo.toml", HEADER, INVENTORY])
        .map(|name| Ok((name, files::read(&root.join(name), MAX_BYTES, "probe policy")?)))
        .collect()
}

/// Return platform-native text bytes for `source`, matching the retained probe receipts.
///
/// The disposable workspace inherits the live policy but rejects injected code or environment settings. See
/// [`policy_projection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/probes/tests.rs).
fn native(source: &str) -> Vec<u8> {
    if cfg!(windows) {
        source.replace('\n', "\r\n").into_bytes()
    } else {
        source.as_bytes().to_vec()
    }
}

/// Return the reviewed host feature and lint prefix from `raw`, requiring complete `suite` coverage.
/// Verify each group and the four Cargo checks in `lints` and `registry`.
///
/// The disposable workspace inherits the live policy but rejects injected code or environment settings. See
/// [`policy_projection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/probes/tests.rs).
///
/// # Errors
/// Reject unexpected attributes, extra code, changed selection or unexercised gates.
fn prefix(
    raw: &[u8],
    suite: &Controls,
    lints: &Value,
    registry: &Value,
) -> Result<String, String> {
    let source = str::from_utf8(raw)
        .map_err(|error| error.to_string())?
        .replace("\r\n", "\n");
    let (header, _docs) = source.split_once("//!").ok_or("missing crate documentation boundary")?;
    let mut gates = GATES.map(|(gate, _)| gate);
    gates.sort_unstable();
    let roots = field(registry, "roots")?;
    let levels = strings(super::array(roots, HEADER)?)?;
    let expected = format!(
        "#![feature({})]#![cfg_attr(doc,feature(rustdoc_missing_doc_code_examples))]#![cfg_attr(doc,\
         deny(rustdoc::missing_doc_code_examples))]#![doc(test(attr(deny(warnings))))]#![deny({})]",
        gates.join(","),
        levels.join(",")
    );
    if header.split_whitespace().collect::<String>() != expected || text(field(registry, "pin")?, "channel")? != PIN {
        return Err("the policy header must contain only reviewed attributes and match the pinned channel".into());
    }
    for (gate, codes) in GATES {
        if !header.contains(gate)
            || codes.iter().any(|&code| {
                !suite
                    .probes
                    .iter()
                    .any(|probe| probe.expected.iter().any(|item| item == code))
            })
        {
            return Err(format!("unexercised gate {gate}"));
        }
    }
    let clippy = field(lints, "clippy")?;
    let reviewed = field(field(registry, "tools")?, "clippy")?;
    for key in CARGO_CHECKS {
        if text(clippy, key)? != "deny" || text(field(reviewed, key)?, "via")? != key {
            return Err(format!("missing individual Cargo check {key}"));
        }
    }
    for (code, group) in GROUPS {
        let key = code.strip_prefix("clippy::").ok_or("invalid Clippy group")?;
        let rule = field(reviewed, key)?;
        if clippy.get(key).is_some()
            || text(rule, "via")? != group
            || text(rule, "level")? != "deny"
            || text(field(clippy, group)?, "level")? != "deny"
        {
            return Err(format!("{code} no longer exercised through {group}"));
        }
    }
    Ok(format!(
        "{header}//! Temporary verification of dashboard lint behavior.\n\n"
    ))
}

/// Create a new disposable workspace under `directory` from frozen `inputs` and `suite`, returning its crate prefix.
///
/// The disposable workspace inherits the live policy but rejects injected code or environment settings. See
/// [`policy_projection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/probes/tests.rs).
///
/// # Errors
/// Reject unexpected configuration, policy or workspace contents and partially written files.
fn prepare(
    directory: &Path,
    inputs: &BTreeMap<&str, Vec<u8>>,
    suite: &Controls,
) -> Result<String, String> {
    let input = |name: &str| inputs.get(name).map(Vec::as_slice).ok_or("missing policy input");
    let cargo = input("Cargo.toml")?;
    let source = str::from_utf8(cargo)
        .map_err(|error| error.to_string())?
        .replace("\r\n", "\n");
    let workspace = manifest(cargo)?;
    let lints = field(field(&workspace, "workspace")?, "lints")?;
    let section = source
        .get(source.find("[workspace.lints.rust]").ok_or("missing lint tables")?..)
        .ok_or("invalid lint section")?;
    if manifest(section.as_bytes())? != json!({"workspace":{"lints":lints}})
        || manifest(input(".cargo/config.toml")?)? != json!({"build":{"warnings":"deny"}})
    {
        return Err("unexpected settings alongside workspace lint tables".into());
    }
    let header = prefix(
        input(HEADER)?,
        suite,
        lints,
        &evidence::parse(input(INVENTORY)?, "probe inventory")?,
    )?;
    let projected = format!("[workspace]\nresolver = \"2\"\nmembers = [\"fixture\"]\n\n{section}");
    for name in CONFIGS {
        let path = directory.join(name);
        fs::create_dir_all(path.parent().ok_or("missing control directory")?).map_err(|error| error.to_string())?;
        files::create(&path, input(name)?)?;
    }
    let member = directory.join("fixture");
    fs::create_dir_all(member.join("src")).map_err(|error| error.to_string())?;
    files::create(&directory.join("Cargo.toml"), &native(&projected))?;
    files::create(
        &member.join("README.md"),
        &native("# Disposable dashboard lint checks\n"),
    )?;
    files::create(&member.join("Cargo.toml"), &native(&suite.package))?;
    files::create(&member.join("src/lib.rs"), &native(&header))?;
    Ok(header)
}

/// Return the closed argv for `route`, without extra lint-level arguments.
///
/// Every mutation has one unique site, and unsafe examples stay on compile-only routes. See
/// [`mutation_scope`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/probes/tests.rs).
///
/// # Errors
/// Reject unknown operations. Only the arithmetic example runs through `cargo test --doc`.
fn command(route: &str) -> Result<Vec<String>, String> {
    let args = match route {
        "fmt" => vec!["cargo", "fmt", "--all", "--", "--check", "--color", "never"],
        "test" => vec!["cargo", "test", "--offline", "--locked", "--doc"],
        "example" | "doc" => {
            vec![
                "cargo",
                "doc",
                "--offline",
                "--locked",
                "--message-format=json",
                "--no-deps",
            ]
        }
        "clippy" | "check" => vec!["cargo", route, "--offline", "--locked", "--message-format=json"],
        _ => return Err("unknown probe route".into()),
    };
    Ok(args.into_iter().map(str::to_owned).collect())
}

/// Capture both streams for `argv` in disposable `directory` under `environment` with a 120-second deadline.
///
/// Hosted color defaults must still yield the expected documentation-only formatting difference. See
/// [`hosted_format_probe`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/probes/tests.rs).
///
/// # Errors
/// Return spawn, timeout, cancellation, quota, cleanup, status or UTF-8 errors.
fn process(
    directory: &Path,
    environment: &BTreeMap<String, String>,
    argv: &[String],
) -> Result<diagnostics::ResultRow, String> {
    let result = execute(
        argv,
        directory,
        environment,
        Options {
            timeout: Duration::from_secs(120),
            stdout_limit: 4 * 1024 * 1024,
            stderr_limit: 1024 * 1024,
            ..Options::default()
        },
    )?;
    Ok(diagnostics::ResultRow {
        code: result.status.code().ok_or("probe exited without status")?,
        stdout: String::from_utf8(result.stdout).map_err(|error| error.to_string())?,
        stderr: String::from_utf8(result.stderr).map_err(|error| error.to_string())?,
    })
}

/// Overwrite the owned temporary `path` with `body`, returning its readback SHA-256.
///
/// A broken compiler cannot trigger mutation, and the original source is restored. See
/// [`bad_control_restores`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/probes/tests.rs).
///
/// # Errors
/// Reject write, read or byte mismatches.
fn replace(
    path: &Path,
    body: &str,
) -> Result<String, String> {
    let bytes = native(body);
    fs::write(path, &bytes).map_err(|error| error.to_string())?;
    if files::read(path, bytes.len(), "probe source")? != bytes {
        return Err("probe content changed".into());
    }
    Ok(sha(&bytes))
}

/// Return all phases of `probe` under `directory`, using the frozen `header`, `suite` and supplied `invoke` operation.
///
/// A broken compiler cannot trigger mutation, and the original source is restored. See
/// [`bad_control_restores`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/probes/tests.rs).
///
/// A failed control prevents mutation. Diagnostics are retained and restoration is attempted after each child failure.
///
/// # Errors
/// Return filesystem and malformed fixture errors. Tool failures are recorded in the corresponding phase.
fn tool_probe<Invoke>(
    directory: &Path,
    header: &str,
    suite: &Controls,
    probe: &Probe,
    mut invoke: Invoke,
) -> Result<Vec<Value>, String>
where
    Invoke: FnMut(&[String]) -> Result<diagnostics::ResultRow, String>,
{
    let manifest_path = directory.join("fixture/Cargo.toml");
    let library = directory.join("fixture/src/lib.rs");
    let args = command(&probe.route)?;
    let mut rows: Vec<Value> = Vec::new();
    for phase in PHASES {
        let changed = phase == "mutation";
        if changed && rows.first().is_some_and(|row| row.get("error").is_some()) {
            continue;
        }
        let body = if changed {
            probe.changed()?
        } else {
            probe.control.clone()
        };
        let (contents, source) = if probe.control == suite.package {
            (body, header.to_owned())
        } else {
            (suite.package.clone(), format!("{header}{body}\n"))
        };
        if probe.route == "test"
            && source != format!("{header}{}\n", suite.documented)
            && source != format!("{header}{}\n", suite.documented.replace("count(3), 2", "count(3), 1"))
        {
            return Err("runtime probes are limited to the known counting example".into());
        }
        let manifest_sha256 = replace(&manifest_path, &contents)?;
        let source_sha256 = replace(&library, &source)?;
        let mut row = json!({"expected":probe.expected,"phase":phase,"command":args,"manifest_sha256":manifest_sha256,"source_sha256":source_sha256});
        let result = invoke(&args).and_then(|output| diagnostics::record(&mut row, probe, changed, &source, output));
        if let Err(error) = result {
            diagnostics::insert(&mut row, "error", Value::String(error))?;
        }
        rows.push(row);
    }
    Ok(rows)
}

/// Run each inert source mutation from `suite` with the reviewed `header` inside `directory`.
/// Return phase receipts without invoking rustc on these texts.
///
/// Each inert mutation must trigger the intended scanner finding before a clean restoration. See
/// [`source_control_receipts`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/probes/tests.rs).
///
/// # Errors
/// Reject I/O and scanner errors, retaining mismatched finding lists on the affected receipt.
fn source_checks(
    directory: &Path,
    header: &str,
    suite: &Controls,
) -> Result<Vec<Value>, String> {
    let path = directory.join("fixture/src/lib.rs");
    let mut rows = Vec::new();
    for case in &suite.source_cases {
        let expected = if case.label == "forbidden allow" {
            "forbidden allow attribute"
        } else {
            "forbidden expect attribute (no registered Clippy exceptions for this site)"
        };
        for phase in PHASES {
            let body = if phase == "mutation" {
                &case.body
            } else {
                &suite.documented
            };
            let digest = replace(&path, &format!("{header}{body}\n"))?;
            let source = super::read_bounded(&path)?.replace("\r\n", "\n");
            let issues = suppressions::source_findings("fixture/src/lib.rs", &source)?;
            let mut row = json!({"guard":"rust_suppressions.inspect","case":case.label,"phase":phase,"findings":issues,"source_sha256":digest});
            let valid = if phase == "mutation" {
                issues.iter().eq([expected])
            } else {
                issues.is_empty()
            };
            if !valid {
                diagnostics::insert(
                    &mut row,
                    "error",
                    Value::String(format!("{} {phase}: unexpected findings", case.label)),
                )?;
            }
            rows.push(row);
        }
    }
    Ok(rows)
}

/// Format, document and test only the restored `suite` example and `header` in `directory` under `environment`.
///
/// A changed manifest or incomplete example prevents the final execution. See
/// [`final_execution_requires_restoration`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/probes/tests.rs).
///
/// # Errors
/// Return changed source or manifest, tool and receipt failures. Diagnostic mismatches remain on their rows.
fn restored(
    directory: &Path,
    header: &str,
    suite: &Controls,
    environment: &BTreeMap<String, String>,
) -> Result<Vec<Value>, String> {
    let library = directory.join("fixture/src/lib.rs");
    let source = format!("{header}{}\n", suite.documented);
    let mut rows = Vec::new();
    for route in ["fmt", "doc", "test"] {
        if super::read_bounded(&directory.join("fixture/Cargo.toml"))?.replace("\r\n", "\n") != suite.package {
            return Err("fixture manifest was not restored".into());
        }
        if super::read_bounded(&library)?.replace("\r\n", "\n") != source {
            return Err("restoration changed the verified source".into());
        }
        let args = if route == "fmt" {
            vec!["cargo".into(), "fmt".into(), "--all".into()]
        } else {
            command(route)?
        };
        let probe = suite
            .probes
            .iter()
            .find(|item| item.route == route)
            .ok_or("missing restoration case")?;
        let output = process(directory, environment, &args)?;
        let mut row = json!({"phase":"restored-examples","command":args,"source_sha256":sha(&files::read(&library,MAX_BYTES,"restored example")?)});
        if let Err(error) = diagnostics::record(&mut row, probe, false, &source, output) {
            diagnostics::insert(&mut row, "error", Value::String(error))?;
        }
        rows.push(row);
    }
    Ok(rows)
}

/// Return the isolated probe environment for `directory` with the fixed compiler selected under `root`.
///
/// Hosted color defaults must still yield the expected documentation-only formatting difference. See
/// [`hosted_format_probe`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/probes/tests.rs).
///
/// # Errors
/// Reject unmatched compiler selection or non-UTF8 environment and path data.
fn environment(
    root: &Path,
    directory: &Path,
) -> Result<BTreeMap<String, String>, String> {
    let pin = matrix::toolchain(root, None)?;
    if pin != PIN {
        return Err("probe toolchain differs from the reviewed channel".into());
    }
    let mut values = matrix::environment(&pin, inherited()?);
    values.extend([
        (
            "CARGO_HOME".into(),
            path_text(&directory.join("cargo-home"))?.to_owned(),
        ),
        (
            "CARGO_TARGET_DIR".into(),
            path_text(&directory.join("target"))?.to_owned(),
        ),
    ]);
    Ok(values)
}

/// Run every pinned probe for checkout `root`, returning success only for 111 clean receipts.
/// `args` may select a new JSON file with `--report`.
///
/// Repeating the report option must leave existing evidence unchanged. See
/// [`reject_ambiguous_commands`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
///
/// # Errors
/// Return CLI, setup, mutation, verification, policy drift or receipt failures.
pub(crate) fn run(
    root: &Path,
    args: &[OsString],
) -> Result<(), String> {
    let mut words = args.iter();
    let report = match from_fn(|_| words.next()) {
        [None, None, None] => None,
        [Some(flag), Some(path), None] if flag == "--report" => Some(Path::new(path)),
        _ => return Err("usage: dashboard-tools probes [--report FILE]".into()),
    };
    let inputs = policies(root)?;
    let suite = controls()?;
    let temporary = Builder::new()
        .prefix("rust-probes-")
        .tempdir()
        .map_err(|error| error.to_string())?;
    let directory = temporary.path();
    let header = prepare(directory, &inputs, &suite)?;
    let env = environment(root, directory)?;
    let lock = process(
        directory,
        &env,
        &["cargo".into(), "generate-lockfile".into(), "--offline".into()],
    )?;
    if lock.code != 0_i32 || !lock.stderr.trim().is_empty() {
        return Err("offline lock generation failed".into());
    }
    let mut results = Vec::new();
    for probe in &suite.probes {
        let rows = tool_probe(directory, &header, &suite, probe, |argv| process(directory, &env, argv))?;
        let errors = rows.iter().filter(|row| row.get("error").is_some()).count();
        event(
            "probes",
            "case",
            format_args!("expected={} errors={errors}", probe.expected.join(",")),
        )?;
        results.extend(rows);
    }
    results.extend(source_checks(directory, &header, &suite)?);
    results.extend(restored(directory, &header, &suite, &env)?);
    temporary.close().map_err(|error| error.to_string())?;
    if inputs != policies(root)? {
        return Err("policy changed during probes".into());
    }
    if let Some(path) = report {
        let digests: BTreeMap<_, _> = inputs.iter().map(|(&name, bytes)| (name, sha(bytes))).collect();
        files::json(path, &json!({"inputs":digests,"results":results}), MAX_BYTES)?;
    }
    if results.len() != 111 || results.iter().any(|row| row.get("error").is_some()) {
        return Err("failed or incomplete compiler control receipts".into());
    }
    event(
        "probes",
        "verified",
        format_args!("tool_cases=29 source_cases=7 restored=3 receipts=111"),
    )
}
