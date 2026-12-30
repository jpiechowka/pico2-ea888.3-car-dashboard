//! Isolated compiler environments, bounded process evidence and deterministic JSON receipts.
use alloc::collections::BTreeMap;
use core::fmt::Write as _;
use core::time::Duration;
use std::fs::{self, OpenOptions};
use std::io::{BufWriter, Error as IoError, Read as _, Write as _};
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;

use dashboard_runner::{Options, cancellation, run_stream};
use flate2::Compression;
use flate2::read::MultiGzDecoder;
use flate2::write::GzEncoder;
use regex::Regex;
use serde::Serialize;
use serde_json::json;

use super::plan::{metadata, strings};
use super::{Job, OUTPUT_LIMIT, Package, WORKSPACES};
use crate::{files, sha};

/// Complete bounded process observations. Failed supervision retains the available bytes.
#[derive(Debug)]
pub(crate) struct Capture {
    /// Native process status, absent when execution or supervision failed.
    pub code: Option<i32>,
    /// Original standard output bytes up to the configured per-channel bound.
    pub stdout: Vec<u8>,
    /// Original standard error bytes up to the configured per-channel bound.
    pub stderr: Vec<u8>,
    /// Independent supervision diagnostic, absent on a normal exit including nonzero exits.
    pub error: Option<String>,
}

/// Prepare a child environment from `original`, neutralizing inherited compiler and tool
/// overrides and explicitly selecting `pin`. No global environment mutation occurs.
///
/// Return explicit environment entries for the child process.
///
/// Inherited wrappers, build overrides and test settings cannot leak into a child. See
/// [`matrix::tests::child_isolation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
pub(crate) fn environment(
    pin: &str,
    mut original: BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let excluded = [
        "RUSTC",
        "RUSTFLAGS",
        "RUSTDOC",
        "CARGO_ENCODED_",
        "CARGO_BUILD_",
        "CARGO_PROFILE_",
        "CARGO_TARGET_",
        "CARGO_INCREMENTAL",
        "CARGO_FEATURE_",
        "CARGO_ALIAS_",
        "CARGO_UNSTABLE_",
        "CLIPPY_",
        "RUSTFMT",
        "DASHBOARD_",
        "BLE_PROBE_",
        "DEFMT_LOG",
        "RUST_TEST_",
        "RUSTUP_TOOLCHAIN",
        "CARGO_TERM_",
    ];
    original.retain(|name, _| {
        let upper = name.to_ascii_uppercase();
        !excluded.iter().any(|prefix| upper.starts_with(prefix))
    });
    original.extend(
        [
            ("RUSTUP_TOOLCHAIN", pin),
            ("CARGO_INCREMENTAL", "0"),
            ("RUSTC_WRAPPER", ""),
            ("RUSTC_WORKSPACE_WRAPPER", ""),
            ("CARGO_TERM_COLOR", "never"),
        ]
        .map(|(key, value)| (key.to_owned(), value.to_owned())),
    );
    original
}

/// Read a toolchain channel from Cargo `path`.
///
/// The workspace compiler pin is read from the dated toolchain file. See
/// [`matrix::tests::child_isolation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
///
/// # Errors
/// Return absent, unreadable or malformed channel declarations.
fn channel(path: &Path) -> Result<String, String> {
    let raw = files::read(path, 64 * 1024, "toolchain declaration")?;
    let value: toml::Value = toml::from_str(str::from_utf8(&raw).map_err(|error| error.to_string())?)
        .map_err(|_syntax| "malformed toolchain TOML")?;
    value
        .get("toolchain")
        .and_then(|table| table.get("channel"))
        .and_then(toml::Value::as_str)
        .map(String::from)
        .ok_or_else(|| "missing toolchain pin".into())
}

/// Return the verified dated nightly across `root` and all five workspace contexts.
/// A caller may explicitly select `override_pin` for planning or initial baselines.
///
/// An undated nightly override is rejected before planning. See
/// [`matrix::tests::child_isolation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
///
/// # Errors
/// Reject malformed channel names and conflicting workspace pins.
pub(crate) fn toolchain(
    root: &Path,
    override_pin: Option<&str>,
) -> Result<String, String> {
    let pin = if let Some(value) = override_pin {
        value.to_owned()
    } else {
        channel(&root.join("rust-toolchain.toml"))?
    };
    let allowed = Regex::new("^nightly-[0-9]{4}-[0-9]{2}-[0-9]{2}$").map_err(|error| error.to_string())?;
    if !allowed.is_match(&pin) {
        return Err("expected a dated nightly".into());
    }
    if override_pin.is_none() {
        for cwd in WORKSPACES {
            let path = root.join(cwd).join("rust-toolchain.toml");
            if path.try_exists().map_err(|error| error.to_string())? && channel(&path)? != pin {
                return Err(format!("inconsistent nightly pin in {cwd}"));
            }
        }
    }
    Ok(pin)
}

/// Return a compact, sorted, ASCII JSON line for serializable `value`, including one LF.
/// Non-ASCII scalars use UTF-16 escapes to match the historical plan and release digests.
///
/// Non-ASCII characters, including a supplementary code point, are emitted deterministically. See
/// [`matrix::tests::child_isolation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
///
/// # Errors
/// Return serialization or output formatting failures.
pub(crate) fn json_line<Payload>(value: &Payload) -> Result<String, String>
where
    Payload: Serialize + ?Sized,
{
    let tree = serde_json::to_value(value).map_err(|error| error.to_string())?;
    let text = serde_json::to_string(&tree).map_err(|error| error.to_string())?;
    let mut line = String::with_capacity(text.len());
    for scalar in text.chars() {
        if scalar < '\u{7f}' {
            line.push(scalar);
        } else {
            for code in scalar.encode_utf16(&mut [0_u16; 2]) {
                write!(line, "\\u{code:04x}").map_err(|error| error.to_string())?;
            }
        }
    }
    line.push('\n');
    Ok(line)
}

/// Store the exact stream `data` under `out` by SHA-256, returning its relative gzip filename.
/// Validate an existing stream before reusing the receipt.
///
/// A corrupted existing stream is rejected before reusing its digest. See
/// [`matrix::tests::receipts::logs`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/receipts.rs).
///
/// # Errors
/// Reject oversized records, changed compressed logs and read, write or finalization errors.
pub(crate) fn save_log(
    out: &Path,
    data: &[u8],
) -> Result<String, String> {
    if data.len() > OUTPUT_LIMIT {
        return Err("matrix stream exceeds byte limit".into());
    }
    let name = format!("logs/{}.gz", sha(data));
    let path = out.join(&name);
    let failure = |error: IoError| format!("matrix evidence stream: {error}");
    if path.try_exists().map_err(failure)? {
        if !path.symlink_metadata().map_err(failure)?.is_file() {
            return Err("matrix log is not a regular file".into());
        }
        let mut bytes = Vec::new();
        let limit = u64::try_from(OUTPUT_LIMIT)
            .map_err(|error| error.to_string())?
            .checked_add(1)
            .ok_or("log bound")?;
        let count = MultiGzDecoder::new(fs::File::open(&path).map_err(failure)?)
            .take(limit)
            .read_to_end(&mut bytes)
            .map_err(failure)?;
        if count != data.len() || bytes != data {
            return Err("changed matrix log".into());
        }
    } else {
        let file = fs::File::create_new(&path).map_err(failure)?;
        let mut encoder = GzEncoder::new(file, Compression::new(5));
        encoder.write_all(data).map_err(failure)?;
        encoder.finish().map_err(failure)?.sync_all().map_err(failure)?;
    }
    Ok(name)
}

/// Run trusted `argv` in `cwd` relative to `root`, using only the supplied `env`.
/// Return a bounded observation even on timeout, cancellation or output overflow.
///
/// An invalid compiler query and a missing working directory produce different observations. See
/// [`matrix::run::tests::observed_statuses`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/run/tests.rs).
pub(crate) fn execute(
    root: &Path,
    argv: &[String],
    cwd: &str,
    env: &BTreeMap<String, String>,
) -> Capture {
    let blocked = |error: String| {
        Capture {
            code: None,
            stdout: Vec::new(),
            stderr: Vec::new(),
            error: Some(error),
        }
    };
    let Some((program, parameters)) = argv.split_first() else {
        return blocked("missing command".into());
    };
    let cancelled = match cancellation() {
        Ok(flag) => flag,
        Err(error) => return blocked(error),
    };
    let limits = Options {
        timeout: Duration::from_mins(30),
        stdout_limit: OUTPUT_LIMIT,
        stderr_limit: OUTPUT_LIMIT,
        input: None,
        cancelled: Some(cancelled),
    };
    let mut launch = Command::new(program);
    let command = launch
        .args(parameters)
        .current_dir(root.join(cwd))
        .env_clear()
        .envs(env);
    match run_stream(command, limits, &mut |_channel, _bytes| Ok(())) {
        Ok(result) => {
            Capture {
                code: result.status.code(),
                stdout: result.stdout,
                stderr: result.stderr,
                error: None,
            }
        }
        Err(failure) => {
            let description = failure.to_string();
            Capture {
                code: None,
                stdout: failure.stdout,
                stderr: failure.stderr,
                error: Some(description),
            }
        }
    }
}

/// Return whether `text` contains an independent compiler, linker or Cargo warning or error.
///
/// Cargo, rustfmt, MSVC and LLD warnings invalidate clean process exits. See
/// [`matrix::tests::receipts::diagnostics`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests/receipts.rs).
///
/// # Errors
/// Return the regex compiler diagnostic if the reviewed expression is invalid.
pub(crate) fn warning(text: &str) -> Result<bool, String> {
    /// Compile once for the many Cargo lines in one verification process.
    static WARNING: OnceLock<Result<Regex, String>> = OnceLock::new();
    let pattern = WARNING.get_or_init(|| {
        Regex::new(concat!(
            r"(?im)^(?:\s*(?:warning|error|fatal error)(?:\[.*?\])?[: ]|.*?:\s*warning\s+(?:LNK|[A-Z])?\d+:",
            r"|.*?\b(?:rust-lld|ld|link(?:\.exe)?):\s*warning:)"
        ))
        .map_err(|error| error.to_string())
    });
    Ok(pattern.as_ref().map_err(Clone::clone)?.is_match(text))
}

/// Query host tool identities and all workspace members under `root` with expected
/// `pin` and a sanitized child `env`. Retain each observed stream under `out`.
///
/// Return the host triple and ordered Cargo package descriptions.
///
/// The first failed tool launch still leaves a preflight record with an explicit error. See
/// [`matrix::tests::preflight_failures`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
///
/// # Errors
/// Reject missing tools, warnings, malformed output, mismatched pins or unpersisted evidence.
pub(crate) fn inventory(
    root: &Path,
    pin: &str,
    out: &Path,
    env: &BTreeMap<String, String>,
) -> Result<(String, Vec<Package>), String> {
    let query = |cwd: &str, arguments: &[&str]| -> Result<Vec<u8>, String> {
        let argv = strings(arguments);
        let result = execute(root, &argv, cwd, env);
        let record = json!({"cwd":cwd,"argv":argv,"exit":result.code,"error":result.error,
            "stdout":save_log(out,&result.stdout)?,"stderr":save_log(out,&result.stderr)?});
        let mut log = OpenOptions::new()
            .append(true)
            .create(true)
            .open(out.join("preflight.jsonl"))
            .map_err(|error| error.to_string())?;
        log.write_all(json_line(&record)?.as_bytes())
            .map_err(|error| error.to_string())?;
        if result.code != Some(0_i32) || warning(&String::from_utf8_lossy(&result.stderr))? {
            return Err(format!(
                "matrix preflight failed in {cwd} for {}, see preflight.jsonl",
                argv.join(" ")
            ));
        }
        Ok(result.stdout)
    };
    let compiler = format!("+{pin}");
    let mut versions = BTreeMap::new();
    for (name, args) in [
        ("active", &["rustup", "show", "active-toolchain"][..]),
        ("rustc", &["rustc", &compiler, "-Vv"]),
        ("cargo", &["cargo", &compiler, "-Vv"]),
        ("rustdoc", &["rustdoc", &compiler, "--version"]),
        ("clippy", &["cargo", &compiler, "clippy", "--version"]),
        ("rustfmt", &["rustfmt", &compiler, "--version"]),
    ] {
        let version = String::from_utf8(query(".", args)?).map_err(|error| error.to_string())?;
        let _prior = versions.insert(name, version.trim().to_owned());
    }
    files::create(&out.join("versions.json"), json_line(&versions)?.as_bytes())?;
    let rustc = versions.get("rustc").ok_or("missing compiler identity")?;
    let mut hosts = rustc.lines().filter_map(|line| line.strip_prefix("host: "));
    let host = hosts.next().ok_or("missing compiler host triple")?;
    if host.is_empty()
        || hosts.next().is_some()
        || !host
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-'))
        || versions
            .get("active")
            .is_none_or(|value| !value.starts_with(&format!("{pin}-{host} ")))
    {
        return Err("rustup did not select the requested dated nightly".into());
    }
    let mut members = Vec::new();
    for cwd in WORKSPACES {
        let bytes = query(
            cwd,
            &[
                "cargo",
                &compiler,
                "metadata",
                "--locked",
                "--format-version",
                "1",
                "--no-deps",
            ],
        )?;
        members.extend(metadata(root, cwd, &bytes)?);
    }
    Ok((host.to_owned(), members))
}

/// Write a new deterministic plan under `out` for `pin`, `host`, `packages`
/// and `jobs`, preserving whether `partial` execution was selected.
///
/// A second write cannot overwrite the inventory or jobs selected by the first run. See
/// [`matrix::tests::metadata_inventory`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
///
/// # Errors
/// Return serialization and I/O errors. An interrupted write leaves an incomplete plan.
pub(crate) fn plan(
    out: &Path,
    pin: &str,
    host: &str,
    packages: &[Package],
    jobs: &[Job],
    partial: bool,
) -> Result<(), String> {
    let header = json!({"schema":1_u8,"pin":pin,"host":host,"partial":partial,"packages":packages,"count":jobs.len()});
    let prefix = json_line(&header)?;
    let document = prefix.strip_suffix("}\n").ok_or("invalid plan header")?;
    let failure = |error: IoError| format!("write verification plan: {error}");
    let mut file = BufWriter::new(fs::File::create_new(out.join("plan.json")).map_err(failure)?);
    writeln!(file, "{document},\"jobs\":[").map_err(failure)?;
    for (index, job) in jobs.iter().enumerate() {
        if index != 0 {
            file.write_all(b",").map_err(failure)?;
        }
        file.write_all(json_line(job)?.as_bytes()).map_err(failure)?;
    }
    file.write_all(b"]}\n").and_then(|()| file.flush()).map_err(failure)
}
