//! Bounded raw ECU evidence rows shared by live and saved views; no decoding or I/O.
use core::fmt;

use super::{EvidenceLines, hex};
use crate::ble::canyonero::CleanupOutcome;
use crate::ble::canyonero::collection::{Command, Error, EvidenceKind, ReadStatus, SendState};
use crate::ble::canyonero::reads::ReadId;
use crate::ble::canyonero::trace::{Step, Trace};
use crate::discovery::archive::TerminalRef;
use crate::discovery::collection::counts::Counts;
use crate::discovery::collection::{RowRef, Summary};

/// Short optional millisecond reading for the fixed 50-byte display lane.
struct Offset(
    /// Elapsed milliseconds or no observation. A zero reading is meaningful.
    Option<u16>,
);

impl fmt::Display for Offset {
    /// Write decimal milliseconds or a missing marker to `f`. Return the formatter result.
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        match self.0.as_ref() {
            Some(ms) => fmt::Display::fmt(ms, f),
            None => f.write_str("--"),
        }
    }
}

/// Writes the final `trace` stage and OPEN timing to `emit`. Only the last command
/// duration has a different origin from the OPEN permit.
fn timings(
    trace: &Trace,
    emit: &mut EvidenceLines<'_>,
) {
    let stage = match trace.step {
        Step::Admission => "admission",
        Step::Publish => "publish evidence",
        Step::Queue => "check queue",
        Step::Credit => "wait for credits",
        Step::Backoff => "wait for packet",
        Step::Submit => "local send",
        Step::Receive => "wait for SDU",
        Step::Decode => "decode SDU",
        Step::Closed => "CLOSE confirmed",
    };
    emit.formatted(format_args!("Stage: {stage} / last cmd {} ms", Offset(trace.last_ms)));
    emit.text("OPEN ms from permit / -- = unavailable");
    emit.formatted(format_args!(
        "Credit ready {} / local send {}",
        Offset(trace.ready_ms),
        Offset(trace.sent_ms)
    ));
    if let Some(opened) = trace.opened_ms {
        emit.formatted(format_args!(
            "First SDU {} / handle at {opened}",
            Offset(trace.first_ms)
        ));
    } else {
        emit.formatted(format_args!(
            "First SDU {} / stopped at {}",
            Offset(trace.first_ms),
            Offset(trace.stopped_ms)
        ));
    }
    emit.formatted(format_args!(
        "OPEN SDUs {} / prepared {} / pool retries {}",
        trace.packets, trace.prepared, trace.retries
    ));
}

/// Writes the exchange status from `metadata` to `emit`, preserving legacy fault codes.
fn status(
    metadata: &Summary,
    emit: &mut EvidenceLines<'_>,
) {
    if let Some(fault) = metadata.fault {
        match fault {
            Error::Stale => emit.text("Failure: Stale"),
            Error::State => emit.text("Failure: State"),
            Error::Capacity => emit.text("Failure: Capacity"),
            Error::Clock => emit.text("Failure: Clock"),
            Error::Timeout => emit.text("Failure: Timeout"),
            Error::Cancelled => emit.text("Failure: Cancelled"),
            Error::Transport => emit.text("Failure: Transport"),
            Error::Frame => emit.text("Failure: Frame"),
            Error::Remote(code) => emit.formatted(format_args!("Failure: Remote({code})")),
            Error::Diagnostic => emit.text("Failure: Diagnostic"),
            Error::PendingLimit => emit.text("Failure: PendingLimit"),
        }
    } else if metadata.completed {
        emit.text("Status: adapter CLOSE acknowledged");
    } else if metadata.ended_at_ms.is_some() {
        emit.text("Status: ended without CLOSE acknowledgment");
    } else {
        emit.text("Status: no final result yet");
    }
}

/// Appends the same first page for live and saved `metadata` to `emit`. The observed
/// DID `counts` exclude adapter setup, CTS and unattempted manifest entries.
pub(super) fn summary(
    metadata: &Summary,
    counts: Counts,
    emit: &mut EvidenceLines<'_>,
) {
    emit.text("ECU READ COLLECTION / raw evidence");
    status(metadata, emit);
    if let Some(last) = metadata.last_submission {
        match last.command {
            Command::Read(id) => emit.formatted(format_args!("Last command: UDS22 {:04X}", id.did())),
            Command::FlowControl(id) => emit.formatted(format_args!("Last command: CTS for {:04X}", id.did())),
            Command::Voltage => emit.text("Last command: Voltage"),
            Command::Open => emit.text("Last command: Open"),
            Command::Arbitration => emit.text("Last command: Arbitration"),
            Command::Close => emit.text("Last command: Close"),
        }
    } else {
        emit.text("Last command: unavailable");
    }
    emit.formatted(format_args!(
        "DIDs attempted {}/{} / replies {} / positive {}",
        counts.attempted,
        ReadId::ALL.len(),
        counts.replies,
        counts.positive
    ));
    if let Some(mv) = metadata.adapter_mv {
        emit.formatted(format_args!("Adapter supply: {mv} mV / not ECU voltage"));
    } else {
        emit.text("Adapter supply: unavailable");
    }
    if let Some(trace) = metadata.trace.as_ref() {
        timings(trace, emit);
    } else {
        emit.text("Stage and OPEN timing unavailable");
        if metadata.fault == Some(Error::Cancelled) {
            emit.text("Legacy code: cancel or transport failure");
        }
    }
    if let Some(handle) = metadata.handle {
        emit.formatted(format_args!("OPEN handle observed: 0x{handle:02X}"));
    } else {
        emit.text("No OPEN handle recorded");
    }
    if let Some(last) = metadata.last_submission {
        emit.text(match last.state {
            SendState::NotAttempted => "Local write: NotAttempted",
            SendState::InFlightUnknown => "Local write: InFlightUnknown",
            SendState::LocallyComplete => "Local write: LocallyComplete",
        });
        emit.text("Local completion is not CAN acknowledgment");
    }
    let cleanup = match metadata.cleanup {
        CleanupOutcome::Pending => "Pending",
        CleanupOutcome::Clean => "Clean",
        CleanupOutcome::Failed => "Failed",
        CleanupOutcome::TimedOut => "TimedOut",
    };
    emit.formatted(format_args!("Closed: {} / cleanup: {cleanup}", metadata.completed));
    emit.formatted(format_args!("Started at: {} ms", metadata.started_at_ms));
    emit.formatted(format_args!("Updated at: {} ms", metadata.updated_at_ms));
    if let Some(at) = metadata.ended_at_ms {
        emit.formatted(format_args!("Ended at: {at} ms"));
    }
    emit.text("Engine 7E0 -> 7E8 / 500000 bit/s / raw CAN");
    emit.text("Plan: 28 fixed UDS22 reads / no writes or unlock");
    emit.text("Reads are active CAN traffic, not passive");
    emit.text("Raw results only; not dashboard measurements");
}

/// Appends one compiled read `record` with exact raw prefix to `emit`, preserving unavailable outcomes.
/// A partial write is not displayed as unsent, and NRCs never become successful measurements.
pub(super) fn row(
    record: RowRef<'_>,
    emit: &mut EvidenceLines<'_>,
) {
    emit.formatted(format_args!(
        "ECU READ {:02}/28 / 22 {:04X}",
        record.id().index().saturating_add(1),
        record.id().did()
    ));
    emit.text(record.id().label());
    if let Some(at) = record.attempted_at_ms() {
        emit.formatted(format_args!("Attempt: {at} ms"));
    } else {
        emit.text("Not attempted");
    }
    match record.submitted_at_ms() {
        Some(at) => emit.formatted(format_args!("Local completion: {at} ms")),
        None if record.attempted_at_ms().is_some() => emit.text("Submission unknown / may have sent bytes"),
        None => {}
    }
    match record.status() {
        Some(ReadStatus::Positive) => emit.text("Positive reply / ECU schema unqualified"),
        Some(ReadStatus::Negative(nrc)) => emit.formatted(format_args!("Negative reply: NRC 0x{nrc:02X}")),
        Some(ReadStatus::SessionNotDefault) => emit.text("Default session not established; stopped"),
        None => emit.text("Complete reply unavailable"),
    }
    if let Some(at) = record.completed_at_ms() {
        emit.formatted(format_args!("Reply: {at} ms"));
    }
    emit.formatted(format_args!(
        "Pending: {} / raw {}/{} bytes",
        record.pending(),
        record.raw().len(),
        record.declared_len()
    ));
    if record.raw().len() != usize::from(record.declared_len()) {
        emit.text("Incomplete retained prefix");
    }
    hex(record.raw(), emit);
}

/// Appends terminal `record` prefix to `emit`; it is not a full transport or CAN transcript.
/// Provenance labels retain their prior Debug spelling, followed by exact raw hex.
#[inline]
pub(super) fn terminal(
    record: TerminalRef<'_>,
    emit: &mut EvidenceLines<'_>,
) {
    emit.text(match record.kind {
        EvidenceKind::Envelope => "Last raw prefix: Envelope",
        EvidenceKind::DiagnosticPayload => "Last raw prefix: DiagnosticPayload",
    });
    emit.formatted(format_args!(
        "Retained {}/{} bytes",
        record.raw.len(),
        record.declared_len
    ));
    emit.text("Latest prefix only / not a full wire transcript");
    hex(record.raw, emit);
}

#[cfg(test)]
/// Frozen Debug-equivalent output coverage for all collection-only labels and numeric payloads.
mod tests {
    use super::*;
    use crate::ble::canyonero::collection::Submission;
    use crate::discovery::collection::Evidence;
    extern crate alloc;
    use self::alloc::format;
    use self::alloc::string::String as Message;
    use self::alloc::vec::Vec;
    use crate::ble::session::fixture_checks::{Checked as _, check, check_eq};

    /// Returns rendered summary `value` rows with each ephemeral scratch row copied by the sink.
    fn rows(value: &Summary) -> Vec<Message> {
        let mut output = Vec::new();
        summary(
            value,
            Counts::default(),
            &mut EvidenceLines::new(Some(&mut |row| output.push(Message::from(row)))),
        );
        output
    }

    /// Full-width counters and timings fit without truncating the last value on either OPEN exit.
    ///
    /// # Errors
    /// Returns the first display mismatch, including any legacy cancellation attributed to the operator.
    #[test]
    fn trace_rows_keep_maximum_offsets_and_legacy_uncertainty() -> Result<(), Message> {
        let mut value = *Evidence::new(0).summary();
        value.fault = Some(Error::Cancelled);
        let legacy = "Legacy code: cancel or transport failure";
        check!(rows(&value).iter().any(|line| line == legacy));
        let mut trace = Trace::new();
        trace.prepared = u8::MAX;
        trace.retries = u8::MAX;
        trace.packets = u8::MAX;
        trace.ready_ms = Some(0xFFFE);
        trace.sent_ms = trace.ready_ms;
        trace.first_ms = trace.ready_ms;
        trace.opened_ms = trace.ready_ms;
        trace.last_ms = trace.ready_ms;
        for stage in [
            Step::Admission,
            Step::Publish,
            Step::Queue,
            Step::Credit,
            Step::Backoff,
            Step::Submit,
            Step::Receive,
            Step::Decode,
            Step::Closed,
        ] {
            trace.step = stage;
            value.trace = Some(trace);
            let output = rows(&value);
            check!(
                output
                    .iter()
                    .all(|line| line.is_ascii() && line.len() <= 50 && line != legacy)
            );
            check!(output.iter().any(|line| line.ends_with("/ last cmd 65534 ms")));
            check!(
                output
                    .iter()
                    .any(|line| line == "Credit ready 65534 / local send 65534")
            );
            check!(output.iter().any(|line| line == "First SDU 65534 / handle at 65534"));
            check!(
                output
                    .iter()
                    .any(|line| line == "OPEN SDUs 255 / prepared 255 / pool retries 255")
            );
        }
        trace.step = Step::Decode;
        trace.stopped_ms = trace.opened_ms.take();
        value.trace = Some(trace);
        check!(
            rows(&value)
                .iter()
                .any(|line| line == "First SDU 65534 / stopped at 65534")
        );
        Ok(())
    }

    /// Every error, including all decimal Remote values, retains the previous derived-Debug row bytes.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn error_rows_match_prior_debug_for_every_variant_and_remote_byte() -> Result<(), Message> {
        let mut value = *Evidence::new(u64::MAX).summary();
        let errors = [
            Error::Stale,
            Error::State,
            Error::Capacity,
            Error::Clock,
            Error::Timeout,
            Error::Cancelled,
            Error::Transport,
            Error::Frame,
            Error::Diagnostic,
            Error::PendingLimit,
        ];
        for fault in errors.into_iter().chain((0..=u8::MAX).map(Error::Remote)) {
            value.fault = Some(fault);
            let output = rows(&value);
            check!(output.iter().any(|row| row == &format!("Failure: {fault:?}")));
            check!(output.iter().all(|row| row.len() <= 50 && row.is_ascii()));
        }
        value.fault = None;
        check!(!rows(&value).iter().any(|row| row.starts_with("Failure:")));
        Ok(())
    }

    /// Every command/state/cleanup combination keeps its original label and fixed DID formatting.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn submission_and_cleanup_rows_match_prior_debug_labels() -> Result<(), Message> {
        let mut value = *Evidence::new(0).summary();
        let commands = [Command::Voltage, Command::Open, Command::Arbitration, Command::Close];
        for command in commands
            .into_iter()
            .chain(ReadId::ALL.into_iter().map(Command::Read))
            .chain(ReadId::ALL.into_iter().map(Command::FlowControl))
        {
            for state in [
                SendState::NotAttempted,
                SendState::InFlightUnknown,
                SendState::LocallyComplete,
            ] {
                value.last_submission = Some(Submission {
                    command,
                    state,
                    attempted_at_ms: None,
                    completed_at_ms: None,
                });
                let output = rows(&value);
                let expected = match command {
                    Command::Read(id) => format!("Last command: UDS22 {:04X}", id.did()),
                    Command::FlowControl(id) => format!("Last command: CTS for {:04X}", id.did()),
                    Command::Open | Command::Close | Command::Arbitration | Command::Voltage => {
                        format!("Last command: {command:?}")
                    }
                };
                check!(output.contains(&expected));
                check!(output.contains(&format!("Local write: {state:?}")));
                check!(output.iter().all(|row| row.len() <= 50));
            }
        }
        for completed in [false, true] {
            for cleanup in [
                CleanupOutcome::Pending,
                CleanupOutcome::Clean,
                CleanupOutcome::Failed,
                CleanupOutcome::TimedOut,
            ] {
                value.completed = completed;
                value.cleanup = cleanup;
                let mut count = EvidenceLines::new(None);
                summary(&value, Counts::default(), &mut count);
                let output = rows(&value);
                check_eq!(count.count, output.len());
                check!(output.contains(&format!("Closed: {completed} / cleanup: {cleanup:?}")));
            }
        }
        Ok(())
    }

    /// Both prefix provenances preserve Debug labels and byte evidence at empty/maximum bounds.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn terminal_kind_rows_match_prior_debug_and_raw_boundaries() -> Result<(), Message> {
        let raw = [0xAB; 245];
        for kind in [EvidenceKind::Envelope, EvidenceKind::DiagnosticPayload] {
            for length in [0, 1, 67, 245] {
                let value = TerminalRef {
                    kind,
                    declared_len: u16::MAX,
                    raw: raw.get(..length).checked()?,
                };
                let mut output = Vec::new();
                terminal(
                    value,
                    &mut EvidenceLines::new(Some(&mut |row| output.push(Message::from(row)))),
                );
                let mut count = EvidenceLines::new(None);
                terminal(value, &mut count);
                check_eq!(count.count, output.len());
                check_eq!(output.first().checked()?.as_str(), format!("Last raw prefix: {kind:?}"));
                check_eq!(
                    output.get(1).checked()?.as_str(),
                    format!("Retained {length}/65535 bytes")
                );
                check_eq!(output.len(), 3 + length.div_ceil(16));
                check!(output.iter().all(|row| row.len() <= 50 && row.is_ascii()));
            }
        }
        Ok(())
    }
}
