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
//! Probe failure provenance and generation fences; all radio events are synthetic.
#[cfg(test)]
#[path = "../../dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Probe failure provenance and generation fences; all radio events are synthetic.
    use dashboard_core::discovery::*;

    use super::checks::{Checked as _, check, check_eq};

    /// Returns a probe with one connectable peer and an explicit Inspect request at 100 ms.
    ///
    /// # Errors
    /// Reports a missing inspection request for the fresh peer.
    fn inspecting() -> Result<Probe, String> {
        let mut probe = Probe::new();
        probe.state_mut().catalog.observe(Advertisement::new(
            Peer {
                address: [1; 6],
                random: false,
            },
            ReportKind::Connectable,
            -50,
            &[],
            100,
        ));
        check!(matches!(
            probe.input(Input::Click, 100),
            Some(Request {
                action: Action::Inspect(_),
                revision: _,
            })
        ));
        Ok(probe)
    }

    #[test]
    /// Ensures late completion cannot convert any terminal inspection failure into success.
    ///
    /// # Errors
    /// An inspection cannot start or a completion clears a terminal discovery error.
    fn failed_inspection_cannot_be_marked_complete_by_a_late_completion() -> Result<(), String> {
        for error in [
            ProbeError::Discovery,
            ProbeError::Timeout,
            ProbeError::Disconnected,
            ProbeError::Cleanup,
        ] {
            let mut probe = inspecting()?;
            probe.event(Event::State {
                revision: probe.state().request.revision,
                phase: RadioPhase::Paused,
                error,
            });
            probe.event(Event::Complete {
                revision: probe.state().request.revision,
                limited: false,
            });
            check!(
                !probe.state().inspection.complete,
                "failure {error:?} relabeled complete"
            );
        }
        Ok(())
    }

    #[test]
    /// Preserves first failure and reader page while enriching terminal context, then fences a new generation.
    ///
    /// # Errors
    /// Late context replaces the first cause, moves the reader or survives a new request.
    fn terminal_context_enriches_first_failure_without_replacing_its_cause() -> Result<(), String> {
        let mut probe = inspecting()?;
        let revision = probe.state().request.revision;
        let context = ConnectionFailureContext {
            local_error: Some(FailureReason::Capacity),
            disconnect_reason: Some(0x16),
        };
        let mut first = InspectionFailure::new(FailureStage::Mtu, FailureReason::Disconnected);
        first.elapsed_ms = Some(215);
        probe.event(Event::Failure {
            revision,
            failure: first,
        });
        probe.state_mut().page = 2;
        probe.event(Event::FailureContext { revision, context });
        check_eq!(probe.state().failure, Some(first));
        check_eq!(probe.state().failure_context, context);
        check_eq!(probe.state().page, 2, "late evidence must not move the reader");
        for incoming in [
            ConnectionFailureContext::default(),
            ConnectionFailureContext {
                local_error: Some(FailureReason::Codec),
                disconnect_reason: Some(8),
            },
        ] {
            probe.event(Event::FailureContext {
                revision,
                context: incoming,
            });
            check_eq!(
                probe.state().failure_context,
                context,
                "preserve first observed evidence"
            );
        }
        probe.event(Event::Complete {
            revision,
            limited: false,
        });
        check!(!probe.state().inspection.complete);
        probe.event(Event::State {
            revision,
            phase: RadioPhase::Paused,
            error: ProbeError::None,
        });
        check!(matches!(
            probe.input(Input::Click, 101),
            Some(Request {
                action: Action::Inspect(_),
                revision: _,
            })
        ));
        check_eq!(probe.state().failure_context, ConnectionFailureContext::default());
        probe.event(Event::FailureContext { revision, context });
        check_eq!(
            probe.state().failure_context,
            ConnectionFailureContext::default(),
            "stale generation ignored"
        );
        Ok(())
    }

    #[test]
    /// Confirms late local ingress failure invalidates completed inventory and cannot be erased by another Complete.
    ///
    /// # Errors
    /// Normal disconnect revokes a clean inventory or a late receive fault fails to revoke it permanently.
    fn terminal_context_can_reveal_a_failure_after_inventory_completed() -> Result<(), String> {
        let mut probe = inspecting()?;
        let revision = probe.state().request.revision;
        for stage in [
            InventoryStage::Services,
            InventoryStage::Characteristics,
            InventoryStage::Descriptors,
            InventoryStage::Reads,
        ] {
            probe.event(Event::Item {
                revision,
                item: InspectionItem::StageComplete(stage),
            });
        }
        probe.event(Event::Complete {
            revision,
            limited: false,
        });
        let normal = ConnectionFailureContext {
            local_error: None,
            disconnect_reason: Some(0x16),
        };
        probe.event(Event::FailureContext {
            revision,
            context: normal,
        });
        check!(probe.state().inspection.complete);
        check!(probe.state().failure.is_none());
        let late = ConnectionFailureContext {
            local_error: Some(FailureReason::Capacity),
            ..normal
        };
        probe.event(Event::FailureContext {
            revision,
            context: late,
        });
        check_eq!(probe.state().failure_context, late);
        check_eq!(
            probe.state().failure,
            Some(InspectionFailure::new(
                FailureStage::ConnectionEvents,
                FailureReason::Capacity
            ))
        );
        check!(!probe.state().inspection.complete);
        probe.event(Event::Complete {
            revision,
            limited: false,
        });
        check!(
            !probe.state().inspection.complete,
            "late completion cannot erase ingress failure"
        );
        Ok(())
    }

    #[test]
    /// Merges local/disconnect evidence independently and rejects both old/current inspection context after
    /// cancel/recovery.
    ///
    /// # Errors
    /// Separate context fields fail to merge or a scan inherits evidence after Back or Recover.
    fn delayed_terminal_code_merges_with_local_error_and_cannot_cross_cancel_or_recovery() -> Result<(), String> {
        for input in [Input::Back, Input::Recover] {
            let mut probe = inspecting()?;
            let revision = probe.state().request.revision;
            probe.event(Event::Failure {
                revision,
                failure: InspectionFailure::new(FailureStage::Services, FailureReason::Disconnected),
            });
            probe.event(Event::FailureContext {
                revision,
                context: ConnectionFailureContext {
                    local_error: Some(FailureReason::Codec),
                    disconnect_reason: None,
                },
            });
            probe.event(Event::FailureContext {
                revision,
                context: ConnectionFailureContext {
                    local_error: None,
                    disconnect_reason: Some(0x16),
                },
            });
            check_eq!(probe.state().failure_context.local_error, Some(FailureReason::Codec));
            check_eq!(probe.state().failure_context.disconnect_reason, Some(0x16));
            check_eq!(
                probe.input(input, 101).map(|request| request.action),
                Some(Action::Scan(true))
            );
            for late in [revision, probe.state().request.revision] {
                probe.event(Event::FailureContext {
                    revision: late,
                    context: ConnectionFailureContext {
                        local_error: Some(FailureReason::Capacity),
                        disconnect_reason: Some(8),
                    },
                });
            }
            check_eq!(probe.state().failure_context, ConnectionFailureContext::default());
        }
        Ok(())
    }

    #[test]
    /// Keeps the first inspection cause through cleanup/late events until an explicit newer Inspect request.
    ///
    /// # Errors
    /// Cleanup loses the first failure or a new request retains an older cause.
    fn first_failure_survives_cleanup_and_only_new_requests_clear_it() -> Result<(), String> {
        let mut probe = inspecting()?;
        let revision = probe.state().request.revision;
        let mut failure = InspectionFailure::new(FailureStage::Characteristics, FailureReason::Att(0x0E));
        failure.range = Some((1, 7));
        failure.last_accepted = Some((4, 5));
        failure.elapsed_ms = Some(321);
        probe.state_mut().page = 8;
        probe.event(Event::Failure { revision, failure });
        check_eq!(probe.state().page, 0, "failure evidence becomes visible immediately");
        for phase in [RadioPhase::Disconnecting, RadioPhase::Paused] {
            probe.event(Event::State {
                revision,
                phase,
                error: ProbeError::None,
            });
            check_eq!(probe.state().failure, Some(failure));
            check_eq!(probe.state().error, ProbeError::Discovery);
        }
        probe.event(Event::Failure {
            revision,
            failure: InspectionFailure::new(FailureStage::ClientTask, FailureReason::Disconnected),
        });
        check_eq!(probe.state().failure, Some(failure));
        probe.event(Event::Complete {
            revision,
            limited: false,
        });
        check!(!probe.state().inspection.complete);
        let next = probe.input(Input::Click, 101).checked()?;
        check!(next.revision > revision);
        check_eq!(probe.state().failure, None);
        check_eq!(probe.state().error, ProbeError::None);
        probe.event(Event::Failure { revision, failure });
        check_eq!(probe.state().failure, None);
        Ok(())
    }

    #[test]
    /// Verifies Back/Recover exclude old inspection failure and completion evidence from scanning state.
    ///
    /// # Errors
    /// Back or Recover fails to resume scanning or a delayed inspection event changes the scan.
    fn cancellation_recovery_and_scan_cannot_receive_old_failure_evidence() -> Result<(), String> {
        for input in [Input::Back, Input::Recover] {
            let mut probe = inspecting()?;
            let old = probe.state().request.revision;
            check_eq!(
                probe.input(input, 101).map(|request| request.action),
                Some(Action::Scan(true))
            );
            let failure = InspectionFailure::new(FailureStage::Mtu, FailureReason::Timeout);
            for revision in [old, probe.state().request.revision] {
                probe.event(Event::Failure { revision, failure });
                check_eq!(probe.state().failure, None);
            }
            probe.event(Event::Complete {
                revision: old,
                limited: false,
            });
            check!(!probe.state().inspection.complete);
        }
        Ok(())
    }

    #[test]
    /// Treats protected reads as retained evidence, while explicit failures preserve partial rows without completion.
    ///
    /// # Errors
    /// A protected read is lost, inventory rows disappear or a failed inspection appears complete.
    fn successful_and_protected_values_complete_but_failures_preserve_partial_rows() -> Result<(), String> {
        for success in [true, false] {
            let mut probe = inspecting()?;
            let revision = probe.state().request.revision;
            let service = Service {
                start: 1,
                end: 7,
                uuid: Uuid::from_wire(&[0x0A, 0x18]).checked()?,
            };
            probe.event(Event::Item {
                revision,
                item: InspectionItem::Service(service),
            });
            let row = characteristic_from_wire(1, 7, 1, 2, &[2, 3, 0, 0x29, 0x2A]).checked()?;
            probe.event(Event::Item {
                revision,
                item: InspectionItem::Characteristic(row),
            });
            probe.event(Event::Item {
                revision,
                item: InspectionItem::Value(InfoValue {
                    service_start: 1,
                    handle: 3,
                    failure: Some(FailureReason::Att(5)),
                    elapsed_ms: 1,
                    uuid: 0x2A29,
                    value: Payload::empty(),
                    result: ReadResult::Protected,
                }),
            });
            if !success {
                probe.event(Event::Failure {
                    revision,
                    failure: InspectionFailure::new(FailureStage::DeviceInfo, FailureReason::Timeout),
                });
            }
            for stage in [
                InventoryStage::Services,
                InventoryStage::Characteristics,
                InventoryStage::Descriptors,
                InventoryStage::Reads,
            ] {
                probe.event(Event::Item {
                    revision,
                    item: InspectionItem::StageComplete(stage),
                });
            }
            probe.event(Event::Complete {
                revision,
                limited: false,
            });
            check_eq!(probe.state().inspection.complete, success);
            check_eq!(probe.state().inspection.services.len(), 1);
            check_eq!(probe.state().inspection.characteristics.len(), 1);
            check_eq!(
                probe.state().inspection.values.first().checked()?.result,
                ReadResult::Protected
            );
        }
        Ok(())
    }

    #[test]
    /// Exhausts declaration lengths and invalid order/handle boundaries, retaining only valid 16/128-bit UUID layouts.
    ///
    /// # Errors
    /// Declaration length, handle order, UUID width or the last valid handle is misclassified.
    fn characteristic_wire_validation_handles_length_order_bounds_and_uuid_widths() -> Result<(), String> {
        for length in 0..=32 {
            let mut bytes = [0xFF; 32];
            bytes[0] = 0x20;
            bytes[1] = 3;
            bytes[2] = 0;
            let result = characteristic_from_wire(1, 7, 1, 2, bytes.get(..length).checked()?);
            check_eq!(result.is_ok(), matches!(length, 5 | 19));
            if let Ok(row) = result {
                check_eq!((row.declaration, row.handle, row.properties), (2, 3, 0x20));
                check_eq!(row.uuid.len, u8::try_from(length.checked_sub(3).checked()?).checked()?);
            }
        }
        for (start, end, previous, decl) in [(0, 7, 0, 2), (7, 1, 1, 2), (1, 7, 1, 1), (1, 7, 3, 3), (1, 7, 1, 7)] {
            check!(matches!(
                characteristic_from_wire(start, end, previous, decl, &[2, 3, 0, 0, 0]),
                Err(FailureReason::DeclarationOrder)
            ));
        }
        for value in [0, 1, 2, 8, u16::MAX] {
            let [lo, hi] = value.to_le_bytes();
            check!(matches!(
                characteristic_from_wire(1, 7, 1, 2, &[2, lo, hi, 0, 0]),
                Err(FailureReason::ValueHandle)
            ));
        }
        let last = characteristic_from_wire(1, u16::MAX, 2, 0xFFFE, &[2, 0xFF, 0xFF, 0, 0]).checked()?;
        check_eq!(last.handle, u16::MAX);
        Ok(())
    }

    #[test]
    /// Checks all raw error-code bytes retain their value and missing timing/ranges stay absent.
    ///
    /// # Errors
    /// Any raw error byte changes, missing measurements become present or the coarse error differs.
    fn failure_codes_and_missing_measurements_remain_exact() -> Result<(), String> {
        for code in u8::MIN..=u8::MAX {
            for reason in [
                FailureReason::Att(code),
                FailureReason::Hci(code),
                FailureReason::DisconnectCode(code),
            ] {
                let failure = InspectionFailure::new(FailureStage::ClientTask, reason);
                check_eq!(failure.reason.code(), Some(code));
                check_eq!(failure.elapsed_ms, None);
                check_eq!(failure.range, None);
                check_eq!(failure.last_accepted, None);
            }
        }
        check_eq!(
            InspectionFailure::new(FailureStage::Connect, FailureReason::Hci(8)).error(),
            ProbeError::Connect
        );
        check_eq!(
            InspectionFailure::new(FailureStage::Mtu, FailureReason::Timeout).error(),
            ProbeError::Timeout
        );
        Ok(())
    }

    #[test]
    /// Confirms global scan faults survive peer clearing/recovery without being relabeled to a newer request.
    ///
    /// # Errors
    /// Clearing peers or pausing changes the retained scan failure or its revision.
    fn global_scan_diagnostics_survive_pause_and_clear_and_keep_the_original_revision() -> Result<(), String> {
        let mut probe = inspecting()?;
        let failure = ScanFailure {
            kind: ScanErrorKind::InvalidSize,
            revision: 1,
            index: 2,
            total_reports: 3,
            report_bytes: 80,
            remaining_bytes: 12,
            declared_data_len: Some(31),
            at_ms: 90,
        };
        probe.state_mut().scan_diagnostics.record(failure);
        check_eq!(
            probe.input(Input::Back, 101).map(|request| request.action),
            Some(Action::Scan(true))
        );
        check_eq!(
            probe.input(Input::Recover, 102).map(|request| request.action),
            Some(Action::Scan(true))
        );
        check_eq!(probe.state().scan_diagnostics.last, Some(failure));
        check_eq!(probe.state().scan_diagnostics.total, 1);
        check!(probe.state().catalog.devices().is_empty());
        Ok(())
    }

    #[test]
    /// Opens non-radio fault details with no peer and proves details navigation cannot issue a connection.
    ///
    /// # Errors
    /// The encoder fault cannot be viewed without a peer or navigation requests a connection.
    fn non_scan_fault_details_are_reachable_without_a_peer_and_never_connect() -> Result<(), String> {
        let mut probe = Probe::new();
        probe.state_mut().fault_latch = FaultLatch::from_parts(Fault::Encoder.bit() | Fault::Usb.bit(), 6).checked()?;
        check_eq!(probe.state().fault_latch.first(), Some(Fault::Encoder), "schema code 6");
        let request = probe.input(Input::Details, 11).ok_or("X opens global fault evidence")?;
        check_eq!(request.action, Action::Scan(false));
        check_eq!(probe.state().screen, Screen::Details);
        probe.event(Event::State {
            revision: request.revision,
            phase: RadioPhase::Paused,
            error: ProbeError::None,
        });
        for input in [Input::Click, Input::Details] {
            check!(
                probe.input(input, 12).is_none(),
                "global evidence cannot initiate inspection"
            );
        }
        check_eq!(probe.input(Input::Back, 13).checked()?.action, Action::Scan(true));
        check_eq!(probe.state().screen, Screen::List);
        check!(probe.state().fault_latch.contains(Fault::Encoder));
        check!(probe.state().fault_latch.contains(Fault::Usb));
        Ok(())
    }

    #[test]
    /// Keeps parser failure evidence accessible without peers and ignores old reports while global details are paused.
    ///
    /// # Errors
    /// Parser failure details disappear, stale advertisements enter the list or navigation opens a connection.
    fn scan_failure_details_are_reachable_without_any_valid_peer() -> Result<(), String> {
        let mut probe = Probe::new();
        check!(probe.input(Input::Details, 10).is_none());
        probe.state_mut().scan_diagnostics.record(ScanFailure {
            kind: ScanErrorKind::InvalidSize,
            revision: 1,
            index: 0,
            total_reports: 1,
            report_bytes: 9,
            remaining_bytes: 9,
            declared_data_len: Some(0),
            at_ms: 10,
        });
        let request = probe.input(Input::Details, 11).ok_or("X opens global diagnostics")?;
        check_eq!(request.action, Action::Scan(false));
        check_eq!(probe.state().screen, Screen::Details);
        probe.event(Event::State {
            revision: request.revision,
            phase: RadioPhase::Paused,
            error: ProbeError::None,
        });
        for input in [Input::Click, Input::Details] {
            check!(probe.input(input, 12).is_none(), "cannot inspect without a peer");
        }
        probe.event(Event::Report {
            revision: 1,
            report: Advertisement::new(
                Peer {
                    address: [1; 6],
                    random: false,
                },
                ReportKind::Connectable,
                -20,
                &[],
                12,
            ),
        });
        check!(probe.state().catalog.devices().is_empty());
        check_eq!(probe.input(Input::Back, 13).checked()?.action, Action::Scan(true));
        check_eq!(probe.state().screen, Screen::List);
        check_eq!(probe.state().scan_diagnostics.total, 1);
        Ok(())
    }
}
