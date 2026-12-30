//! Compile-only firmware and dependency policy checks. No target is executed.
//! The selected checkout supplies all sources, manifests, aliases and compiler settings.
use core::time::Duration;
use std::env;
use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, Output};

use dashboard_runner::{Options, cancellation, run_stream};

use crate::{event, files, output};
mod cargo;
mod clocks;
mod linker;
mod logging;
#[cfg(test)]
mod tests;
mod uart;

/// Explicit subcommands. The target passed to the probe feature test is a compiler target only.
const USAGE: &str = "usage: dashboard-tools contracts profiles | clock-aliases | uart | logging | linker | \
                     probe-security --target TARGET";
/// Only Cortex-M33 hard-float firmware is supported.
const ARM: &str = "thumbv8m.main-none-eabihf";
/// Maximum captured bytes per channel for ordinary compiler commands.
const CHANNEL_LIMIT: usize = 8 * 1024 * 1024;
/// Upper bound for toolchain identification, linker output and catalogue JSON.
const SHORT_LIMIT: usize = 64 * 1024;

/// Run `command` for `stage` within `seconds` and separate `stdout` and `stderr` byte limits.
///
/// Return both streams and status. Expected compiler failures are evaluated by each caller.
///
/// An unavailable working directory fails supervision before a compiler can run. See
/// [`contracts::tests::unavailable_contract_inputs`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/tests.rs).
///
/// # Errors
/// Return cancellation, timeout, excess output and process ownership errors.
/// The runner owns cleanup, and unsanitized compiler output stays private.
fn execute(
    command: &mut Command,
    stage: &'static str,
    seconds: u64,
    stdout: usize,
    stderr: usize,
) -> Result<Output, String> {
    let limits = Options {
        timeout: Duration::from_secs(seconds),
        stdout_limit: stdout,
        stderr_limit: stderr,
        input: None,
        cancelled: Some(cancellation()?),
    };
    let result = run_stream(command, limits, &mut |_channel, _bytes| Ok(()))
        .map_err(|error| format!("{stage} supervision: {error}"))?;
    if result.status.code().is_none() {
        return Err(format!("{stage} did not return a regular exit code"));
    }
    Ok(result)
}

/// Require a successful `result` from `stage` and return the captured bytes.
///
/// Compiler version queries return stdout before the map check starts. See
/// [`contracts::linker::tests::bank_limits`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/linker.rs).
///
/// # Errors
/// Return the exit status and bounded channel counts on failure.
fn success(
    result: Output,
    stage: &str,
) -> Result<Vec<u8>, String> {
    if !result.status.success() {
        return Err(format!(
            "{stage} failed ({}, stdout_bytes={} stderr_bytes={})",
            result.status,
            result.stdout.len(),
            result.stderr.len()
        ));
    }
    Ok(result.stdout)
}

/// Read bounded UTF-8 bytes from the selected checkout file at `path`.
///
/// Return decoded source text.
///
/// A changed clock adapter is detected in the temporary firmware copy. See
/// [`contracts::clocks::tests::clock_consumers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/clocks.rs).
///
/// # Errors
/// Reject inaccessible, oversized or non-UTF-8 sources.
fn text(path: &Path) -> Result<String, String> {
    String::from_utf8(files::read(path, CHANNEL_LIMIT, "firmware source")?)
        .map_err(|_encoding| "invalid UTF-8 firmware source".into())
}

/// Run the contract named in `args` at the current repository root.
/// Clock aliases are inspected as text, including aliases that would invoke a device runner.
///
/// Return success when the chosen contract holds.
///
/// Invalid target names and surplus options fail before resolving a checkout. See
/// [`contracts::tests::unavailable_contract_inputs`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/tests.rs).
///
/// # Errors
/// Reject malformed arguments, checkout or compiler failures, missed negative controls
/// and incomplete evidence. UART writes its result file after all cases have run.
pub(crate) fn run(args: &[OsString]) -> Result<(), String> {
    if args.iter().eq(["--help"]) || args.iter().eq(["-h"]) {
        return output(USAGE.as_bytes());
    }
    let mut words = args.iter();
    let action = words.next().and_then(|value| value.to_str()).ok_or(USAGE)?;
    let checkout = || files::repo(&env::current_dir().map_err(|error| format!("working directory: {error}"))?);
    if action == "probe-security" {
        let flag = words.next().ok_or(USAGE)?;
        let target = words.next().and_then(|value| value.to_str()).ok_or(USAGE)?;
        if flag != "--target"
            || words.next().is_some()
            || target.is_empty()
            || !target
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
        {
            return Err(USAGE.into());
        }
        event(
            "contracts",
            "probe-security",
            format_args!("checking the no-pairing feature guard"),
        )?;
        return cargo::probe(&checkout()?, target);
    }
    if words.next().is_some() {
        return Err(USAGE.into());
    }
    match action {
        "clock-aliases" | "profiles" => clocks::check(&checkout()?, action == "profiles"),
        "uart" => uart::check(&checkout()?.join("firmware")),
        "logging" => logging::check(&checkout()?),
        "linker" => linker::check(&checkout()?),
        _ => Err(USAGE.into()),
    }
}
