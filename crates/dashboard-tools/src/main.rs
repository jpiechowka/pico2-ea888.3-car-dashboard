#![feature(
    marked_unchecked_type_aliases,
    multiple_supertrait_upcastable,
    must_not_suspend,
    non_exhaustive_omitted_patterns_lint,
    strict_provenance_lints,
    supertrait_item_shadowing,
    unqualified_local_imports
)]
#![cfg_attr(doc, feature(rustdoc_missing_doc_code_examples))]
#![cfg_attr(doc, deny(rustdoc::missing_doc_code_examples))]
#![doc(test(attr(deny(warnings))))]
#![deny(unsafe_code)]
//! Offline dashboard command-line tools. No device action is implicit.
extern crate alloc;
pub mod bench;
pub mod build_tools;
#[cfg(test)]
#[path = "../../dashboard-config/tests/support/checks.rs"]
pub mod checks;
pub mod contracts;
pub mod dashboard;
pub mod dashboard_stack;
pub mod evidence;
pub mod files;
pub mod frames;
pub mod gallery;
pub mod image;
pub mod log;
pub mod practical;
pub mod probe;
pub mod source_context;
pub mod suppressions;
pub mod telemetry;

use alloc::collections::BTreeMap;
use core::array::from_fn;
use std::env::args_os;
use std::ffi::{OsStr, OsString};
use std::io::{self, Write as _};
use std::path::Path;
use std::process::ExitCode;

use sha2::{Digest as _, Sha256};

use self::log::event;

/// Return the lowercase SHA-256 identity of the complete `bytes` snapshot.
fn sha(bytes: &[u8]) -> String { dashboard_config_tools::hex_bytes(&Sha256::digest(bytes)) }

/// Write all bytes in `payload` plus a newline to stdout.
///
/// # Errors
/// Return write and flush errors.
fn output(payload: &[u8]) -> Result<(), String> {
    let mut dst = io::stdout().lock();
    dst.write_all(payload)
        .and_then(|()| dst.write_all(b"\n"))
        .and_then(|()| dst.flush())
        .map_err(|error| format!("stdout: {error}"))
}

/// Print a stable JSON map of local tool identities. No device or network access.
///
/// # Errors
/// Return serialization or output errors.
fn version() -> Result<(), String> {
    let versions = BTreeMap::from([("dashboard-tools", env!("CARGO_PKG_VERSION"))]);
    output(&serde_json::to_vec(&versions).map_err(|error| error.to_string())?)
}

/// Static usage keeps user input, paths and flags out of error labels.
const USAGE: &str = "usage: dashboard-tools --version | suppressions | dashboard-options [OPTIONS] | dashboard-build \
                     NAME [OPTIONS] | contracts CHECK | bench OPERATION | gallery startup|probe|widgets SOURCE DEST | \
                     probe-build NAME [OPTIONS] | probe-image ELF INPUTS --result FILE | dashboard-image ELF \
                     --source-context SOURCE --result FILE [--config EAV] | artifact CAPTURE INPUTS UF2 | telemetry \
                     CAPTURE --output JSON | image ELF [OPTIONS] | provenance (hal|radio) VENDOR_ROOT | exec \
                     [OPTIONS] -- PROGRAM ARGS...";

/// Return a bounded provenance report for the single vendor tree specified by `args`.
///
/// # Errors
/// Return usage, unexpected archive, missing or changed source or output error.
fn provenance(args: &[OsString]) -> Result<(), String> {
    let mut words = args.iter();
    let [Some(sub), Some(root), archive, None] = from_fn(|_| words.next()) else {
        return Err(USAGE.into());
    };
    event("provenance", "checking", format_args!("validating local sources"))?;
    let result = if sub == "hal" {
        dashboard_provenance::check_hal(Path::new(root), archive.map(Path::new))
    } else if sub == "radio" && archive.is_none() {
        dashboard_provenance::check_radio(Path::new(root))
    } else {
        return Err(USAGE.into());
    };
    output(result?.as_bytes())
}
/// Dispatch native `args` for `command`, preserving non-Unicode paths.
/// Retain portable child statuses 0 through 255. Return failure on signal termination or wider statuses.
///
/// # Errors
/// Return usage, validation or publication failures.
fn run(
    command: &str,
    args: &[OsString],
) -> Result<ExitCode, String> {
    match command {
        "bench" => bench::run(args)?,
        "contracts" => contracts::run(args)?,
        "dashboard-options" => dashboard::selection(args)?,
        "dashboard-build" => dashboard::run(args)?,
        "suppressions" => suppressions::run(args)?,
        "telemetry" => telemetry::run(args)?,
        "dashboard-image" => practical::run(args)?,
        "artifact" => practical::artifact(args)?,
        "gallery" => gallery::run(args)?,
        "image" => image::run(args)?,
        "probe-build" => probe::build::run(args)?,
        "probe-image" => probe::run(args)?,
        "--version" if args.is_empty() => version()?,
        "--help" if args.is_empty() => output(USAGE.as_bytes())?,
        "provenance" => provenance(args)?,
        "exec" => {
            event("exec", "start", format_args!("arguments={}", args.len()))?;
            let status = dashboard_runner::run_cli_status(args)?;
            if !status.success() {
                log::failure("exec", &status.to_string())?;
                return Ok(status
                    .code()
                    .and_then(|code| u8::try_from(code).ok())
                    .map_or(ExitCode::FAILURE, ExitCode::from));
            }
        }
        _ => return Err(USAGE.into()),
    }
    Ok(ExitCode::SUCCESS)
}
/// Exit successfully only after every requested operation and output write succeeds.
/// Return a nonzero process status on validation, command or output errors.
fn main() -> ExitCode {
    let mut args = args_os().skip(1);
    let command = args.next();
    let tool = match command.as_deref().and_then(OsStr::to_str) {
        Some("bench") => "bench",
        Some("contracts") => "contracts",
        Some("dashboard-options") => "dashboard-options",
        Some("dashboard-build") => "dashboard-build",
        Some("suppressions") => "suppressions",
        Some("telemetry") => "telemetry",
        Some("dashboard-image") => "dashboard-image",
        Some("artifact") => "artifact",
        Some("gallery") => "gallery",
        Some("image") => "image",
        Some("probe-build") => "probe-build",
        Some("probe-image") => "probe-image",
        Some("exec") => "exec",
        Some("provenance") => "provenance",
        Some("--version") => "--version",
        Some("--help") => "--help",
        _ => "dashboard-tools",
    };
    let result = run(tool, &args.collect::<Vec<_>>());
    match result {
        Ok(status) => status,
        Err(error) => {
            match log::failure(tool, &error) {
                Ok(()) => ExitCode::FAILURE,
                Err(_unavailable) => ExitCode::from(2),
            }
        }
    }
}
