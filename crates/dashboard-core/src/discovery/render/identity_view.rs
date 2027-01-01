//! INFO trial rows shared by live and frozen capture rendering; never performs I/O.
use super::{EvidenceLines, hex, reason_line};
use crate::ble::canyonero::{CleanupOutcome, DecodeError, Reason, Stage, TransportDomain, parse_frame};
use crate::discovery::ReadResult;
use crate::discovery::identity::{Evidence, VENDOR_UUIDS};

/// Appends optional bounded `evidence` to `emit`. Absent fields stay unavailable.
///
/// Strings are sanitized for display and exact raw bytes follow separately.
/// Returns unit. A decoded identity does not certify adapter access or ECU data.
// Live/saved rendering and pagination share this traversal; keep one bounded
// implementation instead of expanding it into each utility task/count path.
#[inline(never)]
pub(super) fn details(
    evidence: Option<&Evidence>,
    emit: &mut EvidenceLines<'_>,
) {
    emit.text("NGM INFO / explicit selected-peer trial");
    emit.text("Candidate SPSM 129 / source configured");
    emit.text("Discovered SPSM: unavailable");
    emit.text("INFO stage: one adapter query, no ECU request");
    let Some(trial) = evidence else {
        emit.text("Identity attempt evidence unavailable");
        return;
    };
    emit_row!(
        emit,
        "Stage {} / cleanup {}",
        stage_label(trial.metadata().stage),
        cleanup_label(trial.metadata().cleanup)
    );
    emit_row!(emit, "Started at: {} ms", trial.metadata().started_at_ms);
    emit_row!(emit, "Last stage at: {} ms", trial.metadata().updated_at_ms);
    if let Some(at) = trial.metadata().ended_at_ms {
        emit_row!(emit, "Ended at: {at} ms");
    }
    if let Some(fault) = trial.metadata().fault.as_ref() {
        emit_row!(emit, "First failure: {}", stage_label(fault.stage));
        emit_row!(emit, "Failure observed: {} ms", fault.at_ms);
        emit_row!(emit, "Failure: {}", reason_label(fault.reason));
        match fault.reason {
            Reason::Protocol(error) => {
                emit_row!(emit, "Protocol error: {}", decode_label(error));
                if let DecodeError::UnexpectedType(kind) | DecodeError::Remote(kind) = error {
                    emit_row!(emit, "Reply type: 0x{kind:02X}");
                }
            }
            Reason::Transport(transport) => {
                emit_row!(emit, "Transport domain: {}", domain_label(transport.domain));
                if let Some(code) = transport.code {
                    emit_row!(emit, "Transport code: 0x{code:04X}");
                } else {
                    emit.text("Transport code: unavailable");
                }
                emit.text(if transport.partial_send {
                    "Partial send possible: true"
                } else {
                    "Partial send possible: false"
                });
            }
            Reason::TimedOut
            | Reason::TimeReversed
            | Reason::ClockOverflow
            | Reason::Cancelled
            | Reason::Parked
            | Reason::UnexpectedEvent
            | Reason::UnexpectedEmptySdu
            | Reason::Eof
            | Reason::CleanupTimedOut
            | Reason::CleanupFailed => {}
        }
    }
    vendor_rows(trial, emit);
    channel_rows(trial, emit);
    response_rows(trial, emit);
}

/// Appends the INFO submission, bounded raw response and any complete fields
/// from `trial` to `emit`. Missing timing and partial bytes stay explicit.
fn response_rows(
    trial: &Evidence,
    emit: &mut EvidenceLines<'_>,
) {
    if let Some(at) = trial.metadata().request_submitted_at_ms {
        emit_row!(emit, "INFO submitted: {at} ms");
        emit.text("TX: 1F 11 00 00 / not peer acknowledgment");
    } else {
        emit.text("INFO submission: unconfirmed");
    }
    emit_row!(
        emit,
        "RX {} bytes / {} SDUs",
        trial.metadata().observed_bytes,
        trial.metadata().sdu_count
    );
    if trial.metadata().sdu_count == 0 {
        emit.text("Largest SDU: unavailable");
    } else {
        emit_row!(emit, "Largest SDU: {} bytes", trial.metadata().max_sdu_bytes);
    }
    emit.text(if trial.raw_incomplete() {
        "RX HEX / retained prefix only"
    } else {
        "RX HEX / exact observed bytes"
    });
    hex(trial.raw(), emit);
    // A retained prefix can itself look complete despite omitted trailing bytes.
    // Derive fields only from the entire observed stream, matching PC exports.
    if !trial.raw_incomplete()
        && let Ok(id) = parse_frame(trial.raw())
    {
        field("Vendor", id.vendor, emit);
        field("Model", id.model, emit);
        field("Hardware", id.hardware, emit);
        field("Serial", id.serial, emit);
        field("Firmware", id.firmware, emit);
    }
    emit_row!(
        emit,
        "{}",
        if trial.successful() {
            "INFO + cleanup complete / identity only"
        } else {
            "Partial or failed identity trial"
        }
    );
    emit.text("Device-supplied text; not authentication");
}

/// Appends `label` and borrowed `value` to `emit`, sanitizing each at-most50-byte
/// chunk exactly like raw text rows. None emits the explicit empty-field label.
///
/// Returns unit without retaining the borrowed field or constructing a field array.
fn field(
    label: &str,
    value: Option<&str>,
    emit: &mut EvidenceLines<'_>,
) {
    emit.text(label);
    match value {
        Some(field_text) => {
            for chunk in field_text.as_bytes().chunks(50) {
                emit.printable(chunk);
            }
        }
        None => emit.text("Unavailable (empty field)"),
    }
}

/// Returns an exhaustive technical label for lifecycle `stage`, at most19 ASCII bytes.
const fn stage_label(stage: Stage) -> &'static str {
    match stage {
        Stage::Idle => "Idle",
        Stage::Connecting => "Connecting",
        Stage::Discovering => "Discovering",
        Stage::TransportParameters => "TransportParameters",
        Stage::OpeningCoc => "OpeningCoc",
        Stage::SendingInfo => "SendingInfo",
        Stage::AwaitingInfo => "AwaitingInfo",
        Stage::Closing => "Closing",
        Stage::Finished => "Finished",
    }
}

/// Returns the exact technical `cleanup` state without a nested formatter.
const fn cleanup_label(cleanup: CleanupOutcome) -> &'static str {
    match cleanup {
        CleanupOutcome::Pending => "Pending",
        CleanupOutcome::Clean => "Clean",
        CleanupOutcome::Failed => "Failed",
        CleanupOutcome::TimedOut => "TimedOut",
    }
}

/// Returns the technical `reason` category; payloads receive separate exact rows.
const fn reason_label(reason: Reason) -> &'static str {
    match reason {
        Reason::Protocol(_) => "Protocol",
        Reason::TimedOut => "TimedOut",
        Reason::TimeReversed => "TimeReversed",
        Reason::ClockOverflow => "ClockOverflow",
        Reason::Cancelled => "Cancelled",
        Reason::Parked => "Parked",
        Reason::Transport(_) => "Transport",
        Reason::UnexpectedEvent => "UnexpectedEvent",
        Reason::UnexpectedEmptySdu => "UnexpectedEmptySdu",
        Reason::Eof => "Eof",
        Reason::CleanupTimedOut => "CleanupTimedOut",
        Reason::CleanupFailed => "CleanupFailed",
    }
}

/// Returns the exact protocol `error` category; message-type bytes are rendered separately.
const fn decode_label(error: DecodeError) -> &'static str {
    match error {
        DecodeError::Marker => "Marker",
        DecodeError::UnsupportedSize => "UnsupportedSize",
        DecodeError::UnexpectedType(_) => "UnexpectedType",
        DecodeError::Remote(_) => "Remote",
        DecodeError::TrailingData => "TrailingData",
        DecodeError::Truncated => "Truncated",
        DecodeError::FieldCount => "FieldCount",
        DecodeError::FieldTooLong => "FieldTooLong",
        DecodeError::InvalidUtf8 => "InvalidUtf8",
        DecodeError::ControlCharacter => "ControlCharacter",
    }
}

/// Returns the technical transport `domain` name; absent codes are never inferred as zero.
const fn domain_label(domain: TransportDomain) -> &'static str {
    match domain {
        TransportDomain::Hci => "HCI",
        TransportDomain::Att => "ATT",
        TransportDomain::L2cap => "L2CAP",
        TransportDomain::Local => "Local",
    }
}

/// Returns the bounded read `result` label; raw failure codes remain in their own row.
const fn read_label(result: ReadResult) -> &'static str {
    match result {
        ReadResult::Ok => "Ok",
        ReadResult::Protected => "Protected",
        ReadResult::Unavailable => "Unavailable",
        ReadResult::Error => "Error",
    }
}

/// Appends `label` and decimal `value` to `emit`, keeping None unavailable and
/// Some(0) a valid observed zero. Returns unit; labels are fixed local text.
fn scalar(
    label: &str,
    value: Option<u16>,
    emit: &mut EvidenceLines<'_>,
) {
    match value {
        Some(number) => emit_row!(emit, "{label}: {number}"),
        None => emit_row!(emit, "{label}: unavailable"),
    }
}

/// Write negotiated and offered parameters from `trial` into `emit` when a channel exists.
///
/// A missing peer MTU remains unavailable even when local credits are zero in
/// [`channel_rows_distinguish_missing_peer_mtu_from_zero_credits`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/render/identity_view.rs).
fn channel_rows(
    trial: &Evidence,
    emit: &mut EvidenceLines<'_>,
) {
    if let Some(channel) = trial.metadata().channel.as_ref() {
        emit_row!(
            emit,
            "Offered RX MTU/MPS: {}/{}",
            channel.offered_mtu,
            channel.offered_mps
        );
        scalar("Offered credits", Some(channel.offered_credits), emit);
        scalar("Local RX MTU bytes", channel.local_mtu, emit);
        scalar("Local RX MPS bytes", channel.local_mps, emit);
        scalar("Peer RX MTU bytes", channel.peer_mtu, emit);
        scalar("Peer RX MPS bytes", channel.peer_mps, emit);
        scalar("Local CID", channel.local_cid, emit);
        scalar("Peer CID", channel.peer_cid, emit);
        scalar("Local credits", channel.local_credits, emit);
        scalar("Peer credits", channel.peer_credits, emit);
    }
}
/// Append each configured vendor UUID to `emit` with the bytes or absence observed in `trial`.
///
/// A retained 64-byte read leaves the three absent UUIDs explicitly unobserved in
/// [`vendor_status_and_maximum_scalars_remain_complete`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/render/identity_view.rs).
fn vendor_rows(
    trial: &Evidence,
    emit: &mut EvidenceLines<'_>,
) {
    for (uuid, observed) in VENDOR_UUIDS.iter().zip(&trial.metadata().vendor_values) {
        emit_row!(emit, "VENDOR READ {uuid:04X} / raw, uninterpreted");
        if let Some(reading) = observed.as_ref() {
            emit_row!(
                emit,
                "Handle {:04X} / service {:04X}",
                reading.handle,
                reading.service_start
            );
            emit_row!(emit, "{} / {} ms", read_label(reading.result), reading.elapsed_ms);
            if let Some(failure) = reading.failure {
                reason_line("Read error", failure, emit);
            }
            if reading.value.truncated {
                emit.text("Read prefix truncated");
            }
            hex(reading.value.as_slice(), emit);
        } else {
            emit.text("Not observed");
        }
    }
}
#[cfg(test)]
/// Rendered identity values retain full bounded counters and do not promote omitted bytes.
mod tests {
    extern crate alloc;
    use self::alloc::format;
    use self::alloc::string::String as Message;
    use self::alloc::vec::Vec;
    use super::*;
    use crate::ble::canyonero::{Fault, TransportFault};
    use crate::ble::session::fixture_checks::{Checked as _, check, check_eq};

    /// Fault payloads remain explicit and bounded, including exact remote bytes and unavailable transport codes.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn fault_payloads_use_separate_exact_technical_rows() -> Result<(), Message> {
        let mut evidence = Evidence::new(0);
        evidence.metadata_mut().fault = Some(Fault {
            stage: Stage::AwaitingInfo,
            at_ms: u64::MAX,
            reason: Reason::Protocol(DecodeError::Remote(0xEF)),
        });
        let rendered = rows(&evidence);
        check!(rendered.iter().any(|row| row == "Failure: Protocol"));
        check!(rendered.iter().any(|row| row == "Protocol error: Remote"));
        check!(rendered.iter().any(|row| row == "Reply type: 0xEF"));
        check!(
            rendered
                .iter()
                .any(|row| row == "Failure observed: 18446744073709551615 ms")
        );
        evidence.metadata_mut().fault.as_mut().checked()?.reason = Reason::Transport(TransportFault {
            domain: TransportDomain::L2cap,
            code: None,
            partial_send: true,
        });
        let transport_rows = rows(&evidence);
        check!(transport_rows.iter().any(|row| row == "Failure: Transport"));
        check!(transport_rows.iter().any(|row| row == "Transport domain: L2CAP"));
        check!(transport_rows.iter().any(|row| row == "Transport code: unavailable"));
        check!(transport_rows.iter().any(|row| row == "Partial send possible: true"));
        check!(transport_rows.iter().all(|row| row.is_ascii() && row.len() <= 50));
        Ok(())
    }

    /// Every lifecycle combination retains its complete labels within one50-byte row.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn lifecycle_labels_are_exhaustive_and_unclipped() -> Result<(), Message> {
        for (stage, name) in [
            (Stage::Idle, "Idle"),
            (Stage::Connecting, "Connecting"),
            (Stage::Discovering, "Discovering"),
            (Stage::TransportParameters, "TransportParameters"),
            (Stage::OpeningCoc, "OpeningCoc"),
            (Stage::SendingInfo, "SendingInfo"),
            (Stage::AwaitingInfo, "AwaitingInfo"),
            (Stage::Closing, "Closing"),
            (Stage::Finished, "Finished"),
        ] {
            for (cleanup, label) in [
                (CleanupOutcome::Pending, "Pending"),
                (CleanupOutcome::Clean, "Clean"),
                (CleanupOutcome::Failed, "Failed"),
                (CleanupOutcome::TimedOut, "TimedOut"),
            ] {
                let mut evidence = Evidence::new(u64::MAX);
                evidence.metadata_mut().stage = stage;
                evidence.metadata_mut().cleanup = cleanup;
                evidence.metadata_mut().fault = Some(Fault {
                    stage,
                    reason: Reason::TimedOut,
                    at_ms: u64::MAX,
                });
                let rendered = rows(&evidence);
                check!(
                    rendered
                        .iter()
                        .any(|entry| entry == &format!("Stage {name} / cleanup {label}"))
                );
                check!(rendered.iter().any(|entry| entry == &format!("First failure: {name}")));
                check!(rendered.iter().all(|entry| entry.is_ascii() && entry.len() <= 50));
            }
        }
        Ok(())
    }

    /// All simple reasons and protocol error classes remain distinguishable without Debug formatting.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn every_failure_category_has_an_exact_visible_label() -> Result<(), Message> {
        let mut evidence = Evidence::new(0);
        for (reason, label) in [
            (Reason::TimedOut, "TimedOut"),
            (Reason::TimeReversed, "TimeReversed"),
            (Reason::ClockOverflow, "ClockOverflow"),
            (Reason::Cancelled, "Cancelled"),
            (Reason::Parked, "Parked"),
            (Reason::UnexpectedEvent, "UnexpectedEvent"),
            (Reason::UnexpectedEmptySdu, "UnexpectedEmptySdu"),
            (Reason::Eof, "Eof"),
            (Reason::CleanupTimedOut, "CleanupTimedOut"),
            (Reason::CleanupFailed, "CleanupFailed"),
        ] {
            evidence.metadata_mut().fault = Some(Fault {
                stage: Stage::Closing,
                reason,
                at_ms: 0,
            });
            let rendered = rows(&evidence);
            check!(rendered.iter().any(|entry| entry == &format!("Failure: {label}")));
            check!(rendered.iter().all(|entry| entry.is_ascii() && entry.len() <= 50));
        }
        for (error, label) in [
            (DecodeError::Marker, "Marker"),
            (DecodeError::UnsupportedSize, "UnsupportedSize"),
            (DecodeError::UnexpectedType(0x80), "UnexpectedType"),
            (DecodeError::Remote(0xEF), "Remote"),
            (DecodeError::TrailingData, "TrailingData"),
            (DecodeError::Truncated, "Truncated"),
            (DecodeError::FieldCount, "FieldCount"),
            (DecodeError::FieldTooLong, "FieldTooLong"),
            (DecodeError::InvalidUtf8, "InvalidUtf8"),
            (DecodeError::ControlCharacter, "ControlCharacter"),
        ] {
            evidence.metadata_mut().fault = Some(Fault {
                stage: Stage::AwaitingInfo,
                reason: Reason::Protocol(error),
                at_ms: 0,
            });
            let rendered = rows(&evidence);
            check!(rendered.iter().any(|entry| entry == "Failure: Protocol"));
            check!(
                rendered
                    .iter()
                    .any(|entry| entry == &format!("Protocol error: {label}"))
            );
            check!(rendered.iter().all(|entry| entry.is_ascii() && entry.len() <= 50));
        }
        Ok(())
    }

    /// Every reply byte and transport-domain/code boundary remains exact; unavailable never becomes zero.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn exact_error_codes_domains_and_partial_send_survive_rendering() -> Result<(), Message> {
        let mut evidence = Evidence::new(0);
        for byte in 0..=u8::MAX {
            for error in [DecodeError::Remote(byte), DecodeError::UnexpectedType(byte)] {
                evidence.metadata_mut().fault = Some(Fault {
                    stage: Stage::AwaitingInfo,
                    reason: Reason::Protocol(error),
                    at_ms: 0,
                });
                let rendered = rows(&evidence);
                check!(
                    rendered
                        .iter()
                        .any(|entry| entry == &format!("Reply type: 0x{byte:02X}"))
                );
            }
        }
        for (domain, name) in [
            (TransportDomain::Hci, "HCI"),
            (TransportDomain::Att, "ATT"),
            (TransportDomain::L2cap, "L2CAP"),
            (TransportDomain::Local, "Local"),
        ] {
            for code in [None, Some(0), Some(1), Some(0xFF), Some(0x100), Some(u16::MAX)] {
                for partial_send in [false, true] {
                    evidence.metadata_mut().fault = Some(Fault {
                        stage: Stage::SendingInfo,
                        at_ms: 0,
                        reason: Reason::Transport(TransportFault {
                            domain,
                            code,
                            partial_send,
                        }),
                    });
                    let rendered = rows(&evidence);
                    check!(rendered.iter().any(|entry| entry == "Failure: Transport"));
                    check!(
                        rendered
                            .iter()
                            .any(|entry| entry == &format!("Transport domain: {name}"))
                    );
                    let expected = code.map_or_else(
                        || Message::from("Transport code: unavailable"),
                        |number| format!("Transport code: 0x{number:04X}"),
                    );
                    check!(rendered.iter().any(|entry| entry == &expected));
                    check!(
                        rendered
                            .iter()
                            .any(|entry| entry == &format!("Partial send possible: {partial_send}"))
                    );
                    check!(rendered.iter().all(|entry| entry.is_ascii() && entry.len() <= 50));
                }
            }
        }
        Ok(())
    }

    /// Distinguish an absent channel, absent directional observations and measured zero credits.
    ///
    /// # Errors
    ///
    /// Return the first unexpected row, invalid fixture or count mismatch.
    #[test]
    fn channel_rows_distinguish_missing_peer_mtu_from_zero_credits() -> Result<(), Message> {
        use crate::discovery::identity::ChannelParameters;

        let mut trial = Evidence::new(0);
        let mut absent = EvidenceLines::new(None);
        channel_rows(&trial, &mut absent);
        check_eq!(absent.count, 0);
        let offered = ChannelParameters {
            offered_mtu: 245,
            offered_mps: 247,
            offered_credits: 1,
            local_mtu: Some(245),
            local_mps: Some(247),
            peer_mtu: None,
            peer_mps: None,
            local_cid: Some(0x40),
            peer_cid: None,
            local_credits: Some(0),
            peer_credits: None,
        };
        for (peer_mtu, expected) in [
            (None, "Peer RX MTU bytes: unavailable"),
            (Some(u16::MAX), "Peer RX MTU bytes: 65535"),
        ] {
            let channel = ChannelParameters { peer_mtu, ..offered };
            check!(channel.valid());
            trial.metadata_mut().channel = Some(channel);
            let mut observed = Vec::<Message>::new();
            channel_rows(
                &trial,
                &mut EvidenceLines::new(Some(&mut |line| observed.push(line.into()))),
            );
            check_eq!(
                observed,
                [
                    "Offered RX MTU/MPS: 245/247",
                    "Offered credits: 1",
                    "Local RX MTU bytes: 245",
                    "Local RX MPS bytes: 247",
                    expected,
                    "Peer RX MPS bytes: unavailable",
                    "Local CID: 64",
                    "Peer CID: unavailable",
                    "Local credits: 0",
                    "Peer credits: unavailable",
                ]
            );
            let mut count = EvidenceLines::new(None);
            channel_rows(&trial, &mut count);
            check_eq!(count.count, observed.len());
            check!(rows(&trial).windows(observed.len()).any(|window| window == observed));
        }
        Ok(())
    }

    /// Borrowed vendor records retain full read status, duration, handles and all 64 raw bytes.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn vendor_status_and_maximum_scalars_remain_complete() -> Result<(), Message> {
        use crate::discovery::{FailureReason, InfoValue, Payload};
        let mut evidence = Evidence::new(u64::MAX);
        for (result, label) in [
            (ReadResult::Ok, "Ok"),
            (ReadResult::Protected, "Protected"),
            (ReadResult::Unavailable, "Unavailable"),
            (ReadResult::Error, "Error"),
        ] {
            evidence.metadata_mut().vendor_values[0] = Some(InfoValue {
                service_start: u16::MAX,
                handle: u16::MAX,
                uuid: 0x81,
                value: Payload::new(&[0xFF; 64]),
                result,
                elapsed_ms: u32::MAX,
                failure: if result == ReadResult::Ok {
                    None
                } else {
                    Some(FailureReason::Att(0xFF))
                },
            });
            let rendered = rows(&evidence);
            check!(rendered.iter().any(|entry| entry == "Handle FFFF / service FFFF"));
            check_eq!(
                rendered.iter().filter(|entry| entry.as_str() == "Not observed").count(),
                3
            );
            for uuid in [0x0082_u16, 0xFFF2, 0xFFF3] {
                let heading = format!("VENDOR READ {uuid:04X} / raw, uninterpreted");
                check!(
                    rendered.windows(2).any(
                        |window| matches!(window, [title, status] if title == &heading && status == "Not observed")
                    )
                );
            }
            check!(
                rendered
                    .iter()
                    .any(|entry| entry == &format!("{label} / 4294967295 ms"))
            );
            check_eq!(
                rendered
                    .iter()
                    .filter(|entry| entry.as_str() == "FF FF FF FF FF FF FF FF FF FF FF FF FF FF FF FF")
                    .count(),
                4
            );
            check!(rendered.iter().all(|entry| entry.is_ascii() && entry.len() <= 50));
        }
        Ok(())
    }

    /// Returns all displayed rows for synthetic `evidence`; never performs I/O.
    fn rows(evidence: &Evidence) -> Vec<Message> {
        let mut rows = Vec::new();
        details(
            Some(evidence),
            &mut EvidenceLines::new(Some(&mut |row| rows.push(row.into()))),
        );
        rows
    }

    /// Full-width counters must remain inspectable rather than disappear at the 50-byte row bound.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn maximum_receive_counters_are_complete() -> Result<(), Message> {
        let mut evidence = Evidence::new(u64::MAX);
        evidence.metadata_mut().observed_bytes = u64::MAX;
        evidence.metadata_mut().sdu_count = u32::MAX;
        let rows = rows(&evidence);
        check!(
            rows.iter()
                .any(|entry| entry == "RX 18446744073709551615 bytes / 4294967295 SDUs")
        );
        check!(rows.iter().all(|entry| entry.is_ascii() && entry.len() <= 50));
        Ok(())
    }

    /// No delivered SDU has no maximum; one delivered empty SDU has an observed zero.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn absent_sdu_is_distinct_from_observed_empty_sdu() -> Result<(), Message> {
        let mut evidence = Evidence::new(0);
        check!(rows(&evidence).iter().any(|entry| entry == "Largest SDU: unavailable"));
        evidence.metadata_mut().sdu_count = 1;
        check!(rows(&evidence).iter().any(|entry| entry == "Largest SDU: 0 bytes"));
        Ok(())
    }

    /// A complete-looking retained prefix with omitted trailing bytes is not a complete reply.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn omitted_bytes_suppress_derived_identity() -> Result<(), Message> {
        let raw = b"\x1f\x91\x00\x09v\nm\nh\ns\nf";
        let mut evidence = Evidence::new(0);
        check!(evidence.restore_prefix(raw));
        evidence.metadata_mut().observed_bytes = u64::try_from(raw.len()).checked()?;
        check!(rows(&evidence).iter().any(|entry| entry == "Vendor"));
        evidence.metadata_mut().observed_bytes += 1;
        let rows = rows(&evidence);
        check!(!rows.iter().any(|entry| entry == "Vendor"));
        check!(rows.iter().any(|entry| entry == "RX HEX / retained prefix only"));
        Ok(())
    }
}
