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
//! Raw engine collection capture/export regressions using synthetic peers and no hardware.
#[cfg(test)]
#[path = "probe_capture/archive_crc.rs"]
pub mod archive_crc;
#[cfg(test)]
#[path = "probe_capture/archive_hex.rs"]
pub mod archive_hex;
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Validate synthetic collection admission and export across capture versions.
    use core::ptr::from_ref;

    use dashboard_core::ble::canyonero::CleanupOutcome;
    use dashboard_core::ble::canyonero::collection::{Command, Error, EvidenceKind, ReadStatus, SendState, Submission};
    use dashboard_core::ble::canyonero::reads::ReadId;
    use dashboard_core::discovery::capture::{self, BuildIdentity, BuildProfile};
    use dashboard_core::discovery::collection::Update;
    use dashboard_core::discovery::*;
    use dashboard_host_validation::probe_captures::decode_json;

    use super::archive_crc::fix_crc;
    use super::archive_hex::decode_fixture;
    use super::checks::{Checked as _, check, check_eq};

    /// Returns synthetic selected-peer inspection with an explicit collection and interrupted setup.
    ///
    /// # Errors
    /// The synthetic peer could not be selected for inspection.
    fn fixture() -> Result<Probe, String> {
        let mut probe = Probe::new();
        probe.state_mut().catalog.observe(Advertisement::new(
            Peer {
                address: [0xC0, 1, 2, 3, 4, 5],
                random: true,
            },
            ReportKind::Connectable,
            -42,
            &[],
            1,
        ));
        check!(matches!(
            probe.input(Input::Click, 2).map(|request| request.action),
            Some(Action::Inspect(_))
        ));
        probe.state_mut().request.action = Action::Collect(probe.selected_device().checked()?.peer);
        probe.state_mut().identity_mode = true;
        probe.state_mut().collection_enabled = true;
        probe.state_mut().phase = RadioPhase::Discovering;
        probe
            .state_mut()
            .inspection
            .accept(InspectionItem::Collection(Update::Start { at_ms: 3 }));
        probe
            .state_mut()
            .inspection
            .accept(InspectionItem::Collection(Update::Voltage {
                millivolts: 0,
                at_ms: 4,
            }));
        probe
            .state_mut()
            .inspection
            .accept(InspectionItem::Collection(Update::End {
                at_ms: 5,
                completed: false,
                fault: Some(Error::Cancelled),
                cleanup: CleanupOutcome::Clean,
                last_submission: None,
            }));
        Ok(probe)
    }
    /// Returns deterministic synthetic source/clock identity, not physical build qualification.
    const fn build() -> BuildIdentity {
        BuildIdentity {
            source_digest: [1; 32],
            cpu_hz: 150_000_000,
            spi_hz: 37_500_000,
            profile: BuildProfile::Stock,
            source_identity_available: true,
        }
    }

    /// Returns success if clearing preserves resident storage addresses, removes prior rows and terminal
    /// evidence, and keeps duplicate or premature updates invalid.
    ///
    /// # Errors
    /// A reset changed storage identity, leaked evidence or admitted an out-of-order start.
    #[test]
    fn resident_collection_clear_restart_and_duplicate_ordering() -> Result<(), String> {
        let mut probe = ready()?;
        row(
            &mut probe,
            ReadId::ActiveSession,
            7,
            &[0x62, 0xF1, 0x86, 1],
            ReadStatus::Positive,
        )?;
        update(
            &mut probe,
            Update::TerminalHeader {
                kind: EvidenceKind::Envelope,
                length: 3,
            },
        )?;
        update(
            &mut probe,
            Update::TerminalChunk {
                offset: 0,
                bytes: Payload::new(&[0x1F, 0xB2, 0]),
            },
        )?;
        let resident = from_ref(probe.state().inspection.collection.as_ref().checked()?);
        check!(!probe.state_mut().inspection.collection.start(90));
        check_eq!(
            probe
                .state()
                .inspection
                .collection
                .as_ref()
                .checked()?
                .summary()
                .started_at_ms,
            3
        );
        probe
            .state_mut()
            .inspection
            .accept(InspectionItem::Collection(Update::Start { at_ms: 90 }));
        check_eq!(probe.state().inspection.malformed, 1);
        check_eq!(
            probe.state().inspection.collection.as_ref().checked()?.terminal(),
            &[0x1F, 0xB2, 0]
        );

        clear_twice(&mut probe)?;
        probe
            .state_mut()
            .inspection
            .accept(InspectionItem::Collection(Update::Voltage {
                millivolts: 12300,
                at_ms: 100,
            }));
        probe
            .state_mut()
            .inspection
            .accept(InspectionItem::Collection(Update::Start { at_ms: 100 }));
        check_eq!(probe.state().inspection.malformed, 2);
        check!(probe.state().inspection.collection.is_none());
        probe.state_mut().inspection.started_at_ms = Some(100);
        probe
            .state_mut()
            .inspection
            .accept(InspectionItem::Collection(Update::Start { at_ms: 99 }));
        check_eq!(probe.state().inspection.malformed, 3);
        check!(probe.state().inspection.collection.is_none());
        probe
            .state_mut()
            .inspection
            .accept(InspectionItem::Collection(Update::Start { at_ms: 100 }));
        let fresh = probe.state().inspection.collection.as_ref().checked()?;
        check_eq!(from_ref(fresh), resident);
        check_eq!(fresh.summary().started_at_ms, 100);
        check_eq!(fresh.summary().updated_at_ms, 100);
        check!(fresh.summary().adapter_mv.is_none() && fresh.summary().handle.is_none());
        check!(fresh.summary().terminal_kind.is_none() && fresh.terminal().is_empty());
        check!(!fresh.summary().configured && !fresh.summary().completed && !fresh.successful());
        for id in ReadId::ALL {
            let empty = fresh.row(id);
            check!(empty.raw().is_empty() && empty.status().is_none());
            check!(empty.attempted_at_ms().is_none() && empty.submitted_at_ms().is_none());
            check!(empty.completed_at_ms().is_none());
            check_eq!((empty.pending(), empty.declared_len()), (0, 0));
        }
        Ok(())
    }
    /// Returns success if interrupted collection retains a measured zero supply and explicit incompleteness
    /// in a v6 capture.
    ///
    /// # Errors
    /// Schema, recorded zero supply or exported incompleteness disagreed with the interrupted fixture.
    #[test]
    fn interrupted_collection_is_v6_and_retains_its_adapter_voltage() -> Result<(), String> {
        let probe = fixture()?;
        let mut bytes = [0; 8192];
        let len = capture::encode(&probe, build(), 10, &mut bytes).checked()?;
        let decoded = capture::decode(bytes.get(..len).checked()?).checked()?;
        check_eq!(decoded.metadata().schema_version, 6);
        check_eq!(decoded.counts(), [0; 4]);
        let summary = decoded.metadata().collection.checked()?;
        check_eq!(summary.adapter_mv, Some(0));
        check_eq!(summary.fault, Some(Error::Cancelled));
        check_eq!(decoded.metadata().collection_row_count, 28);
        check_eq!(decoded.records().count(), 28);
        check_eq!(capture::encoded_size(&probe, build(), 10).checked()?, len);
        let json = decode_json(bytes.get(..len).checked()?).checked()?;
        check_eq!(json.pointer("/collection/adapter_supply/millivolts").checked()?, &0_u16);
        check_eq!(json.pointer("/tool_mode").checked()?, "ngm-collector");
        check_eq!(
            json.pointer("/policy").checked()?,
            "explicit-fixed-engine-single-DID-raw-collection-v1"
        );
        check_eq!(
            json.pointer("/collection/rows").checked()?.as_array().checked()?.len(),
            28
        );
        check!(json.pointer("/records").checked()?.as_array().checked()?.is_empty());
        check_eq!(json.pointer("/collection/rows/0/response_complete").checked()?, &false);
        Ok(())
    }

    /// Returns success if synthetic `probe` accepts `update` in order without losing evidence.
    ///
    /// # Errors
    /// The selected collection is absent or the published event was rejected.
    fn update(
        probe: &mut Probe,
        update: Update,
    ) -> Result<(), String> {
        check!(
            probe
                .state_mut()
                .inspection
                .collection
                .as_mut()
                .checked()?
                .apply(update)
        );
        Ok(())
    }

    /// Returns an authorized synthetic collection after adapter setup, without actual I/O.
    ///
    /// # Errors
    /// Reports an invalid selection, refused start or rejected setup update.
    fn ready() -> Result<Probe, String> {
        let mut probe = fixture()?;
        probe.state_mut().inspection.collection.clear();
        check!(probe.state_mut().inspection.collection.start(3));
        update(
            &mut probe,
            Update::Voltage {
                millivolts: 12000,
                at_ms: 4,
            },
        )?;
        update(&mut probe, Update::Opened { handle: 2, at_ms: 5 })?;
        update(&mut probe, Update::Configured { at_ms: 6 })?;
        Ok(probe)
    }

    /// Returns success once `probe` accepts the attempt, submission and `status` header for `id` at
    /// consecutive milliseconds starting at `at`, plus every chunk of `raw`.
    ///
    /// # Errors
    /// Reports a rejected row transition, clock overflow or unrepresentable payload.
    fn row(
        probe: &mut Probe,
        id: ReadId,
        at: u64,
        raw: &[u8],
        status: ReadStatus,
    ) -> Result<(), String> {
        update(probe, Update::Attempt { id, at_ms: at })?;
        update(
            probe,
            Update::Submitted {
                id,
                at_ms: at.checked_add(1).checked()?,
            },
        )?;
        update(
            probe,
            Update::RowHeader {
                id,
                at_ms: at.checked_add(2).checked()?,
                status,
                length: u8::try_from(raw.len()).checked()?,
                pending: 3,
            },
        )?;
        for (index, chunk) in raw.chunks(64).enumerate() {
            update(
                probe,
                Update::Chunk {
                    id,
                    offset: u8::try_from(index.checked_mul(64).checked()?).checked()?,
                    bytes: Payload::new(chunk),
                },
            )?;
        }
        Ok(())
    }

    /// Returns an admitted synthetic capture 200 ms.
    /// `probe` supplies frozen evidence; serializer sizing must equal the returned owned byte length.
    ///
    /// # Errors
    /// Encoding failed or its length disagreed with the size preflight.
    fn encoded(probe: &Probe) -> Result<Vec<u8>, String> {
        let mut bytes = vec![0; 8192];
        let len = capture::encode(probe, build(), 200, &mut bytes).checked()?;
        check_eq!(capture::encoded_size(probe, build(), 200).checked()?, len);
        bytes.truncate(len);
        Ok(bytes)
    }

    /// Returns success if all 28 rows and the maximum terminal envelope fit while unknown or mismatched
    /// widths remain raw.
    ///
    /// # Errors
    /// A row, terminal prefix, width classification or short-buffer check failed.
    #[test]
    fn full_manifest_preserves_maximum_raw_and_never_qualifies_unknown_widths() -> Result<(), String> {
        let mut probe = ready()?;
        for id in ReadId::ALL {
            let mut raw = vec![0xFF; 67];
            raw.get_mut(..3)
                .checked()?
                .copy_from_slice(&[0x62, id.did().to_be_bytes()[0], id.did().to_be_bytes()[1]]);
            if id == ReadId::ActiveSession {
                raw.truncate(4);
                *raw.get_mut(3).checked()? = 1;
            }
            row(
                &mut probe,
                id,
                7_u64.strict_add(u64::try_from(id.index()).checked()?.strict_mul(3)),
                &raw,
                ReadStatus::Positive,
            )?;
        }
        update(
            &mut probe,
            Update::TerminalHeader {
                kind: EvidenceKind::Envelope,
                length: 245,
            },
        )?;
        for (index, bytes) in [0xAA; 245].chunks(64).enumerate() {
            update(
                &mut probe,
                Update::TerminalChunk {
                    offset: u16::try_from(index.checked_mul(64).checked()?).checked()?,
                    bytes: Payload::new(bytes),
                },
            )?;
        }
        update(
            &mut probe,
            Update::End {
                at_ms: 100,
                completed: true,
                fault: None,
                cleanup: CleanupOutcome::Clean,
                last_submission: None,
            },
        )?;
        let bytes = encoded(&probe)?;
        check!(bytes.len() < 8192);
        let view = capture::decode(&bytes).checked()?;
        check_eq!(view.records().count(), 29);
        check!(view.metadata().collection.checked()?.completed);
        check!(probe.state().inspection.collection.as_ref().checked()?.successful());
        let json = decode_json(&bytes).checked()?;
        for value in json.pointer("/collection/rows").checked()?.as_array().checked()? {
            check_eq!(value.pointer("/response_complete").checked()?, &true);
            check!(value.pointer("/candidate").checked()?.is_null());
            check_eq!(value.pointer("/live_measurement").checked()?, &false);
        }
        check_eq!(
            json.pointer("/collection/terminal_prefix/retained_prefix_bytes")
                .checked()?,
            &245_u16
        );
        let mut short = vec![0; bytes.len() - 1];
        check!(capture::encode(&probe, build(), 200, &mut short).is_err());
        let evidence = probe.state_mut().inspection.collection.as_mut().checked()?;
        evidence.summary_mut().cleanup = CleanupOutcome::Failed;
        check!(!evidence.successful());
        evidence.summary_mut().cleanup = CleanupOutcome::Clean;
        evidence.summary_mut().fault = Some(Error::Timeout);
        check!(!evidence.successful());
        Ok(())
    }

    /// Returns success if a negative reply retains its raw bytes without granting live green status.
    ///
    /// # Errors
    /// A negative response lost its raw bytes or granted collection success.
    #[test]
    fn negative_response_does_not_make_a_completed_collection_successful() -> Result<(), String> {
        let mut probe = ready()?;
        for id in ReadId::ALL {
            if id == ReadId::ActiveSession {
                row(&mut probe, id, 7, &[0x62, 0xF1, 0x86, 1], ReadStatus::Positive)?;
            } else {
                row(
                    &mut probe,
                    id,
                    7_u64.strict_add(u64::try_from(id.index()).checked()?.strict_mul(3)),
                    &[0x7F, 0x22, 0x31],
                    ReadStatus::Negative(0x31),
                )?;
            }
        }
        update(
            &mut probe,
            Update::End {
                at_ms: 100,
                completed: true,
                fault: None,
                cleanup: CleanupOutcome::Clean,
                last_submission: None,
            },
        )?;
        check!(!probe.state().inspection.collection.as_ref().checked()?.successful());
        let bytes = encoded(&probe)?;
        let json = decode_json(&bytes).checked()?;
        check_eq!(json.pointer("/collection/rows/1/response_complete").checked()?, &true);
        check_eq!(json.pointer("/collection/rows/1/raw_hex").checked()?, "7f2231");
        check!(json.pointer("/collection/rows/1/candidate").checked()?.is_null());
        Ok(())
    }

    /// Returns success if a nondefault session stops later reads and close acknowledgment remains distinct
    /// from complete terminal publication.
    ///
    /// # Errors
    /// A later attempt or oversized terminal prefix was accepted after session rejection.
    #[test]
    fn nondefault_session_and_terminal_bounds_reject_advancement() -> Result<(), String> {
        let mut probe = ready()?;
        row(
            &mut probe,
            ReadId::ActiveSession,
            7,
            &[0x62, 0xF1, 0x86, 3],
            ReadStatus::SessionNotDefault,
        )?;
        let evidence = probe.state_mut().inspection.collection.as_mut().checked()?;
        check!(!evidence.apply(Update::Attempt {
            id: ReadId::OdxIdentifier,
            at_ms: 10
        }));
        check!(!evidence.apply(Update::TerminalHeader {
            kind: EvidenceKind::DiagnosticPayload,
            length: 68
        }));
        check!(!evidence.apply(Update::TerminalHeader {
            kind: EvidenceKind::Envelope,
            length: 246
        }));
        check!(evidence.apply(Update::TerminalHeader {
            kind: EvidenceKind::Envelope,
            length: 2
        }));
        check!(!evidence.apply(Update::TerminalChunk {
            offset: 1,
            bytes: Payload::new(&[1])
        }));
        check!(evidence.apply(Update::TerminalChunk {
            offset: 0,
            bytes: Payload::new(&[1])
        }));
        check!(!evidence.apply(Update::TerminalChunk {
            offset: 1,
            bytes: Payload::new(&[2, 3])
        }));
        check!(evidence.apply(Update::End {
            at_ms: 10,
            completed: true,
            fault: Some(Error::Diagnostic),
            cleanup: CleanupOutcome::Clean,
            last_submission: None
        }));
        check!(!evidence.successful());
        check_eq!(evidence.terminal(), &[1]);
        let bytes = encoded(&probe)?;
        check!(
            capture::decode(&bytes)
                .checked()?
                .metadata()
                .collection
                .checked()?
                .completed
        );
        check_eq!(
            capture::decode(&bytes)
                .checked()?
                .metadata()
                .collection
                .checked()?
                .fault,
            Some(Error::Diagnostic)
        );
        Ok(())
    }

    /// Returns success if cancellation preserves incomplete row data and terminal prefixes without marking
    /// either complete.
    ///
    /// # Errors
    /// The row or terminal prefix was lost or incorrectly marked complete.
    #[test]
    fn partial_row_and_terminal_prefix_survive_cancellation_without_false_completion() -> Result<(), String> {
        let mut probe = ready()?;
        let id = ReadId::ActiveSession;
        update(&mut probe, Update::Attempt { id, at_ms: 7 })?;
        update(&mut probe, Update::Submitted { id, at_ms: 8 })?;
        update(
            &mut probe,
            Update::RowHeader {
                id,
                at_ms: 9,
                status: ReadStatus::Positive,
                length: 4,
                pending: 0,
            },
        )?;
        update(
            &mut probe,
            Update::Chunk {
                id,
                offset: 0,
                bytes: Payload::new(&[0x62, 0xF1]),
            },
        )?;
        update(
            &mut probe,
            Update::TerminalHeader {
                kind: EvidenceKind::Envelope,
                length: 100,
            },
        )?;
        update(
            &mut probe,
            Update::TerminalChunk {
                offset: 0,
                bytes: Payload::new(&[1, 2, 3]),
            },
        )?;
        update(
            &mut probe,
            Update::End {
                at_ms: 10,
                completed: false,
                fault: Some(Error::Cancelled),
                cleanup: CleanupOutcome::TimedOut,
                last_submission: None,
            },
        )?;
        let bytes = encoded(&probe)?;
        let json = decode_json(&bytes).checked()?;
        check_eq!(json.pointer("/collection/rows/0/raw_hex").checked()?, "62f1");
        check_eq!(json.pointer("/collection/rows/0/response_complete").checked()?, &false);
        check!(json.pointer("/collection/rows/0/candidate").checked()?.is_null());
        check_eq!(
            json.pointer("/collection/terminal_prefix/prefix_complete").checked()?,
            &false
        );
        check_eq!(json.pointer("/collection/terminal_prefix/raw_hex").checked()?, "010203");
        Ok(())
    }

    /// Returns success if cancellation after submission begins preserves unknown effects without claiming
    /// success or a known unsent command.
    ///
    /// # Errors
    /// A truncated archive decoded or the exported submission acquired a false completion.
    #[test]
    fn attempted_write_and_latest_submission_remain_unknown_after_cleanup() -> Result<(), String> {
        let mut probe = ready()?;
        let id = ReadId::ActiveSession;
        update(&mut probe, Update::Attempt { id, at_ms: 7 })?;
        update(
            &mut probe,
            Update::End {
                at_ms: 10,
                completed: false,
                fault: Some(Error::Cancelled),
                cleanup: CleanupOutcome::Clean,
                last_submission: Some(Submission {
                    command: Command::Read(id),
                    state: SendState::InFlightUnknown,
                    attempted_at_ms: Some(7),
                    completed_at_ms: None,
                }),
            },
        )?;
        let bytes = encoded(&probe)?;
        for end in 0..bytes.len() {
            check!(capture::decode(bytes.get(..end).checked()?).is_err());
        }
        let json = decode_json(&bytes).checked()?;
        check_eq!(json.pointer("/collection/rows/0/submission_unknown").checked()?, &true);
        check!(
            json.pointer("/collection/rows/0/locally_submitted_at_boot_ms")
                .checked()?
                .is_null()
        );
        check_eq!(
            json.pointer("/collection/last_submission/state").checked()?,
            "InFlightUnknown"
        );
        check!(
            json.pointer("/collection/last_submission/completed_at_boot_ms")
                .checked()?
                .is_null()
        );
        Ok(())
    }

    /// Returns success if one decoder clears all partial or invalid collection fields before decoding a
    /// legacy capture.
    ///
    /// # Errors
    /// The decoder admitted malformed evidence or retained it on the next legacy decode.
    #[test]
    fn reused_decoder_drops_partial_collection_before_legacy_capture() -> Result<(), String> {
        let mut probe = ready()?;
        for id in ReadId::ALL {
            row(
                &mut probe,
                id,
                7_u64.strict_add(u64::try_from(id.index()).checked()?.strict_mul(3)),
                &[0x62, id.did().to_be_bytes()[0], id.did().to_be_bytes()[1], 1],
                ReadStatus::Positive,
            )?;
        }
        update(
            &mut probe,
            Update::End {
                at_ms: 100,
                completed: true,
                fault: None,
                cleanup: CleanupOutcome::Clean,
                last_submission: None,
            },
        )?;
        let original = encoded(&probe)?;
        probe.state_mut().inspection.collection.clear();
        let legacy = encoded(&probe)?;
        let summary = 24 + usize::from(u16::from_le_bytes(legacy.get(14..16).checked()?.try_into().checked()?));
        check_eq!(
            original.get(summary..summary.strict_add(6)).checked()?,
            &[1, 0xE0, 7, 0xE8, 7, 28]
        );

        let mut invalid_count = original.clone();
        *invalid_count.get_mut(summary.strict_add(5)).checked()? = 27;
        fix_crc(&mut invalid_count)?;
        let mut invalid_field = original.clone();
        // Prefix6 + two times16 + end9 + voltage3 + handle2 precede configured.
        check_eq!(*invalid_field.get_mut(summary.strict_add(36)).checked()?, 1);
        *invalid_field.get_mut(summary.strict_add(36)).checked()? = 2;
        fix_crc(&mut invalid_field)?;
        let mut partial = original.get(..summary.strict_add(14)).checked()?.to_vec();
        let total = u16::try_from(partial.len()).checked()?;
        partial.get_mut(10..12).checked()?.copy_from_slice(&total.to_le_bytes());
        partial
            .get_mut(14..16)
            .checked()?
            .copy_from_slice(&total.checked_sub(24).checked()?.to_le_bytes());
        fix_crc(&mut partial)?;

        let mut decoder = capture::Decoder::new();
        for (bad, expected) in [
            (&invalid_count, capture::CaptureError::InvalidData),
            (&invalid_field, capture::CaptureError::InvalidData),
            (&partial, capture::CaptureError::Truncated),
        ] {
            let valid = decoder.decode(&original).checked()?;
            check!(valid.metadata().collection.checked()?.completed);
            check_eq!(valid.metadata().collection_row_count, 28);
            check_eq!(
                valid
                    .records()
                    .filter(|record| matches!(record, capture::Record::Collection(_)))
                    .count(),
                28
            );
            check_eq!(decoder.decode(bad).err(), Some(expected));
            let restored = decoder.decode(&legacy).checked()?;
            check_eq!(restored.metadata().schema_version, 5);
            check!(restored.metadata().collection.is_none());
            check_eq!(restored.metadata().collection_row_count, 0);
            check!(!restored.records().any(|record| {
                matches!(
                    record,
                    capture::Record::Collection(_) | capture::Record::CollectionEnvelope(_)
                )
            }));
        }
        Ok(())
    }

    /// Returns success if a valid checksum cannot admit reordered or duplicate manifest IDs, a future
    /// schema or oversized input.
    ///
    /// # Errors
    /// The decoder admitted reordered rows, a future schema or an oversized archive.
    #[test]
    fn malformed_manifest_order_and_unknown_versions_are_rejected() -> Result<(), String> {
        let original = encoded(&fixture()?)?;
        let offset = 24
            + usize::from(u16::from_le_bytes(
                original.get(14..16).checked()?.try_into().checked()?,
            ));
        check_eq!(*original.get(offset).checked()?, 5);
        let mut reordered = original.clone();
        *reordered.get_mut(offset.strict_add(3)).checked()? = 1;
        reordered
            .get_mut(offset.strict_add(4)..offset.strict_add(6))
            .checked()?
            .copy_from_slice(&ReadId::OdxIdentifier.did().to_le_bytes());
        fix_crc(&mut reordered)?;
        check!(capture::decode(&reordered).is_err());
        let mut unknown = original;
        unknown.get_mut(8..10).checked()?.copy_from_slice(&7_u16.to_le_bytes());
        fix_crc(&mut unknown)?;
        check!(matches!(capture::decode(&unknown), Err(capture::CaptureError::Version)));
        check!(matches!(
            capture::decode(&vec![0; 8193]),
            Err(capture::CaptureError::TooLarge)
        ));
        Ok(())
    }

    /// Returns success if each frozen legacy fixture decodes in its original format without acquiring
    /// collection evidence.
    ///
    /// # Errors
    /// A frozen capture failed to decode or gained a collection field.
    #[test]
    fn frozen_legacy_formats_have_no_collection_extension() -> Result<(), String> {
        /// Frozen synthetic v5 fixture: legacy v4 record content plus absent identity fields.
        const V5: &str = "424c454341503031050045010400f500226ee3e37dd64340a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a50076b010801d2c0401013c0000000000000002000000010204010203040506000a0000000000000014000000000000000200000001d00302010600010a0000000000000001ce000504094e474d0001140000000000000001d002011c000000000000000300000030750000000000093d0001f7000119000000000000000132000000000000000001010101010000000000000000000103130001010014000102000300000114000500021500012a00000000000000000000000000000000000000000000000000000000800008a02526000000000001070001001400020a18020a000100020003000202292a03090001000300040002012904120001000300292a0000000c000000000300ff58";
        for text in [
            include_str!("fixtures/ble-capture-v1-failure.hex"),
            include_str!("fixtures/ble-capture-v2-failure.hex"),
            include_str!("fixtures/ble-capture-v3-watchdog.hex"),
            include_str!("fixtures/ble-capture-v4-legacy.hex"),
            V5,
        ] {
            let bytes = decode_fixture(text)?;
            let view = capture::decode(&bytes).checked()?;
            check!(view.metadata().collection.is_none());
            check_eq!(view.metadata().collection_row_count, 0);
        }
        let mut probe = fixture()?;
        probe.state_mut().inspection.collection.clear();
        let bytes = encoded(&probe)?;
        check_eq!(capture::decode(&bytes).checked()?.metadata().schema_version, 5);
        check!(decode_json(&bytes).checked()?.get("collection").is_none());
        Ok(())
    }

    /// Returns success after synthetic `probe` accepts the complete INFO bytes and frozen inventory
    /// prerequisites.
    ///
    /// # Errors
    /// The synthetic INFO channel or response could not be admitted.
    fn info_ready(probe: &mut Probe) -> Result<(), String> {
        use dashboard_core::discovery::identity::{ChannelParameters, Evidence as Identity, Update as IdentityUpdate};
        let mut evidence = Identity::new(2);
        check!(evidence.apply(IdentityUpdate::Channel(ChannelParameters {
            offered_mtu: 245,
            offered_mps: 247,
            offered_credits: 8,
            local_mtu: Some(245),
            local_mps: Some(247),
            peer_mtu: Some(512),
            peer_mps: Some(247),
            local_cid: None,
            peer_cid: None,
            local_credits: None,
            peer_credits: None,
        })));
        check!(evidence.apply(IdentityUpdate::RequestSubmitted { at_ms: 3 }));
        let raw = b"\x1f\x91\x00\x09v\nm\nh\ns\nf";
        check!(evidence.apply(IdentityUpdate::Sdu {
            length: u16::try_from(raw.len()).checked()?
        }));
        check!(evidence.apply(IdentityUpdate::Chunk {
            offset: 0,
            bytes: Payload::new(raw)
        }));
        probe.state_mut().inspection.identity = Some(evidence);
        probe.state_mut().inspection.stages = [true; 4];
        Ok(())
    }

    /// Returns success if reservation requires completed INFO and refuses inventory without room for all
    /// worst-case reads.
    ///
    /// # Errors
    /// A prerequisite was ignored or the inventory left insufficient reservation without rejection.
    #[test]
    fn capacity_preflight_checks_info_and_reserves_all_rows_before_first_command() -> Result<(), String> {
        let mut probe = ready()?;
        check!(!capture::collection_fits(&probe, build(), 200));
        info_ready(&mut probe)?;
        check!(capture::collection_fits(&probe, build(), 200));
        probe.state_mut().inspection.omitted = 1;
        check!(!capture::collection_fits(&probe, build(), 200));
        probe.state_mut().inspection.omitted = 0;
        probe.state_mut().inspection.malformed = 1;
        check!(!capture::collection_fits(&probe, build(), 200));
        probe.state_mut().inspection.malformed = 0;
        probe.state_mut().phase = RadioPhase::Paused;
        check!(!capture::collection_fits(&probe, build(), 200));
        probe.state_mut().phase = RadioPhase::Discovering;
        probe.state_mut().request.action = Action::Collect(Peer {
            address: [9; 6],
            random: false,
        });
        check!(!capture::collection_fits(&probe, build(), 200));
        probe.state_mut().request.action = Action::Collect(probe.selected_device().checked()?.peer);
        probe
            .state_mut()
            .inspection
            .identity
            .as_mut()
            .checked()?
            .metadata_mut()
            .request_submitted_at_ms = None;
        check!(!capture::collection_fits(&probe, build(), 200));
        probe
            .state_mut()
            .inspection
            .identity
            .as_mut()
            .checked()?
            .metadata_mut()
            .request_submitted_at_ms = Some(3);
        probe.state_mut().inspection.stages[3] = false;
        check!(!capture::collection_fits(&probe, build(), 200));
        probe.state_mut().inspection.stages[3] = true;
        // Maximum UUID widths remain ordinary bounded inventory; dry-run sizing is shared with encode.
        let uuid = Uuid::from_wire(&[0xAB; 16]).checked()?;
        for i in 0..24 {
            probe
                .state_mut()
                .inspection
                .services
                .push(Service {
                    start: i * 100 + 1,
                    end: i * 100 + 99,
                    uuid,
                })
                .checked()?;
        }
        for i in 0..64 {
            probe
                .state_mut()
                .inspection
                .characteristics
                .push(Characteristic {
                    service_start: 1,
                    declaration: i * 3 + 2,
                    handle: i * 3 + 3,
                    properties: 2,
                    uuid,
                })
                .checked()?;
        }
        for i in 0..128 {
            probe
                .state_mut()
                .inspection
                .descriptors
                .push(Descriptor {
                    service_start: 1,
                    characteristic_handle: 3,
                    handle: i + 4,
                    uuid,
                })
                .checked()?;
        }
        for i in 0..16 {
            probe
                .state_mut()
                .inspection
                .values
                .push(InfoValue {
                    service_start: 1,
                    handle: i + 1,
                    uuid: 0x2A29,
                    value: Payload::new(&[0x41; 64]),
                    result: ReadResult::Ok,
                    failure: None,
                    elapsed_ms: 0,
                })
                .checked()?;
        }
        check!(!capture::collection_fits(&probe, build(), 200));
        Ok(())
    }

    /// Returns success if clearing `probe` twice preserves its resident storage and removes inspection
    /// state and evidence.
    ///
    /// # Errors
    /// The second clear left state, timestamps, counters, stage flags or evidence accessible.
    fn clear_twice(probe: &mut Probe) -> Result<(), String> {
        probe.state_mut().inspection.ended_at_ms = Some(99);
        probe.state_mut().inspection.disconnect_reason = Some(0x16);
        probe.state_mut().inspection.omitted = 2;
        probe.state_mut().inspection.stages = [true; 4];
        probe.state_mut().inspection.complete = true;
        probe.state_mut().inspection.cleanup_complete = true;
        probe.state_mut().inspection.clear();
        probe.state_mut().inspection.clear();
        check!(probe.state().inspection.collection.is_none());
        check!(probe.state_mut().inspection.collection.as_mut().is_none());
        check_eq!(probe.state().inspection.started_at_ms, None);
        check_eq!(probe.state().inspection.ended_at_ms, None);
        check_eq!(probe.state().inspection.disconnect_reason, None);
        check_eq!(probe.state().inspection.malformed, 0);
        check_eq!(probe.state().inspection.omitted, 0);
        check_eq!(probe.state().inspection.stages, [false; 4]);
        check!(!probe.state().inspection.complete && !probe.state().inspection.cleanup_complete);
        check!(probe.state().inspection.identity.is_none() && probe.state().inspection.link.is_none());
        Ok(())
    }
}
