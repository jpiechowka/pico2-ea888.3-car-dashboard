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
//! Derived export hints must retain uncertainty and the original record identity.
#[cfg(test)]
#[path = "probe_capture/archive_hex.rs"]
pub mod archive_hex;
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Verify disabled connection candidates, duplicate endpoint evidence and independent termination assessment.
    use dashboard_core::discovery::capture::{BuildIdentity, BuildProfile, encode};
    use dashboard_core::discovery::*;
    use dashboard_host_validation::probe_captures::decode_json;
    use serde_json::{Value, json};

    use super::archive_hex::decode_fixture;
    use super::checks::{Checked as _, check, check_eq};

    /// Returns short `short` UUID from its little-endian wire encoding.
    ///
    /// # Errors
    /// Reports failure to parse a two-byte UUID.
    fn uuid(short: u16) -> Result<Uuid, String> { Uuid::from_wire(&short.to_le_bytes()).checked() }
    /// Returns a probe with `peer` advertised and explicit Inspect requested at 2 ms.
    ///
    /// # Errors
    /// Reports a missing or misdirected inspection.
    fn probe(peer: Peer) -> Result<Probe, String> {
        let mut scanner = Probe::new();
        scanner
            .state_mut()
            .catalog
            .observe(Advertisement::new(peer, ReportKind::Connectable, -44, &[], 1));
        check_eq!(
            scanner.input(Input::Click, 2).map(|request| request.action),
            Some(Action::Inspect(peer))
        );
        Ok(scanner)
    }
    /// Returns the common explicitly selected public-address peer fixture.
    ///
    /// # Errors
    /// Reports an unexpected selection or inspection request.
    fn base() -> Result<Probe, String> {
        probe(Peer {
            address: [1, 2, 3, 4, 5, 6],
            random: false,
        })
    }
    /// Returns the exact encoded capture of `scanner` at 100 ms with unavailable source identity and synthetic clocks.
    ///
    /// # Errors
    /// Reports failure to admit or encode the fixture within 8192 bytes.
    fn bytes(scanner: &Probe) -> Result<Vec<u8>, String> {
        let mut bytes = vec![0; 8192];
        let length = encode(
            scanner,
            BuildIdentity {
                source_digest: [0; 32],
                source_identity_available: false,
                cpu_hz: 150_000_000,
                spi_hz: 75_000_000,
                profile: BuildProfile::Stock,
            },
            100,
            &mut bytes,
        )
        .checked()?;
        bytes.truncate(length);
        Ok(bytes)
    }
    /// Returns the JSON evidence projection of encoded `scanner`.
    ///
    /// # Errors
    /// Reports fixture encoding, decoding or export failure.
    fn export(scanner: &Probe) -> Result<Value, String> { decode_json(&bytes(scanner)?) }
    /// Offers inclusive service range `start`..=`end` with UUID `id` to `scanner`'s inspection. The model owns
    /// admission.
    fn service(
        scanner: &mut Probe,
        start: u16,
        end: u16,
        id: Uuid,
    ) {
        scanner
            .state_mut()
            .inspection
            .accept(InspectionItem::Service(Service { start, end, uuid: id }));
    }
    /// Offers `scanner` a characteristic for service `start`, declaration `declaration`, raw `props` and UUID `id`.
    /// The value occupies the next handle. The model owns admission.
    ///
    /// # Errors
    /// Returns an error for overflow when no following handle exists.
    fn characteristic(
        scanner: &mut Probe,
        start: u16,
        declaration: u16,
        props: u8,
        id: Uuid,
    ) -> Result<(), String> {
        scanner
            .state_mut()
            .inspection
            .accept(InspectionItem::Characteristic(Characteristic {
                service_start: start,
                declaration,
                handle: declaration.checked_add(1).checked()?,
                properties: props,
                uuid: id,
            }));
        Ok(())
    }
    /// Offers `scanner` a CCCD at `handle`, attached to `characteristic_handle` in service `start`.
    ///
    /// # Errors
    /// Returns an error if the two-byte CCCD UUID cannot be parsed.
    fn descriptor(
        scanner: &mut Probe,
        start: u16,
        characteristic_handle: u16,
        handle: u16,
    ) -> Result<(), String> {
        scanner
            .state_mut()
            .inspection
            .accept(InspectionItem::Descriptor(Descriptor {
                service_start: start,
                characteristic_handle,
                handle,
                uuid: uuid(0x2902)?,
            }));
        Ok(())
    }

    /// UUID canonicalization equates Bluetooth-base aliases while retaining original wire width and bytes.
    ///
    /// # Errors
    /// Returns an error for changed UUID width, wire order or normalized alias handling.
    #[test]
    fn uuid_normalization_preserves_original_width_bytes_and_base_aliases() -> Result<(), String> {
        let mut scanner = base()?;
        for (index, wire) in [
            vec![0xF1, 0xFF],
            vec![0xF1, 0xFF, 0, 0],
            vec![
                0xFB, 0x34, 0x9B, 0x5F, 0x80, 0, 0, 0x80, 0, 0x10, 0, 0, 0xF1, 0xFF, 0, 0,
            ],
            vec![0x78, 0x56, 0x34, 0x12],
            (0_u8..16).collect(),
        ]
        .iter()
        .enumerate()
        {
            service(
                &mut scanner,
                u16::try_from(index)
                    .checked()?
                    .checked_mul(10)
                    .checked()?
                    .checked_add(1)
                    .checked()?,
                u16::try_from(index)
                    .checked()?
                    .checked_mul(10)
                    .checked()?
                    .checked_add(9)
                    .checked()?,
                Uuid::from_wire(wire).checked()?,
            );
        }
        let projection = export(&scanner)?;
        for index in 0_usize..3 {
            check_eq!(
                *projection
                    .get("records")
                    .checked()?
                    .get(index)
                    .checked()?
                    .pointer("/uuid/canonical")
                    .checked()?,
                "0000fff1-0000-1000-8000-00805f9b34fb"
            );
        }
        check_eq!(*projection.pointer("/records/0/uuid/wire_hex").checked()?, "f1ff");
        check_eq!(*projection.pointer("/records/1/uuid/width_bytes").checked()?, 4_u64);
        check_eq!(*projection.pointer("/records/2/uuid/width_bytes").checked()?, 16_u64);
        check_eq!(
            *projection.pointer("/records/3/uuid/canonical").checked()?,
            "12345678-0000-1000-8000-00805f9b34fb"
        );
        check_eq!(
            *projection.pointer("/records/4/uuid/canonical").checked()?,
            "0f0e0d0c-0b0a-0908-0706-050403020100"
        );
        Ok(())
    }

    /// All characteristic property bits remain distinct and never enable a connection profile automatically.
    ///
    /// # Errors
    /// Returns an error for incorrect property flags or an enabled connection recipe.
    #[test]
    fn properties_keep_write_request_command_notify_and_indicate_distinct() -> Result<(), String> {
        let mut scanner = base()?;
        service(&mut scanner, 1, 40, uuid(0xFFF0)?);
        for (index, props) in [0, 1, 2, 4, 8, 16, 32, 64, 128, 255].into_iter().enumerate() {
            characteristic(
                &mut scanner,
                1,
                u16::try_from(index)
                    .checked()?
                    .checked_mul(3)
                    .checked()?
                    .checked_add(2)
                    .checked()?,
                props,
                uuid(0xFFF1)?,
            )?;
        }
        let projection = export(&scanner)?;
        let names = [
            "broadcast",
            "read",
            "write_without_response",
            "write_request",
            "notify",
            "indicate",
            "authenticated_signed_writes",
            "extended_properties",
        ];
        for (index, bits) in [0_u8, 1, 2, 4, 8, 16, 32, 64, 128, 255].into_iter().enumerate() {
            for (bit, name) in names.iter().enumerate() {
                check_eq!(
                    *projection
                        .get("records")
                        .checked()?
                        .get(index.checked_add(1).checked()?)
                        .checked()?
                        .get("property_flags")
                        .checked()?
                        .get(*name)
                        .checked()?,
                    bits & (1 << bit) != 0
                );
            }
        }
        check_eq!(*projection.pointer("/connection_handoff/enabled").checked()?, false);
        check!(projection.pointer("/connection_handoff/profile").checked()?.is_null());
        Ok(())
    }

    /// Duplicate service/characteristic aliases retain separate record indices and cannot yield a silently selected
    /// endpoint.
    ///
    /// # Errors
    /// Returns an error for collapsed records, mislabeled ambiguity or a lost descriptor association.
    #[test]
    fn duplicate_services_and_characteristics_are_never_silently_selected() -> Result<(), String> {
        let mut scanner = base()?;
        service(&mut scanner, 1, 9, uuid(0xFFF0)?);
        service(&mut scanner, 20, 29, Uuid::from_wire(&[0xF0, 0xFF, 0, 0]).checked()?);
        characteristic(&mut scanner, 1, 2, 0x10, uuid(0xFFF1)?)?;
        characteristic(&mut scanner, 1, 5, 0x10, uuid(0xFFF1)?)?;
        characteristic(&mut scanner, 20, 21, 0x10, uuid(0xFFF2)?)?;
        descriptor(&mut scanner, 1, 3, 4)?;
        descriptor(&mut scanner, 1, 6, 7)?;
        let projection = export(&scanner)?;
        let endpoints = projection
            .pointer("/connection_handoff/endpoints")
            .checked()?
            .as_array()
            .checked()?;
        check_eq!(endpoints.len(), 3);
        check!(
            endpoints
                .iter()
                .all(|endpoint| endpoint.get("uuid_pair_unique_in_capture").and_then(Value::as_bool) == Some(false))
        );
        check_eq!(
            *endpoints
                .first()
                .checked()?
                .pointer("/characteristic_record_index")
                .checked()?,
            2_u64
        );
        check_eq!(
            *endpoints
                .get(1)
                .checked()?
                .pointer("/characteristic_record_index")
                .checked()?,
            3_u64
        );
        check_eq!(
            *endpoints.get(2).checked()?.pointer("/service_record_index").checked()?,
            1_u64
        );
        check_eq!(
            *endpoints.first().checked()?.pointer("/cccd_record_indices").checked()?,
            json!([5_u64])
        );
        check_eq!(
            *endpoints.get(1).checked()?.pointer("/cccd_record_indices").checked()?,
            json!([6_u64])
        );
        check_eq!(
            *endpoints.get(2).checked()?.pointer("/cccd_record_indices").checked()?,
            json!([])
        );
        Ok(())
    }

    /// Observed/missing/multiple CCCDs describe evidence only, with saved-handle reuse disabled.
    ///
    /// # Errors
    /// Returns an error for an incorrect subscription claim or authorization to reuse saved handles.
    #[test]
    fn cccd_evidence_does_not_assume_a_writable_or_subscribed_endpoint() -> Result<(), String> {
        let mut scanner = base()?;
        service(&mut scanner, 1, 19, uuid(0xFFF0)?);
        characteristic(&mut scanner, 1, 2, 0x10, uuid(0xFFF1)?)?;
        characteristic(&mut scanner, 1, 8, 0x20, uuid(0xFFF2)?)?;
        characteristic(&mut scanner, 1, 12, 2, uuid(0xFFF3)?)?;
        descriptor(&mut scanner, 1, 3, 4)?;
        descriptor(&mut scanner, 1, 3, 5)?;
        let projection = export(&scanner)?;
        let candidates = projection
            .pointer("/connection_handoff/endpoints")
            .checked()?
            .as_array()
            .checked()?;
        check_eq!(
            *candidates
                .first()
                .checked()?
                .pointer("/cccd_record_indices")
                .checked()?,
            json!([4_u64, 5_u64])
        );
        check_eq!(
            *candidates
                .first()
                .checked()?
                .pointer("/subscription_evidence")
                .checked()?,
            "multiple_cccd_observed"
        );
        check_eq!(
            *candidates
                .get(1)
                .checked()?
                .pointer("/subscription_evidence")
                .checked()?,
            "cccd_not_observed"
        );
        check_eq!(
            *candidates
                .get(2)
                .checked()?
                .pointer("/subscription_evidence")
                .checked()?,
            "not_advertised"
        );
        check_eq!(
            *projection
                .pointer("/connection_handoff/saved_handles_reusable")
                .checked()?,
            false
        );
        Ok(())
    }

    /// Shared address admission allows valid public/static candidates while private/reserved addresses remain blocked
    /// and disabled.
    ///
    /// # Errors
    /// Returns an error for incorrect address qualification or unexpected enablement.
    #[test]
    fn address_candidates_use_shared_admission_and_do_not_make_private_peers_stable() -> Result<(), String> {
        for (address, random, kind) in [
            ([1, 2, 3, 4, 5, 6], false, Some("Public")),
            ([0xC1, 2, 3, 4, 5, 6], true, Some("RandomStatic")),
            ([0x41, 2, 3, 4, 5, 6], true, None),
            ([1, 2, 3, 4, 5, 6], true, None),
            ([0x81, 2, 3, 4, 5, 6], true, None),
            ([0; 6], false, None),
            ([0xFF; 6], false, None),
            ([0xFF; 6], true, None),
            ([0xC0, 0, 0, 0, 0, 0], true, None),
        ] {
            let projection = export(&probe(Peer { address, random })?)?;
            let handoff = projection.pointer("/connection_handoff").checked()?;
            if let Some(expected_kind) = kind {
                check_eq!(*handoff.pointer("/address_candidate/kind").checked()?, expected_kind);
                check_eq!(
                    *handoff.pointer("/address_candidate/address").checked()?,
                    json!(address)
                );
                check!(handoff.pointer("/address_blocker").checked()?.is_null());
            } else {
                check!(handoff.pointer("/address_candidate").checked()?.is_null());
                check!(handoff.pointer("/address_blocker").checked()?.is_string());
            }
            check_eq!(*handoff.pointer("/enabled").checked()?, false);
        }
        Ok(())
    }

    /// Useful endpoint rows cannot hide incomplete, omitted or malformed inventory; even complete evidence has no
    /// inferred profile.
    ///
    /// # Errors
    /// Returns an error for false completion, lost useful endpoint metadata or an invented profile.
    #[test]
    fn partial_omitted_or_malformed_inventory_is_explicit_even_with_useful_rows() -> Result<(), String> {
        let mut scanner = base()?;
        service(&mut scanner, 1, 5, uuid(0xFFF0)?);
        characteristic(&mut scanner, 1, 2, 0x10, uuid(0xFFF1)?)?;
        descriptor(&mut scanner, 1, 3, 4)?;
        check_eq!(
            *export(&scanner)?
                .pointer("/connection_handoff/inventory_complete")
                .checked()?,
            false
        );
        scanner.state_mut().inspection.stages = [true; 4];
        scanner.state_mut().inspection.complete = true;
        scanner.state_mut().inspection.ended_at_ms = Some(50);
        scanner.state_mut().inspection.cleanup_complete = true;
        let projection = export(&scanner)?;
        check_eq!(
            *projection.pointer("/connection_handoff/inventory_complete").checked()?,
            true
        );
        check_eq!(
            *projection
                .pointer("/connection_handoff/endpoints/0/uuid_pair_unique_in_capture")
                .checked()?,
            true
        );
        check_eq!(
            *projection
                .pointer("/connection_handoff/endpoints/0/subscription_evidence")
                .checked()?,
            "cccd_observed"
        );
        check!(projection.pointer("/connection_handoff/profile").checked()?.is_null());
        scanner.state_mut().inspection.complete = false;
        scanner.state_mut().inspection.omitted = 1;
        check_eq!(
            *export(&scanner)?
                .pointer("/connection_handoff/inventory_complete")
                .checked()?,
            false
        );
        scanner.state_mut().inspection.omitted = 0;
        scanner.state_mut().inspection.malformed = 1;
        check_eq!(
            *export(&scanner)?
                .pointer("/connection_handoff/inventory_complete")
                .checked()?,
            false
        );
        Ok(())
    }

    /// Hash candidates require successful untruncated 16-byte evidence and still do not authorize saved-handle reuse.
    ///
    /// # Errors
    /// Returns an error for false hash eligibility, lost truncation evidence or enabled handle reuse.
    #[test]
    fn database_hash_candidates_exclude_failed_truncated_or_invalid_length_reads() -> Result<(), String> {
        for (result, failure, len, truncated, expected) in [
            (ReadResult::Ok, None, 16, false, json!([2_u64])),
            (ReadResult::Ok, None, 15, false, json!([])),
            (ReadResult::Ok, None, 16, true, json!([])),
            (ReadResult::Protected, Some(FailureReason::Att(5)), 0, false, json!([])),
        ] {
            let mut scanner = base()?;
            service(&mut scanner, 1, 5, uuid(0x1801)?);
            characteristic(&mut scanner, 1, 2, 2, uuid(0x2B2A)?)?;
            let mut value = Payload::new([0x77; 16].get(..len).checked()?);
            value.truncated = truncated;
            scanner.state_mut().inspection.accept(InspectionItem::Value(InfoValue {
                service_start: 1,
                handle: 3,
                uuid: 0x2B2A,
                value,
                result,
                failure,
                elapsed_ms: 5,
            }));
            let projection = export(&scanner)?;
            check_eq!(
                *projection
                    .pointer("/connection_handoff/database_hash_read_record_indices")
                    .checked()?,
                expected
            );
            check_eq!(*projection.pointer("/records/2/truncated").checked()?, truncated);
            check_eq!(
                *projection
                    .pointer("/connection_handoff/saved_handles_reusable")
                    .checked()?,
                false
            );
        }
        Ok(())
    }

    /// Frozen schema 2 bytes retain their independent SHA256 and deterministic projection with unavailable newer
    /// hardware metadata.
    ///
    /// # Errors
    /// Returns an error for digest drift, invented hardware metadata or admission of a truncated archive.
    #[test]
    fn legacy_payload_gets_deterministic_projection_and_unknown_hardware_fields() -> Result<(), String> {
        let fixture = include_str!("fixtures/ble-capture-v2-failure.hex");
        let legacy_bytes = decode_fixture(fixture)?;
        let projection = decode_json(&legacy_bytes).checked()?;
        check_eq!(*projection.pointer("/schema").checked()?, 2_u64);
        check_eq!(*projection.pointer("/export_schema").checked()?, 1_u64);
        check_eq!(
            *projection.pointer("/binary/byte_length").checked()?,
            legacy_bytes.len()
        );
        // Independently computed from the frozen fixture with Python hashlib.
        check_eq!(
            *projection.pointer("/binary/sha256").checked()?,
            "2ca1b68c602c8683b38107bfd7e58a026e1eb04b12244ff04b705d608b8d96ba"
        );
        check!(projection.pointer("/led_latch").checked()?.is_null());
        check!(projection.pointer("/build/radio_gspi_hz").checked()?.is_null());
        check_eq!(*projection.pointer("/connection_handoff/version").checked()?, 1_u64);
        check_eq!(
            *projection.pointer("/connection_handoff/status").checked()?,
            "evidence_only"
        );
        check_eq!(projection, decode_json(&legacy_bytes).checked()?);
        check!(decode_json(legacy_bytes.split_last().checked()?.1).is_err());
        Ok(())
    }

    /// Same-service UUID aliases remain ambiguous even when characteristic write properties differ.
    ///
    /// # Errors
    /// Returns an error for a merged record or an endpoint incorrectly presented as unique.
    #[test]
    fn repeated_characteristic_aliases_in_a_single_service_remain_ambiguous() -> Result<(), String> {
        let mut scanner = base()?;
        service(&mut scanner, 1, 10, uuid(0xFFF0)?);
        characteristic(&mut scanner, 1, 2, 8, uuid(0xFFF1)?)?;
        characteristic(&mut scanner, 1, 5, 4, Uuid::from_wire(&[0xF1, 0xFF, 0, 0]).checked()?)?;
        let projection = export(&scanner)?;
        let candidates = projection
            .pointer("/connection_handoff/endpoints")
            .checked()?
            .as_array()
            .checked()?;
        check_eq!(candidates.len(), 2);
        check!(
            candidates
                .iter()
                .all(|endpoint| endpoint.get("uuid_pair_unique_in_capture").and_then(Value::as_bool) == Some(false))
        );
        Ok(())
    }

    /// Advertisement-only evidence creates neither endpoints, completed inventory, termination proof nor an enabled
    /// recipe.
    ///
    /// # Errors
    /// Returns an error for invented inventory, endpoints, profile or teardown evidence.
    #[test]
    fn advertisement_only_handoff_cannot_become_a_completed_connection_recipe() -> Result<(), String> {
        let mut scanner = Probe::new();
        scanner.state_mut().catalog.observe(Advertisement::new(
            Peer {
                address: [1; 6],
                random: false,
            },
            ReportKind::Connectable,
            -44,
            &[],
            1,
        ));
        let projection = export(&scanner)?;
        check_eq!(*projection.pointer("/gatt_requested").checked()?, false);
        check_eq!(
            *projection.pointer("/connection_handoff/inventory_complete").checked()?,
            false
        );
        check_eq!(
            *projection.pointer("/connection_handoff/endpoints").checked()?,
            json!([])
        );
        check_eq!(*projection.pointer("/connection_handoff/enabled").checked()?, false);
        check!(projection.pointer("/connection_handoff/profile").checked()?.is_null());
        check_eq!(
            *projection
                .pointer("/inspection/termination_assessment/status")
                .checked()?,
            "not_observed"
        );
        Ok(())
    }

    /// An old complete flag remains raw evidence while derived abnormal termination is reported without modifying
    /// encoded bytes.
    ///
    /// # Errors
    /// Returns an error for raw evidence mutation or an incorrect termination assessment.
    #[test]
    fn old_complete_flag_does_not_suppress_derived_abnormal_termination_assessment() -> Result<(), String> {
        let mut scanner = base()?;
        service(&mut scanner, 1, 5, uuid(0x1800)?);
        characteristic(&mut scanner, 1, 2, 2, uuid(0x2A00)?)?;
        scanner.state_mut().inspection.link = Some(LinkInfo {
            connected_at_ms: 3,
            connect_elapsed_ms: 1,
            interval_us: 30_000,
            latency: 0,
            supervision_timeout_us: 4_000_000,
            att_mtu: Some(23),
        });
        scanner.state_mut().inspection.stages = [true; 4];
        scanner.state_mut().inspection.complete = true;
        scanner.state_mut().inspection.ended_at_ms = Some(50);
        scanner.state_mut().inspection.cleanup_complete = true;
        scanner.state_mut().inspection.disconnect_reason = Some(0x22);
        let original = bytes(&scanner)?;
        let projection = decode_json(&original).checked()?;
        check_eq!(
            *projection.pointer("/inspection/complete").checked()?,
            true,
            "retain the old firmware's raw claim"
        );
        check_eq!(*projection.pointer("/inspection/disconnect_reason").checked()?, 34_u64);
        check!(projection.pointer("/inspection/failure").checked()?.is_null());
        check_eq!(
            *projection.pointer("/led_latch/mask").checked()?,
            0_u64,
            "do not invent historical latch events"
        );
        check_eq!(
            *projection.pointer("/connection_handoff/inventory_complete").checked()?,
            true
        );
        check_eq!(
            *projection
                .pointer("/inspection/termination_assessment/status")
                .checked()?,
            "abnormal_reason"
        );
        check_eq!(
            *projection
                .pointer("/inspection/termination_assessment/reason_hex")
                .checked()?,
            "0x22"
        );
        check_eq!(
            *projection
                .pointer("/inspection/termination_assessment/reason_label")
                .checked()?,
            "LL response timeout"
        );
        check_eq!(
            *projection
                .pointer("/inspection/termination_assessment/acceptable_for_clean_probe")
                .checked()?,
            false
        );
        check_eq!(
            *projection
                .pointer("/inspection/termination_assessment/version")
                .checked()?,
            1_u64
        );
        check_eq!(original, bytes(&scanner)?);
        Ok(())
    }

    /// Derived teardown assessment distinguishes reason absence/conflict, local ingress faults and unconfirmed cleanup
    /// from normal end.
    ///
    /// # Errors
    /// Returns an error for incorrect termination priority, inventory qualification or an enabled recipe.
    #[test]
    fn termination_assessment_distinguishes_normal_missing_ingress_unconfirmed_and_conflicting_evidence()
    -> Result<(), String> {
        for (reason, cleanup, local_error, context_reason, expected, acceptable) in [
            (Some(0x16), true, None, Some(0x16), "normal_reason", true),
            (Some(0x13), true, None, None, "normal_reason", true),
            (None, true, None, None, "reason_unavailable", false),
            (Some(0), true, None, None, "abnormal_reason", false),
            (Some(0xFF), true, None, None, "abnormal_reason", false),
            (
                Some(0x16),
                true,
                Some(FailureReason::Codec),
                Some(0x16),
                "local_ingress_error",
                false,
            ),
            (Some(0x16), false, None, Some(0x16), "cleanup_unconfirmed", false),
            (Some(0x16), true, None, Some(0x22), "conflicting_reason", false),
        ] {
            let mut scanner = base()?;
            scanner.state_mut().inspection.link = Some(LinkInfo {
                connected_at_ms: 3,
                connect_elapsed_ms: 1,
                interval_us: 30_000,
                latency: 0,
                supervision_timeout_us: 4_000_000,
                att_mtu: Some(23),
            });
            scanner.state_mut().inspection.ended_at_ms = Some(50);
            scanner.state_mut().inspection.cleanup_complete = cleanup;
            scanner.state_mut().inspection.disconnect_reason = reason;
            scanner.state_mut().failure_context = ConnectionFailureContext {
                local_error,
                disconnect_reason: context_reason,
            };
            let projection = export(&scanner)?;
            let assessment = projection.pointer("/inspection/termination_assessment").checked()?;
            check_eq!(*assessment.pointer("/status").checked()?, expected);
            check_eq!(
                *assessment.pointer("/acceptable_for_clean_probe").checked()?,
                acceptable
            );
            check_eq!(
                *projection.pointer("/connection_handoff/inventory_complete").checked()?,
                false,
                "even normal teardown is not completed inventory"
            );
            check_eq!(*projection.pointer("/connection_handoff/enabled").checked()?, false);
        }
        let mut scanner = base()?;
        scanner.state_mut().inspection.ended_at_ms = Some(50);
        scanner.state_mut().inspection.cleanup_complete = true;
        scanner.state_mut().failure = Some(InspectionFailure::new(FailureStage::Connect, FailureReason::Timeout));
        scanner.state_mut().error = ProbeError::Timeout;
        check_eq!(
            *export(&scanner)?
                .pointer("/inspection/termination_assessment/status")
                .checked()?,
            "not_observed"
        );
        Ok(())
    }
}
