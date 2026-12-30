//! Real ARM UART ownership checks. Each case uses a new private compile-only
//! example and requires the expected compiler error codes or a clean positive control.
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::Path;
use std::process::{self, Command};

use serde::Serialize;
use tempfile::{TempPath, tempdir_in};

use super::{CHANNEL_LIMIT, SHORT_LIMIT, cargo, execute};
use crate::{event, files};

/// Positive and negative cases in the original UART evidence order.
pub(super) const CASES: [(&str, Option<&str>); 8] = [
    ("static_control", None),
    ("local_rx_storage", Some("E0597")),
    ("local_tx_storage", Some("E0597")),
    ("reborrowed_uart", Some("E0597")),
    ("static_conversion", None),
    ("borrowed_conversion", Some("E0521")),
    ("send_to_other_core", Some("E0277")),
    ("share_between_cores", Some("E0277")),
];
/// Named source for the ordinary static transmit buffer.
const TX: &str = "static TX: ConstStaticCell<[u8; 16]> = ConstStaticCell::new([0; 16]); let tx = TX.take();";
/// Named source for the ordinary static receive buffer.
const RX: &str = "static RX: ConstStaticCell<[u8; 16]> = ConstStaticCell::new([0; 16]); let rx = RX.take();";
/// Ordinary buffered constructor with the selected resource lifetime.
const DIRECT: &str =
    "let port = BufferedUart::new(uart, peripherals.PIN_0, peripherals.PIN_1, Irqs, tx, rx, Config::default());";
/// Blocking-to-buffered conversion at the selected lifetime.
const CONVERSION: &str = "
use embassy_rp::uart::{Uart, Blocking};
/// Convert the blocking UART0 `uart` using exclusive static `tx` and `rx` rings.
fn convert(uart: Uart<@LIFETIME@, Blocking>, tx: &'static mut [u8], rx: &'static mut [u8]) -> BufferedUart {
    uart.into_buffered::<p::UART0>(Irqs, tx, rx)
}
";
/// Entry body invoking the conversion on an owned peripheral.
const BLOCKING: &str = "let blocking = Uart::new_blocking(peripherals.UART0, peripherals.PIN_0, peripherals.PIN_1, \
                        Config::default());
    let port = convert(blocking, tx, rx);";

/// Per-case evidence retained even for unexpected compiler diagnostics.
#[derive(Serialize)]
struct Record {
    /// Stable identifier of the compiler control.
    case: &'static str,
    /// Expected Rust error code, absent for a positive control.
    expected_error: Option<&'static str>,
    /// True only when both exit status and every emitted error match the expectation.
    passed: bool,
}

/// Return one complete compile-only Rust crate for the trusted `case`.
///
/// Each control substitutes its own lifetimes and storage into the compiler fixture. See
/// [`contracts::tests::uart_controls`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/tests.rs).
///
/// # Errors
/// Reject unknown cases so adding a control requires an explicit source change.
pub(super) fn source(case: &str) -> Result<String, String> {
    let mut conversion = String::new();
    let mut uart = "let uart = peripherals.UART0;";
    let mut tx = TX;
    let mut rx = RX;
    let mut port = DIRECT;
    let mut constraint = "";
    match case {
        "static_control" => {}
        "local_tx_storage" => tx = "let mut ring = [0;16]; let tx = &mut ring;",
        "local_rx_storage" => rx = "let mut ring = [0;16]; let rx = &mut ring;",
        "reborrowed_uart" => uart = "let mut owner = peripherals.UART0; let uart = owner.reborrow();",
        "static_conversion" | "borrowed_conversion" => {
            let lifetime = if case == "static_conversion" { "'static" } else { "'_" };
            conversion = CONVERSION.replace("@LIFETIME@", lifetime);
            uart = "";
            port = BLOCKING;
        }
        "send_to_other_core" => constraint = "fn require_send<T>() where T: Send {} require_send::<BufferedUart>();",
        "share_between_cores" => constraint = "fn require_sync<T>() where T: Sync {} require_sync::<BufferedUart>();",
        _ => return Err("unknown UART fixture".into()),
    }
    Ok(include_str!("uart-template.txt")
        .replace("@CONVERSION@", &conversion)
        .replace("@UART@", uart)
        .replace("@TX@", tx)
        .replace("@RX@", rx)
        .replace("@PORT@", port)
        .replace("@CONSTRAINT@", constraint))
}

/// Return whether the compiler `success` and every `diagnostic` agree with `expected`.
///
/// A wrong diagnostic cannot count as a successful ownership rejection. See
/// [`contracts::tests::uart_controls`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/tests.rs).
pub(super) fn matches(
    success: bool,
    diagnostic: &[cargo::Diagnostic],
    expected: Option<&str>,
) -> bool {
    if expected.is_none() {
        return success && diagnostic.is_empty();
    }
    !success && !diagnostic.is_empty() && diagnostic.iter().all(|item| item.code.as_deref() == expected)
}

/// Compile a disposable `case` under `firmware` and check its `expected` error code.
/// No pre-existing file is overwritten. The owned path is removed after Cargo returns.
///
/// A pre-existing example survives an attempted reservation unchanged. See
/// [`contracts::uart::tests::uart_publication`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/uart.rs).
///
/// # Errors
/// Reject staging, supervision, diagnostic, cleanup or logging failures.
fn control(
    firmware: &Path,
    case: &'static str,
    expected: Option<&'static str>,
) -> Result<Record, String> {
    let name = format!("__uart_guard_{}_{case}", process::id());
    let file = firmware.join("pico2/examples").join(format!("{name}.rs"));
    let mut handle = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&file)
        .map_err(|error| format!("reserve UART example: {error}"))?;
    let owned = TempPath::try_from_path(file).map_err(|error| format!("own UART example: {error}"))?;
    let bytes = source(case)?;
    handle
        .write_all(bytes.as_bytes())
        .and_then(|()| handle.sync_all())
        .map_err(|error| format!("write UART example: {error}"))?;
    drop(handle);
    let result = execute(
        Command::new("cargo").current_dir(firmware).args([
            "check",
            "--locked",
            "-p",
            "dashboard-pico2",
            "--example",
            &name,
            "--message-format=json",
        ]),
        "uart",
        600,
        CHANNEL_LIMIT,
        CHANNEL_LIMIT,
    );
    owned.close().map_err(|error| format!("remove UART example: {error}"))?;
    let completed = result?;
    let errors = cargo::errors(&completed.stdout)?;
    let passed = matches(completed.status.success(), &errors, expected);
    let rendered: usize = errors.iter().map(|error| error.rendered.len()).sum();
    event(
        "contracts",
        "uart",
        format_args!(
            "case={case} expected={} exit={} errors={} diagnostic_bytes={rendered} passed={passed}",
            expected.unwrap_or("success"),
            completed.status,
            errors.len()
        ),
    )?;
    Ok(Record {
        case,
        expected_error: expected,
        passed,
    })
}

/// Publish all UART `records` in the `firmware` target directory via a private staging file.
///
/// The written report preserves the failed outcome and its final newline. See
/// [`contracts::uart::tests::uart_publication`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/uart.rs).
///
/// # Errors
/// Return I/O or serialization failures without truncating prior evidence.
fn publish(
    firmware: &Path,
    records: &[Record],
) -> Result<(), String> {
    let target = firmware.join("target");
    let io = |error: io::Error| format!("UART evidence: {error}");
    fs::create_dir_all(&target).map_err(io)?;
    let directory = tempdir_in(&target).map_err(io)?;
    let staging = directory.path().join("uart-api-guards.json");
    files::json(&staging, &records, SHORT_LIMIT)?;
    let mut report = OpenOptions::new().append(true).open(&staging).map_err(io)?;
    report.write_all(b"\n").and_then(|()| report.sync_all()).map_err(io)?;
    drop(report);
    fs::rename(staging, target.join("uart-api-guards.json")).map_err(io)?;
    directory.close().map_err(io)
}

/// Run every ownership example for the selected `firmware` tree without invoking a device runner.
///
/// A colliding example prevents the suite from publishing incomplete evidence. See
/// [`contracts::uart::tests::uart_publication`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/uart.rs).
///
/// # Errors
/// Return errors for failed controls, incomplete compilation and missing or failed evidence.
pub(super) fn check(firmware: &Path) -> Result<(), String> {
    fs::create_dir_all(firmware.join("pico2/examples")).map_err(|error| format!("UART example directory: {error}"))?;
    let mut records = Vec::new();
    event(
        "contracts",
        "uart",
        format_args!("compiling {} ARM ownership controls", CASES.len()),
    )?;
    for (case, expected) in CASES {
        records.push(control(firmware, case, expected)?);
    }
    publish(firmware, &records)?;
    let failed = records.iter().filter(|record| !record.passed).count();
    if failed != 0 {
        return Err(format!(
            "{failed} UART controls failed, see firmware/target/uart-api-guards.json"
        ));
    }
    event(
        "contracts",
        "uart",
        format_args!("all eight ownership controls matched"),
    )
}

#[cfg(test)]
mod tests {
    //! Serial peripheral ownership regressions.
    use std::{fs, process};

    use tempfile::tempdir;

    use super::{CASES, Record, check, publish};
    use crate::checks::{Checked as _, check, check_eq};
    use crate::evidence;

    /// A colliding example belongs to its creator. Keep it byte-for-byte intact
    /// and never turn a failed control into a passing JSON record.
    ///
    /// # Errors
    /// Return a hidden collision, lost source or different persisted status.
    #[test]
    fn uart_publication() -> Result<(), String> {
        let directory = tempdir().checked()?;
        let root = directory.path();
        let examples = root.join("pico2/examples");
        fs::create_dir_all(&examples).checked()?;
        let (case, expected_error) = *CASES.first().checked()?;
        let occupied = examples.join(format!("__uart_guard_{}_{case}.rs", process::id()));
        fs::write(&occupied, b"reserved source").checked()?;
        let report = root.join("target/uart-api-guards.json");
        check!(check(root).err().checked()?.contains("reserve UART example"));
        check_eq!(fs::read(occupied).checked()?, b"reserved source");
        check!(!report.exists());
        publish(
            root,
            &[Record {
                case,
                expected_error,
                passed: false,
            }],
        )?;
        let raw = fs::read(report).checked()?;
        check!(raw.ends_with(b"\n"));
        let data = evidence::parse(&raw, "UART controls")?;
        check_eq!(data.pointer("/0/passed").checked()?.as_bool(), Some(false));
        check_eq!(data.pointer("/0/case").checked()?.as_str(), Some(case));
        directory.close().checked()
    }
}
