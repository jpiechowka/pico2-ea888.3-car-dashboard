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
//! Bounded discovery evidence, explicit inspection controls and stale-generation regressions.
#[cfg(test)]
#[path = "../../dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Bounded discovery evidence, explicit inspection controls and stale-generation regressions.
    use dashboard_core::discovery::*;

    use super::checks::{Checked as _, check, check_eq};

    /// Returns a synthetic random-address report whose final address byte is `id`,
    /// report type is `kind`, payload is `bytes` and receipt clock is `at_ms` milliseconds.
    ///
    /// Uses fixed -65 dBm RSSI; production payload admission supplies truncation evidence.
    fn report(
        id: u8,
        kind: ReportKind,
        bytes: &[u8],
        at_ms: u64,
    ) -> Advertisement {
        Advertisement::new(
            Peer {
                address: [0xC0, 0, 0, 0, 0, id],
                random: true,
            },
            kind,
            -65,
            bytes,
            at_ms,
        )
    }

    #[test]
    /// Rejects orphan scan responses and preserves distinct accepted advertisement/response payloads.
    ///
    /// # Errors
    /// An orphan response creates a device or packet bytes, name, timestamps or counts diverge.
    fn connectable_advertisement_and_response_keep_independent_payloads() -> Result<(), String> {
        let mut catalog = Catalog::new();
        catalog.observe(report(1, ReportKind::ScanResponse, &[4, 9, b'B', b'L', b'E'], 10));
        check!(
            catalog.devices().is_empty(),
            "a response alone cannot prove connectability"
        );
        catalog.observe(report(1, ReportKind::Connectable, &[2, 1, 6, 3, 3, 0x0A, 0x18], 11));
        catalog.observe(report(1, ReportKind::ScanResponse, &[4, 9, b'B', b'L', b'E'], 12));
        let device = catalog.devices().first().checked()?;
        check_eq!(device.name().as_str(), "BLE");
        check_eq!(device.advertisement.as_slice(), &[2, 1, 6, 3, 3, 0x0A, 0x18]);
        check_eq!(device.response.as_slice(), &[4, 9, b'B', b'L', b'E']);
        check_eq!(device.last_seen_ms, 12);
        check_eq!(device.reports, 2);
        Ok(())
    }

    #[test]
    /// Confirms a shortened response name cannot replace a retained complete advertisement name.
    ///
    /// # Errors
    /// The shortened scan-response name displaces the complete advertisement name.
    fn scan_response_does_not_erase_unnamed_or_complete_advertisement_name() -> Result<(), String> {
        let mut catalog = Catalog::new();
        catalog.observe(report(1, ReportKind::Connectable, &[5, 9, b'T', b'E', b'S', b'T'], 11));
        catalog.observe(report(1, ReportKind::ScanResponse, &[2, 8, b'T'], 12));
        check_eq!(catalog.devices().first().checked()?.name().as_str(), "TEST");
        Ok(())
    }

    #[test]
    /// Treats public/random address kind as identity and preserves discovery order despite stronger RSSI.
    ///
    /// # Errors
    /// Public and random addresses merge or signal strength changes peer order.
    fn address_kind_is_part_of_identity_and_order_does_not_follow_rssi() -> Result<(), String> {
        let mut catalog = Catalog::new();
        let mut packet = report(1, ReportKind::Connectable, &[], 0);
        catalog.observe(packet);
        packet.peer.random = false;
        catalog.observe(packet);
        packet.rssi = -20;
        catalog.observe(packet);
        check_eq!(catalog.devices().len(), 2);
        check!(catalog.devices().first().checked()?.peer.random);
        check_eq!(catalog.devices().get(1).checked()?.rssi, Some(-20));
        Ok(())
    }

    #[test]
    /// Checks 48-peer capacity preserves existing records, counts new-peer loss and still updates known peers.
    ///
    /// # Errors
    /// Capacity, rejected-report count, first peer or known-peer refresh differs.
    fn capacity_keeps_old_records_and_counts_rejected_reports() -> Result<(), String> {
        let mut catalog = Catalog::new();
        for id in 0..60 {
            catalog.observe(report(id, ReportKind::Connectable, &[], 100));
        }
        check_eq!(catalog.devices().len(), 48);
        check_eq!(catalog.overflow_reports(), 12);
        check_eq!(catalog.devices().first().checked()?.peer.address[5], 0);
        catalog.observe(report(0, ReportKind::Connectable, &[2, 1, 6], 200));
        check_eq!(catalog.devices().first().checked()?.last_seen_ms, 200);
        Ok(())
    }

    #[test]
    /// Checks malformed AD length termination, zero padding and exact valid field slicing.
    ///
    /// # Errors
    /// Malformed fields continue parsing, zero padding is consumed or a valid field changes.
    fn malformed_ad_lengths_terminate_without_reading_past_end() -> Result<(), String> {
        for bytes in [&[4, 9, b'A'][..], &[1][..], &[2, 1][..]] {
            let parsed = AdFields::new(bytes).collect::<Vec<_>>();
            check_eq!(parsed.len(), 1);
            check!(parsed.first().checked()?.is_err());
        }
        check_eq!(AdFields::new(&[0, 255, 255]).count(), 0, "zero terminates AD padding");
        let good = AdFields::new(&[2, 1, 6, 3, 3, 0x0A, 0x18]).collect::<Vec<_>>();
        check_eq!(good.get(1).checked()?.as_ref().checked()?.kind, 3);
        check_eq!(good.get(1).checked()?.as_ref().checked()?.data, &[0x0A, 0x18]);
        Ok(())
    }

    #[test]
    /// Rejects nonconnectable reports while permitting directed connectable evidence.
    ///
    /// # Errors
    /// An unrelated packet creates a peer or a directed advertisement fails to do so.
    fn nonconnectable_reports_never_create_a_connectable_record() -> Result<(), String> {
        let mut catalog = Catalog::new();
        catalog.observe(report(1, ReportKind::Other, &[], 0));
        check!(catalog.devices().is_empty());
        catalog.observe(report(1, ReportKind::Directed, &[], 1));
        check_eq!(catalog.devices().len(), 1);
        Ok(())
    }

    #[test]
    /// Retains payload truncation and unavailable RSSI while refusing a regressed report timestamp.
    ///
    /// # Errors
    /// Unknown RSSI, truncation or clock reversal is misreported.
    fn payload_truncation_rssi_unknown_and_time_reversal_are_explicit() -> Result<(), String> {
        let mut catalog = Catalog::new();
        let mut packet = report(1, ReportKind::Connectable, &[3; 40], 200);
        packet.rssi = 127;
        catalog.observe(packet);
        let device = catalog.devices().first().checked()?;
        check_eq!(device.rssi, None);
        check!(device.advertisement.truncated);
        check_eq!(device.age_ms(100), 0);
        catalog.observe(report(1, ReportKind::Connectable, &[], 100));
        check_eq!(catalog.devices().first().checked()?.last_seen_ms, 200);
        Ok(())
    }

    #[test]
    /// Sanitizes control/non-ASCII name bytes and verifies displayed address order.
    ///
    /// # Errors
    /// A name contains unsanitized bytes or the peer address order changes.
    fn untrusted_names_are_printable_and_bounded() -> Result<(), String> {
        let mut catalog = Catalog::new();
        catalog.observe(report(1, ReportKind::Connectable, &[6, 9, b'A', 10, 0xFF, 0, b'Z'], 0));
        check_eq!(catalog.devices().first().checked()?.name().as_str(), "A???Z");
        check_eq!(
            report(1, ReportKind::Connectable, &[], 0).peer.to_string().as_str(),
            "C0:00:00:00:00:01"
        );
        Ok(())
    }

    #[test]
    /// Freezes the selected peer on Inspect and proves Back invalidates late radio results.
    ///
    /// # Errors
    /// Inspect targets another peer, Back fails to resume or an old fault changes the list.
    fn click_freezes_selected_peer_and_back_invalidates_late_results() -> Result<(), String> {
        let mut probe = Probe::new();
        probe.event(Event::Report {
            revision: 1,
            report: report(1, ReportKind::Connectable, &[], 100),
        });
        probe.event(Event::Report {
            revision: 1,
            report: report(2, ReportKind::Connectable, &[], 100),
        });
        check!(probe.input(Input::Rotate(1), 100).is_none());
        let request = probe.input(Input::Click, 101).ok_or("click inspects")?;
        check_eq!(
            request.action,
            Action::Inspect(report(2, ReportKind::Connectable, &[], 0).peer)
        );
        check_eq!(probe.state().screen, Screen::Details);
        let back = probe.input(Input::Back, 102).ok_or("back resumes scan")?;
        check!(back.revision > request.revision);
        probe.event(Event::State {
            revision: request.revision,
            phase: RadioPhase::Fault,
            error: ProbeError::Timeout,
        });
        check!(
            probe.state().phase != RadioPhase::Fault,
            "late fault changed the current phase"
        );
        check_eq!(probe.state().screen, Screen::List);
        Ok(())
    }

    #[test]
    /// Ensures empty/stale selections cannot initiate inspection and expose `InvalidPeer` for stale data.
    ///
    /// # Errors
    /// An empty or expired peer initiates a connection or stale selection lacks its error.
    fn stale_peer_and_empty_list_do_not_initiate_connection() -> Result<(), String> {
        let mut probe = Probe::new();
        check!(probe.input(Input::Click, 100).is_none());
        probe
            .state_mut()
            .catalog
            .observe(report(1, ReportKind::Connectable, &[], 1));
        check!(probe.input(Input::Click, 60_000).is_none());
        check_eq!(probe.state().error, ProbeError::InvalidPeer);
        Ok(())
    }

    #[test]
    /// Requires a pause acknowledgment before Details can inspect, requires all inventory stages for completion,
    /// and clears prior GATT evidence when opening a fresh advertisement view.
    ///
    /// # Errors
    /// Pause, inventory completion or reopening admits stale evidence or an unexpected connection.
    fn x_opens_a_fresh_advertisement_view_and_only_a_second_press_requests_gatt() -> Result<(), String> {
        let mut probe = Probe::new();
        probe
            .state_mut()
            .catalog
            .observe(report(1, ReportKind::Connectable, &[2, 1, 6], 10));
        let peer = probe.selected_device().checked()?.peer;
        let paused = probe.input(Input::Details, 10).checked()?;
        check_eq!(paused.action, Action::Scan(false));
        // Repeated input before the stop acknowledgment cannot start a connection.
        check!(probe.input(Input::Details, 11).is_none());
        check!(probe.input(Input::Click, 11).is_none());
        probe.event(Event::State {
            revision: paused.revision,
            phase: RadioPhase::Paused,
            error: ProbeError::None,
        });
        let inspection = probe.input(Input::Details, 12).checked()?;
        check_eq!(inspection.action, Action::Inspect(peer));
        probe.event(Event::Item {
            revision: inspection.revision,
            item: InspectionItem::Service(Service {
                start: 1,
                end: 10,
                uuid: Uuid::from_wire(&[0x0A, 0x18]).checked()?,
            }),
        });
        probe.event(Event::Complete {
            revision: inspection.revision,
            limited: false,
        });
        check_eq!(probe.state().inspection.services.len(), 1);
        check!(
            !probe.state().inspection.complete,
            "stage acknowledgments are still missing"
        );
        for stage in [
            InventoryStage::Services,
            InventoryStage::Characteristics,
            InventoryStage::Descriptors,
            InventoryStage::Reads,
        ] {
            probe.event(Event::Item {
                revision: inspection.revision,
                item: InspectionItem::StageComplete(stage),
            });
        }
        probe.event(Event::Complete {
            revision: inspection.revision,
            limited: false,
        });
        check!(probe.state().inspection.complete);
        check_eq!(
            probe.input(Input::Back, 13).map(|request| request.action),
            Some(Action::Scan(true))
        );
        let fresh_view = probe.input(Input::Details, 14).checked()?;
        check_eq!(fresh_view.action, Action::Scan(false));
        check_eq!(probe.selected_device().checked()?.peer, peer);
        check_eq!(probe.selected_device().checked()?.advertisement.as_slice(), &[2, 1, 6]);
        check!(probe.state().inspection.services.is_empty());
        check!(!probe.state().inspection.complete);
        probe.event(Event::Complete {
            revision: inspection.revision,
            limited: false,
        });
        check!(
            !probe.state().inspection.complete,
            "old completion cannot repopulate a fresh view"
        );
        Ok(())
    }

    #[test]
    /// Saturates extreme encoder movement to valid selection while pause retains evidence and recovery clears peers.
    ///
    /// # Errors
    /// Rotation escapes the catalogue, pause loses peers or recovery retains them.
    fn huge_encoder_steps_are_bounded_and_pause_does_not_clear_evidence() -> Result<(), String> {
        let mut probe = Probe::new();
        for id in 0..5 {
            probe
                .state_mut()
                .catalog
                .observe(report(id, ReportKind::Connectable, &[], 0));
        }
        check!(probe.input(Input::Rotate(i32::MAX), 1).is_none());
        check_eq!(probe.state().selected, 4);
        check!(probe.input(Input::Rotate(i32::MIN), 1).is_none());
        check_eq!(probe.state().selected, 0);
        check_eq!(probe.input(Input::Back, 1).checked()?.action, Action::Scan(false));
        check_eq!(probe.state().catalog.devices().len(), 5);
        check_eq!(probe.input(Input::Recover, 2).checked()?.action, Action::Scan(true));
        check!(probe.state().catalog.devices().is_empty());
        Ok(())
    }

    #[test]
    /// Rejects vendor/wrong-service/unreadable values from the standard device-information read allowlist.
    ///
    /// # Errors
    /// The standard read policy admits the wrong service, UUID or properties.
    fn vendor_or_wrong_service_values_are_not_allowlisted() -> Result<(), String> {
        let dis = Uuid::from_wire(&[0x0A, 0x18]).checked()?;
        let fw = Uuid::from_wire(&[0x26, 0x2A]).checked()?;
        check!(may_read(dis, fw, 2));
        check!(!may_read(dis, fw, 8));
        check!(!may_read(Uuid::from_wire(&[0xF0, 0xFF]).checked()?, fw, 2));
        check!(!may_read(dis, Uuid::from_wire(&[0xF1, 0xFF]).checked()?, 2));
        Ok(())
    }

    #[test]
    /// Recognizes exact Bluetooth base UUID aliases without accepting near-match vendor UUIDs or nonzero upper 32 bits.
    ///
    /// # Errors
    /// A Bluetooth alias is lost or a modified base or wider number is accepted.
    fn bluetooth_base_uuid_aliases_preserve_read_allowlist_without_matching_vendor_uuids() -> Result<(), String> {
        // 0000180a-0000-1000-8000-00805f9b34fb in ATT little-endian order.
        let mut base = [
            0xFB, 0x34, 0x9B, 0x5F, 0x80, 0, 0, 0x80, 0, 0x10, 0, 0, 0x0A, 0x18, 0, 0,
        ];
        let dis = Uuid::from_wire(&base).checked()?;
        check_eq!(dis.short(), Some(0x180A));
        check!(may_read(dis, Uuid::from_wire(&[0x26, 0x2A, 0, 0]).checked()?, 2));
        base[0] ^= 1;
        check_eq!(Uuid::from_wire(&base).checked()?.short(), None);
        check_eq!(Uuid::from_wire(&[0x26, 0x2A, 1, 0]).checked()?.short(), None);
        Ok(())
    }

    #[test]
    /// Records invalid handle ordering and omitted services explicitly rather than implying complete inventory.
    ///
    /// # Errors
    /// Malformed handles or six excess services are missing from the inventory counters.
    fn invalid_gatt_ranges_and_capacity_cannot_appear_complete() -> Result<(), String> {
        let mut inspection = Inspection::new();
        let uuid = Uuid::from_wire(&[0x0A, 0x18]).checked()?;
        inspection.accept(InspectionItem::Service(Service {
            start: 0,
            end: 10,
            uuid,
        }));
        check_eq!(inspection.malformed, 1);
        for index in 0..30 {
            inspection.accept(InspectionItem::Service(Service {
                start: 1 + index * 10,
                end: 10 + index * 10,
                uuid,
            }));
        }
        check_eq!(inspection.services.len(), 24);
        check_eq!(inspection.omitted, 6);
        inspection.accept(InspectionItem::Characteristic(Characteristic {
            service_start: 1,
            declaration: 4,
            handle: 3,
            properties: 2,
            uuid,
        }));
        check_eq!(inspection.malformed, 2);
        Ok(())
    }

    #[test]
    /// Runs deterministic malformed advertisement streams through field parsing/name selection with bounded
    /// work/output.
    ///
    /// # Errors
    /// An input prefix is unavailable, parsing exceeds its length or a device name is not printable.
    fn deterministic_advertisement_fuzz_is_bounded() -> Result<(), String> {
        let mut seed = 12345_u32;
        for len in 0..=64 {
            for _ in 0_u32..100 {
                let mut bytes = [0_u8; 64];
                for byte in &mut bytes {
                    seed ^= seed << 13_u32;
                    seed ^= seed >> 17_u32;
                    seed ^= seed << 5_u32;
                    *byte = seed.to_le_bytes()[0];
                }
                check!(AdFields::new(bytes.get(..len).checked()?).count() <= len);
                let mut catalog = Catalog::new();
                catalog.observe(report(1, ReportKind::Connectable, bytes.get(..len).checked()?, 1));
                check!(
                    catalog
                        .devices()
                        .first()
                        .checked()?
                        .name()
                        .bytes()
                        .all(|byte| (32..=126).contains(&byte))
                );
            }
        }
        Ok(())
    }

    #[test]
    /// Proves cancelled inspection values, completions and reports cannot reappear after recovery advances generation.
    ///
    /// # Errors
    /// Recovery fails to resume scanning or a cancelled value, completion or peer is published.
    fn cancelled_inspection_cannot_publish_values_or_completion_after_recovery() -> Result<(), String> {
        let mut probe = Probe::new();
        probe
            .state_mut()
            .catalog
            .observe(report(1, ReportKind::Connectable, &[], 10));
        let revision = probe.input(Input::Click, 10).checked()?.revision;
        check_eq!(
            probe.input(Input::Recover, 11).map(|request| request.action),
            Some(Action::Scan(true))
        );
        for event in [
            Event::Item {
                revision,
                item: InspectionItem::Value(InfoValue {
                    service_start: 1,
                    handle: 3,
                    failure: None,
                    elapsed_ms: 1,
                    uuid: 0x2A29,
                    value: Payload::new(b"old"),
                    result: ReadResult::Ok,
                }),
            },
            Event::Complete {
                revision,
                limited: false,
            },
            Event::Report {
                revision,
                report: report(2, ReportKind::Connectable, &[], 12),
            },
        ] {
            probe.event(event);
        }
        check!(probe.state().inspection.values.is_empty());
        check!(!probe.state().inspection.complete);
        check!(probe.state().catalog.devices().is_empty());
        Ok(())
    }

    #[test]
    /// Preserves partial inventory after timeout and records a later capacity-limited completion without claiming
    /// success.
    ///
    /// # Errors
    /// Timeout or capacity loss erases retained rows or permits a complete inventory.
    fn interrupted_and_capacity_limited_results_remain_partial() -> Result<(), String> {
        let mut probe = Probe::new();
        probe
            .state_mut()
            .catalog
            .observe(report(1, ReportKind::Connectable, &[], 0));
        let revision = probe.input(Input::Click, 0).checked()?.revision;
        probe.event(Event::Item {
            revision,
            item: InspectionItem::Service(Service {
                start: 1,
                end: 10,
                uuid: Uuid::from_wire(&[0x0A, 0x18]).checked()?,
            }),
        });
        probe.event(Event::State {
            revision,
            phase: RadioPhase::Paused,
            error: ProbeError::Timeout,
        });
        check_eq!(probe.state().inspection.services.len(), 1);
        check!(!probe.state().inspection.complete);
        probe.event(Event::Complete {
            revision,
            limited: true,
        });
        check!(!probe.state().inspection.complete);
        check_eq!(probe.state().inspection.omitted, 1);
        Ok(())
    }

    #[test]
    /// Rejects queued advertisements across photo pause and repeated scan-generation toggles.
    ///
    /// # Errors
    /// A paused or superseded scan accepts a queued advertisement.
    fn photo_pause_and_repeated_toggles_reject_queued_advertisements() -> Result<(), String> {
        let mut probe = Probe::new();
        probe
            .state_mut()
            .catalog
            .observe(report(1, ReportKind::Connectable, &[2, 1, 6], 10));
        let paused = probe.input(Input::Details, 10).checked()?;
        check_eq!(paused.action, Action::Scan(false));
        probe.event(Event::Report {
            revision: 1,
            report: report(1, ReportKind::Connectable, &[], 11),
        });
        check_eq!(probe.selected_device().checked()?.last_seen_ms, 10);
        let resumed = probe.input(Input::Back, 12).checked()?;
        let paused_again = probe.input(Input::Back, 13).checked()?;
        check_eq!(paused_again.action, Action::Scan(false));
        probe.event(Event::Report {
            revision: resumed.revision,
            report: report(2, ReportKind::Connectable, &[], 14),
        });
        check_eq!(probe.state().catalog.devices().len(), 1);
        Ok(())
    }

    #[test]
    /// Confirms exhausted request generation becomes a terminal fault instead of wrapping into an old identity.
    ///
    /// # Errors
    /// An exhausted request revision wraps, issues work or omits the terminal fault.
    fn request_exhaustion_never_reuses_old_generation() -> Result<(), String> {
        let mut probe = Probe::new();
        probe.state_mut().request.revision = u32::MAX;
        check!(probe.input(Input::Recover, 0).is_none());
        check_eq!(probe.state().request.revision, u32::MAX);
        check_eq!(probe.state().phase, RadioPhase::Fault);
        Ok(())
    }

    #[test]
    /// Exercises 20,000 deterministic input/event interleavings, asserting bounded selection/page/capacity and frozen
    /// peer identity.
    ///
    /// # Errors
    /// An input issues the wrong request, changes the selected peer or exceeds catalogue or page bounds.
    fn deterministic_control_and_report_interleavings_keep_bounded_identity() -> Result<(), String> {
        let mut seed = 81231_u32;
        let mut probe = Probe::new();
        for now in 0..20_000_u64 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            match seed & 7 {
                0 => {
                    check!(probe.input(Input::Rotate(seed.cast_signed()), now).is_none());
                }
                1 => {
                    check!(matches!(
                        probe.input(Input::Back, now),
                        Some(Request {
                            action: Action::Scan(_),
                            revision: _,
                        })
                    ));
                }
                2 => {
                    if let Some(request) = probe.input(Input::Details, now) {
                        check!(matches!(request.action, Action::Inspect(_) | Action::Scan(false)));
                        check_eq!(request, probe.state().request);
                    }
                }
                3 => {
                    check_eq!(
                        probe.input(Input::Recover, now).map(|request| request.action),
                        Some(Action::Scan(true))
                    );
                }
                4 => {
                    let selected = probe.selected_device().map(|device| device.peer);
                    if let Some(Request {
                        action: Action::Inspect(peer),
                        revision: _,
                    }) = probe.input(Input::Click, now)
                    {
                        check_eq!(Some(peer), selected);
                        check_eq!(probe.state().screen, Screen::Details);
                    }
                }
                5 => {
                    probe.event(Event::State {
                        revision: probe.state().request.revision,
                        phase: RadioPhase::Paused,
                        error: ProbeError::None,
                    });
                }
                _ => {
                    probe.event(Event::Report {
                        revision: probe.state().request.revision.saturating_sub(u32::from(seed & 16 != 0)),
                        report: report(seed.to_le_bytes()[0], ReportKind::Connectable, &[2, 1, 6], now),
                    });
                }
            }
            check!(probe.state().catalog.devices().len() <= 48);
            check!(
                probe.state().catalog.devices().is_empty()
                    || probe.state().selected < probe.state().catalog.devices().len()
            );
            check!(probe.state().page <= 4095);
        }
        Ok(())
    }

    #[test]
    /// Models absent-encoder retry progress and idle display separately from radio stalls, including sticky liveness
    /// failure.
    ///
    /// # Errors
    /// Useful progress is rejected, a stall is missed or a late radio update clears the reset decision.
    fn useful_progress_monitors_cover_absent_encoder_idle_display_and_stalled_radio() -> Result<(), String> {
        use dashboard_core::ble::runtime::Liveness;
        use dashboard_core::health::{Progress, ProgressMonitor};
        let mut current = Progress {
            acquisition: 0,
            rendering: 0,
            input: 0,
            completed: 0,
            submitted: 0,
            display_pending: true,
        };
        let mut owner = ProgressMonitor::new(0, current);
        let mut radio = Liveness::new(0);
        for now in (100_u64..=2000).step_by(100) {
            current.rendering += 1;
            current.input += 1;
            // An absent encoder still completes one error/retry every 200 ms.
            current.acquisition += u32::from(now.is_multiple_of(200));
            if now == 200 {
                current.display_pending = false;
                current.completed += 1;
            }
            check!(owner.observe(now, current).is_ok());
            check!(radio.observe(u32::try_from(now).checked()?, now, false));
        }
        // A new transfer after idle gets its own deadline. Completed buffers alone
        // cannot mask a radio owner that has stopped reaching real bus boundaries.
        current.display_pending = true;
        for now in (2100..=2500).step_by(100) {
            current.rendering += 1;
            current.input += 1;
            current.acquisition += 1;
            if now == 2300 {
                current.display_pending = false;
                current.completed += 1;
            }
            check!(owner.observe(now, current).is_ok());
            check_eq!(radio.observe(2000, now, false), now < 2500);
        }
        check!(
            !radio.observe(2001, 2501, false),
            "a late recovery must not cancel reset"
        );
        Ok(())
    }
}
