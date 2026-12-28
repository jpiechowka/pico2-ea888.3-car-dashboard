//! Explicit stable schema-v5 identity fields; no enum discriminant casts or I/O.
use super::{CaptureError, Reader, Writer, read_reason, read_result, result_code, write_reason};
use crate::ble::canyonero::{
    CleanupOutcome,
    DecodeError,
    Fault,
    MAX_FRAME_BYTES,
    Reason,
    Stage,
    TransportDomain,
    TransportFault,
};
use crate::discovery::identity::{CANDIDATE_SPSM, ChannelParameters, Evidence, VENDOR_UUIDS};
use crate::discovery::{InfoValue, Payload, ReadResult};

/// Public source commit bytes for the explicit compatibility policy, big-endian hex order.
const SOURCE: [u8; 20] = [
    0x78, 0x09, 0x1B, 0xB5, 0x59, 0x9C, 0x4F, 0x5E, 0x30, 0x02, 0xFB, 0xD5, 0x70, 0x0B, 0x82, 0x6A, 0x62, 0x5E, 0x8B,
    0x04,
];

/// Returns stable wire stage for `stage`; independent of Rust representation.
///
/// Awaiting INFO encodes as stage 6. See
/// [`remote_and_local_fault_bytes_remain_distinct`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/discovery/archive/identity_codec.rs).
const fn stage_code(stage: Stage) -> u8 {
    match stage {
        Stage::Idle => 0,
        Stage::Connecting => 1,
        Stage::Discovering => 2,
        Stage::TransportParameters => 3,
        Stage::OpeningCoc => 4,
        Stage::SendingInfo => 5,
        Stage::AwaitingInfo => 6,
        Stage::Closing => 7,
        Stage::Finished => 8,
    }
}
/// Returns the stage decoded from stable `code`, or `InvalidData` for unknown values.
///
/// Unknown stage 9 is rejected. See
/// [`remote_and_local_fault_bytes_remain_distinct`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/discovery/archive/identity_codec.rs).
///
/// # Errors
/// Rejects codes outside 0 through 8.
const fn stage(code: u8) -> Result<Stage, CaptureError> {
    Ok(match code {
        0 => Stage::Idle,
        1 => Stage::Connecting,
        2 => Stage::Discovering,
        3 => Stage::TransportParameters,
        4 => Stage::OpeningCoc,
        5 => Stage::SendingInfo,
        6 => Stage::AwaitingInfo,
        7 => Stage::Closing,
        8 => Stage::Finished,
        _ => return Err(CaptureError::InvalidData),
    })
}
/// Appends optional u16 `value` to `writer`; a write error can leave a presence prefix.
/// Returns unit on success or the writer's capacity error.
///
/// Channel fields keep their individual presence flags. See
/// [`identity_roundtrip_preserves_raw_parameters_and_missing_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/tests/discovery_identity.rs).
///
/// # Errors
/// Insufficient space may leave the presence flag alone.
fn optional(
    writer: &mut Writer<'_>,
    value: Option<u16>,
) -> Result<(), CaptureError> {
    writer.bool(value.is_some())?;
    if let Some(number) = value {
        writer.u16(number)?;
    }
    Ok(())
}
/// Returns optional u16 read from `reader`, or an invalid/truncated presence/byte error.
///
/// Unavailable channel observations survive decoding. See
/// [`identity_roundtrip_preserves_raw_parameters_and_missing_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/tests/discovery_identity.rs).
///
/// # Errors
/// Rejects a non-Boolean marker or a missing marker or value.
fn read_optional(reader: &mut Reader<'_>) -> Result<Option<u16>, CaptureError> {
    Ok(if reader.bool()? { Some(reader.u16()?) } else { None })
}
/// Returns stable protocol error tag and optional type byte for `error`.
///
/// A remote refusal 0xE0 encodes as tag 3 plus its byte. See
/// [`remote_and_local_fault_bytes_remain_distinct`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/discovery/archive/identity_codec.rs).
const fn decode_error_code(error: DecodeError) -> (u8, u8) {
    match error {
        DecodeError::Marker => (0, 0),
        DecodeError::UnsupportedSize => (1, 0),
        DecodeError::UnexpectedType(code) => (2, code),
        DecodeError::Remote(code) => (3, code),
        DecodeError::TrailingData => (4, 0),
        DecodeError::Truncated => (5, 0),
        DecodeError::FieldCount => (6, 0),
        DecodeError::FieldTooLong => (7, 0),
        DecodeError::InvalidUtf8 => (8, 0),
        DecodeError::ControlCharacter => (9, 0),
    }
}
/// Returns canonical protocol error read from `reader`, or a format/truncation error;
/// unused bytes must be zero.
///
/// Remote code 0xE6 is outside the admitted code set. See
/// [`remote_and_local_fault_bytes_remain_distinct`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/discovery/archive/identity_codec.rs).
///
/// # Errors
/// Rejects unknown tags, invalid remote codes, stray payloads or truncation.
#[inline]
fn read_decode_error(reader: &mut Reader<'_>) -> Result<DecodeError, CaptureError> {
    let tag = reader.u8()?;
    let code = reader.u8()?;
    if !matches!(tag, 2 | 3) && code != 0 {
        return Err(CaptureError::InvalidData);
    }
    Ok(match tag {
        0 => DecodeError::Marker,
        1 => DecodeError::UnsupportedSize,
        2 => DecodeError::UnexpectedType(code),
        3 if matches!(code, 0xE0..=0xE5 | 0xEF) => DecodeError::Remote(code),
        4 => DecodeError::TrailingData,
        5 => DecodeError::Truncated,
        6 => DecodeError::FieldCount,
        7 => DecodeError::FieldTooLong,
        8 => DecodeError::InvalidUtf8,
        9 => DecodeError::ControlCharacter,
        _ => return Err(CaptureError::InvalidData),
    })
}
/// Appends exact first `fault` to `writer`; bounds errors may leave a partial prefix.
/// Returns unit on success or the writer's capacity error.
///
/// A remote refusal at 1 ms occupies 12 bytes. See
/// [`remote_and_local_fault_bytes_remain_distinct`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/discovery/archive/identity_codec.rs).
///
/// # Errors
/// An exhausted writer can leave a partial fault record.
#[inline]
fn write_fault(
    writer: &mut Writer<'_>,
    fault: Fault,
) -> Result<(), CaptureError> {
    writer.u8(stage_code(fault.stage))?;
    writer.u64(fault.at_ms)?;
    let tag = match fault.reason {
        Reason::Protocol(_) => 0,
        Reason::TimedOut => 1,
        Reason::TimeReversed => 2,
        Reason::ClockOverflow => 3,
        Reason::Cancelled => 4,
        Reason::Parked => 5,
        Reason::Transport(_) => 6,
        Reason::UnexpectedEvent => 7,
        Reason::UnexpectedEmptySdu => 8,
        Reason::Eof => 9,
        Reason::CleanupTimedOut => 10,
        Reason::CleanupFailed => 11,
    };
    writer.u8(tag)?;
    match fault.reason {
        Reason::Protocol(error) => {
            let (protocol_tag, code) = decode_error_code(error);
            writer.u8(protocol_tag)?;
            writer.u8(code)?;
        }
        Reason::Transport(error) => {
            writer.u8(match error.domain {
                TransportDomain::Hci => 0,
                TransportDomain::Att => 1,
                TransportDomain::L2cap => 2,
                TransportDomain::Local => 3,
            })?;
            optional(writer, error.code)?;
            writer.bool(error.partial_send)?;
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
    Ok(())
}
/// Returns first fault read from `reader`, preserving exact stage/time/domain, or a
/// format/truncation error for invalid tags or incomplete bytes.
///
/// Stage, timestamp and remote code survive decoding. See
/// [`remote_and_local_fault_bytes_remain_distinct`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/discovery/archive/identity_codec.rs).
///
/// # Errors
/// Rejects truncated faults and unsupported stages, reasons or domains.
#[inline]
fn read_fault(reader: &mut Reader<'_>) -> Result<Fault, CaptureError> {
    let stage = stage(reader.u8()?)?;
    let at_ms = reader.u64()?;
    let reason = match reader.u8()? {
        0 => Reason::Protocol(read_decode_error(reader)?),
        1 => Reason::TimedOut,
        2 => Reason::TimeReversed,
        3 => Reason::ClockOverflow,
        4 => Reason::Cancelled,
        5 => Reason::Parked,
        6 => {
            let domain = match reader.u8()? {
                0 => TransportDomain::Hci,
                1 => TransportDomain::Att,
                2 => TransportDomain::L2cap,
                3 => TransportDomain::Local,
                _ => return Err(CaptureError::InvalidData),
            };
            Reason::Transport(TransportFault {
                domain,
                code: read_optional(reader)?,
                partial_send: reader.bool()?,
            })
        }
        7 => Reason::UnexpectedEvent,
        8 => Reason::UnexpectedEmptySdu,
        9 => Reason::Eof,
        10 => Reason::CleanupTimedOut,
        11 => Reason::CleanupFailed,
        _ => return Err(CaptureError::InvalidData),
    };
    Ok(Fault { stage, reason, at_ms })
}

/// Appends optional `observation` to `writer` with stable policy/version/source fields.
/// Returns a write/representation error; output is untrusted until full decode.
///
/// All four 64-byte vendor values survive capture. See
/// [`identity_roundtrip_preserves_raw_parameters_and_missing_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/tests/discovery_identity.rs).
///
/// # Errors
/// Rejects oversized values or exhausted output, leaving any written prefix unpublished.
// One metadata encoder owns this path; inline to reuse its temporary stack slots.
#[inline]
pub(super) fn write(
    writer: &mut Writer<'_>,
    observation: Option<&Evidence>,
) -> Result<(), CaptureError> {
    writer.bool(observation.is_some())?;
    let Some(evidence) = observation else {
        return Ok(());
    };
    // Extension version1, policy1: source-configured compatibility candidate.
    writer.u8(1)?;
    writer.u8(1)?;
    writer.u16(CANDIDATE_SPSM)?;
    writer.bytes(&SOURCE)?;
    let metadata = evidence.metadata();
    writer.u64(metadata.started_at_ms)?;
    writer.u64(metadata.updated_at_ms)?;
    writer.opt_u64(metadata.ended_at_ms)?;
    writer.u8(stage_code(metadata.stage))?;
    writer.bool(metadata.fault.is_some())?;
    if let Some(fault) = metadata.fault {
        write_fault(writer, fault)?;
    }
    writer.u8(match metadata.cleanup {
        CleanupOutcome::Pending => 0,
        CleanupOutcome::Clean => 1,
        CleanupOutcome::Failed => 2,
        CleanupOutcome::TimedOut => 3,
    })?;
    for slot in &metadata.vendor_values {
        writer.bool(slot.is_some())?;
        if let Some(value) = slot.as_ref() {
            writer.u16(value.service_start)?;
            writer.u16(value.handle)?;
            writer.u16(value.uuid)?;
            writer.u8(result_code(value.result))?;
            write_reason(writer, value.failure)?;
            writer.u32(value.elapsed_ms)?;
            writer.bool(value.value.truncated)?;
            if value.value.len > 64 {
                return Err(CaptureError::InvalidData);
            }
            writer.u8(value.value.len)?;
            writer.bytes(value.value.as_slice())?;
        }
    }
    writer.bool(metadata.channel.is_some())?;
    if let Some(channel) = metadata.channel.as_ref() {
        writer.u16(channel.offered_mtu)?;
        writer.u16(channel.offered_mps)?;
        writer.u16(channel.offered_credits)?;
        // Preserve wire order without materializing another channel/field array.
        optional(writer, channel.local_mtu)?;
        optional(writer, channel.local_mps)?;
        optional(writer, channel.peer_mtu)?;
        optional(writer, channel.peer_mps)?;
        optional(writer, channel.local_cid)?;
        optional(writer, channel.peer_cid)?;
        optional(writer, channel.local_credits)?;
        optional(writer, channel.peer_credits)?;
    }
    writer.opt_u64(metadata.request_submitted_at_ms)?;
    writer.u64(metadata.observed_bytes)?;
    writer.u32(metadata.sdu_count)?;
    writer.u16(metadata.max_sdu_bytes)?;
    let raw = evidence.raw();
    writer.u8(u8::try_from(raw.len()).map_err(|_overflow| CaptureError::InvalidData)?)?;
    writer.bytes(raw)
}

/// Decodes optional identity evidence from `reader` into unpublished `destination`.
///
/// Clears absent data and rejects unknown policy/source/version and field bounds;
/// full metadata/relationship checks occur after decoding the entire capture.
/// Returns unit on success or a format/truncation error, retaining any unpublished prefix.
///
/// A record missing any suffix cannot pass full admission. See
/// [`identity_roundtrip_preserves_raw_parameters_and_missing_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/tests/discovery_identity.rs).
///
/// # Errors
/// Rejects invalid policy, source, tag or size fields and truncated bytes. Discard partial results.
// One metadata decoder owns this path; keep field temporaries in that owner frame.
#[inline]
pub(super) fn read(
    reader: &mut Reader<'_>,
    destination: &mut Option<Evidence>,
) -> Result<(), CaptureError> {
    *destination = None;
    if !reader.bool()? {
        return Ok(());
    }
    if reader.u8()? != 1 || reader.u8()? != 1 || reader.u16()? != CANDIDATE_SPSM || reader.take(SOURCE.len())? != SOURCE
    {
        return Err(CaptureError::InvalidData);
    }
    let evidence = destination.insert(Evidence::new(reader.u64()?));
    let metadata = evidence.metadata_mut();
    metadata.updated_at_ms = reader.u64()?;
    metadata.ended_at_ms = reader.opt_u64()?;
    metadata.stage = stage(reader.u8()?)?;
    if reader.bool()? {
        metadata.fault = Some(read_fault(reader)?);
    }
    metadata.cleanup = match reader.u8()? {
        0 => CleanupOutcome::Pending,
        1 => CleanupOutcome::Clean,
        2 => CleanupOutcome::Failed,
        3 => CleanupOutcome::TimedOut,
        _ => return Err(CaptureError::InvalidData),
    };
    for (slot, expected) in metadata.vendor_values.iter_mut().zip(VENDOR_UUIDS) {
        if reader.bool()? {
            // The whole destination remains unpublished until capture admission.
            // Fill its final raw storage, avoiding a second 64-byte stack payload.
            let value = slot.insert(InfoValue {
                service_start: 0,
                handle: 0,
                uuid: expected,
                value: Payload::empty(),
                result: ReadResult::Ok,
                failure: None,
                elapsed_ms: 0,
            });
            value.service_start = reader.u16()?;
            value.handle = reader.u16()?;
            value.uuid = reader.u16()?;
            value.result = read_result(reader.u8()?)?;
            value.failure = read_reason(reader)?;
            value.elapsed_ms = reader.u32()?;
            value.value.truncated = reader.bool()?;
            let len = reader.u8()?;
            if len > 64 || value.uuid != expected {
                return Err(CaptureError::InvalidData);
            }
            value
                .value
                .bytes
                .get_mut(..usize::from(len))
                .ok_or(CaptureError::InvalidData)?
                .copy_from_slice(reader.take(usize::from(len))?);
            value.value.len = len;
        }
    }
    if reader.bool()? {
        // Decode only into unpublished final storage, preserving the exact field order.
        let channel = metadata.channel.insert(ChannelParameters {
            offered_mtu: 0,
            offered_mps: 0,
            offered_credits: 0,
            local_mtu: None,
            local_mps: None,
            peer_mtu: None,
            peer_mps: None,
            local_cid: None,
            peer_cid: None,
            local_credits: None,
            peer_credits: None,
        });
        channel.offered_mtu = reader.u16()?;
        channel.offered_mps = reader.u16()?;
        channel.offered_credits = reader.u16()?;
        channel.local_mtu = read_optional(reader)?;
        channel.local_mps = read_optional(reader)?;
        channel.peer_mtu = read_optional(reader)?;
        channel.peer_mps = read_optional(reader)?;
        channel.local_cid = read_optional(reader)?;
        channel.peer_cid = read_optional(reader)?;
        channel.local_credits = read_optional(reader)?;
        channel.peer_credits = read_optional(reader)?;
    }
    metadata.request_submitted_at_ms = reader.opt_u64()?;
    metadata.observed_bytes = reader.u64()?;
    metadata.sdu_count = reader.u32()?;
    metadata.max_sdu_bytes = reader.u16()?;
    let length = usize::from(reader.u8()?);
    if length > MAX_FRAME_BYTES || !evidence.restore_prefix(reader.take(length)?) {
        return Err(CaptureError::InvalidData);
    }
    Ok(())
}

#[cfg(test)]
/// Exact protocol and transport fault encoding without radio operations.
mod tests {
    extern crate alloc;
    use self::alloc::format;
    use self::alloc::string::String as Message;
    use super::*;
    use crate::ble::session::fixture_checks::{Checked as _, check_eq};

    /// A remote refusal has a payload byte. Local decode errors reserve that byte as zero.
    ///
    /// # Errors
    /// Returns an error for changed stage, timestamp, payload or admission of a reserved byte.
    #[test]
    fn remote_and_local_fault_bytes_remain_distinct() -> Result<(), Message> {
        let fault = Fault {
            stage: Stage::AwaitingInfo,
            at_ms: 1,
            reason: Reason::Protocol(DecodeError::Remote(0xE0)),
        };
        let mut bytes = [0; 12];
        let mut writer = Writer {
            bytes: &mut bytes,
            pos: 0,
            measuring: false,
        };
        write_fault(&mut writer, fault).checked()?;
        check_eq!(bytes, [6, 1, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0xE0]);
        check_eq!(read_fault(&mut Reader { bytes: &bytes }), Ok(fault));
        for malformed in [[3, 0xE6], [0, 1], [9, 1], [10, 0]] {
            check_eq!(
                read_decode_error(&mut Reader { bytes: &malformed }),
                Err(CaptureError::InvalidData)
            );
        }
        check_eq!(stage(9), Err(CaptureError::InvalidData));
        Ok(())
    }
}
