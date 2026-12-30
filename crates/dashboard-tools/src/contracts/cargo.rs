//! Structured Cargo diagnostics and the standalone no-pairing negative control.
use std::path::Path;
use std::process::Command;

use serde_json::Value;

use super::{CHANNEL_LIMIT, execute};
use crate::{event, evidence};

/// Only this exact diagnostic establishes the intended feature-unification rejection.
const GUARD: &str =
    "discovery-no-security forbids the security feature; build the BLE probe separately from pairing-enabled firmware";

/// One Rust error from Cargo JSON. Diagnostic text can contain paths and remains private.
pub(super) struct Diagnostic {
    /// Original compiler message, independent of color or source snippets.
    pub message: String,
    /// Optional compiler error code, absent for compile-time guard messages.
    pub code: Option<String>,
    /// Rendered text or the plain message when the renderer supplied none.
    pub rendered: String,
}

/// Collect errors from bounded Cargo `bytes` in original order.
/// Cargo can mix non-JSON tool lines with structured records.
///
/// Return the ordered diagnostic list.
///
/// Mixed Cargo messages retain the compiler error code and its rendered diagnostic. See
/// [`contracts::tests::compiler_diagnostics`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/tests.rs).
///
/// # Errors
/// Reject invalid UTF-8 and malformed or ambiguous Cargo records, including code and rendered fields.
pub(super) fn errors(bytes: &[u8]) -> Result<Vec<Diagnostic>, String> {
    let source = str::from_utf8(bytes).map_err(|_encoding| "invalid Cargo diagnostic encoding")?;
    let mut result = Vec::new();
    for line in source.lines().filter(|line| line.starts_with('{')) {
        let record = evidence::parse(line.as_bytes(), "Cargo diagnostic")?;
        if record
            .get("reason")
            .and_then(Value::as_str)
            .ok_or("Cargo message lacks a reason")?
            != "compiler-message"
        {
            continue;
        }
        let entry = record
            .get("message")
            .and_then(Value::as_object)
            .ok_or("invalid Cargo compiler diagnostic")?;
        let level = entry
            .get("level")
            .and_then(Value::as_str)
            .ok_or("compiler diagnostic lacks a level")?;
        let message = entry
            .get("message")
            .and_then(Value::as_str)
            .ok_or("compiler diagnostic lacks a message")?;
        if level != "error" {
            continue;
        }
        let code = entry
            .get("code")
            .filter(|item| !item.is_null())
            .map(|item| {
                item.get("code")
                    .and_then(Value::as_str)
                    .map(String::from)
                    .ok_or("invalid compiler error code")
            })
            .transpose()?;
        let rendered = entry
            .get("rendered")
            .filter(|item| !item.is_null())
            .map(|item| item.as_str().ok_or("invalid rendered compiler diagnostic"))
            .transpose()?
            .unwrap_or(message);
        result.push(Diagnostic {
            message: message.into(),
            code,
            rendered: rendered.into(),
        });
    }
    Ok(result)
}

/// Require a failing compiler `status` and exactly one expected message in `bytes`.
///
/// Return success only for this rejection.
///
/// Unrelated compiler errors invalidate an otherwise matching feature guard. See
/// [`contracts::tests::security_diagnostic`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/tests.rs).
///
/// # Errors
/// Reject compiler success, unrelated diagnostics and missing or extra errors.
pub(super) fn rejection(
    status: i32,
    bytes: &[u8],
) -> Result<(), String> {
    let diagnostics = errors(bytes)?;
    if status == 0_i32 || !diagnostics.iter().map(|item| item.message.as_str()).eq([GUARD]) {
        return Err(format!(
            "expected only the discovery-no-security feature guard, exit={status} errors={}",
            diagnostics.len()
        ));
    }
    Ok(())
}

/// Verify the no-pairing guard against the vendor source in `root` for compiler `target`.
///
/// Return success for the expected compiler rejection.
///
/// An absent checkout must never satisfy the expected security rejection. See
/// [`contracts::tests::unavailable_contract_inputs`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/tests.rs).
///
/// # Errors
/// Report execution, logging and exact diagnostic mismatches.
pub(super) fn probe(
    root: &Path,
    target: &str,
) -> Result<(), String> {
    let outcome = execute(
        Command::new("cargo").current_dir(root).args([
            "check",
            "--locked",
            "--manifest-path",
            "firmware/vendor/trouble-host/Cargo.toml",
            "--target",
            target,
            "--no-default-features",
            "--message-format=json",
            "--features",
            "central,gatt,scan,discovery-no-security,security,default-packet-pool",
        ]),
        "probe-security",
        300,
        CHANNEL_LIMIT,
        CHANNEL_LIMIT,
    )?;
    let status = outcome.status.code().ok_or("probe guard terminated abnormally")?;
    rejection(status, &outcome.stdout)?;
    event(
        "contracts",
        "probe-security",
        format_args!("exact feature guard verified exit={status}"),
    )
}
