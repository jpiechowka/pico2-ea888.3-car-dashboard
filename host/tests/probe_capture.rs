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
//! Versioned capture codec integrity, bounded evidence, semantic relationships and reusable decoder isolation.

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
    //! Stress archive boundaries with independently encoded fixtures and CRC-valid mutations.

    use dashboard_core::discovery::capture::*;
    use dashboard_core::discovery::*;
    use dashboard_core::health::reset::{BootEvidence, RecoveryCause, ResetRecord, ResetStage};
    use dashboard_host_validation::probe_captures::{decode_json, text_report};

    use super::archive_crc::fix_crc;
    use super::archive_hex::decode_fixture;
    use super::checks::{Checked as _, check, check_eq};

    /// Returns synthetic 280 MHz profile metadata with a known test digest and 280/70 MHz CPU/display clocks.
    const fn build() -> BuildIdentity {
        BuildIdentity {
            source_digest: [0xA5; 32],
            cpu_hz: 280_000_000,
            spi_hz: 70_000_000,
            profile: BuildProfile::Expert280,
            source_identity_available: true,
        }
    }
    /// Returns selected-peer evidence with separate advertisement/response times and one row of each GATT kind.
    /// Inspection is marked complete/cleaned at 50 ms with synthetic link and radio metadata.
    ///
    /// # Errors
    /// Reports failure to start an inspection or parse a short UUID.
    fn probe() -> Result<Probe, String> {
        let mut scanner = Probe::new();
        scanner.state_mut().radio_bus_hz = Some(2_500_000);
        let peer = Peer {
            address: [1, 2, 3, 4, 5, 6],
            random: false,
        };
        scanner
            .state_mut()
            .catalog
            .observe(Advertisement::new(peer, ReportKind::Connectable, -50, &[2, 1, 6], 10));
        scanner.state_mut().catalog.observe(Advertisement::new(
            peer,
            ReportKind::ScanResponse,
            -48,
            &[4, 9, b'N', b'G', b'M'],
            20,
        ));
        check!(matches!(
            scanner.input(Input::Click, 25).map(|request| request.action),
            Some(Action::Inspect(_))
        ));
        scanner.state_mut().inspection.accept(InspectionItem::Service(Service {
            start: 1,
            end: 20,
            uuid: Uuid::from_wire(&[0x0A, 0x18]).checked()?,
        }));
        scanner
            .state_mut()
            .inspection
            .accept(InspectionItem::Characteristic(Characteristic {
                service_start: 1,
                declaration: 2,
                handle: 3,
                properties: 2,
                uuid: Uuid::from_wire(&[0x29, 0x2A]).checked()?,
            }));
        scanner
            .state_mut()
            .inspection
            .accept(InspectionItem::Descriptor(Descriptor {
                service_start: 1,
                characteristic_handle: 3,
                handle: 4,
                uuid: Uuid::from_wire(&[1, 0x29]).checked()?,
            }));
        scanner.state_mut().inspection.accept(InspectionItem::Value(InfoValue {
            service_start: 1,
            handle: 3,
            uuid: 0x2A29,
            value: Payload::new(&[0, 255, b'X']),
            result: ReadResult::Ok,
            failure: None,
            elapsed_ms: 12,
        }));
        scanner.state_mut().inspection.link = Some(LinkInfo {
            connected_at_ms: 28,
            connect_elapsed_ms: 3,
            interval_us: 30_000,
            latency: 0,
            supervision_timeout_us: 4_000_000,
            att_mtu: Some(247),
        });
        scanner.state_mut().inspection.ended_at_ms = Some(50);
        scanner.state_mut().inspection.cleanup_complete = true;
        scanner.state_mut().inspection.stages = [true; 4];
        scanner.state_mut().inspection.complete = true;
        scanner.state_mut().phase = RadioPhase::Paused;
        Ok(scanner)
    }

    /// Rejected declaration prefixes preserve original lengths through 65,535 bytes; every truncation fails and legacy
    /// reuse clears new evidence.
    ///
    /// # Errors
    /// Returns an error for damaged prefix lengths, successful truncated reads or evidence leaked into the legacy view.
    #[test]
    fn rejected_evidence_round_trips_and_legacy_decode_clears_it() -> Result<(), String> {
        let legacy = decode_fixture(include_str!("fixtures/ble-capture-v1-failure.hex").trim())?;
        let mut decoder = Decoder::new();
        let mut scanner = probe()?;
        scanner.state_mut().inspection.complete = false;
        scanner.state_mut().error = ProbeError::Discovery;
        let mut failure = InspectionFailure::new(FailureStage::Characteristics, FailureReason::DeclarationLength);
        failure.range = Some((1, 20));
        failure.last_accepted = Some((2, 3));
        failure.elapsed_ms = Some(119);
        for length in [0, 1, 2, 3, 4, 5, 18, 19, 20, 255, 512, 0xFFFF] {
            let bytes = vec![0xAB; length];
            let rejected = RejectedDeclaration::from_wire(7, &bytes);
            failure.rejected = Some(rejected);
            scanner.state_mut().failure = Some(failure);
            let mut output = [0; 8192];
            let size = encode(&scanner, build(), 60, &mut output).checked()?;
            let view = decoder.decode(output.get(..size).checked()?).checked()?;
            check_eq!(view.metadata().schema_version, 5);
            check_eq!(view.metadata().failure, Some(failure));
            check_eq!(rejected.length(), u16::try_from(length).checked()?);
            check_eq!(rejected.bytes(), bytes.get(..length.min(19)).checked()?);
            check_eq!(rejected.value_handle(), (length >= 3).then_some(0xABAB));
            for end in 0..size {
                check!(decoder.decode(output.get(..end).checked()?).is_err());
            }
            let legacy_view = decoder.decode(&legacy).checked()?;
            check_eq!(legacy_view.metadata().schema_version, 1);
            let old = legacy_view.metadata().failure.checked()?;
            check_eq!(old.reason, FailureReason::DeclarationOrder);
            check_eq!(old.range, Some((1, 20)));
            check_eq!(old.last_accepted, Some((2, 3)));
            check_eq!(old.elapsed_ms, Some(119));
            check_eq!(old.rejected, None);
            check_eq!(legacy_view.counts(), [1; 4]);
        }
        Ok(())
    }

    /// Export retains actual schema/raw rejected bytes; encoding rejects rejected evidence without
    /// characteristic-stage/range context.
    ///
    /// # Errors
    /// Returns an error for changed export fields or acceptance of rejection evidence outside a characteristic failure.
    #[test]
    fn rejected_evidence_export_preserves_raw_fields_and_actual_schema() -> Result<(), String> {
        let legacy = decode_fixture(include_str!("fixtures/ble-capture-v1-failure.hex").trim())?;
        let old = decode_json(&legacy).checked()?;
        check_eq!(*old.pointer("/schema").checked()?, 1_u64);
        check!(old.pointer("/inspection/failure/rejected").checked()?.is_null());
        let mut scanner = probe()?;
        scanner.state_mut().inspection.complete = false;
        scanner.state_mut().error = ProbeError::Discovery;
        let mut failure = InspectionFailure::new(FailureStage::Characteristics, FailureReason::DeclarationOrder);
        failure.range = Some((1, 20));
        failure.rejected = Some(RejectedDeclaration::from_wire(20, &[2, 21, 0, 0x25, 0x2A]));
        scanner.state_mut().failure = Some(failure);
        let mut bytes = [0; 8192];
        let len = encode(&scanner, build(), 60, &mut bytes).checked()?;
        let json = decode_json(bytes.get(..len).checked()?).checked()?;
        check_eq!(*json.pointer("/schema").checked()?, 5_u64);
        let rejected = json.pointer("/inspection/failure/rejected").checked()?;
        check_eq!(*rejected.pointer("/declaration_handle").checked()?, 20_u64);
        check_eq!(*rejected.pointer("/value_handle").checked()?, 21_u64);
        check_eq!(*rejected.pointer("/raw_prefix_hex").checked()?, "021500252a");
        check_eq!(*rejected.pointer("/prefix_truncated").checked()?, false);
        check!(text_report(&json).contains("inspection.failure.rejected.raw_prefix_hex: \"021500252a\""));
        // CRC-valid evidence still needs an appropriate failure context.
        scanner.state_mut().failure.as_mut().checked()?.stage = FailureStage::Mtu;
        check_eq!(
            encode(&scanner, build(), 60, &mut bytes),
            Err(CaptureError::InvalidState)
        );
        scanner.state_mut().failure.as_mut().checked()?.stage = FailureStage::Characteristics;
        scanner.state_mut().failure.as_mut().checked()?.range = None;
        check_eq!(
            encode(&scanner, build(), 60, &mut bytes),
            Err(CaptureError::InvalidState)
        );
        Ok(())
    }

    /// Selected-peer capture retains exact packet timestamps, raw read bytes, build identity, link MTU and operation
    /// duration.
    ///
    /// # Errors
    /// Returns an error for absent records or any mismatch in packet time, link parameters, read bytes or build
    /// identity.
    #[test]
    fn selected_peer_capture_retains_raw_records_build_and_separate_packet_times() -> Result<(), String> {
        let scanner = probe()?;
        let mut output = [0; 8192];
        let size = encode(&scanner, build(), 60, &mut output).checked()?;
        let view = decode(output.get(..size).checked()?).checked()?;
        check_eq!(view.metadata().build, build());
        check_eq!(view.metadata().advertisement.observation().checked()?.at_ms, 10);
        check_eq!(view.metadata().response.observation().checked()?.at_ms, 20);
        check_eq!(view.metadata().link.checked()?.att_mtu, Some(247));
        check_eq!(view.counts(), [1, 1, 1, 1]);
        let records: Vec<_> = view.records().collect();
        check_eq!(records.len(), 4);
        let Record::Value(reading) = *records.get(3).checked()? else {
            return Err("missing value".into());
        };
        check_eq!(reading.bytes, &[0, 255, b'X']);
        check_eq!(reading.elapsed_ms, 12);
        Ok(())
    }

    /// Every truncated prefix/one-byte corruption and trailing data fails; live out-of-service value handles fail
    /// relationship admission.
    ///
    /// # Errors
    /// Returns an error if the decoder accepts damaged, incomplete, oversized or inconsistent evidence.
    #[test]
    fn rejects_every_truncated_prefix_integrity_damage_trailing_and_invalid_live_relations() -> Result<(), String> {
        let mut scanner = probe()?;
        let mut output = [0; 8192];
        let size = encode(&scanner, build(), 60, &mut output).checked()?;
        for end in 0..size {
            check!(decode(output.get(..end).checked()?).is_err(), "prefix {end}");
        }
        for at in 0..size {
            let mut damaged = output;
            *damaged.get_mut(at).checked()? ^= 1;
            check!(decode(damaged.get(..size).checked()?).is_err(), "byte {at}");
        }
        check!(decode(output.get(..size.checked_add(1).checked()?).checked()?).is_err());
        scanner
            .state_mut()
            .inspection
            .characteristics
            .first_mut()
            .checked()?
            .handle = 25;
        check_eq!(
            encode(&scanner, build(), 60, &mut output),
            Err(CaptureError::Relationships)
        );
        Ok(())
    }

    /// Header and full decoding must reject each corrupted envelope identically.
    /// Prefix admission cannot promote an unchecked body into a trusted capture.
    ///
    /// # Errors
    /// Returns an unexpected error class, accepted corrupt data or invalid fixture.
    #[test]
    fn prefix_and_full_decode_preserve_error_order_and_independent_body_validation() -> Result<(), String> {
        let mut bytes = [0; 8192];
        let length = encode(&probe()?, build(), 60, &mut bytes).checked()?;
        let payload = bytes.get_mut(..length).checked()?;
        for end in 0..HEADER_BYTES {
            check_eq!(
                check_header(payload.get(..end).checked()?, length),
                Err(CaptureError::Truncated)
            );
        }
        check_eq!(check_header(payload.get(..HEADER_BYTES).checked()?, length), Ok(()));
        check_eq!(check_header(&[], usize::MAX), Err(CaptureError::TooLarge));
        for index in 0..HEADER_BYTES {
            for bit in [1_u8, 2, 4, 8, 16, 32, 64, 128] {
                *payload.get_mut(index).checked()? ^= bit;
                let expected = check_header(payload, length).err().checked()?;
                check_eq!(decode(payload).err(), Some(expected), "header byte {index}, mask {bit}");
                *payload.get_mut(index).checked()? ^= bit;
            }
        }
        *payload.last_mut().checked()? ^= 0x80;
        check_eq!(check_header(payload, length), Ok(()));
        check_eq!(decode(payload).err(), Some(CaptureError::Integrity));
        *payload.get_mut(8).checked()? = 255;
        *payload.get_mut(10).checked()? ^= 0x80;
        check_eq!(decode(payload).err(), Some(CaptureError::Version));
        *payload.first_mut().checked()? ^= 1;
        check_eq!(decode(payload).err(), Some(CaptureError::Magic));
        Ok(())
    }

    /// An admitted saved view belongs to one byte lease and one decoder. Even a failed
    /// transfer, same-length replacement or failed encode must discard its old metadata.
    ///
    /// # Errors
    /// Returns an error for stale evidence, a missing lease, a bad page count or a validation mismatch.
    #[test]
    fn saved_lease_never_reuses_metadata_after_mutation_return_or_failure() -> Result<(), String> {
        let mut bytes = [0; 8192];
        let mut decoder = Decoder::new();
        let scanner = probe()?;
        let original = decoder.encode(&scanner, build(), 60, &mut bytes).checked()?;
        let mut saved = SavedLease::new(&mut decoder, &mut bytes);
        check!(saved.view().is_none());
        let admitted = saved.admit(original).checked()?;
        let first = saved.view().checked()?;
        check_eq!(first.metadata().captured_at_ms, 60);
        let pages = saved_page_count(&first);
        check_eq!(admitted, pages);
        check!(pages > 1);
        for _ in 0_usize..20 {
            let current = saved.view().checked()?;
            check_eq!(saved_page_count(&current), pages);
            check_eq!(current.counts(), [1; 4]);
            check_eq!(current.records().count(), 4);
        }
        let returning = saved.parts().1.take().checked()?;
        check!(saved.view().is_none());
        check_eq!(saved.admit(original), Err(CaptureError::InvalidState));
        *saved.parts().1 = Some(returning);
        check!(saved.view().is_none());
        check_eq!(saved.admit(original), Ok(pages));
        let (codec, lease) = saved.parts();
        let length = codec
            .encode(&scanner, build(), 80, lease.as_deref_mut().checked()?)
            .checked()?;
        check_eq!(length, original);
        check!(saved.view().is_none());
        check_eq!(saved.admit(length), Ok(pages));
        check_eq!(saved.view().checked()?.metadata().captured_at_ms, 80);
        saved.dismiss();
        check!(saved.view().is_none());
        check_eq!(saved.admit(length), Ok(pages));
        check_eq!(saved.admit(usize::MAX), Err(CaptureError::TooLarge));
        check!(saved.view().is_none());
        check_eq!(saved.admit(length), Ok(pages));
        let body = saved.parts().1.as_deref_mut().checked()?;
        *body.get_mut(HEADER_BYTES).checked()? ^= 0x80;
        check_eq!(saved.admit(length), Err(CaptureError::Integrity));
        check!(saved.view().is_none());
        let (empty_codec, destination) = saved.parts();
        check!(
            empty_codec
                .encode(&Probe::new(), build(), 90, destination.as_deref_mut().checked()?)
                .is_err()
        );
        check!(saved.view().is_none());
        Ok(())
    }

    /// Reads the little-endian metadata length from `bytes` and returns the first record offset.
    ///
    /// # Errors
    /// Reports a missing header field or an out-of-range record start.
    fn records_start(bytes: &[u8]) -> Result<usize, String> {
        let length = u16::from_le_bytes(bytes.get(14..16).checked()?.try_into().checked()?);
        let start = 24_usize.checked_add(usize::from(length)).checked()?;
        check!(start <= bytes.len());
        Ok(start)
    }

    /// An independently packed Python/zlib passive schema 1 fixture decodes without invented inspection or source
    /// identity.
    ///
    /// # Errors
    /// Returns an error for fixture or decoder failure, incorrect metadata or invented records.
    #[test]
    fn passive_fixture_from_independent_python_struct_and_zlib_is_readable() -> Result<(), String> {
        let bytes=decode_fixture("424c4543415030310100ac00000094006d1fdee578aae4cd000000000000000000000000000000000000000000000000000000000000000080d1f008c06878040000630000000000000001000000000200010203040506000a000000000000000a0000000000000001000000000000010a0000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000")?;
        let view = decode(&bytes).checked()?;
        let metadata = view.metadata();
        check_eq!(metadata.build.cpu_hz, 150_000_000);
        check_eq!(metadata.build.spi_hz, 75_000_000);
        check!(!metadata.build.source_identity_available);
        check_eq!(metadata.captured_at_ms, 99);
        check!(!metadata.gatt_requested);
        check_eq!(metadata.peer.address, [1, 2, 3, 4, 5, 6]);
        check_eq!(view.counts(), [0; 4]);
        Ok(())
    }

    /// Recomputed CRCs cannot admit invalid schema/enums/flags/record tags or invalid service relationships.
    ///
    /// # Errors
    /// Returns an error for invalid offsets, checksum failures or an unexpected decision for the mutated record.
    #[test]
    fn crc_valid_malformed_enums_counts_and_relations_are_rejected() -> Result<(), String> {
        let mut output = [0; 8192];
        let size = encode(&probe()?, build(), 60, &mut output).checked()?;
        for (at, value) in [(8, 6), (12, 255), (64, 255), (65, 2), (78, 2), (79, 255), (80, 255)] {
            let mut bytes = output.get(..size).checked()?.to_vec();
            *bytes.get_mut(at).checked()? = value;
            fix_crc(&mut bytes)?;
            check!(decode(&bytes).is_err(), "at {at}");
        }
        let start = records_start(&output)?;
        check_eq!(
            output
                .get(start.checked_add(3).checked()?..start.checked_add(5).checked()?)
                .checked()?,
            &[1, 0]
        );
        for offset in [3, 4] {
            let mut bytes = output.get(..size).checked()?.to_vec();
            *bytes.get_mut(start.checked_add(offset).checked()?).checked()? = 0;
            fix_crc(&mut bytes)?;
            if offset == 3 {
                check!(decode(&bytes).is_err());
            } else {
                // A zero high byte preserves the valid little-endian start handle.
                let view = decode(&bytes).checked()?;
                check_eq!(view.counts(), [1; 4]);
                let Some(Record::Service(service)) = view.records().next() else {
                    return Err("unexpected record kind".into());
                };
                check_eq!(service.start, 1);
            }
        }
        let mut bytes = output.get(..size).checked()?.to_vec();
        *bytes.get_mut(start).checked()? = 5;
        fix_crc(&mut bytes)?;
        check!(decode(&bytes).is_err());
        Ok(())
    }

    /// Wrong-width standard values retain raw evidence with invalid-length status; protected reads require their exact
    /// failure code.
    ///
    /// # Errors
    /// Returns an error for changed raw bytes, lost ATT failure details or acceptance of an unqualified protected read.
    #[test]
    fn standard_failed_reads_and_invalid_raw_length_remain_explicit() -> Result<(), String> {
        let mut scanner = probe()?;
        scanner
            .state_mut()
            .inspection
            .characteristics
            .first_mut()
            .checked()?
            .uuid = Uuid::from_wire(&[0x23, 0x2A]).checked()?;
        scanner.state_mut().inspection.values.first_mut().checked()?.uuid = 0x2A23;
        let mut output = [0; 8192];
        let invalid_size = encode(&scanner, build(), 60, &mut output).checked()?;
        let invalid_view = decode(output.get(..invalid_size).checked()?).checked()?;
        let Record::Value(wrong_width) = invalid_view.records().last().checked()? else {
            return Err("unexpected record kind".into());
        };
        check!(!wrong_width.length_valid());
        check_eq!(wrong_width.bytes, &[0, 255, b'X']);
        scanner.state_mut().inspection.values.first_mut().checked()?.result = ReadResult::Protected;
        scanner.state_mut().inspection.values.first_mut().checked()?.failure = Some(FailureReason::Att(0x0F));
        scanner.state_mut().inspection.values.first_mut().checked()?.value = Payload::empty();
        let size = encode(&scanner, build(), 60, &mut output).checked()?;
        let view = decode(output.get(..size).checked()?).checked()?;
        let Record::Value(reading) = view.records().last().checked()? else {
            return Err("unexpected record kind".into());
        };
        check_eq!(reading.result, ReadResult::Protected);
        check_eq!(reading.failure, Some(FailureReason::Att(0x0F)));
        check_eq!(reading.elapsed_ms, 12);
        scanner.state_mut().inspection.values.first_mut().checked()?.failure = None;
        check!(encode(&scanner, build(), 60, &mut output).is_err());
        Ok(())
    }

    /// Missing peers, short output buffers, orphan/duplicate GATT rows and contradictory passive state fail without
    /// silently dropping evidence.
    ///
    /// # Errors
    /// Returns an error for missing records, fixture overflow or incorrect admission of live evidence.
    #[test]
    fn invalid_live_relationships_and_small_buffers_never_silently_drop_evidence() -> Result<(), String> {
        let mut output = [0; 8192];
        check_eq!(
            encode(&Probe::new(), build(), 0, &mut output),
            Err(CaptureError::NoPeer)
        );
        check_eq!(
            encode(&probe()?, build(), 60, &mut [0; 30]),
            Err(CaptureError::BufferTooSmall)
        );
        let mut scanner = probe()?;
        scanner
            .state_mut()
            .inspection
            .descriptors
            .first_mut()
            .checked()?
            .characteristic_handle = 19;
        check_eq!(
            encode(&scanner, build(), 60, &mut output),
            Err(CaptureError::Relationships)
        );
        // A forged saved inventory must pass the same descriptor boundary as live
        // events. The first descriptor occupies handle 4, immediately after value 3.
        for declaration in [4, 5] {
            let mut candidate = probe()?;
            let row = Characteristic {
                service_start: 1,
                declaration,
                handle: 6,
                properties: 2,
                uuid: Uuid {
                    bytes: [0; 16],
                    len: 16,
                },
            };
            check_eq!(
                candidate.state_mut().inspection.characteristics.push(row),
                Ok(()),
                "room for second characteristic"
            );
            let encoded = encode(&candidate, build(), 60, &mut output);
            if declaration == 4 {
                check_eq!(
                    encoded,
                    Err(CaptureError::Relationships),
                    "declaration collides with descriptor"
                );
            } else {
                check!(encoded.is_ok(), "an adjacent declaration is valid: {encoded:?}");
            }
        }
        let mut orphan = probe()?;
        orphan.state_mut().inspection.values.first_mut().checked()?.handle = 4;
        check_eq!(
            encode(&orphan, build(), 60, &mut output),
            Err(CaptureError::Relationships)
        );
        let mut duplicate = probe()?;
        let service = *duplicate.state().inspection.services.first().checked()?;
        duplicate.state_mut().inspection.services.push(service).checked()?;
        check_eq!(
            encode(&duplicate, build(), 60, &mut output),
            Err(CaptureError::Relationships)
        );
        let mut passive = probe()?;
        passive.state_mut().request.action = Action::Scan(false);
        check_eq!(
            encode(&passive, build(), 60, &mut output),
            Err(CaptureError::InvalidState)
        );
        Ok(())
    }

    /// Returns complete synthetic inventory with four retained vendor reads scoped to
    /// one FFF1 service; only capture admission is exercised, never radio traffic.
    ///
    /// # Errors
    /// Reports missing base records, invalid handles, rejected UUIDs or exceeded capacities.
    fn vendor_probe() -> Result<Probe, String> {
        let mut scanner = probe()?;
        scanner.state_mut().identity_mode = true;
        scanner.state_mut().inspection.services.first_mut().checked()?.uuid =
            Uuid::from_wire(&0xFFF1_u16.to_le_bytes()).checked()?;
        scanner.state_mut().inspection.services.first_mut().checked()?.end = 50;
        scanner.state_mut().inspection.characteristics.clear();
        scanner.state_mut().inspection.descriptors.clear();
        scanner.state_mut().inspection.values.clear();
        let mut evidence = identity::Evidence::new(25);
        for (index, uuid) in identity::VENDOR_UUIDS.into_iter().enumerate() {
            let handle = u16::try_from(index)
                .checked()?
                .checked_mul(3)
                .and_then(|offset| offset.checked_add(3))
                .checked()?;
            scanner
                .state_mut()
                .inspection
                .characteristics
                .push(Characteristic {
                    service_start: 1,
                    declaration: handle.checked_sub(1).checked()?,
                    handle,
                    properties: 2,
                    uuid: Uuid::from_wire(&uuid.to_le_bytes()).checked()?,
                })
                .checked()?;
            *evidence.metadata_mut().vendor_values.get_mut(index).checked()? = Some(InfoValue {
                service_start: 1,
                handle,
                uuid,
                value: Payload::new(&[u8::try_from(index).checked()?, 0xFF]),
                result: ReadResult::Ok,
                failure: None,
                elapsed_ms: 1,
            });
        }
        scanner.state_mut().inspection.identity = Some(evidence);
        Ok(scanner)
    }

    /// Mutates the vendor inventory in `scanner` and returns the expected rejection for `case`, or none for valid
    /// evidence.
    ///
    /// # Errors
    /// Returns an error for an unknown case, missing rows, malformed UUIDs or exceeded record bounds.
    fn vendor_case(
        scanner: &mut Probe,
        case: u8,
    ) -> Result<Option<CaptureError>, String> {
        let inventory = &mut scanner.state_mut().inspection;
        let metadata = inventory.identity.as_mut().checked()?.metadata_mut();
        let expected = match case {
            0 => None,
            1 => {
                inventory.services.first_mut().checked()?.uuid =
                    Uuid::from_wire(&0x180A_u16.to_le_bytes()).checked()?;
                Some(CaptureError::Relationships)
            }
            2..=4 => {
                let mut service = *inventory.services.first().checked()?;
                service.start = 51;
                service.end = 100;
                if case != 2 {
                    service.uuid = Uuid::from_wire(&0x180A_u16.to_le_bytes()).checked()?;
                }
                inventory.services.push(service).checked()?;
                let mut characteristic = *inventory.characteristics.first().checked()?;
                characteristic.service_start = if case == 3 { 1 } else { 51 };
                characteristic.declaration = if case == 3 { 20 } else { 52 };
                characteristic.handle = characteristic.declaration.checked_add(1).checked()?;
                inventory.characteristics.push(characteristic).checked()?;
                (case != 4).then_some(CaptureError::Relationships)
            }
            5 => {
                inventory.characteristics.first_mut().checked()?.properties = 0;
                Some(CaptureError::Relationships)
            }
            6 => {
                metadata.vendor_values.first_mut().checked()?.as_mut().checked()?.handle = 4;
                Some(CaptureError::Relationships)
            }
            7 => {
                metadata
                    .vendor_values
                    .first_mut()
                    .checked()?
                    .as_mut()
                    .checked()?
                    .service_start = 2;
                Some(CaptureError::Relationships)
            }
            8 => {
                inventory.complete = false;
                *inventory.stages.get_mut(3).checked()? = false;
                Some(CaptureError::Relationships)
            }
            9 => {
                inventory.services.first_mut().checked()?.end = 10;
                Some(CaptureError::Relationships)
            }
            10 => {
                inventory.characteristics.get_mut(1).checked()?.handle =
                    inventory.characteristics.first().checked()?.handle;
                Some(CaptureError::Relationships)
            }
            11 => {
                *metadata.vendor_values.first_mut().checked()? = None;
                inventory.characteristics.first_mut().checked()?.properties = 0;
                None
            }
            12 => {
                metadata.vendor_values.fill(None);
                inventory.services.first_mut().checked()?.uuid =
                    Uuid::from_wire(&0x180A_u16.to_le_bytes()).checked()?;
                inventory.complete = false;
                *inventory.stages.get_mut(3).checked()? = false;
                None
            }
            13 => {
                let mut wide = [
                    0xFB, 0x34, 0x9B, 0x5F, 0x80, 0, 0, 0x80, 0, 0x10, 0, 0, 0xF1, 0xFF, 0, 0,
                ];
                inventory.services.first_mut().checked()?.uuid = Uuid::from_wire(&wide).checked()?;
                for characteristic in &mut inventory.characteristics {
                    wide.get_mut(12..14)
                        .checked()?
                        .copy_from_slice(&characteristic.uuid.short().checked()?.to_le_bytes());
                    characteristic.uuid = Uuid::from_wire(&wide).checked()?;
                }
                None
            }
            14 => {
                metadata.updated_at_ms = 61;
                inventory.characteristics.first_mut().checked()?.properties = 0;
                Some(CaptureError::InvalidState)
            }
            _ => return Err(format!("unknown vendor case {case}")),
        };
        Ok(expected)
    }

    /// Vendor scope/uniqueness/readability and ordinary range/handle rejection remain
    /// exact, including aliases, unrelated duplicate UUIDs and partially observed reads.
    ///
    /// # Errors
    /// Returns an error for invalid fixture handles or a changed relationship, error class or saved vendor value.
    #[test]
    fn vendor_capture_relationships_preserve_scope_and_inventory_admission() -> Result<(), String> {
        for case in 0_u8..15 {
            let mut scanner = vendor_probe()?;
            let expected = vendor_case(&mut scanner, case)?;
            let mut output = [0; 8192];
            let result = encode(&scanner, build(), 60, &mut output);
            check_eq!(result.as_ref().err().copied(), expected, "case {case}");
            if let Ok(size) = result {
                let view = decode(output.get(..size).checked()?).checked()?;
                let saved_identity = view.metadata().identity.as_ref().checked()?;
                let original_identity = scanner.state().inspection.identity.as_ref().checked()?;
                for (saved_item, original_item) in saved_identity
                    .metadata()
                    .vendor_values
                    .iter()
                    .zip(&original_identity.metadata().vendor_values)
                {
                    check_eq!(saved_item.is_some(), original_item.is_some());
                    if let (Some(saved), Some(original)) = (saved_item.as_ref(), original_item.as_ref()) {
                        check_eq!(
                            (saved.service_start, saved.handle, saved.uuid),
                            (original.service_start, original.handle, original.uuid)
                        );
                        check_eq!(saved.value.as_slice(), original.value.as_slice());
                    }
                }
            }
        }
        Ok(())
    }

    /// Replaces `scanner`'s inventory with 24 services, 64 characteristics, 128 descriptors and 16 full reads.
    ///
    /// # Errors
    /// Returns an error for handle overflow, invalid full-width UUIDs or rejected records.
    fn fill_inventory(scanner: &mut Probe) -> Result<(), String> {
        let inventory = &mut scanner.state_mut().inspection;
        inventory.services.clear();
        inventory.characteristics.clear();
        inventory.descriptors.clear();
        inventory.values.clear();
        let wide = |short: u16| -> Result<Uuid, String> {
            let mut bytes = [0xFB, 0x34, 0x9B, 0x5F, 0x80, 0, 0, 0x80, 0, 0x10, 0, 0, 0, 0, 0, 0];
            bytes.get_mut(12..14).checked()?.copy_from_slice(&short.to_le_bytes());
            Uuid::from_wire(&bytes).checked()
        };
        for index in 0_u16..24 {
            let start = index.checked_mul(100).and_then(|base| base.checked_add(1)).checked()?;
            inventory
                .services
                .push(Service {
                    start,
                    end: start.checked_add(99).checked()?,
                    uuid: wide(0x180A)?,
                })
                .checked()?;
        }
        for index in 0_u16..64 {
            let start = index
                .checked_div(3)
                .and_then(|group| group.checked_mul(100))
                .and_then(|base| base.checked_add(1))
                .checked()?;
            let declaration = start
                .checked_add(1)
                .and_then(|base| base.checked_add(index.rem_euclid(3).checked_mul(10)?))
                .checked()?;
            let handle = declaration.checked_add(1).checked()?;
            inventory
                .characteristics
                .push(Characteristic {
                    service_start: start,
                    declaration,
                    handle,
                    properties: 2,
                    uuid: wide(0x2A29)?,
                })
                .checked()?;
            for offset in [1, 2] {
                inventory
                    .descriptors
                    .push(Descriptor {
                        service_start: start,
                        characteristic_handle: handle,
                        handle: handle.checked_add(offset).checked()?,
                        uuid: wide(0x2901)?,
                    })
                    .checked()?;
            }
            if index < 16 {
                inventory
                    .values
                    .push(InfoValue {
                        service_start: start,
                        handle,
                        uuid: 0x2A29,
                        value: Payload::new(&[255; 64]),
                        result: ReadResult::Ok,
                        failure: None,
                        elapsed_ms: u32::MAX,
                    })
                    .checked()?;
            }
        }
        Ok(())
    }
    /// Maximum service/characteristic/descriptor/read/name/failure/reset evidence fits 8192 bytes; a 129th descriptor
    /// is rejected after CRC repair.
    ///
    /// # Errors
    /// Returns an error for capacity exhaustion, malformed offsets, acceptance of excess descriptors or lost failure
    /// evidence.
    #[test]
    fn all_model_capacities_fit_with_full_width_uuids_and_values() -> Result<(), String> {
        let mut scanner = probe()?;
        // Learn the longest retained GAP name through the real admission/end path
        // before replacing the inventory with maximum-width synthetic records.
        scanner.state_mut().inspection.services.first_mut().checked()?.uuid = Uuid::from_wire(&[0, 0x18]).checked()?;
        scanner
            .state_mut()
            .inspection
            .characteristics
            .first_mut()
            .checked()?
            .uuid = Uuid::from_wire(&[0, 0x2A]).checked()?;
        scanner.state_mut().inspection.values.first_mut().checked()?.uuid = 0x2A00;
        scanner.state_mut().inspection.values.first_mut().checked()?.value = Payload::new(&[b'N'; 64]);
        scanner.event(Event::InspectionEnd {
            revision: scanner.state().request.revision,
            at_ms: 50,
            cleanup_complete: true,
            disconnect_reason: Some(0x16),
        });
        check_eq!(scanner.selected_device().checked()?.cached_name.checked()?.data.len, 64);
        scanner.state_mut().boot = Some(BootEvidence {
            raw_reason: 1,
            boot_type: Some(0),
            previous: Some(ResetRecord {
                stage: ResetStage::Failure(RecoveryCause::RadioStartup),
                elapsed_ms: u32::MAX,
            }),
        });
        fill_inventory(&mut scanner)?;
        let mut output = [0; 8192];
        let full_size = encode(&scanner, build(), u64::MAX, &mut output).checked()?;
        check!(full_size < 8192);
        check_eq!(
            decode(output.get(..full_size).checked()?).checked()?.counts(),
            [24, 64, 128, 16]
        );
        // Insert a 129th descriptor, keeping the envelope CRC and all row tags valid.
        let descriptor = records_start(&output)?.checked_add(24 * 24 + 64 * 27).checked()?;
        let end = descriptor.checked_add(128 * 26).checked()?;
        let mut bytes = output.get(..end).checked()?.to_vec();
        bytes.extend_from_slice(
            output
                .get(descriptor..descriptor.checked_add(26).checked()?)
                .checked()?,
        );
        bytes.extend_from_slice(output.get(end..full_size).checked()?);
        let len = u16::try_from(bytes.len()).checked()?;
        bytes.get_mut(10..12).checked()?.copy_from_slice(&len.to_le_bytes());
        bytes.get_mut(12..14).checked()?.copy_from_slice(&233_u16.to_le_bytes());
        fix_crc(&mut bytes)?;
        check!(decode(&bytes).is_err());
        // Maximum retained records must still leave room for the longest failure
        // prefix. This synthetic combination measures the bounded storage envelope.
        scanner.state_mut().inspection.complete = false;
        scanner.state_mut().error = ProbeError::Discovery;
        let rejected = RejectedDeclaration::from_wire(0xFFFF, &[0xFF; 253]);
        scanner.state_mut().failure = Some(InspectionFailure {
            stage: FailureStage::Characteristics,
            reason: FailureReason::DeclarationLength,
            range: Some((1, 0xFFFF)),
            last_accepted: Some((0xFFFC, 0xFFFD)),
            rejected: Some(rejected),
            elapsed_ms: Some(u32::MAX),
        });
        let size = encode(&scanner, build(), u64::MAX, &mut output).checked()?;
        check!(size <= 8192);
        let view = decode(output.get(..size).checked()?).checked()?;
        check_eq!(view.counts(), [24, 64, 128, 16]);
        check_eq!(view.metadata().failure.checked()?.rejected, Some(rejected));
        check_eq!(view.metadata().cached_name.checked()?.data.as_slice(), &[b'N'; 64]);
        check_eq!(view.metadata().boot, scanner.state().boot);
        Ok(())
    }
    /// Ending the decoded view releases its input borrow; failed/reused decoding cannot retain the previous peer,
    /// response or GATT rows.
    ///
    /// # Errors
    /// Returns an error for leaked or missing evidence across successive decodes or acceptance of damaged input.
    #[test]
    fn reusable_decoder_releases_buffer_and_replaces_all_prior_evidence() -> Result<(), String> {
        let mut decoder = Decoder::new();
        let mut bytes = vec![0; 8192];
        let size = decoder.encode(&probe()?, build(), 60, &mut bytes).checked()?;
        {
            let view = decoder.decode(bytes.get(..size).checked()?).checked()?;
            check_eq!(view.metadata().response.bytes(), &[4, 9, b'N', b'G', b'M']);
            check_eq!(view.counts(), [1, 1, 1, 1]);
        }
        // Reusing the same mutable buffer must be possible after the view ends.
        *bytes.first_mut().checked()? ^= 1;
        check!(decoder.decode(bytes.get(..size).checked()?).is_err());
        let mut passive = Probe::new();
        passive.state_mut().catalog.observe(Advertisement::new(
            Peer {
                address: [9; 6],
                random: true,
            },
            ReportKind::Connectable,
            -80,
            &[2, 1, 4],
            100,
        ));
        check_eq!(
            passive.input(Input::Details, 101).map(|request| request.action),
            Some(Action::Scan(false))
        );
        let passive_size = decoder.encode(&passive, build(), 110, &mut bytes).checked()?;
        let view = decoder.decode(bytes.get(..passive_size).checked()?).checked()?;
        check_eq!(view.metadata().peer.address, [9; 6]);
        check_eq!(view.metadata().advertisement.bytes(), &[2, 1, 4]);
        check!(view.metadata().response.bytes().is_empty());
        check!(view.metadata().response.observation().is_none());
        check!(view.metadata().link.is_none());
        check!(view.metadata().failure.is_none());
        check_eq!(view.counts(), [0; 4]);
        check_eq!(view.records().count(), 0);
        Ok(())
    }

    /// Alternating current and frozen v1/v2 loads keeps newer latch/radio evidence absent in legacy captures and JSON.
    ///
    /// # Errors
    /// Returns an error for changed fault or clock fields in a current or legacy binary or its export.
    #[test]
    fn frozen_v2_and_v1_do_not_inherit_new_fault_evidence() -> Result<(), String> {
        let old2 = decode_fixture(include_str!("fixtures/ble-capture-v2-failure.hex").trim())?;
        let old1 = decode_fixture(include_str!("fixtures/ble-capture-v1-failure.hex").trim())?;
        let mut decoder = Decoder::new();
        let mut scanner = probe()?;
        scanner.state_mut().fault_latch =
            FaultLatch::from_parts(Fault::Encoder.bit() | Fault::Scan.bit(), 6).checked()?;
        let mut output = [0; 8192];
        let length = encode(&scanner, build(), 60, &mut output).checked()?;
        for _ in 0_u8..3 {
            let view = decoder.decode(output.get(..length).checked()?).checked()?;
            check_eq!(view.metadata().schema_version, 5);
            check_eq!(view.metadata().fault_latch, Some(scanner.state().fault_latch));
            check_eq!(view.metadata().radio_bus_hz, Some(2_500_000));
            for (bytes, version) in [(&old2, 2), (&old1, 1)] {
                let previous = decoder.decode(bytes).checked()?;
                check_eq!(previous.metadata().schema_version, version);
                check_eq!(previous.metadata().fault_latch, None);
                check_eq!(previous.metadata().radio_bus_hz, None);
                check_eq!(previous.counts(), [1; 4]);
            }
        }
        let json = decode_json(output.get(..length).checked()?).checked()?;
        check_eq!(*json.pointer("/led_latch/first").checked()?, "encoder I2C");
        check_eq!(
            json.pointer("/led_latch/sources")
                .checked()?
                .as_array()
                .checked()?
                .len(),
            2
        );
        check_eq!(*json.pointer("/build/radio_gspi_hz").checked()?, 2_500_000_u64);
        let legacy = decode_json(&old2).checked()?;
        check!(legacy.pointer("/led_latch").checked()?.is_null());
        check!(legacy.pointer("/build/radio_gspi_hz").checked()?.is_null());
        Ok(())
    }

    /// CRC-valid unknown latch bits, inconsistent first-fault markers and out-of-range radio clocks are rejected.
    ///
    /// # Errors
    /// Returns an error for invalid mutation offsets or a decoder accepting inconsistent latch or clock values.
    #[test]
    fn crc_valid_fault_metadata_rejects_unknown_bits_bad_first_and_invalid_bus() -> Result<(), String> {
        let bytes = decode_fixture(include_str!("fixtures/ble-capture-v3-watchdog.hex").trim())?;
        let end = records_start(&bytes)?;
        // Frozen schema 3's seven-byte append: mask LE u16, first u8, configured bus LE u32.
        for (bits, first, hz) in [
            (0_u16, 1_u8, 2_500_000_u32),
            (1, 0, 2_500_000),
            (1, 2, 2_500_000),
            (0x200, 10, 2_500_000),
            (0, 0, 300_000_000),
            (0, 0, 50_000_001),
        ] {
            let mut damaged = bytes.clone();
            damaged
                .get_mut(end.checked_sub(7).checked()?..end.checked_sub(5).checked()?)
                .checked()?
                .copy_from_slice(&bits.to_le_bytes());
            *damaged.get_mut(end.checked_sub(5).checked()?).checked()? = first;
            damaged
                .get_mut(end.checked_sub(4).checked()?..end)
                .checked()?
                .copy_from_slice(&hz.to_le_bytes());
            fix_crc(&mut damaged)?;
            check!(decode(&damaged).is_err(), "{bits:x}/{first}/{hz}");
        }
        Ok(())
    }

    /// Missing configured radio clock round-trips as unavailable; an explicit zero clock is invalid data.
    ///
    /// # Errors
    /// Returns an error if the unavailable state is lost or the decoder accepts a configured zero clock.
    #[test]
    fn radio_configuration_unknown_is_distinct_from_invalid_zero() -> Result<(), String> {
        let mut scanner = probe()?;
        let mut bytes = [0; 8192];
        scanner.state_mut().radio_bus_hz = None;
        let length = encode(&scanner, build(), 60, &mut bytes).checked()?;
        check_eq!(
            decode(bytes.get(..length).checked()?)
                .checked()?
                .metadata()
                .radio_bus_hz,
            None
        );
        scanner.state_mut().radio_bus_hz = Some(0);
        check_eq!(
            encode(&scanner, build(), 60, &mut bytes),
            Err(CaptureError::InvalidData)
        );
        Ok(())
    }

    /// Schema4 names/previous-reset evidence round-trip while schema 3 reuse clears them and preserves its own
    /// latch/radio metadata.
    ///
    /// # Errors
    /// Returns an error for a changed observation or carryover into legacy data after decoder reuse.
    #[test]
    fn v4_cached_name_and_reset_record_roundtrip_and_legacy_reuse() -> Result<(), String> {
        let mut scanner = probe()?;
        scanner.state_mut().boot = Some(BootEvidence {
            raw_reason: 1,
            boot_type: Some(0),
            previous: Some(ResetRecord {
                stage: ResetStage::Failure(RecoveryCause::RadioStartup),
                elapsed_ms: 12_001,
            }),
        });
        let mut output = [0; 8192];
        let length = encode(&scanner, build(), 60, &mut output).checked()?;
        let mut decoder = Decoder::new();
        let view = decoder.decode(output.get(..length).checked()?).checked()?;
        check_eq!(view.metadata().schema_version, 5);
        check_eq!(view.metadata().boot, scanner.state().boot);
        check_eq!(view.metadata().cached_name.checked()?.data.as_slice(), b"NGM");
        let old = decode_fixture(include_str!("fixtures/ble-capture-v3-watchdog.hex").trim())?;
        let older = decoder.decode(&old).checked()?;
        check_eq!(older.metadata().schema_version, 3);
        check!(older.metadata().cached_name.is_none());
        check!(older.metadata().boot.is_none());
        check_eq!(older.metadata().fault_latch.checked()?.first(), Some(Fault::Watchdog));
        check_eq!(older.metadata().radio_bus_hz, Some(2_500_000));
        check_eq!(older.counts(), [1; 4]);
        let json = decode_json(output.get(..length).checked()?).checked()?;
        check_eq!(*json.pointer("/boot/raw_watchdog_reason").checked()?, 1_u64);
        check_eq!(*json.pointer("/boot/previous/stage").checked()?, "radio startup");
        check_eq!(
            *json.pointer("/boot/previous/observed_at_previous_boot_ms").checked()?,
            12_001_u64
        );
        check_eq!(*json.pointer("/cached_name/utf8").checked()?, "NGM");
        let legacy_json = decode_json(&old).checked()?;
        check!(
            legacy_json.pointer("/cached_name").checked()?.is_null()
                && legacy_json.pointer("/boot").checked()?.is_null()
        );
        Ok(())
    }

    /// CRC-repaired bad name/boot flags, time bounds and reset-stage relationships fail without leaking partially
    /// decoded metadata on reuse.
    ///
    /// # Errors
    /// Returns an error for malformed offsets, accepted mutations or retained metadata after a failed decode.
    #[test]
    fn v4_metadata_rejects_corrupt_names_timestamps_flags_and_reset_stages_with_valid_crc() -> Result<(), String> {
        let mut scanner = probe()?;
        scanner.state_mut().boot = Some(BootEvidence {
            raw_reason: 1,
            boot_type: None,
            previous: Some(ResetRecord {
                stage: ResetStage::Supervised,
                elapsed_ms: 1,
            }),
        });
        let mut output = [0; 8192];
        let length = encode(&scanner, build(), 60, &mut output).checked()?;
        let end = records_start(&output)?;
        // name present/source/complete/time/length/NGM/trunc =16 bytes;
        // boot present/reason/type absent/previous present/stage/time =12;
        // schema5 appends producer mode and absent identity evidence =2 bytes.
        let name = end.checked_sub(30).checked()?;
        let boot = end.checked_sub(14).checked()?;
        let legacy = decode_fixture(include_str!("fixtures/ble-capture-v3-watchdog.hex").trim())?;
        let mut decoder = Decoder::new();
        for (at, byte) in [
            (name, 2),
            (name.checked_add(1).checked()?, 0),
            (name.checked_add(1).checked()?, 4),
            (name.checked_add(2).checked()?, 2),
            (name.checked_add(11).checked()?, 0),
            (name.checked_add(11).checked()?, 65),
            (name.checked_add(15).checked()?, 2),
            (boot, 2),
            (boot.checked_add(5).checked()?, 2),
            (boot.checked_add(6).checked()?, 2),
            (boot.checked_add(7).checked()?, 0),
            (boot.checked_add(7).checked()?, 255),
        ] {
            let mut broken = output.get(..length).checked()?.to_vec();
            *broken.get_mut(at).checked()? = byte;
            fix_crc(&mut broken)?;
            check!(decode(&broken).is_err(), "offset {at}, byte {byte}");
            check_eq!(
                decoder
                    .decode(output.get(..length).checked()?)
                    .checked()?
                    .metadata()
                    .boot,
                scanner.state().boot
            );
            // Several cuts occur after cached-name insertion. Failed partial
            // metadata must remain unpublished and cannot leak into the next load.
            check!(decoder.decode(&broken).is_err(), "reused offset {at}");
            let older = decoder.decode(&legacy).checked()?;
            check!(older.metadata().cached_name.is_none());
            check!(older.metadata().boot.is_none());
            let view = decoder.decode(output.get(..length).checked()?).checked()?;
            check_eq!(view.metadata().cached_name.checked()?.data.as_slice(), b"NGM");
            check_eq!(view.metadata().boot, scanner.state().boot);
        }
        for at in [0_u64, 61, u64::MAX] {
            let mut broken = output.get(..length).checked()?.to_vec();
            broken
                .get_mut(name.checked_add(3).checked()?..name.checked_add(11).checked()?)
                .checked()?
                .copy_from_slice(&at.to_le_bytes());
            fix_crc(&mut broken)?;
            check!(decode(&broken).is_err());
        }
        // A retained prior stage cannot be attached to a non-watchdog boot.
        let mut broken = output.get(..length).checked()?.to_vec();
        broken
            .get_mut(boot.checked_add(1).checked()?..boot.checked_add(5).checked()?)
            .checked()?
            .fill(0);
        fix_crc(&mut broken)?;
        check!(decode(&broken).is_err());
        // A GAP label must come from a successful non-truncated full read.
        let mut gap = output.get(..length).checked()?.to_vec();
        *gap.get_mut(name.checked_add(1).checked()?).checked()? = 3;
        *gap.get_mut(name.checked_add(15).checked()?).checked()? = 1;
        fix_crc(&mut gap)?;
        check!(decode(&gap).is_err());
        Ok(())
    }
}
