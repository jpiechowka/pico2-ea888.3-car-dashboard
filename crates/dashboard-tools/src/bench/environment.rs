//! Private probes for the active compiler and effective Cargo settings.
use alloc::collections::BTreeMap;
use core::time::Duration;
use std::env::{self, consts};
use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, Output};

use dashboard_runner::{Options, run_stream};
use serde::Deserialize;

/// Cargo sections that can alter builds, dependency resolution, tools or output locations.
pub(crate) const CONFIG_KEYS: [&str; 9] = [
    "build", "target", "profile", "env", "paths", "patch", "source", "unstable", "include",
];
/// Environment prefixes rejected before consulting the compiler.
pub(crate) const ENV_PREFIXES: [&str; 8] = [
    "RUSTC",
    "RUSTFLAGS",
    "RUSTDOC",
    "CARGO_ENCODED_",
    "CARGO_BUILD_",
    "CARGO_PROFILE_",
    "CARGO_TARGET_",
    "CARGO_INCREMENTAL",
];

/// The repository's only accepted build configuration.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BuildSection {
    /// Settings directly below the build table.
    build: WarningPolicy,
}

/// No other setting may accompany the warnings policy.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WarningPolicy {
    /// Must be the literal value `deny`.
    warnings: String,
}

/// Return only the permitted identity variables in `entries`, never echoing values on failure.
///
/// Build overrides must be rejected without exposing their values. See
/// [`compiler_and_configuration_policy`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject compiler, wrapper, Cargo and Criterion output overrides or unreadable recorded values.
pub(super) fn checked_env<Entries>(entries: Entries) -> Result<BTreeMap<String, String>, String>
where
    Entries: IntoIterator<Item = (OsString, OsString)>,
{
    let mut recorded = BTreeMap::new();
    for (name, value) in entries {
        let key = name.to_string_lossy().to_ascii_uppercase();
        if key == "CRITERION_HOME" || (!value.is_empty() && ENV_PREFIXES.iter().any(|prefix| key.starts_with(prefix))) {
            return Err("unset benchmark compiler, output and Cargo configuration overrides".into());
        }
        if key == "RUSTUP_TOOLCHAIN"
            || ["RUSTFLAGS", "CARGO_PROFILE_BENCH_", "CARGO_ENCODED_RUSTFLAGS"]
                .iter()
                .any(|prefix| key.starts_with(prefix))
        {
            let text = value.into_string().map_err(|_value| "non-UTF8 toolchain identity")?;
            if recorded.insert(key, text).is_some() {
                return Err("duplicate benchmark identity variable".into());
            }
        }
    }
    Ok(recorded)
}

/// Return private stdout and stderr for `command`, including the real exit status.
///
/// A real platform query must return both a version and a CPU descriptor. See
/// [`native_snapshot_and_host_probes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Return a supervision failure without forwarding secret Cargo configuration diagnostics.
fn private(command: &mut Command) -> Result<Output, String> {
    run_stream(command, Options::default(), &mut |_, _| Ok(())).map_err(|error| format!("benchmark probe: {error}"))
}

/// Return UTF-8 stdout from `command`, with its trusted `role` in any failure message.
///
/// A real platform query must return both a version and a CPU descriptor. See
/// [`native_snapshot_and_host_probes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Return launch, supervision, nonzero exit, empty output or encoding failures.
fn query(
    command: &mut Command,
    role: &str,
) -> Result<String, String> {
    let result = private(command)?;
    if !result.status.success() || result.stdout.is_empty() {
        return Err(format!("{role} probe failed ({})", result.status));
    }
    String::from_utf8(result.stdout).map_err(|error| format!("{role} encoding: {error}"))
}

/// Return the accepted policy label for Cargo's `key` from its `success` status and private `stdout` and `stderr`.
///
/// Build overrides must be rejected without exposing their values. See
/// [`compiler_and_configuration_policy`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject unexpected configuration, missing warning denial or unrelated command failures.
pub(super) fn setting(
    key: &str,
    success: bool,
    stdout: &[u8],
    stderr: &[u8],
) -> Result<&'static str, String> {
    if key == "build" {
        let config = serde_json::from_slice::<BuildSection>(stdout);
        if success
            && stderr.iter().all(u8::is_ascii_whitespace)
            && config.is_ok_and(|settings| settings.build.warnings == "deny")
        {
            return Ok("warnings=deny");
        }
        return Err("benchmark capture requires the repository build warning policy".into());
    }
    if success || !str::from_utf8(stderr).is_ok_and(|text| text.contains(&format!("config value `{key}` is not set"))) {
        return Err(format!("benchmark capture requires default Cargo config for {key}"));
    }
    Ok("not set")
}

/// Return the effective Cargo policy labels for `host`, including ancestors, user settings and includes.
///
/// Probing a missing workspace cannot establish a trusted toolchain or revision. See
/// [`native_snapshot_and_host_probes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject overrides or configuration probe failures without recording raw settings.
pub(crate) fn configuration(host: &Path) -> Result<BTreeMap<String, String>, String> {
    let mut labels = BTreeMap::new();
    for key in CONFIG_KEYS {
        let result = private(Command::new("cargo").current_dir(host).args([
            "-Z",
            "unstable-options",
            "config",
            "get",
            key,
            "--format",
            "json",
        ]))?;
        let observed = setting(key, result.status.success(), &result.stdout, &result.stderr)?;
        if labels.insert(key.to_owned(), observed.to_owned()).is_some() {
            return Err("duplicate Cargo configuration section".into());
        }
    }
    Ok(labels)
}

/// Return the exact rustup compiler executable and verbose version selected under `host`.
///
/// Probing a missing workspace cannot establish a trusted toolchain or revision. See
/// [`native_snapshot_and_host_probes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject prohibited environment overrides, missing executables or failed toolchain probes.
pub(crate) fn compiler(host: &Path) -> Result<(String, String), String> {
    checked_env(env::vars_os()).map(drop)?;
    let selected = query(
        Command::new("rustup").current_dir(host).args(["which", "rustc"]),
        "rustup",
    )?;
    let path = selected.trim();
    if !Path::new(path).is_file() {
        return Err("rustup compiler is unavailable".into());
    }
    let version = query(Command::new(path).current_dir(host).arg("-Vv"), "rustc")?;
    Ok((path.to_owned(), version))
}

/// Return the platform descriptor and processor identity for matched host comparisons.
///
/// A real platform query must return both a version and a CPU descriptor. See
/// [`native_snapshot_and_host_probes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Return a failing OS probe or unavailable compiler identity.
pub(super) fn platform() -> Result<(String, String), String> {
    #[cfg(windows)]
    let version = query(Command::new("cmd.exe").args(["/d", "/c", "ver"]), "Windows version")?;
    #[cfg(not(windows))]
    let version = query(Command::new("uname").arg("-srm"), "kernel version")?;
    let cpu = env::var("PROCESSOR_IDENTIFIER").unwrap_or_else(|_missing| consts::ARCH.to_owned());
    Ok((format!("{} {}", consts::OS, version.trim()), cpu))
}

/// Return the Git HEAD for the source checkout `root` before capture.
///
/// Probing a missing workspace cannot establish a trusted toolchain or revision. See
/// [`native_snapshot_and_host_probes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject failed Git queries or noncanonical object names.
pub(super) fn revision(root: &Path) -> Result<String, String> {
    let result = run_stream(
        Command::new("git").current_dir(root).args(["rev-parse", "HEAD"]),
        Options {
            timeout: Duration::from_secs(15),
            ..Options::default()
        },
        &mut |_, _| Ok(()),
    )
    .map_err(|error| error.to_string())?;
    let line = str::from_utf8(&result.stdout)
        .map_err(|error| error.to_string())?
        .trim();
    if !result.status.success() || !matches!(line.len(), 40 | 64) || !line.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("missing benchmark Git revision".into());
    }
    Ok(line.to_owned())
}
