//! Parse [Cargo JSON Lines](https://doc.rust-lang.org/cargo/reference/external-tools.html).
//! Keep partial diagnostics on failure. Only complete, unambiguous records bind artifacts.
use alloc::collections::BTreeMap;
use core::time::Duration;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use dashboard_config_tools::build_options::CaptureOptions;
use dashboard_config_tools::clocks;
use dashboard_runner::{Options, Stream, run_stream};
use regex::Regex;
use serde_json::{Value, json};

use super::{ARM, Project, Request, io as failure, path_text};
use crate::{build_tools, event, evidence, files, sha};

/// Rendered output quota. Raw JSON and stderr have independent runner quotas.
const DIAGNOSTIC_LIMIT: usize = 256 * 1024;
/// Always reserve space for this marker in the UTF-8 output.
const END: &[u8] = b"[Cargo diagnostics truncated]\n";

/// Incremental Cargo rendering, independent of successful final metadata decoding.
struct Diagnostics<Writer> {
    /// Destination retained even on compilation failure.
    sink: Writer,
    /// Pending partial JSON row, bounded by the raw stream quota.
    row: Vec<u8>,
    /// Remaining bytes including the truncation marker.
    remaining: usize,
    /// Unicode controls and format characters other than allowed whitespace.
    control: Regex,
}
impl<Writer> Diagnostics<Writer>
where
    Writer: io::Write,
{
    /// Return a fresh bounded renderer for `sink`.
    ///
    /// Fragmented UTF-8 output must respect the retained byte limit. See
    /// [`dashboard::cargo::tests::bounded`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/cargo.rs).
    ///
    /// # Errors
    /// Return a failed Unicode filter construction.
    fn new(sink: Writer) -> Result<Self, String> {
        Ok(Self {
            sink,
            row: Vec::new(),
            remaining: DIAGNOSTIC_LIMIT,
            control: Regex::new(r"[\p{C}&&[^\n\t]]").map_err(|error| error.to_string())?,
        })
    }

    /// Consume one complete line, returning success for absent or unrelated diagnostics.
    ///
    /// Fragmented UTF-8 output must respect the retained byte limit. See
    /// [`dashboard::cargo::tests::bounded`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/cargo.rs).
    ///
    /// # Errors
    /// Return any output or logging error. A broken sink stops the owned compiler tree.
    fn line(&mut self) -> io::Result<()> {
        let record = evidence::parse(&self.row, "compiler message");
        self.row.clear();
        let Ok(value) = record else {
            return Ok(());
        };
        if value.get("reason").and_then(Value::as_str) != Some("compiler-message") {
            return Ok(());
        }
        if let Some(rendered) = value.pointer("/message/rendered").and_then(Value::as_str) {
            let clean = self.control.replace_all(rendered, "");
            for line in clean.lines() {
                let mut rest = line;
                loop {
                    let (piece, tail) = rest.split_at(rest.floor_char_boundary(2048.min(rest.len())));
                    let bytes = piece.len().saturating_add(1);
                    if bytes.saturating_add(END.len()) > self.remaining {
                        self.sink.write_all(END)?;
                        self.sink.flush()?;
                        self.remaining = 0;
                        event(
                            "dashboard-build",
                            "diagnostics",
                            format_args!("compiler diagnostics truncated at {DIAGNOSTIC_LIMIT} bytes"),
                        )
                        .map_err(io::Error::other)?;
                        return Ok(());
                    }
                    writeln!(self.sink, "{piece}")?;
                    self.sink.flush()?;
                    event("dashboard-build", "diagnostics", format_args!("{piece}")).map_err(io::Error::other)?;
                    self.remaining = self
                        .remaining
                        .checked_sub(bytes)
                        .ok_or_else(|| io::Error::other("diagnostic length"))?;
                    if tail.is_empty() {
                        break;
                    }
                    rest = tail;
                }
            }
        }
        Ok(())
    }

    /// Append bounded `chunk` to the pending row. Return success after publishing complete diagnostics.
    ///
    /// Fragmented UTF-8 output must respect the retained byte limit. See
    /// [`dashboard::cargo::tests::bounded`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/cargo.rs).
    ///
    /// # Errors
    /// Return a sink error immediately. Retain the private raw stream in the supervised result.
    fn push(
        &mut self,
        chunk: &[u8],
    ) -> io::Result<()> {
        for piece in chunk.split_inclusive(|&byte| byte == b'\n') {
            if self.remaining == 0 {
                break;
            }
            self.row.extend_from_slice(piece);
            if piece.last() == Some(&b'\n') {
                self.line()?;
            }
        }
        Ok(())
    }
}

/// Return Cargo argv for `request` with isolated `target`. Always expand the complete feature set.
///
/// Conflicting selectors must fail before any compiler launch. See
/// [`dashboard::tests::selectors`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/tests.rs).
///
/// # Errors
/// Return path encoding failures.
pub(super) fn arguments(
    request: &Request,
    target: &Path,
) -> Result<Vec<String>, String> {
    let mut args = [
        "cargo",
        "build",
        "--locked",
        "-p",
        "dashboard-pico2",
        "--release",
        "--target",
        ARM,
        "--target-dir",
        path_text(target)?,
        "--message-format=json",
        "--features",
    ]
    .map(str::to_owned)
    .to_vec();
    args.push(request.options.features.join(","));
    args.push("--no-default-features".into());
    Ok(args)
}

/// Run trusted Cargo `args` under `firmware` with explicit `variables`. Return exact
/// raw stdout after writing private evidence to `directory` and syncing its diagnostics.
///
/// Compiler failure retains raw diagnostics without a completed manifest. See
/// [`dashboard::tests::compiler_failure`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/tests.rs).
///
/// # Errors
/// Return cancellation, stream, timeout, nonzero or file errors. Retain any captured message prefix.
pub(super) fn execute(
    firmware: &Path,
    args: &[String],
    variables: &BTreeMap<String, String>,
    directory: &Path,
) -> Result<Vec<u8>, String> {
    let (program, parameters) = args.split_first().ok_or("missing compiler command")?;
    let mut command = Command::new(program);
    let compiler = command.current_dir(firmware).args(parameters).envs(variables);
    let file = File::create_new(directory.join("cargo-diagnostics.log")).map_err(failure)?;
    let mut diagnostics = Diagnostics::new(file)?;
    let result = run_stream(
        compiler,
        Options {
            timeout: Duration::from_mins(30),
            ..Options::default()
        },
        &mut |channel, bytes| {
            if channel == Stream::Stdout {
                diagnostics.push(bytes)
            } else {
                Ok(())
            }
        },
    );
    let raw = directory.join("cargo-messages.jsonl");
    let completed = match result {
        Ok(output) => output,
        Err(error) => {
            files::create(&raw, &error.stdout)?;
            files::create(&directory.join("cargo-stderr.log"), &error.stderr)?;
            return Err(format!("Cargo supervision: {error}"));
        }
    };
    files::create(&raw, &completed.stdout)?;
    files::create(&directory.join("cargo-stderr.log"), &completed.stderr)?;
    if !diagnostics.row.is_empty() {
        diagnostics.line().map_err(failure)?;
    }
    diagnostics.sink.sync_all().map_err(failure)?;
    if !completed.status.success() {
        return Err(format!(
            "Cargo failed ({}) inspect retained cargo-stderr.log and cargo-diagnostics.log",
            completed.status
        ));
    }
    Ok(completed.stdout)
}

/// One dashboard build-script producer and the binary compiled from the same package.
pub(super) struct Products {
    /// Verified in-tree executable selected by Cargo.
    pub executable: PathBuf,
    /// Build script `OUT_DIR` containing the generated files.
    pub directory: PathBuf,
    /// Unique environment values reported by Cargo.
    pub variables: BTreeMap<String, String>,
}

/// Return the regular generated `path` under `target` after checking lexical and resolved ancestry.
///
/// A changed build product or ambiguous producer must fail. See
/// [`dashboard::tests::generated`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/tests.rs).
///
/// # Errors
/// Reject nonabsolute, linked or unowned compiler outputs.
fn owned(
    target: &Path,
    path: &Path,
) -> Result<PathBuf, String> {
    if !path.is_absolute() || !path.starts_with(target) || path == target {
        return Err("compiler output outside private target".into());
    }
    let canonical = path.canonicalize().map_err(failure)?;
    let base = target.canonicalize().map_err(failure)?;
    if !canonical.starts_with(base) || super::external(&canonical)? != path {
        return Err("compiler output path changed during resolution".into());
    }
    Ok(path.to_owned())
}

/// Return named environment strings from `record` without accepting duplicates or non-pairs.
///
/// A changed build product or ambiguous producer must fail. See
/// [`dashboard::tests::generated`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/tests.rs).
///
/// # Errors
/// Return malformed and repeated build-script variables.
fn environment(record: &Value) -> Result<BTreeMap<String, String>, String> {
    let mut variables = BTreeMap::new();
    let rows = record
        .get("env")
        .and_then(Value::as_array)
        .ok_or("missing build script environment")?;
    for row in rows {
        let [key, value] =
            serde_json::from_value::<[String; 2]>(row.clone()).map_err(|_shape| "invalid Cargo environment pair")?;
        if variables.insert(key, value).is_some() {
            return Err("duplicate Cargo environment key".into());
        }
    }
    Ok(variables)
}

/// Return the unique products reported in `raw` for `firmware` under `target`.
///
/// A changed build product or ambiguous producer must fail. See
/// [`dashboard::tests::generated`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/tests.rs).
///
/// # Errors
/// Reject duplicate keys, partial messages, competing producers or missing success.
pub(super) fn products(
    raw: &[u8],
    firmware: &Path,
    target: &Path,
) -> Result<Products, String> {
    let manifest = firmware.join("pico2/Cargo.toml").canonicalize().map_err(failure)?;
    let mut artifact = None;
    let mut scripts = BTreeMap::new();
    let mut finished = false;
    for line in raw.split(|&byte| byte == b'\n').filter(|line| !line.is_empty()) {
        let record = evidence::parse(line, "Cargo output")?;
        if finished {
            return Err("Cargo output after completion".into());
        }
        match record.get("reason").and_then(Value::as_str) {
            Some("build-finished") => {
                if record.get("success").and_then(Value::as_bool) != Some(true) {
                    return Err("missing successful build".into());
                }
                finished = true;
            }
            Some("compiler-artifact") => {
                let path = Path::new(
                    record
                        .get("manifest_path")
                        .and_then(Value::as_str)
                        .ok_or("missing manifest path")?,
                );
                if path.canonicalize().map_err(failure)? != manifest
                    || record.pointer("/target/kind") != Some(&json!(["bin"]))
                {
                    continue;
                }
                let package = record
                    .get("package_id")
                    .and_then(Value::as_str)
                    .ok_or("missing package")?;
                let executable = record
                    .get("executable")
                    .and_then(Value::as_str)
                    .ok_or("missing executable")?;
                if record.pointer("/target/name").and_then(Value::as_str) != Some("pico2")
                    || record.pointer("/profile/test").and_then(Value::as_bool) != Some(false)
                    || package.is_empty()
                    || artifact
                        .replace((package.to_owned(), owned(target, Path::new(executable))?))
                        .is_some()
                {
                    return Err("ambiguous dashboard executable".into());
                }
            }
            Some("build-script-executed") => {
                let package = record
                    .get("package_id")
                    .and_then(Value::as_str)
                    .ok_or("missing script package")?;
                let variables = environment(&record)?;
                if variables.keys().any(|key| key.starts_with("DASHBOARD_")) {
                    let directory = record.get("out_dir").and_then(Value::as_str).ok_or("missing OUT_DIR")?;
                    if !scripts.is_empty()
                        || scripts
                            .insert(package.to_owned(), (owned(target, Path::new(directory))?, variables))
                            .is_some()
                    {
                        return Err("competing dashboard build scripts".into());
                    }
                }
            }
            Some("compiler-message") => {}
            _ => return Err("unknown Cargo output message".into()),
        }
    }
    let (package, executable) = artifact
        .filter(|_| finished)
        .ok_or("missing executable or build completion")?;
    let (directory, variables) = scripts.remove(&package).ok_or("missing matching dashboard producer")?;
    if !executable.is_file() || !build_tools::ordinary_directory(&directory)? {
        return Err("invalid build paths".into());
    }
    Ok(Products {
        executable,
        directory,
        variables,
    })
}

impl Products {
    /// Return success when generated `name` matches both `expected` bytes and the digest from `key`.
    ///
    /// A changed build product or ambiguous producer must fail. See
    /// [`dashboard::tests::generated`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/tests.rs).
    ///
    /// # Errors
    /// Reject redirected, missing, oversized or changed outputs.
    fn verify(
        &self,
        name: &str,
        key: &str,
        expected: &[u8],
    ) -> Result<(), String> {
        let file = owned(&self.directory, &self.directory.join(name))?;
        if files::read(&file, expected.len(), name)? != expected || self.variables.get(key) != Some(&sha(expected)) {
            return Err(format!(
                "generated {name} differs from accepted inputs or Cargo identity"
            ));
        }
        Ok(())
    }

    /// Compare generated bytes with `project` and independently recomputed `options`.
    /// Return clock metadata and both source files for the build archive.
    ///
    /// A changed build product or ambiguous producer must fail. See
    /// [`dashboard::tests::generated`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/tests.rs).
    ///
    /// # Errors
    /// Reject unsupported selections, wrong package output and mismatched hashes or bytes.
    pub(super) fn verify_all(
        &self,
        project: &Project,
        options: &CaptureOptions,
    ) -> Result<(Value, Vec<u8>, Vec<u8>), String> {
        let (source, metadata) = clocks::generate(
            options.normalized.requested.clock,
            &options.optimization,
            options.features.clone(),
        )?;
        self.verify("dashboard.eav", "DASHBOARD_CONFIG_SHA256", &project.eav)?;
        self.verify("startup_profile.bin", "DASHBOARD_STARTUP_SHA256", &project.profile)?;
        self.verify("startup_asset.bin", "DASHBOARD_STARTUP_ASSET_SHA256", &project.asset)?;
        self.verify("clock_profile.rs", "DASHBOARD_CLOCK_SOURCE_SHA256", &source)?;
        self.verify("clock_profile.json", "DASHBOARD_CLOCK_METADATA_SHA256", &metadata)?;
        Ok((
            json!({"out_dir":self.directory,"source_sha256":sha(&source),"metadata_sha256":sha(&metadata)}),
            source,
            metadata,
        ))
    }
}

#[cfg(test)]
mod tests {
    //! Incremental, redacted diagnostic sink tests.
    use std::io;

    use serde_json::json;

    use super::{Diagnostics, END};
    use crate::checks::{Checked as _, check, check_eq};

    /// Return the exact streamed fixture for `message` including an actual newline delimiter.
    fn diagnostic(message: &str) -> Vec<u8> {
        let mut bytes = json!({"reason":"compiler-message","message":{"rendered":message}})
            .to_string()
            .into_bytes();
        bytes.push(b'\n');
        bytes
    }

    /// Return any mismatch for partial UTF-8, ignored machine messages, control stripping or truncation.
    ///
    /// # Errors
    /// Return diagnostic sink or assertion errors.
    #[test]
    fn bounded() -> Result<(), String> {
        let mut rendered = Diagnostics::new(Vec::new())?;
        rendered
            .push(b"{\"reason\":\"compiler-artifact\",\"message\":{\"rendered\":\"private\"}}\n")
            .checked()?;
        check!(rendered.sink.is_empty());
        for byte in diagnostic("abc\u{001b}\r\u{202e}\u{03a9}\n") {
            rendered.push(&[byte]).checked()?;
        }
        check_eq!(rendered.sink.as_slice(), "abc\u{03a9}\n".as_bytes());
        rendered.remaining = END.len().saturating_add(5);
        rendered.push(&diagnostic("two\nmore")).checked()?;
        check!(rendered.sink.ends_with(END));
        let used = rendered.sink.len();
        rendered.push(&diagnostic("excess")).checked()?;
        check_eq!(rendered.sink.len(), used);
        Ok(())
    }

    /// Return an error if mid-diagnostic writer failures get silently dropped.
    ///
    /// # Errors
    /// Return a fixture mismatch.
    #[test]
    fn sink_error() -> Result<(), String> {
        let mut storage = [0_u8; 2];
        let mut rendered = Diagnostics::new(storage.as_mut_slice())?;
        let problem = rendered.push(&diagnostic("compiler failure")).err().checked()?;
        check_eq!(problem.kind(), io::ErrorKind::WriteZero);
        Ok(())
    }
}
