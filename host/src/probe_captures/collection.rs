//! Offline raw collection projection; never grants live qualification or replays saved traffic.
use dashboard_core::ble::canyonero::collection::Error;
use dashboard_core::ble::canyonero::reads::{CandidateValue, ReadId};
use dashboard_core::ble::canyonero::trace::Trace;
use dashboard_core::discovery::capture::{CaptureView, Record};
use dashboard_core::discovery::collection::counts::Counts;
use serde_json::{Value, json};

use super::hex;

/// Returns the frozen `observations` with elapsed milliseconds and explicit counter scopes.
/// Missing timings serialize as null. Local readiness and submission do not establish peer receipt.
fn trace(observations: &Trace) -> Value {
    json!({
        "step":format!("{:?}", observations.step),
        "last_ms":observations.last_ms,
        "prepared":observations.prepared,
        "retries":observations.retries,
        "scope":"Last stage before cleanup. Last command duration in ms. Prepared commands and local pre-grant resource retries span collection and saturate at 255. No command retry.",
        "open":{
            "ready_ms":observations.ready_ms,
            "sent_ms":observations.sent_ms,
            "first_ms":observations.first_ms,
            "opened_ms":observations.opened_ms,
            "stopped_ms":observations.stopped_ms,
            "packets":observations.packets,
            "scope":"Milliseconds from OPEN permit to credit readiness, local send, first delivered SDU, valid handle or stop without handle. Packets count delivered SDUs including malformed input. Null timing means unavailable."
        }
    })
}

/// Returns an explicitly unqualified family candidate from complete response `raw` for `id`.
/// Unknown schemas, negatives, mismatches and incomplete replies return JSON null.
///
/// The complete negative reply `7f2231` has no candidate value.
/// See [`negative_response_does_not_make_a_completed_collection_successful`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_collection_captures.rs).
fn candidate(
    id: ReadId,
    raw: &[u8],
) -> Value {
    let Some(value) = id.candidate(raw) else {
        return Value::Null;
    };
    let (number, unit) = match value {
        CandidateValue::Degrees(reading) => (reading, "degrees"),
        CandidateValue::AbsoluteKpa(reading) => (reading, "kPa absolute"),
        CandidateValue::Celsius(reading) => (reading, "degC"),
        CandidateValue::Volts(reading) => (reading, "V at ECU module"),
        CandidateValue::Lambda(reading) => (reading, "lambda"),
    };
    json!({"value":number,"unit":unit,"qualification":"unqualified family interpretation; no sentinel or exact ECU qualification","live_measurement":false})
}
/// Returns the collection-only JSON for admitted `view`, or null for legacy/identity-only captures.
/// All raw bytes remain lossless; candidate values are segregated from raw outcome and completeness.
///
/// Cancellation retains row prefix `62f1` and terminal prefix `010203` without a measurement.
/// See [`partial_row_and_terminal_prefix_survive_cancellation_without_false_completion`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_collection_captures.rs).
pub(super) fn project(view: &CaptureView<'_>) -> Value {
    let Some(summary) = view.metadata().collection else {
        return Value::Null;
    };
    let counts = Counts::from(view);
    let fault_scope = match summary.fault {
        Some(Error::Cancelled) if summary.trace.is_none() => {
            "Legacy cancellation code can also mean transport failure."
        }
        Some(Error::Cancelled) => "Collection cancelled. No inference about unconfirmed wire effects.",
        Some(Error::Transport) => "Local transport failure. No inference of peer or ECU refusal.",
        _ => "First collection fault, independent of link cleanup.",
    };
    let rows: Vec<Value> = view
        .records()
        .filter_map(|record| {
            let Record::Collection(row) = record else {
                return None;
            };
            Some(
                json!({"manifest_index":row.id().index(),"did":format!("{:04X}",row.id().did()),"label":row.id().label(),
            "request_hex":hex(&row.id().request()),"attempted":row.attempted_at_ms().is_some(),"attempted_at_boot_ms":row.attempted_at_ms(),
            "locally_submitted_at_boot_ms":row.submitted_at_ms(),"response_at_boot_ms":row.completed_at_ms(),
            "submission_unknown":row.attempted_at_ms().is_some()&&row.submitted_at_ms().is_none(),
            "result":row.status().map(|submission|format!("{submission:?}")),"pending_nrc_78_count":row.pending(),
            "declared_response_bytes":row.declared_len(),"retained_response_bytes":row.raw().len(),
            "response_complete":row.complete(),"raw_hex":hex(row.raw()),
            "candidate_expected_data_bytes":row.id().expected_data_len(),
            "classification":if row.complete(){row.id().classify(row.raw()).ok().map(|classification|format!("{classification:?}"))}else{None},
            "candidate":if row.complete(){candidate(row.id(),row.raw())}else{Value::Null},"live_measurement":false}),
            )
        })
        .collect();
    let terminal=view.records().find_map(|record|if let Record::CollectionEnvelope(reading)=record{Some(json!({"kind":format!("{:?}",reading.kind),
        "declared_prefix_bytes":reading.declared_len,"retained_prefix_bytes":reading.raw.len(),"raw_hex":hex(reading.raw),
        "prefix_complete":!reading.raw.is_empty() && reading.raw.len()==usize::from(reading.declared_len),
        "scope":"Only a nonempty prefix retained in full counts as complete here. This does not imply a complete reply or wire transcript."}))}else{None});
    json!({"policy":"explicit-fixed-engine-single-DID-raw-collection-v1","qualification":"unqualified raw evidence; no live vehicle values or alarms",
        "route":{"request_can_id":"7E0","response_can_id":"7E8","protocol":"classical raw CAN00 with host ISO-TP","physical_route_qualified":false},
        "started_at_boot_ms":summary.started_at_ms,"updated_at_boot_ms":summary.updated_at_ms,"ended_at_boot_ms":summary.ended_at_ms,
        "adapter_supply":{"millivolts":summary.adapter_mv,"scope":"adapter-reported supply, not ECU module or battery-post voltage"},
        "fresh_handle_observed":summary.handle,"fixed_arbitration_acknowledged":summary.configured,
        "close_acknowledged":summary.completed,"fault":summary.fault.map(|fault|format!("{fault:?}")),"cleanup":format!("{:?}",summary.cleanup),
        "last_submission":summary.last_submission.map(|submission|json!({"command":format!("{:?}",submission.command),"state":format!("{:?}",submission.state),"attempted_at_boot_ms":submission.attempted_at_ms,"completed_at_boot_ms":submission.completed_at_ms})),
        "trace":summary.trace.as_ref().map(trace),"fault_scope":fault_scope,
        "did_counts":{"attempted":counts.attempted,"complete_replies":counts.replies,"positive":counts.positive,
            "scope":"Attempts include unknown submissions. Complete replies include fully retained negatives and nondefault session results."},
        "manifest_count":view.metadata().collection_row_count,"rows":rows,"terminal_prefix":terminal,
        "plan_scope":"Route, rows and request_hex describe the fixed plan. An attempt requires a recorded timestamp. DID counts exclude setup and CTS.",
        "limits":"Local submission does not prove CAN acceptance. Saved handles and responses grant no command authority. Read requests and ISO-TP flow control are active traffic."})
}

#[cfg(test)]
mod tests {
    //! Synthetic archive-to-text cases without hardware or a real peer.
    use dashboard_core::ble::canyonero::CleanupOutcome;
    use dashboard_core::ble::canyonero::collection::{EvidenceKind, ReadStatus};
    use dashboard_core::ble::canyonero::trace::Step;
    use dashboard_core::discovery::capture::{self, BuildIdentity, BuildProfile};
    use dashboard_core::discovery::collection::Update;
    use dashboard_core::discovery::{Action, Advertisement, Input, Payload, Peer, Probe, RadioPhase, ReportKind};

    use super::*;
    use crate::probe_captures::{decode_json, text_report};

    /// Returns an exported synthetic session with an optional frozen `observations` trace,
    /// a complete or partial negative reply `raw` and the final `fault`.
    ///
    /// # Errors
    /// Returns a fixture or codec error when a transition or archive is rejected.
    fn exported(
        observations: Option<Trace>,
        raw: &[u8],
        fault: Error,
    ) -> Result<Value, String> {
        let mut probe = Probe::new();
        let peer = Peer {
            address: [1; 6],
            random: false,
        };
        probe
            .state_mut()
            .catalog
            .observe(Advertisement::new(peer, ReportKind::Connectable, -40, &[], 1));
        if probe.input(Input::Click, 2).is_none() {
            return Err("synthetic peer not selected".into());
        }
        let state = probe.state_mut();
        state.request.action = Action::Collect(peer);
        state.collection_enabled = true;
        state.identity_mode = true;
        state.phase = RadioPhase::Discovering;
        if !state.inspection.collection.start(3) {
            return Err("collection start rejected".into());
        }
        let evidence = state.inspection.collection.as_mut().ok_or("missing collection")?;
        let id = ReadId::ActiveSession;
        for update in [
            Update::Voltage {
                millivolts: 0,
                at_ms: 4,
            },
            Update::Opened { handle: 0, at_ms: 5 },
            Update::Configured { at_ms: 6 },
            Update::Attempt { id, at_ms: 7 },
            Update::Submitted { id, at_ms: 8 },
            Update::RowHeader {
                id,
                at_ms: 9,
                status: ReadStatus::Negative(0x31),
                length: 3,
                pending: 0,
            },
            Update::Chunk {
                id,
                offset: 0,
                bytes: Payload::new(raw),
            },
            Update::TerminalHeader {
                kind: EvidenceKind::Envelope,
                length: 0,
            },
        ] {
            if !evidence.apply(update) {
                return Err("collection evidence rejected".into());
            }
        }
        if let Some(value) = observations
            && !evidence.apply(Update::Trace(value))
        {
            return Err("trace rejected".into());
        }
        if !evidence.apply(Update::End {
            at_ms: 10,
            completed: false,
            fault: Some(fault),
            cleanup: CleanupOutcome::Clean,
            last_submission: None,
        }) {
            return Err("collection end rejected".into());
        }
        let live = Counts::from(&*evidence);
        let build = BuildIdentity {
            source_digest: [1; 32],
            source_identity_available: true,
            cpu_hz: 150_000_000,
            spi_hz: 37_500_000,
            profile: BuildProfile::Stock,
        };
        let mut bytes = [0; 8192];
        let len = capture::encode(&probe, build, 11, &mut bytes).map_err(|error| format!("{error:?}"))?;
        let encoded = bytes.get(..len).ok_or("missing capture bytes")?;
        let saved = capture::decode(encoded).map_err(|error| format!("{error:?}"))?;
        if live != Counts::from(&saved.view()) {
            return Err("DID counts changed after saving".into());
        }
        decode_json(encoded)
    }

    /// Returns success if legacy and traced captures preserve missing observations, zero offsets
    /// and the distinction between an attempted read and a fully retained negative reply.
    ///
    /// # Errors
    /// Reports an invalid fixture or a mismatched JSON or flattened text field.
    #[test]
    fn collection_exports_observations_and_plan_separately() -> Result<(), String> {
        let legacy = exported(None, &[0x7F, 0x22], Error::Cancelled)?;
        let mut observed = Trace::new();
        observed.step = Step::Receive;
        observed.prepared = 4;
        observed.ready_ms = Some(0);
        observed.sent_ms = Some(0);
        observed.first_ms = Some(1);
        observed.opened_ms = Some(1);
        observed.packets = 1;
        let traced = exported(Some(observed), &[0x7F, 0x22, 0x31], Error::Transport)?;
        for (value, version, complete) in [(&legacy, 6_u8, 0_u8), (&traced, 7, 1)] {
            for (path, expected) in [
                ("/schema", json!(version)),
                ("/collection/did_counts/attempted", json!(1_u8)),
                ("/collection/did_counts/complete_replies", json!(complete)),
                ("/collection/did_counts/positive", json!(0_u8)),
                ("/collection/terminal_prefix/prefix_complete", json!(false)),
                ("/collection/rows/0/attempted", json!(true)),
                ("/collection/rows/1/attempted", json!(false)),
            ] {
                if value.pointer(path) != Some(&expected) {
                    return Err(format!("wrong v{version} field {path}"));
                }
            }
        }
        let prior = text_report(&legacy);
        if !prior.contains("collection.trace: null\n")
            || !prior.contains("Legacy cancellation code can also mean transport failure")
        {
            return Err("legacy capture acquired a transport diagnosis".into());
        }
        let report = text_report(&traced);
        for field in [
            "collection.trace.open.ready_ms: 0",
            "collection.trace.open.first_ms: 1",
            "collection.trace.open.stopped_ms: null",
            "collection.fault: \"Transport\"",
            "collection.rows[1].attempted: false",
        ] {
            if !report.lines().any(|line| line == field) {
                return Err(format!("missing trace field {field}"));
            }
        }
        Ok(())
    }
}
