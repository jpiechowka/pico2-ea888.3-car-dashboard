//! Pinned compiler ABI, mutation and executable documentation checks.
use alloc::collections::BTreeMap;
use std::env;
use std::ffi::OsString;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use dashboard_runner::{Options, run_stream};
use flate2::read::MultiGzDecoder;
use serde_json::Value;

use crate::{event, evidence, files};

/// Compile a fixed `pattern` once for repeated item and snippet checks, returning a regex or syntax error.
///
/// Discovery must match a valid one-based source location on either supported path separator. See
/// [`definition_coordinates`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests.rs).
macro_rules! matcher {
    ($pattern:literal) => {{
        /// Shared immutable regular expression at this call site.
        static EXPRESSION: std::sync::LazyLock<Result<regex::Regex, regex::Error>> =
            std::sync::LazyLock::new(|| regex::Regex::new($pattern));
        EXPRESSION.as_ref().map_err(|error| error.to_string())
    }};
}

pub mod abi;
pub mod examples;
pub mod probes;

/// Exact compiler channel used by the fixture and documentation suites.
pub(crate) const PIN: &str = "nightly-2026-12-27";
/// Selected Cargo checks without enabling the duplicate-version group member.
pub(crate) const CARGO_CHECKS: [&str; 4] = [
    "cargo_common_metadata",
    "negative_feature_names",
    "redundant_feature_names",
    "wildcard_dependencies",
];
/// Language gates and the corresponding rustc lint names that require the gates.
pub(crate) const GATES: [(&str, &[&str]); 7] = [
    ("strict_provenance_lints", &["implicit_provenance_casts"]),
    ("multiple_supertrait_upcastable", &["multiple_supertrait_upcastable"]),
    ("must_not_suspend", &["must_not_suspend"]),
    (
        "non_exhaustive_omitted_patterns_lint",
        &["non_exhaustive_omitted_patterns"],
    ),
    (
        "supertrait_item_shadowing",
        &[
            "shadowing_supertrait_items",
            "resolving_to_items_shadowing_supertrait_items",
        ],
    ),
    ("marked_unchecked_type_aliases", &["unmarked_unchecked_type_aliases"]),
    ("unqualified_local_imports", &["unqualified_local_imports"]),
];
/// Maximum evidence size per file or example-driver stream in bytes, including decompressed data.
pub(crate) const MAX_BYTES: usize = 64 * 1024 * 1024;

/// Check the generated Clippy `flags` against the four reviewed Cargo denials.
///
/// The ABI and snippet producers each project the real host manifest. A whole-group flag would silently
/// reintroduce the duplicate-version lint.
///
/// # Errors
/// Return an omitted, duplicated or unintended flag.
#[cfg(test)]
fn check_cargo_levels(flags: &[String]) -> Result<(), String> {
    use crate::checks::{check, check_eq};

    for key in CARGO_CHECKS {
        let expected = format!("-Dclippy::{key}");
        let count = flags.iter().filter(|flag| flag.as_str() == expected).count();
        check_eq!(count, 1_usize, "expected exactly one {expected}");
    }
    for flag in flags {
        if let Some((_, name)) = flag.split_once("clippy::") {
            let key = name.replace('-', "_");
            check!(
                !matches!(key.as_str(), "cargo" | "multiple_crate_versions"),
                "unexpected {flag}"
            );
        }
    }
    Ok(())
}

/// Return the only element of `values`.
///
/// Two reported library archives cannot satisfy a single linker input. See
/// [`complete_success_only`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/abi/tests.rs).
///
/// # Errors
/// Reject missing or ambiguous observations with `role` as context.
fn one<Values>(
    values: Values,
    role: &str,
) -> Result<Values::Item, String>
where
    Values: IntoIterator,
{
    let mut items = values.into_iter();
    let item = items.next().ok_or_else(|| format!("missing {role}"))?;
    if items.next().is_some() {
        return Err(format!("ambiguous {role}"));
    }
    Ok(item)
}

/// Return the required member of `record` at `key`.
///
/// Incomplete or malformed artifact records cannot count as a successful Cargo build. See
/// [`complete_success_only`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/abi/tests.rs).
///
/// # Errors
/// Reject missing keys separately from explicit null.
fn field<'data>(
    record: &'data Value,
    key: &str,
) -> Result<&'data Value, String> {
    record.get(key).ok_or_else(|| format!("missing field {key}"))
}

/// Return the string at `key` in `record`.
///
/// Incomplete or malformed artifact records cannot count as a successful Cargo build. See
/// [`complete_success_only`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/abi/tests.rs).
///
/// # Errors
/// Reject missing or non-text fields.
fn text<'data>(
    record: &'data Value,
    key: &str,
) -> Result<&'data str, String> {
    field(record, key)?
        .as_str()
        .ok_or_else(|| format!("invalid string field {key}"))
}

/// Return the array at `key` in `record`.
///
/// Incomplete or malformed artifact records cannot count as a successful Cargo build. See
/// [`complete_success_only`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/abi/tests.rs).
///
/// # Errors
/// Reject missing or non-array fields.
fn array<'data>(
    record: &'data Value,
    key: &str,
) -> Result<&'data [Value], String> {
    field(record, key)?
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| format!("invalid array field {key}"))
}

/// Return owned strings in the supplied `values` in source order.
///
/// Incomplete or malformed artifact records cannot count as a successful Cargo build. See
/// [`complete_success_only`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/abi/tests.rs).
///
/// # Errors
/// Reject a non-string member.
fn strings(values: &[Value]) -> Result<Vec<String>, String> {
    values
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| "expected a string list".to_owned())
        })
        .collect()
}

/// Return each nonempty line from `source` as one unambiguous JSON object.
///
/// Only complete compiler events with the expected diagnostic and completion record can pass. See
/// [`diagnostic_identity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/probes/tests.rs).
///
/// # Errors
/// Reject malformed JSON, duplicate keys and non-object records.
fn json_lines(source: &str) -> Result<Vec<Value>, String> {
    source
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let value = evidence::parse(line.as_bytes(), "quality evidence")?;
            if !value.is_object() {
                return Err("unexpected JSON record".into());
            }
            Ok(value)
        })
        .collect()
}

/// Return UTF-8 data from `path`, decompressing concatenated gzip streams within the same 64 MiB limit.
///
/// A truncated gzip stream must fail even if the first test name was readable. See
/// [`verified_unit_names`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
///
/// # Errors
/// Reject invalid streams, excessive lengths and lossy text decoding.
pub(crate) fn read_bounded(path: &Path) -> Result<String, String> {
    let bytes = files::read(path, MAX_BYTES, "documentation evidence")?;
    let payload = if path.extension().is_some_and(|suffix| suffix == "gz") {
        let limit = u64::try_from(MAX_BYTES)
            .map_err(|error| error.to_string())?
            .saturating_add(1);
        let mut expanded = Vec::new();
        let size = MultiGzDecoder::new(bytes.as_slice())
            .take(limit)
            .read_to_end(&mut expanded)
            .map_err(|error| format!("gzip evidence: {error}"))?;
        if size > MAX_BYTES {
            return Err("documentation evidence bound exceeded".into());
        }
        expanded
    } else {
        bytes
    };
    String::from_utf8(payload).map_err(|error| format!("quality evidence UTF-8: {error}"))
}

/// Return `path` as UTF-8 for subprocess argv and receipts.
///
/// The real ARMv6-M check resolves the local toolchain and fixture before compiling the high-word example. See
/// [`compile_only_high_word`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/abi/tests.rs).
///
/// # Errors
/// Refuse unrepresentable paths rather than changing identity through replacement characters.
fn path_text(path: &Path) -> Result<&str, String> { path.to_str().ok_or_else(|| "non-UTF8 verification path".into()) }

/// Return the absolute filesystem identity of `path`, spelling ordinary Windows drive paths as Cargo does.
///
/// The real ARMv6-M check resolves the local toolchain and fixture before compiling the high-word example. See
/// [`compile_only_high_word`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/abi/tests.rs).
///
/// # Errors
/// Reject missing, inaccessible or unrepresentable paths.
fn resolved(path: &Path) -> Result<PathBuf, String> {
    let canonical = path
        .canonicalize()
        .map_err(|error| format!("verification path: {error}"))?;
    #[cfg(windows)]
    if let Some(value) = path_text(&canonical)?.strip_prefix("\\\\?\\") {
        if let Some(rest) = value.strip_prefix("UNC\\") {
            return Ok(PathBuf::from(format!("\\\\{rest}")));
        }
        return Ok(PathBuf::from(value));
    }
    Ok(canonical)
}

/// Return a UTF-8 snapshot of the inherited process environment for reviewed tool invocations.
///
/// The real ARMv6-M check resolves the local toolchain and fixture before compiling the high-word example. See
/// [`compile_only_high_word`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/abi/tests.rs).
///
/// # Errors
/// Reject unrepresentable variables without exposing their values.
fn inherited() -> Result<BTreeMap<String, String>, String> {
    env::vars_os()
        .map(|(key, value)| {
            Ok((
                key.into_string().map_err(|_bad| "non-UTF8 environment key")?,
                value.into_string().map_err(|_bad| "non-UTF8 environment value")?,
            ))
        })
        .collect()
}

/// Return the private output and status of trusted `argv` in `directory`, with exactly `environment` and
/// the timeout, stream caps and optional stdin of `options`.
///
/// The real ARMv6-M check resolves the local toolchain and fixture before compiling the high-word example. See
/// [`compile_only_high_word`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/abi/tests.rs).
///
/// # Errors
/// Return missing command, supervision or cleanup failures. Callers must check the actual exit status.
fn execute(
    argv: &[String],
    directory: &Path,
    environment: &BTreeMap<String, String>,
    options: Options<'_>,
) -> Result<Output, String> {
    let (program, arguments) = argv.split_first().ok_or("missing verification command")?;
    let mut child = Command::new(program);
    run_stream(
        child
            .args(arguments)
            .current_dir(directory)
            .env_clear()
            .envs(environment),
        options,
        &mut |_, _| Ok(()),
    )
    .map_err(|error| format!("verification command failed: {error}"))
}

/// Return the parsed TOML document in `bytes` as a typed JSON tree.
///
/// Changing a single inherited deny level invalidates the ABI policy. See
/// [`inherits_workspace_policy`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/abi/tests.rs).
///
/// # Errors
/// Reject malformed or duplicate TOML keys.
fn manifest(bytes: &[u8]) -> Result<Value, String> {
    toml::from_str(str::from_utf8(bytes).map_err(|error| error.to_string())?)
        .map_err(|error| format!("manifest: {error}"))
}

/// Locate the checkout containing the current workspace, returning its absolute path.
///
/// The real ARMv6-M check resolves the local toolchain and fixture before compiling the high-word example. See
/// [`compile_only_high_word`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/abi/tests.rs).
///
/// # Errors
/// Reject a working directory outside the dashboard checkout.
fn root() -> Result<PathBuf, String> {
    let cwd = env::current_dir().map_err(|error| error.to_string())?;
    let candidate = cwd
        .ancestors()
        .find(|ancestor| ancestor.join("docs/validation/rust-lint-inventory.json").is_file())
        .ok_or("run the quality command inside the dashboard checkout")?;
    resolved(candidate)
}

/// Run offline quality `tool` with its remaining native `args` and return verification status.
///
/// A conflicting selector must not overwrite previously recorded evidence. See
/// [`reject_ambiguous_commands`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
///
/// # Errors
/// Return argument, build, evidence and publication failures. No embedded binary is executed.
pub(crate) fn run(
    tool: &str,
    args: &[OsString],
) -> Result<(), String> {
    let repo = root()?;
    event("quality", "start", format_args!("tool={tool} pin={PIN}"))?;
    match tool {
        "abi" => abi::run(&repo, args)?,
        "examples" => examples::run(&repo, args)?,
        "probes" => probes::run(&repo, args)?,
        _ => return Err("expected abi, examples or probes".into()),
    }
    event("quality", "complete", format_args!("tool={tool}"))
}
