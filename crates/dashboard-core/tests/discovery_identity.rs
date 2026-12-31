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
//! Identity evidence admission, persistent format compatibility and bounded publication regressions.
#[cfg(test)]
#[path = "../../dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Identity evidence admission, persistent format compatibility and bounded publication regressions.
    use core::str::from_utf8;

    use dashboard_core::ble::canyonero::{CleanupOutcome, Fault, Reason, Stage, TransportDomain, TransportFault};
    use dashboard_core::discovery::capture::{self, BuildIdentity, BuildProfile};
    use dashboard_core::discovery::identity::{ChannelParameters, Evidence, Update, VENDOR_UUIDS};
    use dashboard_core::discovery::*;
    use dashboard_core::health::reset::{BootEvidence, ResetRecord, ResetStage};

    use super::checks::{Checked as _, check, check_eq};

    /// Returns synthetic local/peer channel observations, with unavailable CID/credit snapshots.
    const fn channel() -> ChannelParameters {
        ChannelParameters {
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
        }
    }
    /// Returns synthetic selected-peer evidence, four unique vendor endpoints and completed inventory stages.
    ///
    /// # Errors
    /// Returns an error if Inspect is unavailable, an endpoint is out of range or UUID parsing fails.
    fn probe() -> Result<Probe, String> {
        let mut scanner = Probe::new();
        scanner.state_mut().identity_mode = true;
        scanner.state_mut().catalog.observe(Advertisement::new(
            Peer {
                address: [1, 2, 3, 4, 5, 6],
                random: false,
            },
            ReportKind::Connectable,
            -50,
            &[2, 1, 6],
            10,
        ));
        check!(matches!(
            scanner.input(Input::Click, 20),
            Some(Request {
                action: Action::Inspect(_),
                revision: _,
            })
        ));
        scanner.state_mut().inspection.accept(InspectionItem::Service(Service {
            start: 1,
            end: 100,
            uuid: uuid(0xFFF1)?,
        }));
        for (index, uuid_value) in VENDOR_UUIDS.into_iter().enumerate() {
            let offset = u16::try_from(index).checked()?.checked_mul(3).checked()?;
            scanner
                .state_mut()
                .inspection
                .accept(InspectionItem::Characteristic(Characteristic {
                    service_start: 1,
                    declaration: offset.checked_add(2).checked()?,
                    handle: offset.checked_add(3).checked()?,
                    properties: 2,
                    uuid: uuid(uuid_value)?,
                }));
        }
        scanner.state_mut().inspection.stages = [true; 4];
        scanner.state_mut().phase = RadioPhase::Paused;
        update(&mut scanner, Update::Start { at_ms: 20 });
        Ok(scanner)
    }
    /// Parses synthetic `value` as a little-endian 16-bit UUID.
    ///
    /// # Errors
    /// Returns the fixture position if a two-byte UUID is rejected.
    fn uuid(value: u16) -> Result<Uuid, String> { Uuid::from_wire(&value.to_le_bytes()).checked() }
    /// Applies `value` to `scanner` through the actual generation-fenced model event path.
    fn update(
        scanner: &mut Probe,
        value: Update,
    ) {
        scanner.event(Event::Item {
            revision: scanner.state().request.revision,
            item: InspectionItem::Identity(value),
        });
    }
    /// Returns a synthetic 64-byte read of vendor endpoint `index` in `0..4`.
    ///
    /// # Errors
    /// Reports an unknown endpoint or an index that cannot be represented in the value or handle.
    fn vendor(index: usize) -> Result<InfoValue, String> {
        let byte = u8::try_from(index).checked()?;
        Ok(InfoValue {
            service_start: 1,
            handle: u16::from(byte).checked_mul(3).checked()?.checked_add(3).checked()?,
            uuid: *VENDOR_UUIDS.get(index).checked()?,
            value: Payload::new(&[byte; 64]),
            result: ReadResult::Ok,
            failure: None,
            elapsed_ms: 3,
        })
    }
    /// Returns encoded synthetic `scanner` at 100 ms with nonzero test source identity.
    ///
    /// # Errors
    /// Reports a rejected capture or an exhausted 8192-byte buffer.
    fn encode(scanner: &Probe) -> Result<Vec<u8>, String> {
        let mut bytes = vec![0; 8192];
        let size = capture::encode(
            scanner,
            BuildIdentity {
                source_digest: [0x55; 32],
                cpu_hz: 150_000_000,
                spi_hz: 37_500_000,
                profile: BuildProfile::Stock,
                source_identity_available: true,
            },
            100,
            &mut bytes,
        )
        .checked()?;
        bytes.truncate(size);
        Ok(bytes)
    }
    /// Returns a structurally valid synthetic INFO with five one-byte fields.
    const fn info() -> &'static [u8] { b"\x1f\x91\x00\x09v\nm\nh\ns\nf" }
    /// Returns success after replaying synthetic vendor reads, INFO fragments and cleanup through `scanner`.
    ///
    /// # Errors
    /// Reports missing identity storage, vendor index errors or an invalid INFO split or length.
    fn finish(scanner: &mut Probe) -> Result<(), String> {
        for index in 0..4 {
            if scanner
                .state()
                .inspection
                .identity
                .as_ref()
                .checked()?
                .metadata()
                .vendor_values
                .get(index)
                .checked()?
                .is_none()
            {
                update(scanner, Update::Vendor(vendor(index)?));
            }
        }
        update(scanner, Update::Channel(channel()));
        update(scanner, Update::RequestSubmitted { at_ms: 30 });
        update(
            scanner,
            Update::Sdu {
                length: u16::try_from(info().len()).checked()?,
            },
        );
        update(
            scanner,
            Update::Chunk {
                offset: 0,
                bytes: Payload::new(info().get(..3).checked()?),
            },
        );
        update(
            scanner,
            Update::Chunk {
                offset: 3,
                bytes: Payload::new(info().get(3..).checked()?),
            },
        );
        update(
            scanner,
            Update::Stage {
                stage: Stage::Closing,
                at_ms: 40,
                fault: None,
            },
        );
        update(
            scanner,
            Update::End {
                at_ms: 50,
                cleanup: CleanupOutcome::Clean,
            },
        );
        Ok(())
    }

    /// Returns success if raw INFO and vendor data survive capture while standard reads remain empty.
    ///
    /// # Errors
    /// The v5 round trip loses raw INFO or vendor evidence, or accepts a truncated capture.
    #[test]
    fn identity_roundtrip_preserves_raw_parameters_and_missing_fields() -> Result<(), String> {
        let mut scanner = probe()?;
        for index in 0..4 {
            update(&mut scanner, Update::Vendor(vendor(index)?));
        }
        finish(&mut scanner)?;
        check_eq!(scanner.state().inspection.malformed, 0);
        check!(scanner.state().inspection.values.is_empty());
        let bytes = encode(&scanner)?;
        let decoded = capture::decode(&bytes).checked()?;
        check_eq!(decoded.metadata().schema_version, 5);
        let evidence = decoded.metadata().identity.as_ref().checked()?;
        check!(evidence.successful());
        check_eq!(evidence.raw(), info());
        check_eq!(evidence.metadata().channel, Some(channel()));
        check_eq!(evidence.metadata().sdu_count, 1);
        check_eq!(
            evidence.metadata().observed_bytes,
            u64::try_from(info().len()).checked()?
        );
        for (index, slot) in evidence.metadata().vendor_values.iter().enumerate() {
            let value = slot.as_ref().checked()?;
            check_eq!(value.value.as_slice(), &[u8::try_from(index).checked()?; 64]);
            check_eq!(value.uuid, *VENDOR_UUIDS.get(index).checked()?);
        }
        for end in 0..bytes.len() {
            check!(capture::decode(bytes.get(..end).checked()?).is_err());
        }
        Ok(())
    }

    /// Returns success if clean teardown preserves the initial connection timeout and absent reply evidence.
    ///
    /// # Errors
    /// Cleanup replaces the initial timeout or introduces channel or reply evidence.
    #[test]
    fn connection_failure_and_first_cause_survive_clean_teardown() -> Result<(), String> {
        let mut scanner = probe()?;
        scanner.state_mut().inspection.stages = [false; 4];
        scanner.state_mut().inspection.services.clear();
        scanner.state_mut().inspection.characteristics.clear();
        let first = Fault {
            stage: Stage::Connecting,
            reason: Reason::TimedOut,
            at_ms: 25,
        };
        update(
            &mut scanner,
            Update::Stage {
                stage: Stage::Closing,
                at_ms: 25,
                fault: Some(first),
            },
        );
        update(
            &mut scanner,
            Update::Stage {
                stage: Stage::Closing,
                at_ms: 26,
                fault: Some(Fault {
                    stage: Stage::Closing,
                    reason: Reason::CleanupFailed,
                    at_ms: 26,
                }),
            },
        );
        update(
            &mut scanner,
            Update::End {
                at_ms: 30,
                cleanup: CleanupOutcome::Clean,
            },
        );
        let bytes = encode(&scanner)?;
        let decoded = capture::decode(&bytes).checked()?;
        let evidence = decoded.metadata().identity.as_ref().checked()?;
        check_eq!(evidence.metadata().fault, Some(first));
        check!(!evidence.successful());
        check!(evidence.metadata().channel.is_none());
        check!(evidence.raw().is_empty());
        Ok(())
    }

    /// Returns success if gaps, duplicates and stale revisions leave only the contiguous prefix and observed length.
    ///
    /// # Errors
    /// Discontinuous, duplicate or stale chunks change the prefix, count or decoded incomplete status.
    #[test]
    fn partial_publication_gaps_duplicates_and_stale_revisions_never_fabricate_bytes() -> Result<(), String> {
        let mut scanner = probe()?;
        update(&mut scanner, Update::Channel(channel()));
        update(&mut scanner, Update::RequestSubmitted { at_ms: 30 });
        update(&mut scanner, Update::Sdu { length: 245 });
        update(
            &mut scanner,
            Update::Chunk {
                offset: 0,
                bytes: Payload::new(&[7; 64]),
            },
        );
        update(
            &mut scanner,
            Update::Chunk {
                offset: 65,
                bytes: Payload::new(&[8; 3]),
            },
        );
        update(
            &mut scanner,
            Update::Chunk {
                offset: 0,
                bytes: Payload::new(&[9; 3]),
            },
        );
        scanner.event(Event::Item {
            revision: scanner.state().request.revision.checked_sub(1).checked()?,
            item: InspectionItem::Identity(Update::Chunk {
                offset: 64,
                bytes: Payload::new(&[10; 3]),
            }),
        });
        check_eq!(scanner.state().inspection.malformed, 2);
        let evidence = scanner.state().inspection.identity.as_ref().checked()?;
        check_eq!(evidence.raw(), &[7; 64]);
        check!(evidence.raw_incomplete());
        let bytes = encode(&scanner)?;
        let decoded = capture::decode(&bytes).checked()?;
        check_eq!(
            decoded
                .metadata()
                .identity
                .as_ref()
                .checked()?
                .metadata()
                .observed_bytes,
            245
        );
        check!(!decoded.metadata().identity.as_ref().checked()?.successful());
        Ok(())
    }

    /// Returns success if unrequested or ambiguous vendor reads stay out of both vendor and standard evidence.
    ///
    /// # Errors
    /// A vendor value with invalid provenance is accepted or contaminates standard reads.
    #[test]
    fn vendor_reads_reject_wrong_service_duplicates_properties_and_unrequested_updates() -> Result<(), String> {
        let mut scanner = probe()?;
        scanner.state_mut().inspection.identity = None;
        update(&mut scanner, Update::Vendor(vendor(0)?));
        check_eq!(scanner.state().inspection.malformed, 1);
        update(&mut scanner, Update::Start { at_ms: 20 });
        scanner
            .state_mut()
            .inspection
            .characteristics
            .first_mut()
            .checked()?
            .properties = 0;
        update(&mut scanner, Update::Vendor(vendor(0)?));
        scanner
            .state_mut()
            .inspection
            .characteristics
            .first_mut()
            .checked()?
            .properties = 2;
        scanner.state_mut().inspection.services.first_mut().checked()?.uuid = uuid(0x180A)?;
        update(&mut scanner, Update::Vendor(vendor(0)?));
        scanner.state_mut().inspection.services.first_mut().checked()?.uuid = uuid(0xFFF1)?;
        scanner
            .state_mut()
            .inspection
            .characteristics
            .get_mut(1)
            .checked()?
            .uuid = uuid(VENDOR_UUIDS[0])?;
        update(&mut scanner, Update::Vendor(vendor(0)?));
        check_eq!(scanner.state().inspection.malformed, 4);
        check!(
            scanner
                .state()
                .inspection
                .identity
                .as_ref()
                .checked()?
                .metadata()
                .vendor_values
                .iter()
                .all(Option::is_none)
        );
        scanner.state_mut().inspection.accept(InspectionItem::Value(vendor(0)?));
        check_eq!(scanner.state().inspection.malformed, 5);
        Ok(())
    }

    /// Returns success if failed cleanup and an omitted byte each revoke an otherwise successful trial.
    ///
    /// # Errors
    /// Failed cleanup, a missing byte or a late chunk incorrectly preserves success.
    #[test]
    fn cleanup_and_raw_omission_independently_revoke_success() -> Result<(), String> {
        let mut scanner = probe()?;
        finish(&mut scanner)?;
        let evidence = scanner.state_mut().inspection.identity.as_mut().checked()?;
        check!(evidence.successful());
        evidence.metadata_mut().cleanup = CleanupOutcome::Failed;
        check!(!evidence.successful());
        evidence.metadata_mut().cleanup = CleanupOutcome::Clean;
        evidence.metadata_mut().observed_bytes = evidence.metadata().observed_bytes.checked_add(1).checked()?;
        check!(!evidence.successful());
        check!(!evidence.apply(Update::Chunk {
            offset: u16::try_from(info().len()).checked()?,
            bytes: Payload::new(&[1])
        }));
        Ok(())
    }

    /// Returns success if only a complete valid INFO frame qualifies and all raw input bytes remain intact.
    ///
    /// # Errors
    /// An invalid frame passes, valid INFO fails or the stored bytes differ from the input.
    #[test]
    fn clean_metadata_still_requires_exact_valid_complete_frame() -> Result<(), String> {
        for (raw, expected) in [
            (info(), true),
            (info().split_last().checked()?.1, false),
            (b"\x1f\x80\0\0".as_slice(), false),
            (b"\x1f\x91\0\x05\n\n\n\n\xff".as_slice(), false),
            (b"\x1f\x91\0\x05\n\n\n\n\0".as_slice(), false),
            (b"\x1f\x91\0\x04bad!".as_slice(), false),
            (b"\x1f\x91\0\x09v\nm\nh\ns\nf\x1f".as_slice(), false),
        ] {
            let mut evidence = Evidence::new(20);
            for index in 0..4 {
                check!(evidence.apply(Update::Vendor(vendor(index)?)));
            }
            check!(evidence.apply(Update::Channel(channel())));
            check!(evidence.apply(Update::RequestSubmitted { at_ms: 30 }));
            check!(evidence.apply(Update::Sdu {
                length: u16::try_from(raw.len()).checked()?
            }));
            check!(evidence.apply(Update::Chunk {
                offset: 0,
                bytes: Payload::new(raw)
            }));
            check!(evidence.apply(Update::End {
                at_ms: 50,
                cleanup: CleanupOutcome::Clean
            }));
            check!(evidence.valid(50));
            check_eq!(evidence.successful(), expected);
            check_eq!(evidence.raw(), raw);
        }
        Ok(())
    }

    /// Returns success if missing channel limits, invalid vendor reads and reversed stages cannot qualify a trial.
    ///
    /// # Errors
    /// Missing channel limits, invalid vendor evidence or reversed stage timing is mishandled.
    #[test]
    fn success_requires_complete_channel_and_all_four_valid_vendor_reads() -> Result<(), String> {
        let mut scanner = probe()?;
        finish(&mut scanner)?;
        let original = scanner.state().inspection.identity.checked()?;
        check!(original.successful());
        for index in 0..4 {
            let mut missing = original;
            *missing.metadata_mut().vendor_values.get_mut(index).checked()? = None;
            check!(!missing.successful());
            let mut truncated = original;
            truncated
                .metadata_mut()
                .vendor_values
                .get_mut(index)
                .checked()?
                .as_mut()
                .checked()?
                .value
                .truncated = true;
            check!(!truncated.successful());
            let mut protected = original;
            protected
                .metadata_mut()
                .vendor_values
                .get_mut(index)
                .checked()?
                .as_mut()
                .checked()?
                .result = ReadResult::Protected;
            protected
                .metadata_mut()
                .vendor_values
                .get_mut(index)
                .checked()?
                .as_mut()
                .checked()?
                .failure = Some(FailureReason::Att(5));
            check!(!protected.successful());
            let mut partial = original;
            let parameters = partial.metadata_mut().channel.as_mut().checked()?;
            match index {
                0 => parameters.local_mtu = None,
                1 => parameters.local_mps = None,
                2 => parameters.peer_mtu = None,
                _ => parameters.peer_mps = None,
            }
            check!(!partial.successful());
        }
        let mut evidence = Evidence::new(20);
        check!(evidence.apply(Update::Stage {
            stage: Stage::AwaitingInfo,
            at_ms: 30,
            fault: None
        }));
        check!(!evidence.apply(Update::Stage {
            stage: Stage::Connecting,
            at_ms: 31,
            fault: None
        }));
        let fault = Fault {
            stage: Stage::AwaitingInfo,
            reason: Reason::TimeReversed,
            at_ms: 10,
        };
        check!(evidence.apply(Update::Stage {
            stage: Stage::Closing,
            at_ms: 10,
            fault: Some(fault)
        }));
        check_eq!(evidence.metadata().fault, Some(fault));
        check_eq!(evidence.metadata().updated_at_ms, 30);
        check!(evidence.valid(30));
        Ok(())
    }

    /// Parses the trimmed hexadecimal `text` of a frozen legacy capture into raw bytes.
    ///
    /// # Errors
    /// Returns the first malformed pair or a final unpaired digit.
    fn hex(text: &str) -> Result<Vec<u8>, String> {
        text.trim()
            .as_bytes()
            .chunks(2)
            .map(|pair| {
                check_eq!(pair.len(), 2, "odd number of hex digits");
                u8::from_str_radix(from_utf8(pair).checked()?, 16).checked()
            })
            .collect()
    }
    /// Returns success if legacy decoding clears prior identity data and unknown versions remain protected.
    ///
    /// # Errors
    /// A frozen fixture fails, leaks identity from v5 or an unknown version loses protection.
    #[test]
    fn legacy_versions_clear_identity_and_unknown_versions_stay_protected() -> Result<(), String> {
        let mut scanner = probe()?;
        finish(&mut scanner)?;
        let bytes = encode(&scanner)?;
        let mut decoder = capture::Decoder::new();
        for (version, text) in [
            (
                1,
                include_str!("../../../host/tests/fixtures/ble-capture-v1-failure.hex"),
            ),
            (
                2,
                include_str!("../../../host/tests/fixtures/ble-capture-v2-failure.hex"),
            ),
            (
                3,
                include_str!("../../../host/tests/fixtures/ble-capture-v3-watchdog.hex"),
            ),
            (
                4,
                include_str!("../../../host/tests/fixtures/ble-capture-v4-legacy.hex"),
            ),
        ] {
            check!(decoder.decode(&bytes).checked()?.metadata().identity.is_some());
            let old = hex(text)?;
            let view = decoder.decode(&old).checked()?;
            check_eq!(view.metadata().schema_version, version);
            check!(view.metadata().identity.is_none());
        }
        let mut unknown = bytes.clone();
        // V7 carries a collection trace. The next unsupported version must remain protected.
        unknown.get_mut(8..10).checked()?.copy_from_slice(&8_u16.to_le_bytes());
        let crc = capture_store::crc32(unknown.get(..20).checked()?);
        unknown.get_mut(20..24).checked()?.copy_from_slice(&crc.to_le_bytes());
        check_eq!(
            capture::check_header(&unknown, unknown.len()),
            Err(capture::CaptureError::Version)
        );
        Ok(())
    }

    /// Returns success after `scanner` caches a 64-byte GAP name and clears its inventory for the capacity test.
    ///
    /// # Errors
    /// Reports rejected UUIDs or a missing or shortened cached name.
    fn cache_name(scanner: &mut Probe) -> Result<(), String> {
        // Learn a maximum-width name through the admitted GAP read/end path first.
        scanner.state_mut().inspection.accept(InspectionItem::Service(Service {
            start: 101,
            end: 110,
            uuid: uuid(0x1800)?,
        }));
        scanner
            .state_mut()
            .inspection
            .accept(InspectionItem::Characteristic(Characteristic {
                service_start: 101,
                declaration: 102,
                handle: 103,
                properties: 2,
                uuid: uuid(0x2A00)?,
            }));
        scanner.state_mut().inspection.accept(InspectionItem::Value(InfoValue {
            service_start: 101,
            handle: 103,
            uuid: 0x2A00,
            value: Payload::new(&[b'N'; 64]),
            result: ReadResult::Ok,
            failure: None,
            elapsed_ms: 1,
        }));
        scanner.event(Event::InspectionEnd {
            revision: scanner.state().request.revision,
            at_ms: 25,
            cleanup_complete: true,
            disconnect_reason: Some(0x16),
        });
        check_eq!(scanner.selected_device().checked()?.cached_name.checked()?.data.len, 64);
        scanner.state_mut().inspection.values.clear();
        scanner.state_mut().inspection.services.clear();
        scanner.state_mut().inspection.characteristics.clear();
        Ok(())
    }

    /// Returns success after filling `scanner` with 24 services, 64 characteristics, 128 descriptors and read evidence.
    ///
    /// # Errors
    /// Reports invalid handles or UUIDs, missing vendor endpoints or insufficient inventory capacity.
    fn fill_inventory(scanner: &mut Probe) -> Result<(), String> {
        let wide = |short: u16| {
            let mut bytes = [0xFB, 0x34, 0x9B, 0x5F, 0x80, 0, 0, 0x80, 0, 0x10, 0, 0, 0, 0, 0, 0];
            bytes.get_mut(12..14).checked()?.copy_from_slice(&short.to_le_bytes());
            Uuid::from_wire(&bytes).checked()
        };
        for index in 0_u16..24 {
            let base = index.checked_mul(100).checked()?;
            scanner
                .state_mut()
                .inspection
                .services
                .push(Service {
                    start: base.checked_add(1).checked()?,
                    end: base.checked_add(100).checked()?,
                    uuid: wide(if index == 0 { 0xFFF1 } else { 0x180A })?,
                })
                .checked()?;
        }
        for index in 0..64_u16 {
            let (service, index_in_service, short) = if index < 4 {
                (1, index, *VENDOR_UUIDS.get(usize::from(index)).checked()?)
            } else {
                let standard = index.checked_sub(4).checked()?;
                (
                    standard
                        .checked_div(3)
                        .checked()?
                        .checked_mul(100)
                        .checked()?
                        .checked_add(101)
                        .checked()?,
                    standard.checked_rem(3).checked()?,
                    0x2A29,
                )
            };
            let offset = index_in_service.checked_mul(10).checked()?;
            let declaration = service.checked_add(1).checked()?.checked_add(offset).checked()?;
            let handle = declaration.checked_add(1).checked()?;
            scanner
                .state_mut()
                .inspection
                .characteristics
                .push(Characteristic {
                    service_start: service,
                    declaration,
                    handle,
                    properties: 2,
                    uuid: wide(short)?,
                })
                .checked()?;
            for descriptor_offset in [1, 2] {
                scanner
                    .state_mut()
                    .inspection
                    .descriptors
                    .push(Descriptor {
                        service_start: service,
                        characteristic_handle: handle,
                        handle: handle.checked_add(descriptor_offset).checked()?,
                        uuid: wide(0x2901)?,
                    })
                    .checked()?;
            }
            match index {
                0..4 => {
                    let mut value = vendor(usize::from(index))?;
                    value.handle = handle;
                    update(scanner, Update::Vendor(value));
                }
                4..20 => {
                    scanner
                        .state_mut()
                        .inspection
                        .values
                        .push(InfoValue {
                            service_start: service,
                            handle,
                            uuid: short,
                            value: Payload::new(&[255; 64]),
                            result: ReadResult::Ok,
                            failure: None,
                            elapsed_ms: u32::MAX,
                        })
                        .checked()?;
                }
                // The remaining declarations have descriptors but no captured standard read.
                _ => {}
            }
        }
        Ok(())
    }

    /// Returns success after publishing 245 bytes and failed cleanup to `scanner` in owner order.
    ///
    /// # Errors
    /// Reports a chunk offset outside the 16-bit protocol field.
    fn fill_stream(scanner: &mut Probe) -> Result<(), String> {
        update(scanner, Update::Channel(channel()));
        update(scanner, Update::RequestSubmitted { at_ms: 30 });
        update(scanner, Update::Sdu { length: 245 });
        for (index, chunk) in [0xFF; 245].chunks(64).enumerate() {
            update(
                scanner,
                Update::Chunk {
                    offset: u16::try_from(index).checked()?.checked_mul(64).checked()?,
                    bytes: Payload::new(chunk),
                },
            );
        }
        update(
            scanner,
            Update::Stage {
                stage: Stage::Closing,
                at_ms: 40,
                fault: Some(Fault {
                    stage: Stage::AwaitingInfo,
                    reason: Reason::TimedOut,
                    at_ms: 40,
                }),
            },
        );
        update(
            scanner,
            Update::End {
                at_ms: 50,
                cleanup: CleanupOutcome::Failed,
            },
        );
        Ok(())
    }

    /// Returns success after attaching maximum-width packet, reset, scan and transport evidence to `scanner`.
    ///
    /// # Errors
    /// Reports a missing peer, identity trial or prepared channel.
    fn fill_diagnostics(scanner: &mut Probe) -> Result<(), String> {
        let peer = scanner.selected_device().checked()?.peer;
        scanner
            .state_mut()
            .catalog
            .observe(Advertisement::new(peer, ReportKind::Connectable, -50, &[0; 31], 10));
        scanner
            .state_mut()
            .catalog
            .observe(Advertisement::new(peer, ReportKind::ScanResponse, -49, &[0; 31], 12));
        scanner.state_mut().inspection.ended_at_ms = Some(50);
        scanner.state_mut().inspection.link = Some(LinkInfo {
            connected_at_ms: 21,
            connect_elapsed_ms: u32::MAX,
            interval_us: u32::MAX,
            latency: u16::MAX,
            supervision_timeout_us: u32::MAX,
            att_mtu: Some(247),
        });
        scanner.state_mut().boot = Some(BootEvidence {
            raw_reason: 1,
            boot_type: Some(0),
            previous: Some(ResetRecord {
                stage: ResetStage::Supervised,
                elapsed_ms: u32::MAX,
            }),
        });
        scanner.state_mut().failure = Some(InspectionFailure {
            stage: FailureStage::Characteristics,
            reason: FailureReason::DeclarationLength,
            range: Some((1, u16::MAX)),
            last_accepted: Some((0xFFFD, 0xFFFE)),
            elapsed_ms: Some(u32::MAX),
            rejected: Some(RejectedDeclaration::from_wire(u16::MAX, &[0xFF; 253])),
        });
        scanner.state_mut().scan_diagnostics.record(ScanFailure {
            kind: ScanErrorKind::InvalidSize,
            revision: 1,
            index: 0,
            total_reports: 1,
            report_bytes: 255,
            remaining_bytes: 255,
            declared_data_len: Some(255),
            at_ms: 10,
        });
        let evidence = scanner.state_mut().inspection.identity.as_mut().checked()?;
        let parameters = evidence.metadata_mut().channel.as_mut().checked()?;
        parameters.local_cid = Some(0x40);
        parameters.peer_cid = Some(0x7F);
        parameters.local_credits = Some(u16::MAX);
        parameters.peer_credits = Some(u16::MAX);
        evidence.metadata_mut().fault = Some(Fault {
            stage: Stage::AwaitingInfo,
            at_ms: 40,
            reason: Reason::Transport(TransportFault {
                domain: TransportDomain::L2cap,
                code: Some(u16::MAX),
                partial_send: true,
            }),
        });
        Ok(())
    }

    /// Returns success if full inventory and identity evidence fit 8192 bytes and event sizes stay within budget.
    ///
    /// # Errors
    /// Full inventory or identity bytes are lost, encoding exceeds 8192 bytes or event size limits fail.
    #[test]
    fn maximum_inventory_and_identity_evidence_fit_existing_envelope() -> Result<(), String> {
        let mut scanner = probe()?;
        cache_name(&mut scanner)?;
        fill_inventory(&mut scanner)?;
        fill_stream(&mut scanner)?;
        fill_diagnostics(&mut scanner)?;
        let bytes = encode(&scanner)?;
        check!(
            bytes.len() <= 8192,
            "maximum identity capture={} Event={} Update={} InfoValue={} Evidence={} OptionalEvidence={} \
             Inspection={} Decoder={}",
            bytes.len(),
            size_of::<Event>(),
            size_of::<Update>(),
            size_of::<InfoValue>(),
            size_of::<Evidence>(),
            size_of::<Option<Evidence>>(),
            size_of::<Inspection>(),
            size_of::<capture::Decoder>()
        );
        let decoded = capture::decode(&bytes).checked()?;
        check_eq!(decoded.counts(), [24, 64, 128, 16]);
        check_eq!(decoded.metadata().identity.as_ref().checked()?.raw().len(), 245);
        check!(size_of::<Update>() <= size_of::<InfoValue>().checked_add(8).checked()?);
        check!(size_of::<Event>() <= 128);
        Ok(())
    }
}
