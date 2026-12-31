//! Capture v6 and v7 share raw collection records. Only v7 appends frozen diagnostics to metadata.
use super::{CaptureError, Reader, Writer};
use crate::ble::canyonero::CleanupOutcome;
use crate::ble::canyonero::collection::{Command, Error, EvidenceKind, ReadStatus, SendState, Submission};
use crate::ble::canyonero::reads::ReadId;
use crate::ble::canyonero::trace::Trace;
use crate::discovery::collection::{Evidence, RowRef, Summary};

/// Borrowed latest terminal prefix, not a complete command transcript or successful response.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::canyonero::collection::EvidenceKind;
/// use dashboard_core::discovery::capture::TerminalRef;
/// let prefix = TerminalRef {
///     kind: EvidenceKind::Envelope,
///     declared_len: 3,
///     raw: &[1, 2],
/// };
/// assert!(
///     prefix.raw.len() < usize::from(prefix.declared_len),
///     "partial envelope"
/// );
/// ```
#[derive(Clone, Copy, Debug)]
pub struct TerminalRef<'capture> {
    /// Envelope or reassembled diagnostic provenance.
    pub kind: EvidenceKind,
    /// Announced prefix length, at most 245, including bytes not yet published.
    pub declared_len: u16,
    /// Exact retained prefix, never longer than the declared length.
    pub raw: &'capture [u8],
}

/// Returns the closed manifest entry for canonical index `code`; arbitrary DIDs cannot be constructed.
///
/// Index 28 lies outside the fixed manifest. See
/// [`flow_control_and_remote_fault_keep_explicit_payloads`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive/collection_codec.rs).
///
/// # Errors
/// Rejects an index outside the compiled manifest.
fn read_id(code: u8) -> Result<ReadId, CaptureError> {
    ReadId::ALL
        .get(usize::from(code))
        .copied()
        .ok_or(CaptureError::InvalidData)
}
/// Returns stable fault tag and auxiliary byte for `error`; no representation casts.
///
/// Remote code 0xE0 is preserved after tag 7. See
/// [`flow_control_and_remote_fault_keep_explicit_payloads`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive/collection_codec.rs).
const fn fault_code(error: Error) -> (u8, u8) {
    match error {
        Error::Stale => (0, 0),
        Error::State => (1, 0),
        Error::Capacity => (2, 0),
        Error::Clock => (3, 0),
        Error::Timeout => (4, 0),
        Error::Cancelled => (5, 0),
        Error::Frame => (6, 0),
        Error::Remote(code) => (7, code),
        Error::Diagnostic => (8, 0),
        Error::PendingLimit => (9, 0),
        Error::Transport => (10, 0),
    }
}
/// Decodes stable fault `tag`/`value`, rejecting noncanonical auxiliary fields.
/// Returns the recorded protocol error, or `InvalidData` for an unknown/noncanonical encoding.
///
/// A local frame failure rejects a stray remote byte. See
/// [`flow_control_and_remote_fault_keep_explicit_payloads`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive/collection_codec.rs).
///
/// # Errors
/// Rejects an unknown tag or a nonzero payload on a local error.
const fn fault(
    tag: u8,
    value: u8,
) -> Result<Error, CaptureError> {
    if tag != 7 && value != 0 {
        return Err(CaptureError::InvalidData);
    }
    Ok(match tag {
        0 => Error::Stale,
        1 => Error::State,
        2 => Error::Capacity,
        3 => Error::Clock,
        4 => Error::Timeout,
        5 => Error::Cancelled,
        6 => Error::Frame,
        7 => Error::Remote(value),
        8 => Error::Diagnostic,
        9 => Error::PendingLimit,
        10 => Error::Transport,
        _ => return Err(CaptureError::InvalidData),
    })
}
/// Writes `command` as stable kind plus optional compiled read identity; errors leave a prefix.
/// `writer` receives or measures the encoding. Returns unit on completion or its capacity error.
///
/// A session read and its flow control encode as 3,0 and 4,0. See
/// [`flow_control_and_remote_fault_keep_explicit_payloads`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive/collection_codec.rs).
///
/// # Errors
/// Rejects an unrepresentable read index or an exhausted writer.
fn write_command(
    writer: &mut Writer<'_>,
    command: Command,
) -> Result<(), CaptureError> {
    let (tag, read) = match command {
        Command::Voltage => (0, None),
        Command::Open => (1, None),
        Command::Arbitration => (2, None),
        Command::Read(id) => (3, Some(id)),
        Command::FlowControl(id) => (4, Some(id)),
        Command::Close => (5, None),
    };
    writer.u8(tag)?;
    if let Some(id) = read {
        writer.u8(u8::try_from(id.index()).map_err(|_overflow| CaptureError::InvalidData)?)?;
    }
    Ok(())
}
/// Reads one closed command from `reader`, rejecting unknown tags/identities.
/// Returns the decoded command or a truncation/invalid-data error after consuming its prefix.
///
/// A flow-control tag rejects an out-of-range index. See
/// [`flow_control_and_remote_fault_keep_explicit_payloads`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive/collection_codec.rs).
///
/// # Errors
/// Rejects a missing or unknown command or manifest index.
fn read_command(reader: &mut Reader<'_>) -> Result<Command, CaptureError> {
    Ok(match reader.u8()? {
        0 => Command::Voltage,
        1 => Command::Open,
        2 => Command::Arbitration,
        3 => Command::Read(read_id(reader.u8()?)?),
        4 => Command::FlowControl(read_id(reader.u8()?)?),
        5 => Command::Close,
        _ => return Err(CaptureError::InvalidData),
    })
}
/// Writes or measures `summary` in `writer`, including its manifest count and optional v7 trace.
/// Returns unit on completion. Errors leave untrusted partial output.
///
/// A 7 ms start populates both initial timestamps. See
/// [`summary_decode_retains_only_partial_destination_on_error`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive/collection_codec.rs).
///
/// # Errors
/// Rejects invalid traces or transport errors without a trace. An invalid command index or
/// exhausted writer can leave a partial summary.
// Real encoding and worst-case admission share this body under utility LTO.
#[inline(never)]
pub(super) fn write_summary(
    writer: &mut Writer<'_>,
    summary: &Summary,
) -> Result<(), CaptureError> {
    if summary.fault == Some(Error::Transport) && summary.trace.is_none() {
        return Err(CaptureError::InvalidData);
    }
    writer.u8(1)?;
    writer.u16(0x7E0)?;
    writer.u16(0x7E8)?;
    writer.u8(28)?;
    writer.u64(summary.started_at_ms)?;
    writer.u64(summary.updated_at_ms)?;
    writer.opt_u64(summary.ended_at_ms)?;
    writer.bool(summary.adapter_mv.is_some())?;
    if let Some(millivolts) = summary.adapter_mv {
        writer.u16(millivolts)?;
    }
    writer.opt_u8(summary.handle)?;
    writer.bool(summary.configured)?;
    writer.bool(summary.completed)?;
    writer.bool(summary.fault.is_some())?;
    if let Some(error) = summary.fault {
        let (tag, value) = fault_code(error);
        writer.u8(tag)?;
        writer.u8(value)?;
    }
    writer.u8(match summary.cleanup {
        CleanupOutcome::Pending => 0,
        CleanupOutcome::Clean => 1,
        CleanupOutcome::Failed => 2,
        CleanupOutcome::TimedOut => 3,
    })?;
    writer.bool(summary.last_submission.is_some())?;
    if let Some(last) = summary.last_submission {
        write_command(writer, last.command)?;
        writer.u8(match last.state {
            SendState::NotAttempted => 0,
            SendState::InFlightUnknown => 1,
            SendState::LocallyComplete => 2,
        })?;
        writer.opt_u64(last.attempted_at_ms)?;
        writer.opt_u64(last.completed_at_ms)?;
    }
    writer.u8(match summary.terminal_kind {
        None => 0,
        Some(EvidenceKind::Envelope) => 1,
        Some(EvidenceKind::DiagnosticPayload) => 2,
    })?;
    writer.u16(summary.terminal_len)?;
    if let Some(trace) = summary.trace.as_ref() {
        if !trace.valid() {
            return Err(CaptureError::InvalidData);
        }
        writer.bytes(&trace.bytes())?;
    }
    Ok(())
}
/// Reads `reader` into reusable unpublished `destination`, returning the fixed manifest count 28.
/// `with_trace` requires exactly one additional 16-byte diagnostic snapshot in the v7 summary.
///
/// After the version/address/count prefix passes, fields replace the slot in wire order;
/// truncation/invalid-data errors may leave partial metadata, which must never be published.
/// Full timestamp, response and cleanup relationships remain the outer decoder's responsibility.
///
/// Omitting the final byte cannot publish a complete summary. See
/// [`summary_decode_retains_only_partial_destination_on_error`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive/collection_codec.rs).
///
/// # Errors
/// Rejects truncated metadata, an unexpected version, address or count, and noncanonical fields.
pub(super) fn read_summary(
    reader: &mut Reader<'_>,
    destination: &mut Option<Summary>,
    with_trace: bool,
) -> Result<u8, CaptureError> {
    if reader.u8()? != 1 || reader.u16()? != 0x7E0 || reader.u16()? != 0x7E8 {
        return Err(CaptureError::InvalidData);
    }
    let count = reader.u8()?;
    if count != 28 {
        return Err(CaptureError::InvalidData);
    }
    let summary = destination.insert(Summary::new(0));
    summary.started_at_ms = reader.u64()?;
    summary.updated_at_ms = reader.u64()?;
    summary.ended_at_ms = reader.opt_u64()?;
    summary.adapter_mv = if reader.bool()? { Some(reader.u16()?) } else { None };
    summary.handle = reader.opt_u8()?;
    summary.configured = reader.bool()?;
    summary.completed = reader.bool()?;
    summary.fault = if reader.bool()? {
        Some(fault(reader.u8()?, reader.u8()?)?)
    } else {
        None
    };
    summary.cleanup = match reader.u8()? {
        0 => CleanupOutcome::Pending,
        1 => CleanupOutcome::Clean,
        2 => CleanupOutcome::Failed,
        3 => CleanupOutcome::TimedOut,
        _ => return Err(CaptureError::InvalidData),
    };
    summary.last_submission = if reader.bool()? {
        Some(Submission {
            command: read_command(reader)?,
            state: match reader.u8()? {
                0 => SendState::NotAttempted,
                1 => SendState::InFlightUnknown,
                2 => SendState::LocallyComplete,
                _ => return Err(CaptureError::InvalidData),
            },
            attempted_at_ms: reader.opt_u64()?,
            completed_at_ms: reader.opt_u64()?,
        })
    } else {
        None
    };
    summary.terminal_kind = match reader.u8()? {
        0 => None,
        1 => Some(EvidenceKind::Envelope),
        2 => Some(EvidenceKind::DiagnosticPayload),
        _ => return Err(CaptureError::InvalidData),
    };
    summary.terminal_len = reader.u16()?;
    if with_trace {
        let bytes = reader.take(16)?.try_into().map_err(|_size| CaptureError::Truncated)?;
        summary.trace = Some(Trace::from_bytes(bytes).ok_or(CaptureError::InvalidData)?);
    }
    if summary.fault == Some(Error::Transport) && summary.trace.is_none() {
        return Err(CaptureError::InvalidData);
    }
    Ok(count)
}
/// Writes borrowed `row` as tag 5, preserving incomplete prefix state; errors leave partial bytes.
/// `writer` receives or measures the record. Returns unit on completion or its capacity error.
///
/// A present zero adds all eight timestamp bytes. See
/// [`row_timestamp_presence_and_extrema_keep_exact_wire_bytes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive/collection_codec.rs).
///
/// # Errors
/// Rejects an unrepresentable index or length, or exhausted output.
// Keep real rows and reservation rows on the same bounded serializer call path.
#[inline(never)]
fn write_row(
    writer: &mut Writer<'_>,
    row: RowRef<'_>,
) -> Result<(), CaptureError> {
    writer.record(5, |record| {
        record.u8(u8::try_from(row.id().index()).map_err(|_overflow| CaptureError::InvalidData)?)?;
        record.u16(row.id().did())?;
        record.opt_u64(row.attempted_at_ms())?;
        record.opt_u64(row.submitted_at_ms())?;
        record.opt_u64(row.completed_at_ms())?;
        let (tag, nrc) = match row.status() {
            None => (0, 0),
            Some(ReadStatus::Positive) => (1, 0),
            Some(ReadStatus::Negative(code)) => (2, code),
            Some(ReadStatus::SessionNotDefault) => (3, 0),
        };
        record.u8(tag)?;
        record.u8(nrc)?;
        record.u8(row.pending())?;
        record.u8(row.declared_len())?;
        record.u8(u8::try_from(row.raw().len()).map_err(|_overflow| CaptureError::InvalidData)?)?;
        record.bytes(row.raw())
    })
}
/// Reads one tag 5 body from `reader`, returning a borrowed row after primitive bounds validation.
///
/// A maximum timestamp stays distinct from a missing timestamp. See
/// [`row_timestamp_presence_and_extrema_keep_exact_wire_bytes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive/collection_codec.rs).
///
/// # Errors
/// Rejects unknown or mismatched DIDs, bad status or bounds, and truncated fields.
// Validation-only callers discard the row; inlining avoids constructing its unused return value.
#[inline]
pub(super) fn read_row<'capture>(reader: &mut Reader<'capture>) -> Result<RowRef<'capture>, CaptureError> {
    let id = read_id(reader.u8()?)?;
    if reader.u16()? != id.did() {
        return Err(CaptureError::InvalidData);
    }
    let attempted_at_ms = reader.opt_u64()?;
    let submitted_at_ms = reader.opt_u64()?;
    let completed_at_ms = reader.opt_u64()?;
    let tag = reader.u8()?;
    let nrc = reader.u8()?;
    if tag != 2 && nrc != 0 {
        return Err(CaptureError::InvalidData);
    }
    let status = match tag {
        0 => None,
        1 => Some(ReadStatus::Positive),
        2 => Some(ReadStatus::Negative(nrc)),
        3 => Some(ReadStatus::SessionNotDefault),
        _ => return Err(CaptureError::InvalidData),
    };
    let pending = reader.u8()?;
    let declared_len = reader.u8()?;
    let len = usize::from(reader.u8()?);
    if len > 67 || usize::from(declared_len) > 67 || len > usize::from(declared_len) || pending > 3 {
        return Err(CaptureError::InvalidData);
    }
    Ok(RowRef::new(
        id,
        [attempted_at_ms, submitted_at_ms, completed_at_ms],
        status,
        pending,
        declared_len,
        reader.take(len)?,
    ))
}
/// Writes the one borrowed terminal prefix as tag 6; errors preserve an untrusted prefix.
///
/// `writer` receives or measures `terminal`'s provenance, declared length and exact retained bytes.
/// Returns unit on completion or the writer's capacity error; semantic admission is separate.
///
/// A two-byte retained prefix preserves its declared length of three. See
/// [`interrupted_terminal_keeps_the_declared_length`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive/collection_codec.rs).
///
/// # Errors
/// An unrepresentable length or insufficient space leaves an incomplete record.
fn write_terminal(
    writer: &mut Writer<'_>,
    terminal: TerminalRef<'_>,
) -> Result<(), CaptureError> {
    writer.record(6, |record| {
        record.u8(match terminal.kind {
            EvidenceKind::Envelope => 0,
            EvidenceKind::DiagnosticPayload => 1,
        })?;
        record.u16(terminal.declared_len)?;
        record.u16(u16::try_from(terminal.raw.len()).map_err(|_overflow| CaptureError::InvalidData)?)?;
        record.bytes(terminal.raw)
    })
}
/// Reads a terminal prefix without allocating or claiming complete envelope semantics.
///
/// `reader` supplies the tag 6 body. Returns borrowed provenance/bytes or truncation/invalid-data errors;
/// the declared limit is 245 bytes for envelopes and 67 for diagnostic payloads.
///
/// A diagnostic prefix declaring 68 bytes is invalid. See
/// [`interrupted_terminal_keeps_the_declared_length`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive/collection_codec.rs).
///
/// # Errors
/// Rejects unknown kinds, invalid lengths or truncated data.
pub(super) fn read_terminal<'capture>(reader: &mut Reader<'capture>) -> Result<TerminalRef<'capture>, CaptureError> {
    let kind = match reader.u8()? {
        0 => EvidenceKind::Envelope,
        1 => EvidenceKind::DiagnosticPayload,
        _ => return Err(CaptureError::InvalidData),
    };
    let declared_len = reader.u16()?;
    let len = reader.u16()?;
    if declared_len > 245 || len > declared_len || (kind == EvidenceKind::DiagnosticPayload && declared_len > 67) {
        return Err(CaptureError::InvalidData);
    }
    Ok(TerminalRef {
        kind,
        declared_len,
        raw: reader.take(usize::from(len))?,
    })
}
/// Writes all 28 manifest rows and optional terminal prefix borrowed from `evidence`; no evidence clone.
/// `writer` receives or measures the records. Returns unit or a capacity error leaving a partial prefix.
///
/// The envelope follows all 28 rows even with no read attempts. See
/// [`interrupted_terminal_keeps_the_declared_length`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive/collection_codec.rs).
///
/// # Errors
/// Rejects unrepresentable row or terminal fields and insufficient space.
pub(super) fn write_records(
    writer: &mut Writer<'_>,
    evidence: &Evidence,
) -> Result<(), CaptureError> {
    for id in ReadId::ALL {
        write_row(writer, evidence.row(id))?;
    }
    if let Some(kind) = evidence.summary().terminal_kind {
        write_terminal(
            writer,
            TerminalRef {
                kind,
                declared_len: evidence.summary().terminal_len,
                raw: evidence.terminal(),
            },
        )?;
    }
    Ok(())
}
/// Runs the same serializers over maximal small metadata/rows to reserve bytes without large arrays.
///
/// `writer` receives or measures the worst-case 3276-byte collection extension using sizing data.
/// Returns unit if the extension fits or a capacity error after advancing through the admitted prefix.
///
/// A 3276-byte extension fits exactly at offset 4916. See
/// [`maximum_reservation_uses_real_serializers_and_honors_8192_boundary`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive/collection_codec.rs).
///
/// # Errors
/// Returns a capacity error if the extension exceeds the remaining record budget.
pub(super) fn reserve(writer: &mut Writer<'_>) -> Result<(), CaptureError> {
    /// Immutable maximal-size input, avoiding a runtime Summary construction.
    /// The deliberately inconsistent fields are sizing data, never admissible evidence.
    static SUMMARY: Summary = Summary {
        started_at_ms: 0,
        updated_at_ms: 0,
        ended_at_ms: Some(0),
        adapter_mv: Some(0),
        handle: Some(0),
        configured: true,
        completed: false,
        fault: Some(Error::Remote(0)),
        cleanup: CleanupOutcome::Clean,
        last_submission: Some(Submission {
            command: Command::FlowControl(ReadId::ActiveSession),
            state: SendState::LocallyComplete,
            attempted_at_ms: Some(0),
            completed_at_ms: Some(0),
        }),
        terminal_kind: Some(EvidenceKind::Envelope),
        terminal_len: 245,
        trace: Some(Trace::new()),
    };
    write_summary(writer, &SUMMARY)?;
    for id in ReadId::ALL {
        write_row(
            writer,
            RowRef::new(id, [Some(0); 3], Some(ReadStatus::Positive), 3, 67, &[0; 67]),
        )?;
    }
    write_terminal(
        writer,
        TerminalRef {
            kind: EvidenceKind::Envelope,
            declared_len: 245,
            raw: &[0; 245],
        },
    )
}

#[cfg(test)]
/// Serialization-size regressions; synthetic maximal bodies are not admissible vehicle evidence.
mod tests {
    extern crate alloc;
    use self::alloc::format;
    use self::alloc::string::String as Message;
    use super::*;
    use crate::ble::session::fixture_checks::{Checked as _, check, check_eq};

    /// Compact runtime timestamps retain the v6 presence-octet/little-endian-u64 wire contract.
    ///
    /// # Errors
    /// Returns an error for any changed timestamp byte or unexpected trailing data.
    #[test]
    fn row_timestamp_presence_and_extrema_keep_exact_wire_bytes() -> Result<(), Message> {
        for mask in 0_u8..8 {
            for values in [[0, u64::MAX, 17], [u64::MAX, 17, 0], [17, 0, u64::MAX]] {
                let times = {
                    let [attempted, submitted, completed] = values;
                    [
                        (mask & 1 != 0).then_some(attempted),
                        (mask & 2 != 0).then_some(submitted),
                        (mask & 4 != 0).then_some(completed),
                    ]
                };
                let row = RowRef::new(ReadId::ActiveSession, times, None, 0, 0, &[]);
                let mut bytes = [0_u8; 64];
                let mut writer = Writer {
                    bytes: &mut bytes,
                    pos: 0,
                    measuring: false,
                };
                write_row(&mut writer, row).checked()?;
                let len = writer.pos;
                let mut expected = heapless::Vec::<u8, 64>::from_slice(&[
                    5,
                    u8::try_from(11 + 8 * mask.count_ones()).checked()?,
                    0,
                    0,
                    0x86,
                    0xF1,
                ])
                .checked()?;
                for time in times {
                    expected.push(u8::from(time.is_some())).checked()?;
                    if let Some(value) = time {
                        expected.extend_from_slice(&value.to_le_bytes()).checked()?;
                    }
                }
                expected.extend_from_slice(&[0; 5]).checked()?;
                check_eq!(bytes.get(..len).checked()?, expected.as_slice(), "mask={mask}");
                let mut reader = Reader {
                    bytes: bytes.get(3..len).checked()?,
                };
                let decoded = read_row(&mut reader).checked()?;
                check_eq!(
                    [
                        decoded.attempted_at_ms(),
                        decoded.submitted_at_ms(),
                        decoded.completed_at_ms()
                    ],
                    times,
                );
                check!(reader.bytes.is_empty());
            }
        }

        Ok(())
    }

    /// Truncated summary fields stay unpublished in the caller's slot instead of returning a large value.
    ///
    /// # Errors
    /// Returns an error for missing partial fields or a failed full decode after truncation.
    #[test]
    fn summary_decode_retains_only_partial_destination_on_error() -> Result<(), Message> {
        let summary = *Evidence::new(7).summary();
        let mut bytes = [0; 128];
        let mut writer = Writer {
            bytes: &mut bytes,
            pos: 0,
            measuring: false,
        };
        write_summary(&mut writer, &summary).checked()?;
        let length = writer.pos;
        let mut destination = None;
        check_eq!(
            read_summary(
                &mut Reader {
                    bytes: bytes.get(..length.checked_sub(1).checked()?).checked()?
                },
                &mut destination,
                false
            ),
            Err(CaptureError::Truncated)
        );
        let partial = destination.as_ref().checked()?;
        check_eq!((partial.started_at_ms, partial.updated_at_ms), (7, 7));
        check_eq!(
            read_summary(
                &mut Reader {
                    bytes: bytes.get(..length).checked()?
                },
                &mut destination,
                false
            ),
            Ok(28)
        );
        check_eq!(destination, Some(summary));

        Ok(())
    }

    /// Returns unit when every truncated trace clears the previous observation
    /// before failing and an untraced transport fault cannot enter a legacy write.
    ///
    /// # Errors
    /// Reports a retained trace, incomplete admission or invalid transport serialization.
    #[test]
    fn trace_requires_all_sixteen_bytes_even_on_decoder_reuse() -> Result<(), Message> {
        let mut summary = *Evidence::new(1).summary();
        summary.fault = Some(Error::Transport);
        summary.ended_at_ms = Some(1);
        summary.cleanup = CleanupOutcome::Clean;
        let mut bytes = [0; 128];
        let mut writer = Writer {
            bytes: &mut bytes,
            pos: 0,
            measuring: false,
        };
        check_eq!(write_summary(&mut writer, &summary), Err(CaptureError::InvalidData));
        check_eq!(writer.pos, 0);
        summary.trace = Some(Trace::new());
        write_summary(&mut writer, &summary).checked()?;
        let length = writer.pos;
        for end in length.checked_sub(16).checked()?..length {
            let mut destination = Some(summary);
            let mut reader = Reader {
                bytes: bytes.get(..end).checked()?,
            };
            check_eq!(
                read_summary(&mut reader, &mut destination, true),
                Err(CaptureError::Truncated)
            );
            check_eq!(destination.checked()?.trace, None);
        }
        Ok(())
    }

    /// Maximal v7 summary 83 + 28 rows of 105 each + terminal 253 reserves exactly 3276 bytes.
    ///
    /// # Errors
    /// Returns an error for a wrong extension size or acceptance beyond 8192 bytes.
    #[test]
    fn maximum_reservation_uses_real_serializers_and_honors_8192_boundary() -> Result<(), Message> {
        let mut output = [0; 8192];
        let mut actual = Writer {
            bytes: &mut output,
            pos: 0,
            measuring: false,
        };
        reserve(&mut actual).checked()?;
        check_eq!(actual.pos, 67 + 16 + 28 * 105 + 253);
        let mut measured = Writer {
            bytes: &mut [],
            pos: 8192 - 3276,
            measuring: true,
        };
        reserve(&mut measured).checked()?;
        check_eq!(measured.pos, 8192);
        measured.pos = 8192 - 3276 + 1;
        check_eq!(reserve(&mut measured), Err(CaptureError::TooLarge));

        Ok(())
    }

    /// A flow-control submission has the same closed index as its read but a different command tag.
    ///
    /// # Errors
    /// Returns an error for changed command or fault bytes, an invalid ID or accepted noncanonical metadata.
    #[test]
    fn flow_control_and_remote_fault_keep_explicit_payloads() -> Result<(), Message> {
        let mut bytes = [0; 4];
        let mut writer = Writer {
            bytes: &mut bytes,
            pos: 0,
            measuring: false,
        };
        let id = ReadId::ActiveSession;
        write_command(&mut writer, Command::Read(id)).checked()?;
        write_command(&mut writer, Command::FlowControl(id)).checked()?;
        check_eq!(bytes, [3, 0, 4, 0]);
        let mut reader = Reader { bytes: &bytes };
        check_eq!(read_command(&mut reader), Ok(Command::Read(id)));
        check_eq!(read_command(&mut reader), Ok(Command::FlowControl(id)));
        check_eq!(
            read_command(&mut Reader { bytes: &[4, 28] }),
            Err(CaptureError::InvalidData)
        );
        check_eq!(fault_code(Error::Remote(0xE0)), (7, 0xE0));
        check_eq!(fault(7, 0xE0), Ok(Error::Remote(0xE0)));
        check_eq!(fault(6, 0xE0), Err(CaptureError::InvalidData));
        check_eq!(fault_code(Error::Transport), (10, 0));
        check_eq!(fault(10, 0), Ok(Error::Transport));
        check_eq!(fault(10, 1), Err(CaptureError::InvalidData));
        check_eq!(fault(11, 0), Err(CaptureError::InvalidData));
        Ok(())
    }

    /// All 28 empty records precede a short final envelope even when only part was published.
    ///
    /// # Errors
    /// Returns an error for a missing row, changed prefix or admission of a diagnostic length over 67.
    #[test]
    fn interrupted_terminal_keeps_the_declared_length() -> Result<(), Message> {
        use crate::discovery::Payload;
        use crate::discovery::collection::Update;
        let mut evidence = Evidence::new(1);
        check!(evidence.apply(Update::TerminalHeader {
            kind: EvidenceKind::Envelope,
            length: 3
        }));
        check!(evidence.apply(Update::TerminalChunk {
            offset: 0,
            bytes: Payload::new(&[1, 2])
        }));
        let mut bytes = [0; 512];
        let mut writer = Writer {
            bytes: &mut bytes,
            pos: 0,
            measuring: false,
        };
        write_records(&mut writer, &evidence).checked()?;
        let length = writer.pos;
        let mut records = Reader {
            bytes: bytes.get(..length).checked()?,
        };
        for id in ReadId::ALL {
            let (tag, mut body) = super::super::record_body(&mut records).checked()?;
            check_eq!(tag, 5);
            check_eq!(read_row(&mut body).checked()?.id(), id);
            check!(body.bytes.is_empty());
        }
        let (tag, mut body) = super::super::record_body(&mut records).checked()?;
        check_eq!(tag, 6);
        let prefix = read_terminal(&mut body).checked()?;
        check_eq!(prefix.kind, EvidenceKind::Envelope);
        check_eq!(prefix.declared_len, 3);
        check_eq!(prefix.raw, &[1, 2]);
        check!(records.bytes.is_empty() && body.bytes.is_empty());
        check!(matches!(
            read_terminal(&mut Reader {
                bytes: &[1, 68, 0, 0, 0]
            }),
            Err(CaptureError::InvalidData)
        ));
        Ok(())
    }
}
