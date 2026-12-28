//! Derived policy assessment, never a rewrite of historical firmware evidence.
use dashboard_core::ble::termination::{normal_reason, reason_label};
use dashboard_core::discovery::capture::CaptureMetadata;
use serde_json::{Value, json};

/// Returns a versioned termination assessment derived from immutable metadata `metadata`.
///
/// Distinguishes unobserved/local-error/unconfirmed/conflicting/missing/normal/abnormal evidence;
/// clean eligibility also requires link and end time, but does not certify complete inspection.
///
/// Disconnect code `0x22` remains abnormal even when the saved completion flag is true.
/// See [`old_complete_flag_does_not_suppress_derived_abnormal_termination_assessment`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_handoff.rs).
pub(super) fn termination(metadata: &CaptureMetadata) -> Value {
    let reason = metadata.disconnect_reason;
    let consistent = metadata
        .failure_context
        .disconnect_reason
        .is_none_or(|code| Some(code) == reason);
    let status = if !metadata.gatt_requested || (metadata.link.is_none() && reason.is_none()) {
        "not_observed"
    } else if metadata.failure_context.local_error.is_some() {
        "local_ingress_error"
    } else if !metadata.cleanup_complete {
        "cleanup_unconfirmed"
    } else if !consistent {
        "conflicting_reason"
    } else if reason.is_none() {
        "reason_unavailable"
    } else if normal_reason(reason) {
        "normal_reason"
    } else {
        "abnormal_reason"
    };
    json!({"version":1_u8,"status":status,
        "reason_hex":reason.map(|code|format!("0x{code:02X}")),
        "reason_label":reason.map(reason_label),
        "acceptable_for_clean_probe":status == "normal_reason" && metadata.link.is_some() && metadata.ended_at_ms.is_some(),
        "scope":"Derived termination assessment only; original completion, failure and LED fields remain historical evidence. Normal termination does not establish successful inspection or adapter compatibility."})
}
