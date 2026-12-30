//! Single-record terminal and machine diagnostics. Captured streams contain UTF-8 JSON Lines.
use core::fmt::{self, Write as _};
use std::env::var_os;
use std::io::{self, IsTerminal as _};
use std::process;
use std::sync::OnceLock;
use std::time::Instant;

use serde::Serialize;

/// Bound caller-formatted details before serialization, excluding the terminal truncation mark.
const MAX_DETAIL: usize = 2048;

/// Text sink retaining only whole Unicode scalars. Once clipped, later fragments are ignored.
#[derive(Default)]
struct Detail {
    /// Bounded message, without environment or command-line dumps.
    text: String,
    /// True if formatting exceeded the byte budget.
    truncated: bool,
}

impl fmt::Write for Detail {
    /// Append the fitting prefix of `s` and return success unless a scalar boundary cannot be read.
    ///
    /// A split Unicode scalar at the limit cannot let subsequent text rejoin the retained prefix. See
    /// [`bounded_detail_keeps_only_the_prefix`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/log.rs).
    fn write_str(
        &mut self,
        s: &str,
    ) -> fmt::Result {
        if !self.truncated {
            let room = MAX_DETAIL.saturating_sub(self.text.len());
            if s.len() > room {
                let end = s.floor_char_boundary(room);
                self.text.push_str(s.get(..end).ok_or(fmt::Error)?);
                self.truncated = true;
            } else {
                self.text.push_str(s);
            }
        }
        Ok(())
    }
}

/// One operation, correlated across events by process and elapsed time.
#[derive(Serialize)]
struct Record<'msg> {
    /// Uppercase severity used by JSON consumers.
    level: &'static str,
    /// Stable host command identifier.
    tool: &'static str,
    /// Processing phase or failure point.
    stage: &'static str,
    /// OS process identifier of this command.
    pid: u32,
    /// Monotonic milliseconds since the first host event.
    elapsed_ms: u128,
    /// Text is escaped before it reaches either sink.
    message: &'msg str,
    /// True when only the initial message was retained.
    truncated: bool,
}

/// Write one escaped `record` to `output`, styling trusted prefixes only in `colour` mode.
///
/// An embedded escape stays inert, and a failed sink reports its error. See
/// [`escape_and_write_failure`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/log.rs).
///
/// # Errors
/// Returns any formatting, write or flush error. A broken pipe can leave a partial record.
fn emit<Writer>(
    output: &mut Writer,
    record: &Record<'_>,
    colour: bool,
) -> io::Result<()>
where
    Writer: io::Write,
{
    if colour {
        let ansi = if record.level == "ERROR" { 31_u8 } else { 36_u8 };
        let suffix = if record.truncated { " [truncated]" } else { "" };
        writeln!(
            output,
            "\x1b[1;{ansi}m{level}\x1b[0m \x1b[1m{tool}/{stage}\x1b[0m pid={pid} +{elapsed}ms {msg}{suffix}",
            level = record.level,
            tool = record.tool,
            stage = record.stage,
            pid = record.pid,
            elapsed = record.elapsed_ms,
            msg = record.message.escape_default()
        )?;
    } else {
        serde_json::to_writer(&mut *output, record)?;
        output.write_all(b"\n")?;
    }
    output.flush()
}

/// Bind the static `tool` and `stage` to bounded `message` text at `level`.
///
/// A child process emits one informational event and one error with matching process identity and separate
/// stages. See
/// [`correlated_record_delivery`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/log.rs).
///
/// # Errors
/// Returns an error when the command cannot publish the event to stderr.
fn record(
    level: &'static str,
    tool: &'static str,
    stage: &'static str,
    message: fmt::Arguments<'_>,
) -> Result<(), String> {
    /// Monotonic process-local anchor, initialized on the first diagnostic.
    static START: OnceLock<Instant> = OnceLock::new();
    let elapsed_ms = START.get_or_init(Instant::now).elapsed().as_millis();
    let mut detail = Detail::default();
    detail
        .write_fmt(message)
        .map_err(|error| format!("diagnostic formatting: {error}"))?;
    let item = Record {
        level,
        tool,
        stage,
        pid: process::id(),
        elapsed_ms,
        message: &detail.text,
        truncated: detail.truncated,
    };
    let mut stream = io::stderr().lock();
    let colour =
        stream.is_terminal() && var_os("NO_COLOR").is_none() && var_os("TERM").is_none_or(|term| term != "dumb");
    emit(&mut stream, &item, colour).map_err(|error| format!("diagnostic output: {error}"))
}

/// Send informational `message` for `tool` and `stage`.
///
/// A child process emits one informational event and one error with matching process identity and separate
/// stages. See
/// [`correlated_record_delivery`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/log.rs).
///
/// # Errors
/// Return any diagnostic stream failure.
pub(super) fn event(
    tool: &'static str,
    stage: &'static str,
    message: fmt::Arguments<'_>,
) -> Result<(), String> {
    record("INFO", tool, stage, message)
}

/// Report the final diagnostic for `tool` and `error`.
///
/// A child process emits one informational event and one error with matching process identity and separate
/// stages. See
/// [`correlated_record_delivery`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/log.rs).
///
/// # Errors
/// Return any logging error. Failure remains observable
/// through the process exit code even if the diagnostic stream is unavailable.
pub(super) fn failure(
    tool: &'static str,
    error: &str,
) -> Result<(), String> {
    record("ERROR", tool, "failed", format_args!("{error}"))
}

/// Byte-limit, terminal escape and delivery failures.
#[cfg(test)]
mod tests {
    use core::fmt::Write as _;

    use super::{Detail, MAX_DETAIL, Record, emit};
    use crate::checks::{Checked as _, check, check_eq};

    /// A cut through a multi-byte scalar must not admit later text or corrupt the prefix.
    ///
    /// # Errors
    /// Return a fixture or comparison error.
    #[test]
    fn bounded_detail_keeps_only_the_prefix() -> Result<(), String> {
        let mut detail = Detail::default();
        let prefix = "a".repeat(MAX_DETAIL.saturating_sub(1));
        detail.write_str(&prefix).checked()?;
        detail.write_str("\u{00b0}").checked()?;
        detail.write_str("x").checked()?;
        check!(detail.truncated, "a multi-byte suffix crosses the budget");
        check_eq!(detail.text, prefix, "the tail must never be rejoined");
        Ok(())
    }

    /// Embedded control sequences cannot forge a second record or set a terminal title.
    ///
    /// # Errors
    /// Return a fixture or comparison error.
    #[test]
    fn escape_and_write_failure() -> Result<(), String> {
        let record = Record {
            level: "ERROR",
            tool: "test",
            stage: "failure",
            pid: 1,
            elapsed_ms: 2,
            message: "bad\n\x1b]title",
            truncated: false,
        };
        let mut buf = Vec::new();
        emit(&mut buf, &record, false).checked()?;
        check_eq!(buf.split(|byte| *byte == b'\n').count(), 2, "one line terminator");
        check!(!buf.contains(&27), "no escape prefix in the machine stream");
        let value: serde_json::Value = serde_json::from_slice(&buf).checked()?;
        check_eq!(
            value.get("message").and_then(serde_json::Value::as_str),
            Some(record.message),
            "JSON escape roundtrip"
        );
        buf.clear();
        emit(&mut buf, &record, true).checked()?;
        check!(buf.starts_with(b"\x1b[1;31mERROR"), "red failure label");
        check!(
            !buf.windows(2).any(|window| window == b"\x1b]"),
            "escaped terminal command"
        );
        let mut full: &mut [u8] = &mut [];
        check!(
            emit(&mut full, &record, false).is_err(),
            "broken log stream must propagate"
        );
        Ok(())
    }

    /// Confirm two real stderr events preserve severity, stage, monotonic timing and one process identity.
    ///
    /// # Errors
    /// Return missing child execution, framing problems or an inconsistent diagnostic field.
    #[test]
    fn correlated_record_delivery() -> Result<(), String> {
        use std::env;
        use std::process::Command;

        use dashboard_runner::{Options, run_stream};
        use serde_json::Value;

        use super::{event, failure};

        /// Internal marker seen only by the single supervised test child.
        const CHILD: &str = "DASHBOARD_LOG_TEST_CHILD";
        if env::var_os(CHILD).is_some() {
            event("fixture", "prepare", format_args!("plain\nsecond line"))?;
            return failure("fixture", "reported failure");
        }
        let mut command = Command::new(env::current_exe().checked()?);
        let configured = command
            .args(["--exact", "log::tests::correlated_record_delivery", "--nocapture"])
            .env(CHILD, "1")
            .env("NO_COLOR", "1");
        let captured = run_stream(configured, Options::default(), &mut |_, _| Ok(())).checked()?;
        check!(captured.status.success());
        let messages = str::from_utf8(&captured.stderr)
            .checked()?
            .lines()
            .map(serde_json::from_str::<Value>)
            .collect::<Result<Vec<_>, _>>()
            .checked()?;
        let [first, last] = <&[_; 2]>::try_from(messages.as_slice()).checked()?.each_ref();
        for (row, level, stage, message) in [
            (first, "INFO", "prepare", "plain\nsecond line"),
            (last, "ERROR", "failed", "reported failure"),
        ] {
            check_eq!(row.get("tool").checked()?, "fixture");
            check_eq!(row.get("level").checked()?, level);
            check_eq!(row.get("stage").checked()?, stage);
            check_eq!(row.get("message").checked()?, message);
            check_eq!(row.get("truncated").checked()?, &false);
        }
        check_eq!(first.get("pid").checked()?, last.get("pid").checked()?);
        check!(
            first.get("elapsed_ms").and_then(Value::as_u64).checked()?
                <= last.get("elapsed_ms").and_then(Value::as_u64).checked()?
        );
        Ok(())
    }
}
