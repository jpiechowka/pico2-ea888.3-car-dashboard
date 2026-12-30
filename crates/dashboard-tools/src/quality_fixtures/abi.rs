//! Compile-only ARMv6-M fixture and independently checked HAL archive selection. No device runner is invoked.
use alloc::collections::BTreeMap;
use core::array::from_fn;
use core::fmt::Write as _;
use core::time::Duration;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};

use dashboard_runner::Options;
use serde_json::{Value, json};
use tempfile::Builder;

use super::{
    CARGO_CHECKS,
    MAX_BYTES,
    PIN,
    array,
    examples,
    execute,
    field,
    inherited,
    manifest,
    one,
    path_text,
    read_bounded,
    resolved,
    strings,
    text,
};
use crate::{evidence, files, matrix, output, sha, suppressions};

#[cfg(test)]
mod tests;

/// Separate link-only target for the RP2040 ABI regression.
const TARGET: &str = "thumbv6m-none-eabi";
/// Host-relative fixture path and object stem.
const FIXTURE: &str = "host/tests/fixtures/rp2040_di_abi.rs";
/// Retained HAL package used only by the external link step.
const HAL: &str = "firmware/vendor/embassy-rp";
/// Only the exact four-feature RP2040 library may satisfy this check.
const FEATURES: [&str; 4] = ["intrinsics", "rom-func-cache", "rom-v2-intrinsics", "rp2040"];
/// The real binary and its unsafe calling example are linted together but never executed.
const MODULE: &str = r#"
/// Compile the example against this binary's actual entry point.
mod documented_usage {
    /// Check that bit 32 reaches all three double-word routines.
    ///
    /// # Safety
    ///
    /// Requires the same RP2040 ROM and ARM runtime as the entry point.
    /// This symbol exists only in metadata and has no startup environment.
    ///
    /// # Panics
    ///
    /// Panics if the total differs from the expected full-width count.
    #[unsafe(no_mangle)]
    unsafe extern "C" fn verify_high_word() {
"#;

/// Return Cargo's canonical local package identity for absolute HAL `path` and `version`.
///
/// A registry package cannot supply the archive of the checked-out HAL. See
/// [`rejects_other_builds`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/abi/tests.rs).
///
/// # Errors
/// Reject non-UTF8 or unrepresentable path segments.
fn package_id(
    path: &Path,
    version: &str,
) -> Result<String, String> {
    let normalized = path_text(path)?.replace('\\', "/");
    let mut uri = String::from("path+file://");
    if !normalized.starts_with('/') {
        uri.push('/');
    }
    for (index, byte) in normalized.bytes().enumerate() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) || (cfg!(windows) && index == 1 && byte == b':') {
            uri.push(char::from(byte));
        } else {
            write!(uri, "%{byte:02X}").map_err(|error| error.to_string())?;
        }
    }
    Ok(format!("{uri}#{version}"))
}

/// Select the single RP2040 archive from `record`, returning a verified absolute path under `target`
/// for the HAL checked out in `root`.
///
/// A library from the wrong architecture or an empty archive must fail selection. See
/// [`bounds_and_format`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/abi/tests.rs).
///
/// # Errors
/// Reject stale or foreign package, target, profile, feature, filename and archive evidence.
fn archive(
    root: &Path,
    target: &Path,
    record: &Value,
) -> Result<PathBuf, String> {
    let hal = root.join(HAL);
    let manifest_path = hal.join("Cargo.toml");
    let data = manifest(&files::read(&manifest_path, MAX_BYTES, "HAL manifest")?)?;
    let package = field(&data, "package")?;
    let profile = field(record, "profile")?;
    let library = field(record, "target")?;
    let mut features = strings(array(record, "features")?)?;
    features.sort_unstable();
    if text(record, "package_id")? != package_id(&hal, text(package, "version")?)?
        || Path::new(text(record, "manifest_path")?) != manifest_path
        || Path::new(text(library, "src_path")?) != hal.join("src/lib.rs")
        || field(library, "kind")? != &json!(["lib"])
        || field(library, "crate_types")? != &json!(["lib"])
        || text(library, "edition")? != text(package, "edition")?
        || !field(record, "executable")?.is_null()
        || text(profile, "opt_level")? != "3"
        || ["test", "debug_assertions", "overflow_checks"]
            .iter()
            .any(|key| profile.get(key).and_then(Value::as_bool) != Some(false))
        || features != FEATURES
    {
        return Err("unexpected RP2040 HAL source, target, profile or features".into());
    }
    let paths = strings(array(record, "filenames")?)?;
    let path = one(
        paths
            .iter()
            .map(Path::new)
            .filter(|path| path.extension().is_some_and(|ext| ext == "rlib")),
        "HAL .rlib",
    )?;
    let valid = matcher!(r"^libembassy_rp(?:-[0-9a-f]{16})?\.rlib$")?;
    if !path.is_absolute()
        || path.components().any(|part| part == Component::ParentDir)
        || path_text(path)?.chars().any(char::is_control)
        || !path.starts_with(target.join(TARGET).join("release"))
        || !path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| valid.is_match(name))
        || path.is_symlink()
        || !path.is_file()
        || resolved(path)? != path
    {
        return Err("untrusted HAL archive path".into());
    }
    let mut header = [0_u8; 9];
    File::open(path)
        .and_then(|mut file| file.read_exact(&mut header))
        .map_err(|error| format!("invalid HAL archive header: {error}"))?;
    if !header.starts_with(b"!<arch>\n") {
        return Err("invalid HAL archive header".into());
    }
    Ok(path.to_owned())
}

/// Validate Cargo's complete JSONL `receipt` and return the selected library for this `root`.
///
/// An earlier successful artifact cannot mask a later failed or repeated completion. See
/// [`complete_success_only`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/abi/tests.rs).
///
/// # Errors
/// Reject redirects, malformed records, duplicate keys, diagnostics or absent, repeated or late completion.
fn hal_artifact(
    root: &Path,
    receipt: &Path,
) -> Result<PathBuf, String> {
    if receipt.is_symlink() || !receipt.is_file() {
        return Err("missing or redirected Cargo receipt".into());
    }
    let mut selected = None;
    let mut complete = false;
    for line in read_bounded(receipt)?.lines() {
        if complete {
            return Err("extra Cargo record after build completion".into());
        }
        let record = evidence::parse(line.as_bytes(), "Cargo evidence")?;
        match text(&record, "reason")? {
            "build-finished" => {
                if field(&record, "success")?.as_bool() != Some(true) {
                    return Err("unsuccessful HAL build".into());
                }
                complete = true;
            }
            "compiler-artifact" => {
                if text(field(&record, "target")?, "name")? == "embassy_rp" && selected.replace(record).is_some() {
                    return Err("ambiguous HAL library records".into());
                }
            }
            "compiler-message" => {
                if matches!(
                    text(field(&record, "message")?, "level")?,
                    "warning" | "error" | "failure-note"
                ) {
                    return Err("unexpected HAL compiler diagnostic".into());
                }
            }
            "build-script-executed" => {}
            _ => return Err("unrecognized HAL Cargo event".into()),
        }
    }
    if !complete {
        return Err("missing successful HAL build completion".into());
    }
    let target = resolved(receipt)?
        .parent()
        .ok_or("missing HAL artifact directory")?
        .to_owned();
    archive(root, &target, &selected.ok_or("missing HAL artifact")?)
}

/// Return a Clippy-only translation unit combining `source` with its exact extracted no-run `metadata`.
///
/// A low-word operand cannot replace bit 32, even when the displayed and extracted code agree. See
/// [`compile_only_high_word`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/abi/tests.rs).
///
/// # Errors
/// Reject unmatched snippets, hidden examples, missing visible calls, wrong high words or incorrect bit counts.
fn example_source(
    source: &[u8],
    metadata: &[u8],
) -> Result<Vec<u8>, String> {
    let data = evidence::parse(metadata, "ABI doctest output")?;
    let case = one(examples::discover(&data, "2024")?, "ABI doctest")?;
    let raw = str::from_utf8(source).map_err(|error| error.to_string())?;
    let docs = suppressions::lex(raw)?
        .into_iter()
        .filter(|token| token.kind == "doc")
        .map(|token| token.text.strip_prefix(' ').unwrap_or(&token.text).to_owned())
        .collect::<Vec<_>>()
        .join("\n");
    let block = one(examples::blocks(&docs, false)?, "ABI block")?;
    if !case.problems.is_empty()
        || case.negative
        || !case.compile_only
        || !case.name.contains(" - count_bits (line ")
        || !block.example
        || case.info != block.info
        || case.code != block.compiled()
    {
        return Err("expected a matching no_run entry-point example".into());
    }
    let code: String = suppressions::lex(&block.displayed())?
        .into_iter()
        .filter(|token| matches!(token.kind, "ident" | "punct"))
        .map(|token| token.text)
        .collect();
    let captured = matcher!(r"let(\w+)=unsafe\{count_bits\((0x[0-9a-fA-F_]+)\)\};assert_eq!\((\w+),([\d_]+)_i32,")?
        .captures(&code)
        .ok_or("missing visible ABI call and result assertion")?;
    let (_, [binding, operand, compared, expected]) = captured.extract();
    if binding != compared {
        return Err("wrong ABI result binding".into());
    }
    let value = u64::from_str_radix(&operand.trim_start_matches("0x").replace('_', ""), 16)
        .map_err(|error| error.to_string())?;
    if value != 1_u64 << 32_i32 {
        return Err("the ABI example must isolate bit 32".into());
    }
    let total = (value & 0xFFFF_FFFF)
        .count_ones()
        .saturating_add(value.count_ones())
        .saturating_add(value.leading_zeros())
        .saturating_add(value.trailing_zeros());
    if expected.replace('_', "").parse::<u32>() != Ok(total) {
        return Err("incorrect ABI example bit count".into());
    }
    Ok(format!("{raw}{MODULE}{}\n    }}\n}}\n", case.code).into_bytes())
}

/// Return rustc, Clippy and rustdoc flags from the workspace-inheriting host `bytes` in Cargo priority order.
///
/// Warnings must precede individual denies when inheriting the host policy. See
/// [`inherits_workspace_policy`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/abi/tests.rs).
///
/// # Errors
/// Reject missing, weakened or unknown lint configuration, edition or inheritance.
fn lint_flags(bytes: &[u8]) -> Result<BTreeMap<&'static str, Vec<String>>, String> {
    let data = manifest(bytes)?;
    if field(&data, "lints")? != &json!({"workspace":true}) || text(field(&data, "package")?, "edition")? != "2024" {
        return Err("the ARM ABI fixture requires reviewed host lint inheritance and edition".into());
    }
    let tables = field(field(&data, "workspace")?, "lints")?;
    let mut policies = BTreeMap::new();
    for (tool, required) in [
        ("rust", vec!["warnings", "missing_docs", "unsafe_op_in_unsafe_fn"]),
        (
            "clippy",
            vec!["all", "pedantic", "nursery"]
                .into_iter()
                .chain(CARGO_CHECKS)
                .collect(),
        ),
        ("rustdoc", vec!["all", "missing_doc_code_examples"]),
    ] {
        let table = field(tables, tool)?.as_object().ok_or("invalid lint table")?;
        if required.iter().any(|name| !table.contains_key(*name)) {
            return Err(format!("{tool} missing required denies"));
        }
        let mut flags = Vec::new();
        for (name, spec) in table {
            let level = if let Some(value) = spec.as_str() {
                value
            } else {
                if !spec.as_object().is_some_and(|fields| {
                    fields
                        .keys()
                        .all(|key| matches!(key.as_str(), "level" | "priority" | "check-cfg"))
                }) {
                    return Err(format!("unrecognized {tool} lint settings for {name}"));
                }
                text(spec, "level")?
            };
            let priority = match spec.get("priority") {
                None => 0_i64,
                Some(value) => value.as_i64().ok_or("invalid lint priority")?,
            };
            let prefix = match level {
                "deny" => "-D",
                "forbid" => "-F",
                _ => return Err(format!("invalid or weakened {tool} lint {name}")),
            };
            let lint = if tool == "rust" {
                name.clone()
            } else {
                format!("{tool}::{name}")
            };
            flags.push((priority, format!("{prefix}{lint}")));
            if let Some(predicates) = spec.get("check-cfg") {
                if lint != "unexpected_cfgs" {
                    return Err("unexpected check-cfg setting".into());
                }
                for predicate in strings(predicates.as_array().ok_or("expected check-cfg array")?)? {
                    flags.push((priority, format!("--check-cfg={predicate}")));
                }
            }
        }
        flags.sort_unstable();
        policies.extend([(tool, flags.into_iter().map(|(_, value)| value).collect())]);
    }
    Ok(policies)
}

/// Per-run evidence with disjoint captures for every tool.
struct Verification {
    /// Absolute host workspace.
    host: PathBuf,
    /// Reviewed binary fixture.
    fixture: PathBuf,
    /// Fresh output directory.
    out: PathBuf,
    /// Isolated effective compiler environment.
    environment: BTreeMap<String, String>,
    /// Receipt rows in execution order.
    commands: Vec<Value>,
    /// Every failed stage, including extent checks.
    failures: Vec<String>,
}

impl Verification {
    /// Run one pinned `step` with `args` and optional metadata-only `input`, returning captured stdout.
    ///
    /// A low-word operand cannot replace bit 32, even when the displayed and extracted code agree. See
    /// [`compile_only_high_word`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/abi/tests.rs).
    ///
    /// # Errors
    /// Reject supervision and evidence failures. Ordinary tool failures remain in the final receipt.
    fn stage(
        &mut self,
        step: &str,
        args: &[String],
        input: Option<&[u8]>,
    ) -> Result<Vec<u8>, String> {
        let mut command = vec!["rustup".into(), "run".into(), PIN.into()];
        command.extend_from_slice(args);
        command.push(if input.is_some() {
            "-".into()
        } else {
            path_text(&self.fixture)?.to_owned()
        });
        let result = execute(
            &command,
            &self.host,
            &self.environment,
            Options {
                timeout: Duration::from_secs(180),
                input,
                ..Options::default()
            },
        )?;
        for (channel, bytes) in [("stdout", &result.stdout), ("stderr", &result.stderr)] {
            files::create(&self.out.join(format!("{step}.{channel}")), bytes)?;
        }
        let mut receipt = json!({"step":step,"command":command,"status":result.status.code()});
        if let Some(data) = input {
            receipt
                .as_object_mut()
                .ok_or("invalid ABI receipt")?
                .extend([("stdin_sha256".into(), Value::String(sha(data)))]);
        }
        self.commands.push(receipt);
        if !result.status.success()
            || matcher!(r"(?m)^\s*warning(?:\[.*?\])?:")?.is_match(&String::from_utf8_lossy(&result.stderr))
        {
            self.failures.push(step.to_owned());
        }
        Ok(result.stdout)
    }

    /// Check each ABI gate for `source` under the exact lint `policy`, returning after every ordinary tool status.
    ///
    /// A low-word operand cannot replace bit 32, even when the displayed and extracted code agree. See
    /// [`compile_only_high_word`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/abi/tests.rs).
    ///
    /// # Errors
    /// Return missing tool policies, I/O or supervision failures.
    fn tools(
        &mut self,
        source: &[u8],
        policy: &BTreeMap<&str, Vec<String>>,
    ) -> Result<(), String> {
        let mut common = [
            "--edition=2024",
            "--crate-name",
            "rp2040_di_abi",
            "--target",
            TARGET,
            "-Copt-level=2",
            "-Cpanic=abort",
        ]
        .map(str::to_owned)
        .to_vec();
        common.extend_from_slice(policy.get("rust").ok_or("missing rustc flags")?);
        let mut clippy = vec!["clippy-driver".to_owned()];
        clippy.extend_from_slice(&common);
        clippy.extend_from_slice(policy.get("clippy").ok_or("missing Clippy flags")?);
        clippy.extend([
            "--emit=metadata".into(),
            "--out-dir".into(),
            path_text(&self.out)?.to_owned(),
        ]);
        let mut documentation = vec!["rustdoc".to_owned()];
        documentation.extend_from_slice(&common);
        documentation.extend_from_slice(policy.get("rustdoc").ok_or("missing rustdoc flags")?);
        let config = self.host.parent().ok_or("invalid host directory")?.join("rustfmt.toml");
        self.stage(
            "format",
            &[
                "rustfmt".into(),
                "--check".into(),
                "--edition=2024".into(),
                "--config-path".into(),
                path_text(&config)?.to_owned(),
            ],
            None,
        )
        .map(drop)?;
        self.stage("clippy", &clippy, None).map(drop)?;
        let mut object = vec!["rustc".to_owned()];
        object.extend(common);
        object.extend([
            "--emit=obj".into(),
            "-o".into(),
            path_text(&self.out.join("probe.o"))?.to_owned(),
        ]);
        self.stage("object", &object, None).map(drop)?;
        for mode in ["public", "private"] {
            let mut command = documentation.clone();
            if mode == "private" {
                command.push("--document-private-items".into());
            }
            command.extend(["-o".into(), path_text(&self.out.join(mode))?.to_owned()]);
            self.stage(mode, &command, None).map(drop)?;
            let page = self.out.join(mode).join("rp2040_di_abi/index.html");
            if !page.metadata().is_ok_and(|meta| meta.is_file() && meta.len() != 0) {
                self.failures.push(format!("missing {mode} documentation"));
            }
        }
        documentation.extend(["-Zunstable-options".into(), "--output-format=doctest".into()]);
        let extraction = self.stage("extraction", &documentation, None)?;
        if !self.failures.iter().any(|failure| failure == "extraction") {
            match example_source(source, &extraction) {
                Ok(example) => self.stage("example-clippy", &clippy, Some(&example)).map(drop)?,
                Err(error) => self.failures.push(format!("example extraction: {error}")),
            }
        }
        Ok(())
    }
}

/// Verify only the fixed ABI fixture from `root`, returning success after checking the object and receipts in `out`.
///
/// A low-word operand cannot replace bit 32, even when the displayed and extracted code agree. See
/// [`compile_only_high_word`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/abi/tests.rs).
///
/// # Errors
/// Reject source drift, any failed stage or an object other than ELF32 little-endian relocatable ARM.
/// The caller owns the fresh directory. Failed commands leave their streams and receipts for diagnosis.
fn verify(
    root: &Path,
    out: &Path,
) -> Result<(), String> {
    let host = root.join("host");
    let fixture = root.join(FIXTURE);
    if fixture.is_symlink() || resolved(&fixture)? != fixture {
        return Err("unexpected ABI source path".into());
    }
    let pin = matrix::toolchain(root, None)?;
    if pin != PIN {
        return Err("unexpected compiler pin".into());
    }
    let mut environment = matrix::environment(&pin, inherited()?);
    environment.extend([
        ("CARGO_MANIFEST_DIR".into(), path_text(&host)?.to_owned()),
        ("CARGO_TARGET_DIR".into(), path_text(&out.join("target"))?.to_owned()),
    ]);
    let source = files::read(&fixture, MAX_BYTES, "ABI source")?;
    let path = host.join("Cargo.toml");
    let bytes = files::read(&path, MAX_BYTES, "ABI policy")?;
    let mut run = Verification {
        host,
        fixture,
        out: out.to_owned(),
        environment,
        commands: Vec::new(),
        failures: Vec::new(),
    };
    run.tools(&source, &lint_flags(&bytes)?)?;
    let object = files::read(&out.join("probe.o"), MAX_BYTES, "ABI object");
    if !object
        .as_ref()
        .is_ok_and(|data| data.starts_with(b"\x7fELF\x01\x01") && data.get(16..20) == Some(b"\x01\x00\x28\x00"))
    {
        run.failures.push("missing or unexpected ABI object format".into());
    }
    if files::read(&run.fixture, MAX_BYTES, "ABI source")? != source
        || files::read(&path, MAX_BYTES, "ABI policy")? != bytes
    {
        run.failures
            .push("fixture or manifest changed during verification".into());
    }
    let receipt = json!({"source_sha256":sha(&source),"manifest_sha256":sha(&bytes),"commands":run.commands,"failures":run.failures});
    files::json(&out.join("result.json"), &receipt, MAX_BYTES)?;
    if !run.failures.is_empty() {
        return Err(format!("ARM ABI source checks failed: {}", run.failures.join(", ")));
    }
    Ok(())
}

/// Check the fixture in `root` or select one HAL archive from `args`. Return success after the selected operation.
///
/// An existing ABI output path is never reused as an evidence directory. See
/// [`reject_ambiguous_commands`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
///
/// # Errors
/// Return argument, artifact, process or output errors. No target code executes or flashes.
pub(crate) fn run(
    root: &Path,
    args: &[OsString],
) -> Result<(), String> {
    let mut words = args.iter();
    match from_fn(|_| words.next()) {
        [None, None, None] => {
            let directory = Builder::new()
                .prefix("rp2040-abi-")
                .tempdir()
                .map_err(|error| error.to_string())?;
            verify(root, &resolved(directory.path())?)?;
            directory.close().map_err(|error| error.to_string())
        }
        [Some(mode), Some(path), None] if mode == "--hal-artifact" => {
            output(path_text(&hal_artifact(root, Path::new(path))?)?.as_bytes())
        }
        [Some(mode), Some(path), None] if mode == "--out" => {
            let out = Path::new(path);
            if out.as_os_str().is_empty() || out.try_exists().map_err(|error| error.to_string())? {
                return Err("ABI output directory must be new".into());
            }
            fs::create_dir_all(out).map_err(|error| error.to_string())?;
            verify(root, &resolved(out)?)
        }
        _ => Err("usage: dashboard-tools abi [--out DIR | --hal-artifact FILE]".into()),
    }
}
