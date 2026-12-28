//! INFO evidence projected from validated capture bytes; never live device authentication.
use core::str::from_utf8;

use dashboard_core::ble::canyonero::{DecodeError, FrameDecoder, MAX_FIELD_BYTES, MAX_FRAME_BYTES, Reason};
use dashboard_core::discovery::identity::{CANDIDATE_SPSM, Evidence, SOURCE_COMMIT, VENDOR_UUIDS};
use serde_json::{Value, json};

use super::{hex, reason};

/// Fixed local policy for the explicit selected-peer, source-configured INFO-only trial.
pub(super) const POLICY: &str = "manual-selected-peer-no-pairing-configured-spsm129-info-only-v1";

/// Returns an explicit decoder category and optional received message byte from `error`.
///
/// A negative reply preserves its message type `0xe1` as decimal 225.
/// See [`partial_and_negative_replies_preserve_raw_failures`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_ngm_export.rs).
fn protocol_error(error: DecodeError) -> Value {
    let code = match error {
        DecodeError::UnexpectedType(code) | DecodeError::Remote(code) => Some(code),
        DecodeError::Marker
        | DecodeError::UnsupportedSize
        | DecodeError::TrailingData
        | DecodeError::Truncated
        | DecodeError::FieldCount
        | DecodeError::FieldTooLong
        | DecodeError::InvalidUtf8
        | DecodeError::ControlCharacter => None,
    };
    json!({"kind":format!("{error:?}").split('(').next().unwrap_or("Unknown"),"raw_message_type":code})
}

/// Returns JSON null for absent evidence, otherwise lossless bounded observations and derived parsing.
/// `evidence` must have passed the capture decoder; absent fields remain null and no I/O is performed.
///
/// A missing submission timestamp means unconfirmed completion, never proof of zero transmitted bytes.
///
/// An L2CAP connection error retains code `0x1234` without inventing a channel or reply.
/// See [`connection_error_exports_raw_domain_code_without_inventing_channel_or_reply`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_ngm_export.rs).
pub(super) fn project(evidence: Option<&Evidence>) -> Value {
    let Some(trial) = evidence else { return Value::Null };
    let mut decoder = FrameDecoder::new();
    let parsed = decoder.push(trial.raw());
    let fields = if trial.raw_incomplete() {
        None
    } else {
        decoder.identity()
    };
    let metadata = trial.metadata();
    let fault = metadata.fault.map(|detail| {
        let (protocol, transport) = match detail.reason {
            Reason::Protocol(error) => (protocol_error(error), Value::Null),
            Reason::Transport(error) => (Value::Null,json!({"domain":format!("{:?}",error.domain),"raw_code_u16":error.code,"partial_send":error.partial_send})),
            Reason::TimedOut | Reason::TimeReversed | Reason::ClockOverflow | Reason::Cancelled |
            Reason::Parked | Reason::UnexpectedEvent | Reason::UnexpectedEmptySdu | Reason::Eof |
            Reason::CleanupTimedOut | Reason::CleanupFailed => (Value::Null,Value::Null),
        };
        json!({"stage":format!("{:?}",detail.stage),"at_boot_ms":detail.at_ms,
            "kind":format!("{:?}",detail.reason).split('(').next().unwrap_or("Unknown"),
            "protocol":protocol,"transport":transport})
    });
    let vendors: Vec<Value> = VENDOR_UUIDS.into_iter().zip(metadata.vendor_values).map(|(uuid,entry)|json!({
        "uuid_u16":uuid,"read":entry.map(|reading|json!({"service_start_handle":reading.service_start,"handle":reading.handle,
            "result":format!("{:?}",reading.result),"failure":reason(reading.failure),"elapsed_ms":reading.elapsed_ms,
            "raw_hex":hex(reading.value.as_slice()),"retained_bytes":reading.value.as_slice().len(),
            "utf8":from_utf8(reading.value.as_slice()).ok(),"truncated":reading.value.truncated,"capacity_bytes":64_usize}))
    })).collect();
    json!({
        "version":1_u8,"policy":POLICY,"source_commit":SOURCE_COMMIT,
        "scope":"Untrusted identity text derived from captured INFO bytes; not authentication, ECU support or vehicle data.",
        "candidate":{"configured_spsm":CANDIDATE_SPSM,"discovered_spsm":null,"provenance":"source-configured compatibility trial; no SPSM enumeration"},
        "stage":format!("{:?}",metadata.stage),"fault":fault,"cleanup":format!("{:?}",metadata.cleanup),
        "started_at_boot_ms":metadata.started_at_ms,"updated_at_boot_ms":metadata.updated_at_ms,"ended_at_boot_ms":metadata.ended_at_ms,
        "elapsed_ms":metadata.ended_at_ms.map(|end|end.saturating_sub(metadata.started_at_ms)),
        "successful":trial.successful(),"vendor_reads":vendors,
        "channel":metadata.channel.map(|channel|json!({
            "offered_local_receive":{"mtu_bytes":channel.offered_mtu,"mps_bytes":channel.offered_mps,"initial_credits":channel.offered_credits},
            "observed_local_receive":{"mtu_bytes":channel.local_mtu,"mps_bytes":channel.local_mps,"cid":channel.local_cid,"remaining_credits":channel.local_credits},
            "observed_peer_receive":{"mtu_bytes":channel.peer_mtu,"mps_bytes":channel.peer_mps,"cid":channel.peer_cid,"remaining_credits":channel.peer_credits}
        })),
        "request":{"allowed_hex":"1f110000","submitted":metadata.request_submitted_at_ms.is_some(),"submitted_at_boot_ms":metadata.request_submitted_at_ms,
            "local_completion_confirmed":metadata.request_submitted_at_ms.is_some(),
            "outcome":if metadata.request_submitted_at_ms.is_some(){"local_completion_confirmed"}else{"unconfirmed"},
            "scope":"submitted is a legacy alias for local_completion_confirmed, not peer processing acknowledgment. False/null means completion is unconfirmed: an attempt and partial or complete bytes may already have been sent; it does not mean unsent and does not authorize retry."},
        "reply":{"raw_prefix_hex":hex(trial.raw()),"retained_bytes":trial.raw().len(),"observed_bytes":metadata.observed_bytes,
            "omitted_observed_bytes":metadata.observed_bytes.saturating_sub(u64::try_from(trial.raw().len()).unwrap_or(u64::MAX)),"prefix_incomplete":trial.raw_incomplete(),
            "capacity_bytes":MAX_FRAME_BYTES,"observed_sdu_count":metadata.sdu_count,"max_observed_sdu_bytes":(metadata.sdu_count>0).then_some(metadata.max_sdu_bytes),
            "declared_body_bytes":decoder.declared_body_bytes(),
            "retained_prefix_parse_status":parsed.ok().map(|status|format!("{status:?}")),"retained_prefix_parse_error":decoder.error().map(protocol_error),
            "derived_fields":fields.map(|detail|json!({"vendor":detail.vendor,"model":detail.model,"hardware":detail.hardware,"serial":detail.serial,"firmware":detail.firmware,"trailing_lf":detail.trailing_lf})),
            "field_limit_bytes":MAX_FIELD_BYTES,
            "observation_scope":"Only SDUs delivered by the transport owner are counted; lower-layer rejected ingress may be unavailable. Parsed fields require all observed bytes retained."}
    })
}
