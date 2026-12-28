#![feature(
    marked_unchecked_type_aliases,
    multiple_supertrait_upcastable,
    must_not_suspend,
    non_exhaustive_omitted_patterns_lint,
    strict_provenance_lints,
    supertrait_item_shadowing,
    unqualified_local_imports
)]
#![cfg_attr(doc, feature(rustdoc_missing_doc_code_examples))]
#![cfg_attr(doc, deny(rustdoc::missing_doc_code_examples))]
#![doc(test(attr(deny(warnings))))]
#![deny(clippy::print_stderr, clippy::print_stdout, unsafe_code)]
//! Probe RGB qualification, fault precedence and cross-thread latch conservation.

/// Production cross-core channels used to exercise real bounded report overflow.
#[path = "../../firmware/ble-probe/src/report_delivery.rs"]
mod bridge;
/// Production atomic status policy, independent of physical PWM/GPIO writes.
#[path = "../../firmware/ble-probe/src/status.rs"]
mod status;

use dashboard_core::discovery::{capture_ui as cap, *};

use self::status::Status;

/// Publishes `model` with a fresh live capture UI into `status`.
/// Returns active-low RGB levels at 0 ms without an external fatal fault.
fn levels(
    status: &Status,
    model: &Probe,
) -> [bool; 3] {
    status.publish(model, &cap::CaptureUi::new());
    status.levels(0, false)
}

/// Scan-only faults retain a 500 ms red phase across healthy activity until recovery.
#[test]
fn scan_only_faults_blink_slowly_and_remain_latched_across_healthy_publications() {
    for fault in [Fault::Scan, Fault::Advertisement] {
        let status = Status::new();
        let mut model = start(&status);
        inventory(&status, &mut model);
        status.record(fault);
        assert_eq!(status.error_latch(), ErrorLatch::ScanOnly);
        for phase in [
            RadioPhase::Scanning,
            RadioPhase::Paused,
            RadioPhase::Connecting,
            RadioPhase::Disconnecting,
        ] {
            model.state_mut().phase = phase;
            status.publish(&model, &cap::CaptureUi::new());
            for at in [0, 499, 1000, u64::MAX - 615] {
                assert_eq!(status.levels(at, false), [false, true, true], "on at {at}");
            }
            for at in [500, 999, 1500] {
                assert_eq!(status.levels(at, false), [true; 3], "off at {at}");
            }
        }
        assert_eq!(
            status
                .input(&mut model, Input::Recover, 1600)
                .map(|request| request.action),
            Some(Action::Scan(true))
        );
        assert_eq!(status.error_latch(), ErrorLatch::None);
        model.state_mut().phase = RadioPhase::Scanning;
        assert_eq!(levels(&status, &model), [true, true, false]);
        status.record(Fault::Scan);
        status.publish(&model, &cap::CaptureUi::new());
        assert_eq!(status.levels(500, false), [true; 3]);
    }
}

/// Non-scan faults override scan blinking in either order; fatal status overrides both patterns.
#[test]
fn non_scan_faults_override_scan_blink_and_fatal_overrides_both() {
    for fault in [
        Fault::Probe,
        Fault::Capacity,
        Fault::Storage,
        Fault::Usb,
        Fault::Encoder,
        Fault::Timing,
        Fault::Watchdog,
    ] {
        for scan_first in [false, true] {
            let status = Status::new();
            status.record(if scan_first { Fault::Scan } else { fault });
            status.record(if scan_first { fault } else { Fault::Advertisement });
            assert_eq!(status.error_latch(), ErrorLatch::Other);
            assert_eq!(status.levels(500, false), [false, true, true]);
            assert_eq!(status.levels(125, true), [true; 3]);
            assert_eq!(status.levels(250, true), [false, true, true]);
        }
    }
}

/// Scanning energizes only blue under the board's active-low electrical convention.
#[test]
fn scanning_drives_only_the_active_low_blue_channel() {
    let status = Status::new();
    let mut model = Probe::new();
    model.state_mut().phase = RadioPhase::Scanning;
    assert_eq!(levels(&status, &model), [true, true, false]);
}

/// Borrowed delivery rejects stale payloads, retains copied evidence and never changes request authority.
#[test]
fn borrowed_events_preserve_generation_and_evidence_after_source_reuse() {
    let status = Status::new();
    let mut model = start(&status);
    inventory(&status, &mut model);
    let request = model.state().request;
    let mut source = Event::Item {
        revision: request.revision - 1,
        item: InspectionItem::Value(InfoValue {
            service_start: 1,
            handle: 3,
            uuid: 0x2A00,
            value: Payload::new(b"retained"),
            result: ReadResult::Ok,
            failure: None,
            elapsed_ms: 7,
        }),
    };
    status.event_ref(&mut model, &source);
    assert!(model.state().inspection.values.is_empty());
    assert_eq!(status.error_latch(), ErrorLatch::None);
    if let Event::Item { revision, .. } = &mut source {
        *revision = request.revision;
    }
    status.event_ref(&mut model, &source);
    source = Event::Complete {
        revision: request.revision,
        limited: false,
    };
    status.event_ref(&mut model, &source);
    assert_eq!(model.state().inspection.values[0].value.as_slice(), b"retained");
    assert!(model.state().inspection.complete);
    assert_eq!(model.state().request, request);
    status.event_ref(
        &mut model,
        &Event::InspectionEnd {
            revision: request.revision,
            at_ms: 30,
            cleanup_complete: false,
            disconnect_reason: None,
        },
    );
    assert_eq!(status.error_latch(), ErrorLatch::Other);
    assert_eq!(model.state().request, request);
}

/// Returns a model inspecting the selected public peer after a click at 20 ms.
/// `status` receives scanning/report/input transitions; panics if the click is not admitted.
fn start(status: &Status) -> Probe {
    let mut model = Probe::new();
    status.event(
        &mut model,
        Event::State {
            revision: 1,
            phase: RadioPhase::Scanning,
            error: ProbeError::None,
        },
    );
    status.event(
        &mut model,
        Event::Report {
            revision: 1,
            report: Advertisement::new(
                Peer {
                    address: [1, 2, 3, 4, 5, 6],
                    random: false,
                },
                ReportKind::Connectable,
                -40,
                &[2, 1, 2],
                10,
            ),
        },
    );
    assert!(matches!(
        status.input(&mut model, Input::Click, 20).map(|request| request.action),
        Some(Action::Inspect(_))
    ));
    model
}
/// Delivers `item` to `model` under its current request generation through `status` fault observation.
fn event(
    status: &Status,
    model: &mut Probe,
    item: InspectionItem,
) {
    status.event(
        model,
        Event::Item {
            revision: model.state().request.revision,
            item,
        },
    );
}
/// Populates `model` with link, GAP service/name characteristic and four completed stages.
/// `status` observes each current-generation item; link starts at 25 ms with ATT MTU 23.
fn inventory(
    status: &Status,
    model: &mut Probe,
) {
    event(
        status,
        model,
        InspectionItem::Link(LinkInfo {
            connected_at_ms: 25,
            connect_elapsed_ms: 5,
            interval_us: 30_000,
            latency: 0,
            supervision_timeout_us: 4_000_000,
            att_mtu: Some(23),
        }),
    );
    event(
        status,
        model,
        InspectionItem::Service(Service {
            start: 1,
            end: 4,
            uuid: Uuid::from_wire(&[0, 0x18]).unwrap(),
        }),
    );
    event(
        status,
        model,
        InspectionItem::Characteristic(Characteristic {
            service_start: 1,
            declaration: 2,
            handle: 3,
            properties: 2,
            uuid: Uuid::from_wire(&[0, 0x2A]).unwrap(),
        }),
    );
    for stage in [
        InventoryStage::Services,
        InventoryStage::Characteristics,
        InventoryStage::Descriptors,
        InventoryStage::Reads,
    ] {
        event(status, model, InspectionItem::StageComplete(stage));
    }
}
/// Reports terminal cleanup for `model` at 50 ms through `status`, with reason 0x16.
/// `cleanup_complete` controls the independent cleanup acknowledgment.
fn end(
    status: &Status,
    model: &mut Probe,
    cleanup_complete: bool,
) {
    status.event(
        model,
        Event::InspectionEnd {
            revision: model.state().request.revision,
            at_ms: 50,
            cleanup_complete,
            disconnect_reason: Some(0x16),
        },
    );
}
/// Reports completion then Paused for `model` through `status` at the current generation.
/// `limited` marks capacity-limited enumeration, preventing clean success.
fn complete(
    status: &Status,
    model: &mut Probe,
    limited: bool,
) {
    status.event(
        model,
        Event::Complete {
            revision: model.state().request.revision,
            limited,
        },
    );
    status.event(
        model,
        Event::State {
            revision: model.state().request.revision,
            phase: RadioPhase::Paused,
            error: ProbeError::None,
        },
    );
}

/// Connection and complete inventory remain non-green until acknowledged normal cleanup.
#[test]
fn connection_and_inventory_cannot_turn_green_before_terminal_cleanup() {
    let status = Status::new();
    let mut model = start(&status);
    for phase in [
        RadioPhase::Stopping,
        RadioPhase::Connecting,
        RadioPhase::Discovering,
        RadioPhase::Disconnecting,
    ] {
        model.state_mut().phase = phase;
        assert_eq!(levels(&status, &model), [true, true, false]);
        assert_eq!(status.levels(500, false), [true, true, true]);
    }
    inventory(&status, &mut model);
    complete(&status, &mut model, false);
    assert_eq!(levels(&status, &model), [false, false, true]);
    end(&status, &mut model, true);
    assert_eq!(levels(&status, &model), [true, false, true]);
    // Remote user termination after completed work is also a normal reason.
    model.state_mut().inspection.disconnect_reason = Some(0x13);
    model.state_mut().failure_context.disconnect_reason = Some(0x13);
    assert_eq!(levels(&status, &model), [true, false, true]);
}

/// A separately selected identity image cannot qualify green using standard GATT alone.
#[test]
fn identity_image_requires_its_own_clean_result_and_latches_partial_failure() {
    let status = Status::new();
    let mut model = start(&status);
    model.state_mut().identity_mode = true;
    inventory(&status, &mut model);
    end(&status, &mut model, true);
    complete(&status, &mut model, false);
    assert_ne!(levels(&status, &model), [true, false, true]);
    model.state_mut().inspection.identity = Some(identity::Evidence::new(20));
    let revision = model.state().request.revision;
    status.event(
        &mut model,
        Event::Item {
            revision,
            item: InspectionItem::Identity(identity::Update::Stage {
                stage: dashboard_core::ble::canyonero::Stage::Closing,
                at_ms: 30,
                fault: Some(dashboard_core::ble::canyonero::Fault {
                    stage: dashboard_core::ble::canyonero::Stage::OpeningCoc,
                    reason: dashboard_core::ble::canyonero::Reason::TimedOut,
                    at_ms: 30,
                }),
            }),
        },
    );
    assert!(status.fault_latch().contains(Fault::Probe));
    assert_eq!(levels(&status, &model), [false, true, true]);
}

/// Populates `model` with complete synthetic INFO and all scoped vendor reads through actual admission.
/// `status` observes each event; final identity/link cleanup is deliberately left pending.
fn identity_ready(
    status: &Status,
    model: &mut Probe,
) {
    use dashboard_core::ble::canyonero::Stage;
    use identity::{ChannelParameters, Update, VENDOR_UUIDS};
    model.state_mut().identity_mode = true;
    inventory(status, model);
    event(
        status,
        model,
        InspectionItem::Service(Service {
            start: 5,
            end: 20,
            uuid: Uuid::from_wire(&0xFFF1_u16.to_le_bytes()).unwrap(),
        }),
    );
    for (i, uuid) in VENDOR_UUIDS.into_iter().enumerate() {
        event(
            status,
            model,
            InspectionItem::Characteristic(Characteristic {
                service_start: 5,
                declaration: 6 + i as u16 * 2,
                handle: 7 + i as u16 * 2,
                properties: 2,
                uuid: Uuid::from_wire(&uuid.to_le_bytes()).unwrap(),
            }),
        );
    }
    event(status, model, InspectionItem::Identity(Update::Start { at_ms: 20 }));
    for (i, uuid) in VENDOR_UUIDS.into_iter().enumerate() {
        event(
            status,
            model,
            InspectionItem::Identity(Update::Vendor(InfoValue {
                service_start: 5,
                handle: 7 + i as u16 * 2,
                uuid,
                value: Payload::new(&[1]),
                result: ReadResult::Ok,
                failure: None,
                elapsed_ms: 1,
            })),
        );
    }
    for update in [
        Update::Channel(ChannelParameters {
            offered_mtu: 245,
            offered_mps: 247,
            offered_credits: 1,
            local_mtu: Some(245),
            local_mps: Some(247),
            peer_mtu: Some(245),
            peer_mps: Some(247),
            local_cid: None,
            peer_cid: None,
            local_credits: None,
            peer_credits: None,
        }),
        Update::RequestSubmitted { at_ms: 30 },
        Update::Sdu { length: 13 },
        Update::Chunk {
            offset: 0,
            bytes: Payload::new(b"\x1f\x91\x00\x09v\nm\nh\ns\nf"),
        },
        Update::Stage {
            stage: Stage::Closing,
            at_ms: 40,
            fault: None,
        },
    ] {
        event(status, model, InspectionItem::Identity(update));
    }
}

/// Returns a selected synthetic collector with valid INFO pending final cleanup.
/// `status` applies the setup observations through the actual fault-latching reducer.
fn collector_ready(status: &Status) -> Probe {
    let mut model = start(status);
    model.state_mut().collection_enabled = true;
    model.state_mut().request.action = Action::Collect(model.selected_device().unwrap().peer);
    identity_ready(status, &mut model);
    use collection::Update;
    for update in [
        Update::Start { at_ms: 50 },
        Update::Voltage {
            millivolts: 12000,
            at_ms: 51,
        },
        Update::Opened { handle: 2, at_ms: 52 },
        Update::Configured { at_ms: 53 },
    ] {
        event(status, &mut model, InspectionItem::Collection(update));
    }
    model
}

/// Publishes a complete response `raw` for closed manifest `id` through actual `status`/model admission.
/// Request timestamps are consecutive from54ms; `result` is the correlated protocol outcome.
/// `model` receives the ordered attempt, completion and raw response under its current revision.
fn collector_row(
    status: &Status,
    model: &mut Probe,
    id: dashboard_core::ble::canyonero::reads::ReadId,
    result: dashboard_core::ble::canyonero::collection::ReadStatus,
    raw: &[u8],
) {
    use collection::Update;
    let at = 54 + id.index() as u64 * 3;
    for update in [
        Update::Attempt { id, at_ms: at },
        Update::Submitted { id, at_ms: at + 1 },
        Update::RowHeader {
            id,
            at_ms: at + 2,
            status: result,
            length: raw.len() as u8,
            pending: 0,
        },
        Update::Chunk {
            id,
            offset: 0,
            bytes: Payload::new(raw),
        },
    ] {
        event(status, model, InspectionItem::Collection(update));
    }
}

/// Finishes the synthetic INFO lifecycle and link at190/200ms, retaining collection outcome independently.
/// `status` applies actual latch policy to `model` while publishing terminal cleanup and completion.
fn collector_cleanup(
    status: &Status,
    model: &mut Probe,
) {
    event(
        status,
        model,
        InspectionItem::Identity(identity::Update::End {
            at_ms: 190,
            cleanup: dashboard_core::ble::canyonero::CleanupOutcome::Clean,
        }),
    );
    status.event(
        model,
        Event::InspectionEnd {
            revision: model.state().request.revision,
            at_ms: 200,
            cleanup_complete: true,
            disconnect_reason: Some(0x16),
        },
    );
    complete(status, model, false);
}

/// Actual RGB policy needs all28 positive complete responses and both clean terminal lifecycles.
#[test]
fn collector_green_requires_all_positive_responses_and_clean_terminal_evidence() {
    use dashboard_core::ble::canyonero::CleanupOutcome;
    use dashboard_core::ble::canyonero::collection::ReadStatus;
    use dashboard_core::ble::canyonero::reads::ReadId;
    let status = Status::new();
    let mut model = collector_ready(&status);
    for id in ReadId::ALL {
        collector_row(
            &status,
            &mut model,
            id,
            ReadStatus::Positive,
            &[0x62, (id.did() >> 8) as u8, id.did() as u8, 1],
        );
    }
    assert_ne!(levels(&status, &model), [true, false, true]);
    event(
        &status,
        &mut model,
        InspectionItem::Collection(collection::Update::End {
            at_ms: 150,
            completed: true,
            fault: None,
            cleanup: CleanupOutcome::Clean,
            last_submission: None,
        }),
    );
    assert_ne!(levels(&status, &model), [true, false, true]);
    collector_cleanup(&status, &mut model);
    assert_eq!(model.state().inspection.malformed, 0);
    assert_eq!(status.fault_latch(), FaultLatch::EMPTY);
    assert_eq!(levels(&status, &model), [true, false, true]);
}

/// Complete negatives, early close, incomplete raw publication and unknown writes remain red after cleanup.
#[test]
fn collector_negative_early_close_partial_and_unknown_outcomes_never_turn_green() {
    use collection::Update;
    use dashboard_core::ble::canyonero::CleanupOutcome;
    use dashboard_core::ble::canyonero::collection::{Error, EvidenceKind, ReadStatus};
    use dashboard_core::ble::canyonero::reads::ReadId;
    for case in 0..5 {
        let status = Status::new();
        let mut model = collector_ready(&status);
        if case == 3 {
            event(
                &status,
                &mut model,
                InspectionItem::Collection(Update::Attempt {
                    id: ReadId::ActiveSession,
                    at_ms: 54,
                }),
            );
        } else {
            for id in ReadId::ALL {
                if case == 1 {
                    collector_row(
                        &status,
                        &mut model,
                        id,
                        ReadStatus::SessionNotDefault,
                        &[0x62, 0xF1, 0x86, 3],
                    );
                    break;
                }
                if case == 2 {
                    for update in [
                        Update::Attempt { id, at_ms: 54 },
                        Update::Submitted { id, at_ms: 55 },
                        Update::RowHeader {
                            id,
                            at_ms: 56,
                            status: ReadStatus::Positive,
                            length: 4,
                            pending: 0,
                        },
                        Update::Chunk {
                            id,
                            offset: 0,
                            bytes: Payload::new(&[0x62, 0xF1]),
                        },
                    ] {
                        event(&status, &mut model, InspectionItem::Collection(update));
                    }
                    break;
                }
                if case == 0 && id == ReadId::OdxIdentifier {
                    collector_row(&status, &mut model, id, ReadStatus::Negative(0x31), &[0x7F, 0x22, 0x31]);
                } else {
                    collector_row(
                        &status,
                        &mut model,
                        id,
                        ReadStatus::Positive,
                        &[0x62, (id.did() >> 8) as u8, id.did() as u8, 1],
                    );
                }
            }
        }
        if case == 4 {
            event(
                &status,
                &mut model,
                InspectionItem::Collection(Update::TerminalHeader {
                    kind: EvidenceKind::Envelope,
                    length: 4,
                }),
            );
            event(
                &status,
                &mut model,
                InspectionItem::Collection(Update::TerminalChunk {
                    offset: 0,
                    bytes: Payload::new(&[0x1F]),
                }),
            );
        }
        event(
            &status,
            &mut model,
            InspectionItem::Collection(Update::End {
                at_ms: 150,
                completed: matches!(case, 0 | 1 | 4),
                fault: matches!(case, 2 | 3).then_some(Error::Cancelled),
                cleanup: CleanupOutcome::Clean,
                last_submission: None,
            }),
        );
        collector_cleanup(&status, &mut model);
        assert_eq!(model.state().inspection.malformed, 0, "case {case}");
        assert!(status.fault_latch().contains(Fault::Probe), "case {case}");
        assert_eq!(levels(&status, &model), [false, true, true], "case {case}");
    }
}

/// A clean INFO result becomes green only after link cleanup; saved views never reuse live success.
#[test]
fn clean_identity_requires_both_cleanup_observations_and_saved_view_stays_amber() {
    use dashboard_core::ble::canyonero::CleanupOutcome;
    use identity::Update;
    let status = Status::new();
    let mut model = start(&status);
    identity_ready(&status, &mut model);
    complete(&status, &mut model, false);
    assert_ne!(levels(&status, &model), [true, false, true]);
    event(
        &status,
        &mut model,
        InspectionItem::Identity(Update::End {
            at_ms: 50,
            cleanup: CleanupOutcome::Clean,
        }),
    );
    assert_ne!(levels(&status, &model), [true, false, true]);
    end(&status, &mut model, true);
    assert_eq!(levels(&status, &model), [true, false, true]);
    let mut ui = cap::CaptureUi::new();
    assert!(matches!(
        status.capture_input(
            &mut ui,
            cap::Input::XHold,
            60,
            cap::Context {
                save: cap::SaveAvailability::Ready,
                revision: 2,
            },
        ),
        Some(cap::Action::Refresh { .. })
    ));
    status.publish(&model, &ui);
    assert_ne!(status.levels(0, false), [true, false, true]);
    model
        .state_mut()
        .inspection
        .identity
        .as_mut()
        .unwrap()
        .metadata_mut()
        .cleanup = CleanupOutcome::TimedOut;
    assert_ne!(levels(&status, &model), [true, false, true]);
}

/// All termination bytes and absence retain inventory; only 0x13/0x16 qualify clean success.
#[test]
fn terminal_reason_is_checked_after_completed_inventory_without_losing_evidence() {
    // Includes the observed 0x22 after all stages finished, HCI success (not a
    // valid clean-disconnect reason), unknown/reserved bytes and no reason.
    for reason in (0..=u8::MAX).map(Some).chain([None]) {
        let status = Status::new();
        let mut model = start(&status);
        inventory(&status, &mut model);
        let revision = model.state().request.revision;
        status.event(
            &mut model,
            Event::InspectionEnd {
                revision,
                at_ms: 50,
                cleanup_complete: true,
                disconnect_reason: reason,
            },
        );
        complete(&status, &mut model, false);
        assert!(
            model.state().inspection.cleanup_complete,
            "ack is independent of reason"
        );
        assert_eq!(model.state().inspection.disconnect_reason, reason);
        assert_eq!(model.state().inspection.services.len(), 1);
        assert_eq!(model.state().inspection.characteristics.len(), 1);
        assert_eq!(model.state().inspection.stages, [true; 4]);
        if matches!(reason, Some(0x13 | 0x16)) {
            assert!(model.state().failure.is_none());
            assert_eq!(levels(&status, &model), [true, false, true]);
        } else {
            assert!(!model.state().inspection.complete, "{reason:?}");
            assert_eq!(model.state().error, ProbeError::Disconnected, "{reason:?}");
            assert_eq!(
                model.state().failure.unwrap().reason,
                reason.map_or(FailureReason::Disconnected, FailureReason::DisconnectCode)
            );
            assert_eq!(levels(&status, &model), [false, true, true]);
            assert!(status.fault_latch().contains(Fault::Probe));
            assert_eq!(
                status.input(&mut model, Input::Back, 60).map(|request| request.action),
                Some(Action::Scan(true))
            );
            assert_eq!(levels(&status, &model), [false, true, true]);
            assert_eq!(
                status
                    .input(&mut model, Input::Recover, 70)
                    .map(|request| request.action),
                Some(Action::Scan(true))
            );
            assert_eq!(status.fault_latch(), FaultLatch::EMPTY);
        }
    }
}

/// Local ingress failure before or after teardown prevents success without replacing the first cause.
#[test]
fn late_ingress_error_cannot_hide_behind_normal_disconnect_or_overwrite_first_failure() {
    for prior in [
        None,
        Some(InspectionFailure::new(
            FailureStage::Characteristics,
            FailureReason::DeclarationOrder,
        )),
    ] {
        for context_first in [false, true] {
            let status = Status::new();
            let mut model = start(&status);
            inventory(&status, &mut model);
            let revision = model.state().request.revision;
            if let Some(failure) = prior {
                status.event(&mut model, Event::Failure { revision, failure });
            }
            let context = Event::FailureContext {
                revision,
                context: ConnectionFailureContext {
                    local_error: Some(FailureReason::Codec),
                    disconnect_reason: Some(0x16),
                },
            };
            if context_first {
                status.event(&mut model, context);
            }
            end(&status, &mut model, true);
            complete(&status, &mut model, false);
            if !context_first {
                status.event(&mut model, context);
            }
            // Later publication must neither restore success nor erase context.
            complete(&status, &mut model, false);
            assert_eq!(
                model.state().failure.unwrap().reason,
                prior.map_or(FailureReason::Codec, |f| f.reason)
            );
            assert_eq!(model.state().failure_context.local_error, Some(FailureReason::Codec));
            assert_eq!(model.state().failure_context.disconnect_reason, Some(0x16));
            assert!(!model.state().inspection.complete);
            assert_eq!(levels(&status, &model), [false, true, true]);
        }
    }
}

/// Recovery advances generation so stale terminal context cannot relatch or contaminate scanning.
#[test]
fn stale_terminal_context_and_disconnect_do_not_poison_recovered_scan() {
    let status = Status::new();
    let mut model = start(&status);
    inventory(&status, &mut model);
    let revision = model.state().request.revision;
    assert_eq!(
        status
            .input(&mut model, Input::Recover, 40)
            .map(|request| request.action),
        Some(Action::Scan(true))
    );
    status.event(
        &mut model,
        Event::FailureContext {
            revision,
            context: ConnectionFailureContext {
                local_error: Some(FailureReason::Codec),
                disconnect_reason: Some(0x22),
            },
        },
    );
    status.event(
        &mut model,
        Event::InspectionEnd {
            revision,
            at_ms: 50,
            cleanup_complete: true,
            disconnect_reason: Some(0x22),
        },
    );
    assert!(model.state().failure.is_none());
    assert_eq!(model.state().failure_context, ConnectionFailureContext::default());
    assert_eq!(status.fault_latch(), FaultLatch::EMPTY);
}

/// Green qualification independently rejects missing/abnormal/mismatched reasons and local errors.
#[test]
fn green_defensively_requires_reason_and_no_local_error_even_in_a_precompleted_model() {
    for case in 0..4 {
        let status = Status::new();
        let mut model = start(&status);
        inventory(&status, &mut model);
        end(&status, &mut model, true);
        complete(&status, &mut model, false);
        match case {
            0 => model.state_mut().inspection.disconnect_reason = Some(0x22),
            1 => model.state_mut().inspection.disconnect_reason = None,
            2 => model.state_mut().failure_context.disconnect_reason = Some(0x13),
            _ => model.state_mut().failure_context.local_error = Some(FailureReason::Codec),
        }
        assert_ne!(levels(&status, &model), [true, false, true]);
    }
}

/// Operation timeout remains the first failure; a failed connection needs no disconnect reason.
#[test]
fn first_operation_failure_survives_abnormal_teardown_and_failed_connect_needs_no_reason() {
    for connected in [false, true] {
        let status = Status::new();
        let mut model = start(&status);
        if connected {
            inventory(&status, &mut model);
        }
        let revision = model.state().request.revision;
        let failure = InspectionFailure::new(
            if connected {
                FailureStage::DeviceInfo
            } else {
                FailureStage::Connect
            },
            FailureReason::Timeout,
        );
        status.event(&mut model, Event::Failure { revision, failure });
        status.event(
            &mut model,
            Event::InspectionEnd {
                revision,
                at_ms: 50,
                cleanup_complete: true,
                disconnect_reason: connected.then_some(0x22),
            },
        );
        complete(&status, &mut model, false);
        assert_eq!(model.state().failure, Some(failure));
        assert_eq!(model.state().error, ProbeError::Timeout);
        assert_eq!(
            model.state().failure_context.disconnect_reason,
            connected.then_some(0x22)
        );
        assert_eq!(levels(&status, &model), [false, true, true]);
    }
}

/// Leaving a clean inspection restores blue scanning, then amber when explicitly paused.
#[test]
fn completed_live_probe_returns_to_blue_on_back_and_amber_when_paused() {
    let status = Status::new();
    let mut model = start(&status);
    inventory(&status, &mut model);
    end(&status, &mut model, true);
    complete(&status, &mut model, false);
    assert_eq!(levels(&status, &model), [true, false, true]);
    assert_eq!(
        status.input(&mut model, Input::Back, 100).map(|request| request.action),
        Some(Action::Scan(true))
    );
    let revision = model.state().request.revision;
    status.event(
        &mut model,
        Event::State {
            revision,
            phase: RadioPhase::Scanning,
            error: ProbeError::None,
        },
    );
    assert_eq!(levels(&status, &model), [true, true, false]);
    assert_eq!(
        status.input(&mut model, Input::Back, 101).map(|request| request.action),
        Some(Action::Scan(false))
    );
    let revision = model.state().request.revision;
    status.event(
        &mut model,
        Event::State {
            revision,
            phase: RadioPhase::Paused,
            error: ProbeError::None,
        },
    );
    assert_eq!(levels(&status, &model), [false, false, true]);
}

/// Completed enumeration retains rejected/truncated read evidence and remains red.
#[test]
fn rejected_reads_and_truncation_cannot_hide_behind_complete_enumeration() {
    for (result, failure, truncated) in [
        (ReadResult::Protected, Some(FailureReason::Att(5)), false),
        (ReadResult::Unavailable, Some(FailureReason::Att(2)), false),
        (ReadResult::Error, Some(FailureReason::Timeout), false),
        (ReadResult::Ok, None, true),
    ] {
        let status = Status::new();
        let mut model = start(&status);
        inventory(&status, &mut model);
        let mut value = Payload::new(b"test");
        value.truncated = truncated;
        event(
            &status,
            &mut model,
            InspectionItem::Value(InfoValue {
                service_start: 1,
                handle: 3,
                uuid: 0x2A00,
                value,
                result,
                failure,
                elapsed_ms: 10,
            }),
        );
        end(&status, &mut model, true);
        complete(&status, &mut model, false);
        assert!(
            model.state().inspection.complete,
            "enumeration and per-read outcome are distinct"
        );
        assert_eq!(levels(&status, &model), [false, true, true]);
    }
}

/// Fixed-size standard values qualify only at their exact lengths across all 0..=64-byte replies.
#[test]
fn successful_att_reply_with_invalid_standard_field_length_is_not_clean() {
    for (service, uuid, required) in [
        (0x1800u16, 0x2A01u16, 2),
        (0x1800, 0x2A04, 8),
        (0x180A, 0x2A23, 8),
        (0x180A, 0x2A50, 7),
        (0x1801, 0x2B2A, 16),
    ] {
        for length in 0..=64 {
            let status = Status::new();
            let mut model = start(&status);
            inventory(&status, &mut model);
            model.state_mut().inspection.services[0].uuid = Uuid::from_wire(&service.to_le_bytes()).unwrap();
            model.state_mut().inspection.characteristics[0].uuid = Uuid::from_wire(&uuid.to_le_bytes()).unwrap();
            event(
                &status,
                &mut model,
                InspectionItem::Value(InfoValue {
                    service_start: 1,
                    handle: 3,
                    uuid,
                    value: Payload::new(&[0; 64][..length]),
                    result: ReadResult::Ok,
                    failure: None,
                    elapsed_ms: 10,
                }),
            );
            end(&status, &mut model, true);
            complete(&status, &mut model, false);
            assert_eq!(model.state().inspection.values.len(), 1, "retain raw evidence");
            assert_eq!(
                levels(&status, &model),
                if length == required {
                    [true, false, true]
                } else {
                    [false, true, true]
                },
                "UUID {uuid:04X}, length {length}"
            );
        }
    }
}

/// Every probe error stays latched through a successful retry; protected recovery clears it and peers.
#[test]
fn every_probe_failure_latches_across_retry_and_only_y_recovery_clears() {
    for error in [
        ProbeError::Scan,
        ProbeError::Connect,
        ProbeError::Timeout,
        ProbeError::Discovery,
        ProbeError::Capacity,
        ProbeError::Disconnected,
        ProbeError::Cleanup,
        ProbeError::Transport,
        ProbeError::InvalidPeer,
    ] {
        let status = Status::new();
        let mut model = start(&status);
        let revision = model.state().request.revision;
        status.event(
            &mut model,
            Event::State {
                revision,
                phase: RadioPhase::Paused,
                error,
            },
        );
        assert_eq!(levels(&status, &model), [false, true, true]);
        assert!(matches!(
            status.input(&mut model, Input::Click, 30).map(|request| request.action),
            Some(Action::Inspect(_))
        ));
        inventory(&status, &mut model);
        end(&status, &mut model, true);
        complete(&status, &mut model, false);
        assert_eq!(levels(&status, &model), [false, true, true]);
        assert_eq!(
            status
                .input(&mut model, Input::Recover, 100)
                .map(|request| request.action),
            Some(Action::Scan(true))
        );
        assert_eq!(
            status.levels(0, false),
            [true, true, false],
            "clear also removes stale green activity"
        );
        assert!(model.state().catalog.devices().is_empty());
        let revision = model.state().request.revision;
        status.event(
            &mut model,
            Event::State {
                revision,
                phase: RadioPhase::Scanning,
                error: ProbeError::None,
            },
        );
        assert_eq!(levels(&status, &model), [true, true, false]);
    }
}

/// Back and recovery invalidate late failure, cleanup and completion events from the prior generation.
#[test]
fn cancel_and_recovery_reject_late_failure_and_completion_generations() {
    for input in [Input::Back, Input::Recover] {
        let status = Status::new();
        let mut model = start(&status);
        let revision = model.state().request.revision;
        assert_eq!(
            status.input(&mut model, input, 30).map(|request| request.action),
            Some(Action::Scan(true))
        );
        status.event(
            &mut model,
            Event::Failure {
                revision,
                failure: InspectionFailure::new(FailureStage::Connect, FailureReason::Timeout),
            },
        );
        status.event(
            &mut model,
            Event::InspectionEnd {
                revision,
                at_ms: 40,
                cleanup_complete: false,
                disconnect_reason: None,
            },
        );
        status.event(
            &mut model,
            Event::Complete {
                revision,
                limited: true,
            },
        );
        let current = model.state().request.revision;
        status.event(
            &mut model,
            Event::State {
                revision: current,
                phase: RadioPhase::Scanning,
                error: ProbeError::None,
            },
        );
        assert_eq!(levels(&status, &model), [true, true, false]);
    }
}

/// Missing stages, malformed declarations, omissions, incomplete cleanup and limited results latch red.
#[test]
fn short_invalid_limited_and_missing_stage_results_are_red() {
    for case in 0..5 {
        let status = Status::new();
        let mut model = start(&status);
        inventory(&status, &mut model);
        match case {
            0 => model.state_mut().inspection.stages[2] = false,
            1 => {
                event(
                    &status,
                    &mut model,
                    InspectionItem::Characteristic(Characteristic {
                        service_start: 1,
                        declaration: 3,
                        handle: 3,
                        properties: 2,
                        uuid: Uuid::from_wire(&[0, 0x2A]).unwrap(),
                    }),
                )
            }
            2 => model.state_mut().inspection.omitted = u32::MAX,
            _ => {}
        }
        end(&status, &mut model, case != 3);
        complete(&status, &mut model, case == 4);
        assert_eq!(levels(&status, &model), [false, true, true]);
    }
}

/// Post-completion corruption of timing, peer, link, MTU or stages removes green eligibility.
#[test]
fn clean_green_requires_matching_peer_link_timestamps_and_all_stages() {
    for case in 0..7 {
        let status = Status::new();
        let mut model = start(&status);
        inventory(&status, &mut model);
        end(&status, &mut model, true);
        complete(&status, &mut model, false);
        match case {
            0 => model.state_mut().inspection.ended_at_ms = None,
            1 => model.state_mut().inspection.ended_at_ms = Some(19),
            2 => model.state_mut().inspection.cleanup_complete = false,
            3 => model.state_mut().inspection.link = None,
            4 => model.state_mut().inspection.link.as_mut().unwrap().att_mtu = None,
            5 => model.state_mut().selected = 10,
            _ => model.state_mut().inspection.stages[0] = false,
        }
        assert_eq!(levels(&status, &model), [false, false, true]);
    }
}

/// New fault evidence relatches despite saturated lifetime counters; activity never clears it.
#[test]
fn faults_win_every_activity_update_even_after_diagnostic_counters_saturate() {
    for fault in [
        Fault::Probe,
        Fault::Scan,
        Fault::Capacity,
        Fault::Storage,
        Fault::Usb,
        Fault::Encoder,
        Fault::Timing,
        Fault::Watchdog,
        Fault::Advertisement,
    ] {
        let status = Status::new();
        let mut model = Probe::new();
        model.state_mut().phase = RadioPhase::Scanning;
        model.state_mut().dropped_reports = u32::MAX;
        model.state_mut().malformed_reports = u32::MAX;
        // Lifetime counters alone do not relatch after a clear.
        assert_eq!(
            status
                .input(&mut model, Input::Recover, 10)
                .map(|request| request.action),
            Some(Action::Scan(true))
        );
        status.record(fault);
        assert_eq!(levels(&status, &model), [false, true, true]);
        assert_eq!(
            status
                .input(&mut model, Input::Recover, 11)
                .map(|request| request.action),
            Some(Action::Scan(true))
        );
        assert_eq!(levels(&status, &model), [true, true, false]);
        status.record(fault);
        status.record(fault);
        assert_eq!(
            status.levels(999, false),
            [matches!(fault, Fault::Scan | Fault::Advertisement), true, true]
        );
    }
}

/// Concurrent activity publication cannot overwrite scan faults recorded after recovery.
#[test]
fn concurrent_activity_publication_never_loses_a_fault_after_recovery() {
    use std::sync::{Arc, Barrier};
    let status = Arc::new(Status::new());
    let barrier = Arc::new(Barrier::new(2));
    let other = status.clone();
    let sync = barrier.clone();
    let worker = std::thread::spawn(move || {
        let leader = sync.wait().is_leader();
        for _ in 0..10_000 {
            other.record(Fault::Scan);
        }
        leader
    });
    let mut model = Probe::new();
    assert_eq!(
        status
            .input(&mut model, Input::Recover, 0)
            .map(|request| request.action),
        Some(Action::Scan(true))
    );
    let leader = barrier.wait().is_leader();
    for _ in 0..10_000 {
        status.publish(&model, &cap::CaptureUi::new());
    }
    assert_ne!(worker.join().unwrap(), leader);
    assert_eq!(status.levels(0, false), [false, true, true]);
}

/// Missing optional encoder and invalidated USB sessions are neutral; established-device failures latch.
#[test]
fn optional_encoder_and_normal_usb_reset_are_neutral_but_actual_failures_latch() {
    let status = Status::new();
    let model = Probe::new();
    status.encoder_failed(false);
    status.usb_failed(false);
    assert_eq!(levels(&status, &model), [true, true, false]);
    status.encoder_failed(true);
    assert_eq!(status.levels(0, false), [false, true, true]);
    let status = Status::new();
    status.usb_failed(true);
    assert_eq!(status.levels(0, false), [false, true, true]);
}

/// Blink phases use elapsed milliseconds without overflow; fatal red overrides recovery and activity.
#[test]
fn blinking_uses_elapsed_milliseconds_and_fatal_fault_overrides_recovery() {
    let status = Status::new();
    for (now, blue_high) in [
        (0, false),
        (499, false),
        (500, true),
        (999, true),
        (1000, false),
        (1_000_500, true),
    ] {
        assert_eq!(status.levels(now, false), [true, true, blue_high]);
    }
    let mut model = Probe::new();
    assert_eq!(
        status
            .input(&mut model, Input::Recover, 0)
            .map(|request| request.action),
        Some(Action::Scan(true))
    );
    for (now, red_high) in [(0, false), (124, false), (125, true), (249, true), (250, false)] {
        assert_eq!(status.levels(now, true), [red_high, true, true]);
    }
    model.state_mut().phase = RadioPhase::Fault;
    assert_eq!(levels(&status, &model), [false, true, true]);
    assert_eq!(status.levels(125, false), [true, true, true]);
    // No multiplication, deadline addition or stateful catch-up can overflow.
    assert_eq!(Status::new().levels(u64::MAX, false), [true, true, true]);
}

/// Pending capture work is magenta and saved browsing amber, even after a clean live inspection.
#[test]
fn capture_activity_and_saved_browsing_never_present_saved_evidence_as_live_success() {
    let status = Status::new();
    let mut model = start(&status);
    inventory(&status, &mut model);
    end(&status, &mut model, true);
    complete(&status, &mut model, false);
    let mut ui = cap::CaptureUi::new();
    let context = cap::Context {
        save: cap::SaveAvailability::Ready,
        revision: model.state().request.revision,
    };
    let Some(cap::Action::Refresh { id }) = status.capture_input(&mut ui, cap::Input::XHold, 50, context) else {
        panic!()
    };
    status.publish(&model, &ui);
    assert_eq!(status.levels(0, false), [false, true, false]);
    status.capture_complete(
        &mut ui,
        id,
        &cap::Completion::listed([cap::Slot::Saved { generation: 1 }; 4], [None; 4]),
    );
    let Some(cap::Action::Load { id, .. }) = status.capture_input(&mut ui, cap::Input::Click, 60, context) else {
        panic!()
    };
    status.capture_complete(&mut ui, id, &cap::Completion::loaded(3));
    status.publish(&model, &ui);
    assert_eq!(status.levels(0, false), [false, false, true]);
}

/// Ordinary confirmation expiry neither adds Storage nor clears an existing fault, including protected-slot Reset.
#[test]
fn confirmation_expiry_keeps_the_existing_latch_without_a_storage_failure() {
    for slot in [
        cap::Slot::Saved { generation: 1 },
        cap::Slot::SavedBlocked { generation: 1 },
    ] {
        for prior in [None, Some(Fault::Watchdog), Some(Fault::Storage)] {
            for click in [false, true] {
                let status = Status::new();
                let mut ui = cap::CaptureUi::new();
                let context = cap::Context {
                    save: cap::SaveAvailability::Ready,
                    revision: 1,
                };
                let Some(cap::Action::Refresh { id }) = status.capture_input(&mut ui, cap::Input::XHold, 0, context)
                else {
                    panic!()
                };
                status.capture_complete(&mut ui, id, &cap::Completion::listed([slot; 4], [None; 4]));
                if let Some(fault) = prior {
                    status.record(fault);
                }
                let before = status.fault_latch();
                assert!(status.capture_input(&mut ui, cap::Input::XShort, 10, context).is_none());
                let action = if click {
                    status.capture_input(&mut ui, cap::Input::Click, 10_010, context)
                } else {
                    status.capture_tick(&mut ui, 10_010)
                };
                assert_eq!(action, None);
                assert_eq!(ui.pending(), None);
                status.publish(&Probe::new(), &ui);
                assert_eq!(status.fault_latch(), before);
                if before == FaultLatch::EMPTY {
                    assert_ne!(status.levels(0, false), [false, true, true]);
                }
                assert!(
                    status
                        .capture_input(&mut ui, cap::Input::Back, 10_011, context)
                        .is_none()
                );
                assert!(
                    status
                        .capture_input(&mut ui, cap::Input::XShort, 10_012, context)
                        .is_none()
                );
                assert_eq!(status.capture_tick(&mut ui, 10_011), None);
                assert!(
                    status.fault_latch().contains(Fault::Storage),
                    "clock reversal is still a fault"
                );
            }
        }
    }
}

/// Capture timeout or a failed hidden request still latches red after leaving its screen.
#[test]
fn capture_failure_and_timeout_survive_back_and_hidden_completion() {
    for timeout in [false, true] {
        let status = Status::new();
        let mut ui = cap::CaptureUi::new();
        let context = cap::Context {
            save: cap::SaveAvailability::Ready,
            revision: 1,
        };
        let Some(cap::Action::Refresh { id }) = status.capture_input(&mut ui, cap::Input::XHold, 0, context) else {
            panic!()
        };
        if timeout {
            assert!(status.capture_tick(&mut ui, 30_000).is_none());
        } else {
            assert!(status.capture_input(&mut ui, cap::Input::Back, 1, context).is_none());
            status.capture_complete(&mut ui, id, &cap::Completion::failed(cap::UiError::Storage));
        }
        status.publish(&Probe::new(), &ui);
        assert_eq!(status.levels(0, false), [false, true, true]);
    }
}

/// All four real operation timeouts retain their fence and red fault through stale and then matching completion.
#[test]
fn operation_timeouts_cannot_overlap_or_clear_fault_on_late_success() {
    for operation in [
        cap::Operation::Refresh,
        cap::Operation::Load,
        cap::Operation::Save,
        cap::Operation::Reset,
    ] {
        let status = Status::new();
        let mut ui = cap::CaptureUi::new();
        let context = cap::Context {
            save: cap::SaveAvailability::Ready,
            revision: 1,
        };
        let Some(cap::Action::Refresh { id }) = status.capture_input(&mut ui, cap::Input::XHold, 0, context) else {
            panic!()
        };
        status.capture_complete(
            &mut ui,
            id,
            &cap::Completion::listed(
                [if operation == cap::Operation::Reset {
                    cap::Slot::SavedBlocked { generation: 1 }
                } else {
                    cap::Slot::Saved { generation: 1 }
                }; 4],
                [None; 4],
            ),
        );
        let action = match operation {
            cap::Operation::Refresh => status.capture_input(&mut ui, cap::Input::XHold, 10, context),
            cap::Operation::Load => status.capture_input(&mut ui, cap::Input::Click, 10, context),
            cap::Operation::Save | cap::Operation::Reset => {
                assert!(status.capture_input(&mut ui, cap::Input::XShort, 9, context).is_none());
                status.capture_input(&mut ui, cap::Input::Click, 10, context)
            }
        };
        assert!(action.is_some());
        let id = ui.pending().unwrap();
        assert!(status.capture_tick(&mut ui, 30_010).is_none());
        assert_eq!(ui.screen(), cap::Screen::Error(cap::UiError::Timeout));
        assert_eq!(status.capture_input(&mut ui, cap::Input::Click, 30_011, context), None);
        assert_eq!(ui.pending(), Some(id));
        let completion = match operation {
            cap::Operation::Refresh => cap::Completion::listed([cap::Slot::Empty; 4], [None; 4]),
            cap::Operation::Load => cap::Completion::loaded(1),
            cap::Operation::Save => {
                cap::Completion::saved(
                    2,
                    names::SavedIdentity {
                        peer: Peer {
                            address: [1; 6],
                            random: true,
                        },
                        name: Payload::new(b"Saved"),
                    },
                )
            }
            cap::Operation::Reset => cap::Completion::reset(),
        };
        status.capture_complete(&mut ui, id + 1, &completion);
        assert_eq!(ui.pending(), Some(id));
        status.capture_complete(&mut ui, id, &completion);
        assert_eq!(ui.pending(), None);
        assert_eq!(ui.screen(), cap::Screen::Error(cap::UiError::Timeout));
        status.publish(&Probe::new(), &ui);
        assert!(status.fault_latch().contains(Fault::Storage));
        assert_eq!(status.levels(0, false), [false, true, true]);
    }
}

/// Empty/saved slots and expected admission rejections are neutral; damaged/unavailable slots latch red.
#[test]
fn empty_slots_and_admission_guards_are_neutral_corrupt_or_unknown_slots_are_red() {
    for (slot, red) in [
        (cap::Slot::Empty, false),
        (cap::Slot::Saved { generation: 1 }, false),
        (cap::Slot::Corrupt, true),
        (cap::Slot::Unsupported, true),
        (cap::Slot::Unavailable, true),
        (cap::Slot::SavedBlocked { generation: 1 }, true),
    ] {
        let status = Status::new();
        let mut ui = cap::CaptureUi::new();
        let ctx = cap::Context {
            save: cap::SaveAvailability::NoPeer,
            revision: 1,
        };
        let Some(cap::Action::Refresh { id }) = status.capture_input(&mut ui, cap::Input::XHold, 0, ctx) else {
            panic!()
        };
        status.capture_complete(&mut ui, id, &cap::Completion::listed([slot; 4], [None; 4]));
        status.publish(&Probe::new(), &ui);
        assert_eq!(
            status.levels(0, false),
            if red { [false, true, true] } else { [true, true, false] }
        );
    }
    let status = Status::new();
    for error in [cap::UiError::Empty, cap::UiError::NoPeer, cap::UiError::Busy] {
        status.capture_error(error);
    }
    assert_eq!(status.levels(0, false), [true, true, false]);
}

/// A later valid advertisement cannot erase fault evidence from a malformed earlier packet.
#[test]
fn malformed_advertisement_is_latched_even_if_a_valid_packet_immediately_replaces_it() {
    let status = Status::new();
    let mut model = Probe::new();
    for bytes in [&[3, 1][..], &[2, 1, 2][..]] {
        status.event(
            &mut model,
            Event::Report {
                revision: 1,
                report: Advertisement::new(
                    Peer {
                        address: [1; 6],
                        random: false,
                    },
                    ReportKind::Connectable,
                    -40,
                    bytes,
                    10,
                ),
            },
        );
    }
    assert_eq!(levels(&status, &model), [false, true, true]);
}

/// Actual 32-entry channel overflow relatches after recovery even when its drop counter is saturated.
#[test]
fn actual_report_channel_overflow_relatches_after_clear_with_a_saturated_counter() {
    use core::sync::atomic::Ordering;
    let report = Event::Report {
        revision: 1,
        report: Advertisement::new(
            Peer {
                address: [7; 6],
                random: true,
            },
            ReportKind::Connectable,
            -50,
            &[2, 1, 2],
            1,
        ),
    };
    let mut model = Probe::new();
    while bridge::REPORTS.try_receive().is_ok() {}
    assert_eq!(
        bridge::STATUS
            .input(&mut model, Input::Recover, 0)
            .map(|request| request.action),
        Some(Action::Scan(true))
    );
    bridge::DROPPED_REPORTS.store(u32::MAX, Ordering::Relaxed);
    for _ in 0..32 {
        bridge::emit_report(report);
    }
    assert_eq!(bridge::STATUS.levels(0, false), [true, true, false]);
    bridge::emit_report(report);
    assert_eq!(bridge::STATUS.levels(0, false), [false, true, true]);
    assert_eq!(bridge::DROPPED_REPORTS.load(Ordering::Relaxed), u32::MAX);
    assert_eq!(
        bridge::STATUS
            .input(&mut model, Input::Recover, 1)
            .map(|request| request.action),
        Some(Action::Scan(true))
    );
    assert_eq!(bridge::STATUS.levels(0, false), [true, true, false]);
    bridge::emit_report(report);
    assert_eq!(bridge::STATUS.levels(0, false), [false, true, true]);
    while bridge::REPORTS.try_receive().is_ok() {}
}

/// Stale peer rejection latches red, while exhausted request generations force fatal blinking.
#[test]
fn idle_stale_peer_rejection_latches_and_request_exhaustion_remains_fatal() {
    let status = Status::new();
    let mut model = start(&status);
    model.state_mut().phase = RadioPhase::Paused;
    assert!(status.input(&mut model, Input::Click, 30_011).is_none());
    assert_eq!(levels(&status, &model), [false, true, true]);
    model.state_mut().request.revision = u32::MAX;
    assert!(status.input(&mut model, Input::Recover, 31_000).is_none());
    assert_eq!(levels(&status, &model), [false, true, true]);
    assert_eq!(status.levels(125, false), [true, true, true]);
}

/// Recovery preserves a pending storage fence; only its matching late failure adds new fault evidence.
#[test]
fn late_storage_failure_after_recovery_is_new_evidence_but_stale_reply_is_ignored() {
    let status = Status::new();
    let mut model = Probe::new();
    let mut ui = cap::CaptureUi::new();
    let context = cap::Context {
        save: cap::SaveAvailability::Ready,
        revision: 1,
    };
    let Some(cap::Action::Refresh { id }) = status.capture_input(&mut ui, cap::Input::XHold, 0, context) else {
        panic!()
    };
    assert_eq!(
        status.capture_input(&mut ui, cap::Input::Recover, 1, context),
        Some(cap::Action::Recover)
    );
    assert_eq!(
        status
            .input(&mut model, Input::Recover, 1)
            .map(|request| request.action),
        Some(Action::Scan(true))
    );
    status.capture_complete(&mut ui, id + 1, &cap::Completion::failed(cap::UiError::Storage));
    status.publish(&model, &ui);
    assert_eq!(
        status.levels(0, false),
        [false, true, false],
        "pending operation keeps its ownership fence"
    );
    status.capture_complete(&mut ui, id, &cap::Completion::failed(cap::UiError::Storage));
    status.publish(&model, &ui);
    assert_eq!(status.levels(0, false), [false, true, true]);
}

/// The first fault and all nine source bits survive repeated publication until explicit recovery.
#[test]
fn latch_retains_first_and_all_sources_until_recovery() {
    for first in Fault::ALL {
        let status = Status::new();
        let mut model = Probe::new();
        status.record(first);
        for fault in Fault::ALL {
            status.record(fault);
            status.record(fault);
            status.publish(&model, &cap::CaptureUi::new());
            assert_eq!(status.fault_latch().first(), Some(first));
            assert!(status.fault_latch().contains(fault));
        }
        assert_eq!(status.fault_latch().bits(), 0x1FF);
        assert_eq!(
            status
                .input(&mut model, Input::Recover, 100)
                .map(|request| request.action),
            Some(Action::Scan(true))
        );
        assert_eq!(status.fault_latch(), FaultLatch::EMPTY);
        status.record(Fault::Usb);
        status.publish(&model, &cap::CaptureUi::new());
        assert_eq!(status.fault_latch().first(), Some(Fault::Usb));
        assert_eq!(status.fault_latch().bits(), Fault::Usb.bit());
    }
}

/// Concurrent writers conserve every fault bit and retain one stable first cause through later faults.
#[test]
fn concurrent_sources_and_activity_cannot_lose_latched_bits_or_first_cause() {
    let status = Status::new();
    std::thread::scope(|scope| {
        let writers = Fault::ALL.map(|fault| {
            let status = &status;
            scope.spawn(move || {
                for _ in 0..1000 {
                    status.record(fault);
                }
            })
        });
        let publisher = scope.spawn(|| {
            for _ in 0..1000 {
                status.publish(&Probe::new(), &cap::CaptureUi::new());
            }
        });
        for writer in writers {
            assert!(writer.join().is_ok(), "fault writer panicked");
        }
        assert!(publisher.join().is_ok(), "status publisher panicked");
    });
    let latch = status.fault_latch();
    assert_eq!(latch.bits(), 0x1FF);
    assert!(latch.contains(latch.first().unwrap()));
    let first = latch.first();
    for fault in Fault::ALL {
        status.record(fault);
    }
    assert_eq!(status.fault_latch().first(), first);
}
