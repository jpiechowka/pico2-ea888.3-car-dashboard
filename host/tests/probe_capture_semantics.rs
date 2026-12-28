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
//! Independent review regressions: accepted evidence must be internally coherent.
#[cfg(test)]
#[path = "probe_capture/archive_crc.rs"]
pub mod archive_crc;
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Compare live admission and CRC-repaired archive semantics for the same synthetic inspection.
    use dashboard_core::discovery::capture::*;
    use dashboard_core::discovery::*;

    use super::archive_crc::fix_crc;
    use super::checks::{Checked as _, check, check_eq};

    /// Returns a selected public-peer inspection started at 11 ms after boot following an advertisement at 10 ms.
    ///
    /// # Errors
    /// Reports failure to begin inspection of the selected peer.
    fn probe() -> Result<Probe, String> {
        let mut scanner = Probe::new();
        scanner.state_mut().catalog.observe(Advertisement::new(
            Peer {
                address: [1; 6],
                random: false,
            },
            ReportKind::Connectable,
            -50,
            &[],
            10,
        ));
        check!(matches!(
            scanner.input(Input::Click, 11).map(|request| request.action),
            Some(Action::Inspect(_))
        ));
        Ok(scanner)
    }
    /// Encodes `scanner` at boot-relative `at` milliseconds with synthetic build metadata into 8192 temporary bytes.
    /// Returns the encoded length without retaining the archive.
    ///
    /// # Errors
    /// Reports the exact capture admission or capacity error.
    fn encode_probe(
        scanner: &Probe,
        at: u64,
    ) -> Result<usize, CaptureError> {
        encode(
            scanner,
            BuildIdentity {
                source_digest: [1; 32],
                cpu_hz: 150_000_000,
                spi_hz: 75_000_000,
                profile: BuildProfile::Stock,
                source_identity_available: true,
            },
            at,
            &mut [0; 8192],
        )
    }
    /// A generic completion event cannot claim complete inventory without individual stage acknowledgments.
    ///
    /// # Errors
    /// Returns an error for a failed fixture or a false completion before stage acknowledgments.
    #[test]
    fn completion_without_all_stage_acknowledgments_is_not_complete() -> Result<(), String> {
        let mut scanner = probe()?;
        scanner.event(Event::Complete {
            revision: scanner.state().request.revision,
            limited: false,
        });
        check!(
            !scanner.state().inspection.complete,
            "zero completed stages cannot claim complete inventory"
        );
        Ok(())
    }
    /// Manually asserted complete metadata with missing stages is rejected by capture admission.
    ///
    /// # Errors
    /// Returns an error for fixture failure or admission of a contradictory completion claim.
    #[test]
    fn capture_rejects_complete_metadata_with_missing_stages() -> Result<(), String> {
        let mut scanner = probe()?;
        scanner.state_mut().inspection.complete = true;
        check!(
            encode_probe(&scanner, 12).is_err(),
            "capture must reject contradictory completion"
        );
        Ok(())
    }
    /// Capture/end times preceding peer observation or inspection start are rejected.
    ///
    /// # Errors
    /// Returns an error for fixture failure or acceptance of a reversed boot timeline.
    #[test]
    fn capture_rejects_reversed_boot_timeline() -> Result<(), String> {
        let mut scanner = probe()?;
        scanner.state_mut().inspection.ended_at_ms = Some(9);
        check!(
            encode_probe(&scanner, 8).is_err(),
            "end/capture precede start and peer observation"
        );
        Ok(())
    }

    /// Global scan errors may predate the selected peer but never the capture's future, including CRC-repaired binary
    /// imports.
    ///
    /// # Errors
    /// Returns an error for an incorrect scan-time boundary, ambiguous fixture offset or acceptance after CRC repair.
    #[test]
    fn global_scan_time_may_predate_peer_but_cannot_follow_capture() -> Result<(), String> {
        let mut scanner = probe()?;
        for at_ms in [0, 9, 10, 12, 13] {
            scanner.state_mut().scan_diagnostics.last = Some(ScanFailure {
                kind: ScanErrorKind::InvalidSize,
                revision: 1,
                index: 0,
                total_reports: 1,
                report_bytes: 3,
                remaining_bytes: 3,
                declared_data_len: None,
                at_ms,
            });
            check_eq!(encode_probe(&scanner, 12).is_ok(), at_ms <= 12, "scan at {at_ms}");
        }
        scanner.state_mut().scan_diagnostics.last.as_mut().checked()?.at_ms = 1001;
        let mut buffer = [0; 8192];
        let len = encode(
            &scanner,
            BuildIdentity {
                source_digest: [1; 32],
                cpu_hz: 150_000_000,
                spi_hz: 75_000_000,
                profile: BuildProfile::Stock,
                source_identity_available: true,
            },
            2000,
            &mut buffer,
        )
        .checked()?;
        let offsets: Vec<_> = buffer
            .get(..len)
            .checked()?
            .windows(8)
            .enumerate()
            .filter_map(|(offset, bytes)| (bytes == 1001_u64.to_le_bytes()).then_some(offset))
            .collect();
        check_eq!(offsets.len(), 1, "unique scan timestamp in this fixture");
        let offset = *offsets.first().checked()?;
        buffer
            .get_mut(offset..offset.checked_add(8).checked()?)
            .checked()?
            .copy_from_slice(&2001_u64.to_le_bytes());
        fix_crc(buffer.get_mut(..len).checked()?)?;
        check_eq!(
            decode(buffer.get(..len).checked()?).err().checked()?,
            CaptureError::InvalidState
        );
        Ok(())
    }
    /// A passive snapshot cannot attach cleanup/disconnect evidence without an inspection attempt.
    ///
    /// # Errors
    /// Returns an error for fixture failure or admission of orphaned cleanup evidence.
    #[test]
    fn passive_capture_rejects_orphan_cleanup_evidence() -> Result<(), String> {
        let mut scanner = probe()?;
        scanner.state_mut().inspection = Inspection::new();
        scanner.state_mut().request.action = Action::Scan(false);
        scanner.state_mut().inspection.cleanup_complete = true;
        scanner.state_mut().inspection.disconnect_reason = Some(0x13);
        check!(
            encode_probe(&scanner, 12).is_err(),
            "passive capture cannot claim connection cleanup"
        );
        Ok(())
    }
    /// Live admission rejects crossing declaration/value ranges, counts malformed rows and keeps the valid prefix
    /// saveable.
    ///
    /// # Errors
    /// Returns an error for row loss, bad malformed counts or rejection of the retained prefix.
    #[test]
    fn live_model_rejects_crossing_characteristic_declaration_ranges() -> Result<(), String> {
        let mut scanner = probe()?;
        let uuid = Uuid::from_wire(&[0x0A, 0x18]).checked()?;
        scanner.state_mut().inspection.accept(InspectionItem::Service(Service {
            start: 1,
            end: 20,
            uuid,
        }));
        for (declaration, handle) in [(2, 8), (4, 9)] {
            scanner
                .state_mut()
                .inspection
                .accept(InspectionItem::Characteristic(Characteristic {
                    service_start: 1,
                    declaration,
                    handle,
                    properties: 2,
                    uuid,
                }));
        }
        check_eq!(
            scanner.state().inspection.characteristics.len(),
            1,
            "live admission must agree with codec relations"
        );
        check_eq!(scanner.state().inspection.malformed, 1);
        check!(encode_probe(&scanner, 12).is_ok(), "valid prefix remains saveable");
        Ok(())
    }

    /// Recomputed envelope CRCs cannot admit contradictory revision/count/time/cleanup/stage bookkeeping.
    ///
    /// # Errors
    /// Returns an error for shifted fixture fields or admission of contradictory metadata with valid checksums.
    #[test]
    fn crc_valid_imports_reject_inconsistent_bookkeeping() -> Result<(), String> {
        let scanner = probe()?;
        let mut buffer = [0; 8192];
        let len = encode(
            &scanner,
            BuildIdentity {
                source_digest: [1; 32],
                cpu_hz: 150_000_000,
                spi_hz: 75_000_000,
                profile: BuildProfile::Stock,
                source_identity_available: true,
            },
            12,
            &mut buffer,
        )
        .checked()?;
        // Shared prefix offsets retained since schema v1 in this minimal layout. Mutate
        // fields rather than CRCs, then independently recompute both envelope CRCs.
        check_eq!(*buffer.get(78).checked()?, 1); // gatt_requested
        check_eq!(buffer.get(129..137).checked()?, &11_u64.to_le_bytes()); // started_at_ms
        for (at, bytes) in [
            (74_usize, 0_u32.to_le_bytes().to_vec()), // zero request revision
            (104, 0_u32.to_le_bytes().to_vec()),      // impossible zero peer reports
            (66, 9_u64.to_le_bytes().to_vec()),       // capture before observation/start
            (88, 11_u64.to_le_bytes().to_vec()),      // first after last
            (113, 9_u64.to_le_bytes().to_vec()),      // packet before first observation
            (139, vec![1]),                           // cleanup with no terminal timestamp
            (141, vec![1]),                           // characteristics completed without services
            (152, vec![1]),                           // complete with no stage acknowledgments
        ] {
            let mut damaged = buffer.get(..len).checked()?.to_vec();
            damaged
                .get_mut(at..at.checked_add(bytes.len()).checked()?)
                .checked()?
                .copy_from_slice(&bytes);
            fix_crc(&mut damaged)?;
            check_eq!(
                decode(&damaged).err().checked()?,
                CaptureError::InvalidState,
                "field {at}"
            );
        }
        Ok(())
    }

    /// Pending/failed attempts retain valid partial evidence; returning to fresh passive details clears old inspection
    /// state.
    ///
    /// # Errors
    /// Reports invalid transition commands or rejection of a pending, failed or passive capture.
    #[test]
    fn partial_failure_and_passive_snapshots_keep_valid_evidence() -> Result<(), String> {
        let mut scanner = probe()?;
        check!(
            encode_probe(&scanner, 12).is_ok(),
            "pending attempt has unavailable end/link"
        );
        scanner.state_mut().failure = Some(InspectionFailure::new(FailureStage::Connect, FailureReason::Timeout));
        scanner.state_mut().error = ProbeError::Timeout;
        scanner.state_mut().inspection.ended_at_ms = Some(12);
        scanner.state_mut().inspection.cleanup_complete = true;
        check!(
            encode_probe(&scanner, 13).is_ok(),
            "failed attempt has no established link"
        );
        check_eq!(
            scanner.input(Input::Back, 14).map(|request| request.action),
            Some(Action::Scan(true))
        );
        check_eq!(
            scanner.input(Input::Details, 15).map(|request| request.action),
            Some(Action::Scan(false))
        );
        check!(
            encode_probe(&scanner, 16).is_ok(),
            "fresh passive view clears old inspection"
        );
        Ok(())
    }

    /// Independently completed reads remain saveable despite descriptor limits, and all acknowledged stages permit
    /// completion.
    ///
    /// # Errors
    /// Returns an error for invalid stage accounting or rejection of a legitimate partial or complete inventory.
    #[test]
    fn valid_completed_and_independently_limited_stages_remain_saveable() -> Result<(), String> {
        let mut scanner = probe()?;
        scanner.state_mut().inspection.stages = [true, true, false, true];
        scanner.state_mut().inspection.omitted = 1;
        check!(
            encode_probe(&scanner, 12).is_ok(),
            "descriptor limit does not erase completed reads"
        );
        scanner.state_mut().inspection.stages = [true; 4];
        scanner.state_mut().inspection.omitted = 0;
        scanner.event(Event::Complete {
            revision: scanner.state().request.revision,
            limited: false,
        });
        check!(scanner.state().inspection.complete);
        check!(encode_probe(&scanner, 12).is_ok());
        Ok(())
    }
}
