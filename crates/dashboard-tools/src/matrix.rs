//! Generate and run the pinned cross-workspace Rust verification matrix.
//! Commands originate from the live checkout. Stored plans are evidence only.
//!
//! No firmware or browser runner is selected for cross-target tests.
use alloc::collections::BTreeMap;
use std::ffi::OsString;
use std::io::Error as IoError;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{env, fs};

use crate::{event, files, output};

pub mod evaluate;
pub mod externs;
pub mod io;
pub mod plan;
pub mod run;
#[cfg(test)]
mod tests;

pub(crate) use self::externs::{coverage, documentation_externs, require_completion};
pub(crate) use self::io::{Capture, environment, execute, inventory, json_line, plan, save_log, toolchain, warning};
pub(crate) use self::plan::{Job, Package, complete_plan};
pub(crate) use self::run::verify;

/// Stable metadata and format order across the five Cargo workspaces.
pub(crate) const WORKSPACES: [&str; 5] = [".", "host", "configurator", "studio-helper", "firmware"];
/// Dashboard firmware package.
pub(crate) const PICO: &str = "dashboard-pico2";
/// Standalone BLE utilities built independently of the dashboard.
pub(crate) const PROBE: &str = "dashboard-ble-probe";
/// Cortex-M33 hard-float compiler target.
pub(crate) const ARM: &str = "thumbv8m.main-none-eabihf";
/// Browser compiler target.
pub(crate) const WASM: &str = "wasm32-unknown-unknown";
/// Maximum uncompressed bytes per observed child stream.
pub(crate) const OUTPUT_LIMIT: usize = 64 * 1024 * 1024;
/// Supported command-line forms, intentionally excluding externally supplied command vectors.
const USAGE: &str = "usage: dashboard-tools matrix plan|baseline|strict [--pin DATED_NIGHTLY] [--out NEW_DIR] [--only \
                     GLOB]... [--shard I/N]";

/// Local plan and execution options.
struct Options {
    /// Planning only, initial baseline or strict candidate.
    mode: String,
    /// Optional dated nightly for planning and baselines.
    pin: Option<String>,
    /// Exclusive evidence directory, generated when omitted.
    out: Option<PathBuf>,
    /// Case-sensitive job label filters.
    only: Vec<String>,
    /// One-based partition number and count.
    shard: String,
}

/// Parse `args` with exact option names. Preserve native output directory spelling.
///
/// Return the mode, toolchain, selection and evidence options.
///
/// An explicit compiler override is rejected for strict verification. See
/// [`matrix::tests::child_isolation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
///
/// # Errors
/// Reject missing arguments, duplicate scalar options and a compiler override in strict mode.
fn options(args: &[OsString]) -> Result<Options, String> {
    let mut mode = None;
    let mut pin = None;
    let mut out = None;
    let mut shard = None;
    let mut only = Vec::new();
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let token = word.to_str().ok_or(USAGE)?;
        if matches!(token, "plan" | "baseline" | "strict") && mode.is_none() {
            mode = Some(token.to_owned());
            continue;
        }
        let (key, value) = if let Some((key, value)) = token.split_once('=') {
            (key, OsString::from(value))
        } else {
            (token, words.next().ok_or(USAGE)?.clone())
        };
        if value.is_empty() || value.as_encoded_bytes().starts_with(b"--") {
            return Err(USAGE.into());
        }
        if key == "--out" && out.is_none() {
            out = Some(PathBuf::from(value));
            continue;
        }
        let text = value.into_string().map_err(|_encoding| USAGE)?;
        match key {
            "--only" => only.push(text),
            "--pin" if pin.is_none() => pin = Some(text),
            "--shard" if shard.is_none() => shard = Some(text),
            _ => return Err(USAGE.into()),
        }
    }
    let selected = mode.ok_or(USAGE)?;
    if selected == "strict" && pin.is_some() {
        return Err("strict verification requires the checked-in nightly".into());
    }
    Ok(Options {
        mode: selected,
        pin,
        out,
        only,
        shard: shard.unwrap_or_else(|| "1/1".into()),
    })
}

/// Return an exclusively created absolute evidence directory under `root` or the explicit
/// location selected by `options`. Store the entire run under its own log directory.
///
/// A second run cannot reuse an evidence directory. See
/// [`matrix::tests::preflight_failures`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
///
/// # Errors
/// Fail on existing targets, invalid timestamps or filesystem errors.
fn directory(
    root: &Path,
    options: &Options,
) -> Result<PathBuf, String> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_micros();
    let path = options.out.as_ref().map_or_else(
        || {
            root.join(".superpowers/sdd/strict-nightly/matrix")
                .join(format!("{}-{timestamp}", options.mode))
        },
        |selected| root.join(selected),
    );
    let failure = |error: IoError| format!("matrix report directory: {error}");
    let parent = path.parent().ok_or("missing matrix output parent")?;
    fs::create_dir_all(parent).map_err(failure)?;
    fs::DirBuilder::new().create(&path).map_err(failure)?;
    fs::DirBuilder::new().create(path.join("logs")).map_err(failure)?;
    Ok(evaluate::plain(&path.canonicalize().map_err(failure)?).to_path_buf())
}

/// Read the parent environment once and return the compiler-neutral child selection at `pin`.
///
/// The selected pin is carried into preflight even when the checkout is missing. See
/// [`matrix::tests::preflight_failures`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
///
/// # Errors
/// Reject keys or values not representable in UTF-8 rather than dropping variables.
pub(crate) fn process_environment(pin: &str) -> Result<BTreeMap<String, String>, String> {
    let pairs = env::vars_os()
        .map(|(key, value)| {
            let name = key.into_string().map_err(|_encoding| "non-UTF-8 environment name")?;
            let text = value.into_string().map_err(|_encoding| "non-UTF-8 environment value")?;
            Ok((name, text))
        })
        .collect::<Result<BTreeMap<_, _>, String>>()?;
    Ok(environment(pin, pairs))
}

/// Plan or run the checkout's compiler and evidence commands selected by `args`.
///
/// A strict pin override fails before any compiler or filesystem work. See
/// [`matrix::tests::preflight_failures`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
///
/// # Errors
/// Return the first input, inventory, execution, evidence or logging failure.
/// A partial selection remains partial regardless of its exit status.
pub(crate) fn run(args: &[OsString]) -> Result<(), String> {
    if args.iter().eq(["--help"]) || args.iter().eq(["-h"]) {
        return output(USAGE.as_bytes());
    }
    let selection = options(args)?;
    let checkout = files::repo(&env::current_dir().map_err(|error| error.to_string())?)?;
    let root = evaluate::plain(&checkout);
    let pin = toolchain(root, selection.pin.as_deref())?;
    let out = directory(root, &selection)?;
    event(
        "matrix",
        "inventory",
        format_args!("mode={} pin={pin} output={}", selection.mode, out.display()),
    )?;
    let mut child = process_environment(&pin)?;
    let metadata = out.join("metadata");
    let _directory = child.insert(
        "CARGO_TARGET_DIR".into(),
        metadata.to_str().ok_or("non-UTF-8 target path")?.to_owned(),
    );
    let (host, members) = inventory(root, &pin, &out, &child)?;
    let partial = !selection.only.is_empty() || selection.shard != "1/1";
    let jobs = if selection.mode != "baseline" && !partial {
        complete_plan(&pin, &host, &members)?
    } else {
        plan::select(
            plan::enumerate(&pin, &host, &members, selection.mode != "baseline")?,
            &selection.only,
            &selection.shard,
        )?
    };
    plan(&out, &pin, &host, &members, &jobs, partial)?;
    event(
        "matrix",
        "plan",
        format_args!("jobs={} partial={partial} workspaces={}", jobs.len(), WORKSPACES.len()),
    )?;
    if selection.mode != "plan" {
        verify(root, &out, &child, &jobs, partial, &selection.mode)?;
    }
    Ok(())
}
