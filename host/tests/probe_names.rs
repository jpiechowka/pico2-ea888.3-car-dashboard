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
//! Observed BLE name provenance across raw packet replacement, explicit inspection and peer identity boundaries.

#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Check cache priority against raw advertisement, scan-response and explicit GAP read evidence.
    use dashboard_core::discovery::*;

    use super::checks::{Checked as _, check, check_eq};

    /// Public-address peer fixture in display byte order.
    const PEER: Peer = Peer {
        address: [1, 2, 3, 4, 5, 6],
        random: false,
    };

    /// Returns a -60 dBm `kind` report for `peer` with bounded raw `data` captured at `at_ms` milliseconds.
    fn report(
        peer: Peer,
        kind: ReportKind,
        data: &[u8],
        at_ms: u64,
    ) -> Advertisement {
        Advertisement::new(peer, kind, -60, data, at_ms)
    }

    /// Retained display name survives nameless reports while the separately stored raw advertisement remains current.
    ///
    /// # Errors
    /// Returns an error for a missing peer, lost name, replaced raw packet or stale report time.
    #[test]
    fn name_survives_packets_without_name_and_raw_evidence_stays_current() -> Result<(), String> {
        let mut catalog = Catalog::new();
        catalog.observe(report(PEER, ReportKind::Connectable, b"\x03\x09TV", 1));
        catalog.observe(report(PEER, ReportKind::Connectable, &[2, 1, 6], 2));
        let device = catalog.devices().first().checked()?;
        check_eq!(device.name(), "TV");
        check_eq!(device.advertisement.as_slice(), &[2, 1, 6]);
        check_eq!(device.advertisement_meta.checked()?.at_ms, 2);
        Ok(())
    }

    /// An empty shortened-name response cannot erase a nonempty shortened advertisement name.
    ///
    /// # Errors
    /// Returns an error for a missing peer or a shortened name erased by the empty response.
    #[test]
    fn empty_short_response_does_not_hide_nonempty_short_advertisement() -> Result<(), String> {
        let mut catalog = Catalog::new();
        catalog.observe(report(PEER, ReportKind::Connectable, b"\x03\x08TV", 1));
        catalog.observe(report(PEER, ReportKind::ScanResponse, &[1, 8], 2));
        check_eq!(catalog.devices().first().checked()?.name(), "TV");
        Ok(())
    }

    /// Returns an explicitly inspecting probe with one `service` UUID and readable Device Name at handle 3.
    ///
    /// # Errors
    /// Reports failure to start an inspection or decode a two-byte UUID.
    fn inspecting(service: u16) -> Result<Probe, String> {
        let mut scanner = Probe::new();
        scanner.event(Event::Report {
            revision: 1,
            report: report(PEER, ReportKind::Connectable, &[2, 1, 6], 1),
        });
        let revision = scanner.input(Input::Click, 2).checked()?.revision;
        for item in [
            InspectionItem::Service(Service {
                start: 1,
                end: 5,
                uuid: Uuid::from_wire(&service.to_le_bytes()).checked()?,
            }),
            InspectionItem::Characteristic(Characteristic {
                service_start: 1,
                declaration: 2,
                handle: 3,
                properties: 2,
                uuid: Uuid::from_wire(&[0, 0x2A]).checked()?,
            }),
        ] {
            scanner.event(Event::Item { revision, item });
        }
        Ok(scanner)
    }

    /// Publishes current-generation Device Name `data` with `result` into `scanner`; failed reads retain disconnect
    /// evidence.
    fn value(
        scanner: &mut Probe,
        result: ReadResult,
        data: Payload<64>,
    ) {
        scanner.event(Event::Item {
            revision: scanner.state().request.revision,
            item: InspectionItem::Value(InfoValue {
                service_start: 1,
                handle: 3,
                uuid: 0x2A00,
                value: data,
                result,
                failure: (result != ReadResult::Ok).then_some(FailureReason::Disconnected),
                elapsed_ms: 1,
            }),
        });
    }

    /// Publishes cleanup-complete inspection termination into `scanner` for `revision` at `at_ms` milliseconds.
    fn end(
        scanner: &mut Probe,
        revision: u32,
        at_ms: u64,
    ) {
        scanner.event(Event::InspectionEnd {
            revision,
            at_ms,
            cleanup_complete: true,
            disconnect_reason: Some(0x16),
        });
    }

    /// GAP name becomes reusable only after clean inspection end, survives scan return and is cleared by recovery.
    ///
    /// # Errors
    /// Reports early use, failure to retain the observed name or stale reuse after recovery.
    #[test]
    fn explicit_admitted_gap_name_is_retained_after_return_to_scan() -> Result<(), String> {
        let mut scanner = inspecting(0x1800)?;
        value(&mut scanner, ReadResult::Ok, Payload::new(b"Light"));
        check!(scanner.selected_device().checked()?.name().is_empty());
        let revision = scanner.state().request.revision;
        end(&mut scanner, revision, 5);
        check_eq!(scanner.selected_device().checked()?.name(), "Light");
        check_eq!(
            scanner.input(Input::Back, 6).map(|request| request.action),
            Some(Action::Scan(true))
        );
        scanner.event(Event::Report {
            revision: scanner.state().request.revision,
            report: report(PEER, ReportKind::Connectable, &[2, 1, 6], 7),
        });
        check_eq!(scanner.selected_device().checked()?.name(), "Light");
        check_eq!(
            scanner.input(Input::Recover, 8).map(|request| request.action),
            Some(Action::Scan(true))
        );
        scanner.event(Event::Report {
            revision: scanner.state().request.revision,
            report: report(PEER, ReportKind::Connectable, &[2, 1, 6], 9),
        });
        check!(scanner.selected_device().checked()?.name().is_empty());
        Ok(())
    }

    /// Failed/empty/truncated/wrong-service names and stale-generation/time completions cannot name the peer.
    ///
    /// # Errors
    /// Returns an error for an incorrect peer label after failed reads, a foreign service or stale completion.
    #[test]
    fn failed_empty_truncated_foreign_or_stale_gap_evidence_does_not_name_peer() -> Result<(), String> {
        for (service, result, data) in [
            (0x1800, ReadResult::Protected, Payload::new(b"No")),
            (0x1800, ReadResult::Unavailable, Payload::new(b"No")),
            (0x1800, ReadResult::Error, Payload::new(b"No")),
            (0x1800, ReadResult::Ok, Payload::empty()),
            (0x1800, ReadResult::Ok, Payload::new(&[b'X'; 65])),
            (0x180A, ReadResult::Ok, Payload::new(b"Wrong service")),
        ] {
            let mut scanner = inspecting(service)?;
            value(&mut scanner, result, data);
            let revision = scanner.state().request.revision;
            end(&mut scanner, revision, 5);
            check!(scanner.selected_device().checked()?.name().is_empty());
        }
        for (revision, at) in [(1, 5), (2, 0)] {
            let mut scanner = inspecting(0x1800)?;
            value(&mut scanner, ReadResult::Ok, Payload::new(b"No"));
            end(&mut scanner, revision, at);
            check!(scanner.selected_device().checked()?.name().is_empty());
        }
        Ok(())
    }

    /// Complete names outrank short names; regressed/malformed packets and differing address types cannot overwrite
    /// identity.
    ///
    /// # Errors
    /// Returns an error for a priority regression or cross-address-type reuse of another peer name.
    #[test]
    fn cache_respects_complete_names_time_and_exact_peer_identity() -> Result<(), String> {
        let mut catalog = Catalog::new();
        catalog.observe(report(PEER, ReportKind::Connectable, b"\x03\x09TV", 10));
        catalog.observe(report(PEER, ReportKind::Connectable, b"\x02\x08T", 11));
        catalog.observe(report(PEER, ReportKind::Connectable, b"\x04\x09OLD", 9));
        let random = Peer { random: true, ..PEER };
        catalog.observe(report(random, ReportKind::ScanResponse, b"\x04\x09BAD", 12));
        check_eq!(catalog.devices().len(), 1);
        catalog.observe(report(random, ReportKind::Connectable, &[2, 1, 6], 13));
        check_eq!(catalog.devices().first().checked()?.name(), "TV");
        check!(catalog.devices().get(1).checked()?.name().is_empty());
        catalog.observe(report(PEER, ReportKind::ScanResponse, b"\x04\x09NEW", 14));
        check_eq!(catalog.devices().first().checked()?.name(), "NEW");
        catalog.observe(report(PEER, ReportKind::ScanResponse, &[2, 1, 6, 20, 9, b'X'], 15));
        check_eq!(catalog.devices().first().checked()?.name(), "NEW");
        Ok(())
    }

    /// Truncated complete packets stay raw but cannot replace a good cache; an equal-time
    /// complete observation may replace it, clearing the old retained name's suffix.
    ///
    /// # Errors
    /// Returns an error for raw packet loss, replacement by a truncated name or incorrect equal-time priority.
    #[test]
    fn packet_cache_commit_keeps_priority_time_and_exact_raw_prefix() -> Result<(), String> {
        let mut catalog = Catalog::new();
        catalog.observe(report(PEER, ReportKind::Connectable, b"\x05\x09LONG", 10));
        let original = catalog.devices().first().checked()?.cached_name.checked()?;
        let mut truncated = report(PEER, ReportKind::ScanResponse, b"\x03\x09A\xFF", 11);
        truncated.data.truncated = true;
        catalog.observe_ref(&truncated);
        check_eq!(catalog.devices().first().checked()?.cached_name, Some(original));
        check_eq!(catalog.devices().first().checked()?.response, truncated.data);
        catalog.observe(report(PEER, ReportKind::ScanResponse, b"\x02\x09Z", 11));
        let replaced = catalog.devices().first().checked()?.cached_name.checked()?;
        check_eq!(replaced.data, Payload::new(b"Z"));
        check_eq!(replaced.source, names::NameSource::ScanResponse);
        check_eq!(replaced.at_ms, 11);
        catalog.observe(report(PEER, ReportKind::Connectable, &[2, 1, 6], 12));
        catalog.observe(report(PEER, ReportKind::ScanResponse, &[2, 1, 6], 12));
        check_eq!(catalog.devices().first().checked()?.name(), "Z");
        check_eq!(catalog.devices().first().checked()?.cached_name, Some(replaced));
        Ok(())
    }

    /// GAP commit copies the original payload exactly, including unused storage, while
    /// later shorter reads replace it and older cache times cannot overwrite the result.
    ///
    /// # Errors
    /// Returns an error for changed read storage, altered timestamps or replacement by older evidence.
    #[test]
    fn gap_cache_borrows_read_without_changing_raw_storage_or_observation_times() -> Result<(), String> {
        let mut scanner = inspecting(0x1800)?;
        let mut raw = Payload::new(&[0xFF; 64]);
        raw.len = 3;
        raw.bytes.get_mut(..3).checked()?.copy_from_slice(b"A\0Z");
        value(&mut scanner, ReadResult::Ok, raw);
        let revision = scanner.state().request.revision;
        end(&mut scanner, revision, 20);
        check_eq!(scanner.selected_device().checked()?.cached_name.checked()?.data, raw);
        check_eq!(scanner.state().inspection.values.first().checked()?.value, raw);
        check_eq!(
            scanner.selected_device().checked()?.advertisement.as_slice(),
            &[2, 1, 6]
        );
        check_eq!(scanner.selected_device().checked()?.last_seen_ms, 1);
        check_eq!(scanner.selected_device().checked()?.name(), "A?Z");
        value(&mut scanner, ReadResult::Ok, Payload::new(b"new"));
        end(&mut scanner, revision, 19);
        check_eq!(scanner.selected_device().checked()?.cached_name.checked()?.data, raw);
        end(&mut scanner, revision, 20);
        let cached = scanner.selected_device().checked()?.cached_name.checked()?;
        check_eq!(cached.data, Payload::new(b"new"));
        check_eq!(cached.source, names::NameSource::Gap);
        check_eq!(cached.at_ms, 20);
        check!(cached.complete && !cached.data.truncated);
        Ok(())
    }
}
