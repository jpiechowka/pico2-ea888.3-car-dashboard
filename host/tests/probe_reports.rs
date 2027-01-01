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
//! Exact legacy HCI report decoding, partial-batch diagnostics and callback compatibility.

#[path = "../../firmware/ble-probe/src/reports.rs"]
pub mod reports;

#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Check exact raw packet boundaries, filter behavior and callback compatibility without hardware.
    use bt_hci::FromHciBytes as _;
    use bt_hci::param::{LeAdvReports, LeAdvReportsIter};
    use dashboard_core::discovery::{Event, ReportKind, ScanDiagnostics, ScanErrorKind, ScanFailure};

    use super::checks::{Checked as _, check, check_eq};
    use super::reports;

    /// Returns owned events and diagnostics from counted HCI `bytes` at 1234 ms.
    /// `revision` enables that scan generation; None suppresses reports and errors.
    ///
    /// # Errors
    /// Reports failure to decode the outer HCI batch envelope.
    fn decode(
        bytes: &[u8],
        revision: Option<u32>,
    ) -> Result<(Vec<Event>, ScanDiagnostics), String> {
        let reports = LeAdvReports::from_hci_bytes_complete(bytes).checked()?;
        let mut events = Vec::new();
        let mut diagnostics = ScanDiagnostics::new();
        let sink = reports::Reports::new();
        sink.set_revision(revision);
        check_eq!(sink.revision(), revision);
        reports::parse_reports(
            sink.revision(),
            reports,
            1234,
            |entry| {
                events.push(Event::Report {
                    revision: entry.revision,
                    report: entry.report,
                });
            },
            |failure| diagnostics.record(failure),
        );
        Ok((events, diagnostics))
    }

    /// Accepted random-address reports preserve reversed wire address, payload, RSSI and generation.
    ///
    /// # Errors
    /// Returns an error for drift in the selected scan generation, address, payload, RSSI or timestamp.
    #[test]
    fn accepted_report_preserves_address_payload_rssi_and_scan_identity() -> Result<(), String> {
        let (events, diagnostics) = decode(&[1, 0, 1, 1, 2, 3, 4, 5, 6, 3, 2, 1, 6, 0x9E], Some(7))?;
        check_eq!(events.len(), 1);
        let Event::Report { revision, report } = *events.first().checked()? else {
            return Err("expected advertisement".into());
        };
        check_eq!(revision, 7);
        check_eq!(report.peer.address, [6, 5, 4, 3, 2, 1]);
        check!(report.peer.random);
        check_eq!(report.kind, ReportKind::Connectable);
        check_eq!(report.data.as_slice(), [2, 1, 6]);
        check_eq!(report.rssi, -98);
        check_eq!(report.at_ms, 1234);
        check_eq!(diagnostics.total, 0);
        Ok(())
    }

    /// All 256 RSSI encodings, including unavailable 127, survive parsing as raw evidence.
    ///
    /// # Errors
    /// Returns an error for a changed raw RSSI byte, wrong report type or false parsing failure.
    #[test]
    fn every_rssi_byte_is_delivered_without_becoming_a_parse_failure() -> Result<(), String> {
        for rssi in i8::MIN..=i8::MAX {
            let (events, diagnostics) = decode(&[1, 4, 0, 1, 2, 3, 4, 5, 6, 0, rssi.cast_unsigned()], Some(7))?;
            check_eq!(events.len(), 1, "RSSI {rssi}");
            let Event::Report { report, revision: _ } = *events.first().checked()? else {
                return Err("expected advertisement".into());
            };
            check_eq!(report.rssi, rssi);
            check_eq!(report.kind, ReportKind::ScanResponse);
            check_eq!(diagnostics.total, 0);
        }
        Ok(())
    }

    /// Invalid event-kind bytes produce one value failure with exact cursor and generation evidence.
    ///
    /// # Errors
    /// Returns an error for lost failure context or publication of an invalid event kind.
    #[test]
    fn invalid_event_kind_retains_failure_category_and_batch_context() -> Result<(), String> {
        let (events, diagnostics) = decode(&[1, 5, 0, 1, 2, 3, 4, 5, 6, 0, 0x9E], Some(9))?;
        check!(events.is_empty());
        check_eq!(
            (diagnostics.total, diagnostics.invalid_size, diagnostics.invalid_value),
            (1, 0, 1)
        );
        check_eq!(
            diagnostics.last,
            Some(ScanFailure {
                kind: ScanErrorKind::InvalidValue,
                revision: 9,
                index: 0,
                total_reports: 1,
                report_bytes: 10,
                remaining_bytes: 10,
                declared_data_len: Some(0),
                at_ms: 1234
            })
        );
        Ok(())
    }

    /// Missing RSSI and incomplete declared data both reject the record as a size failure.
    ///
    /// # Errors
    /// Returns an error for admission of a partial record or the wrong failure category.
    #[test]
    fn missing_rssi_and_truncated_data_are_size_failures() -> Result<(), String> {
        for bytes in [
            &[1, 0, 0, 1, 2, 3, 4, 5, 6, 0][..],
            &[1, 0, 0, 1, 2, 3, 4, 5, 6, 2, 0xAA][..],
        ] {
            let (events, diagnostics) = decode(bytes, Some(9))?;
            check!(events.is_empty());
            check_eq!(
                (diagnostics.total, diagnostics.invalid_size, diagnostics.invalid_value),
                (1, 1, 0)
            );
            check_eq!(diagnostics.last.checked()?.kind, ScanErrorKind::InvalidSize);
        }
        Ok(())
    }

    /// A malformed second record preserves the first event and stops once without guessing a third.
    ///
    /// # Errors
    /// Returns an error for lost earlier reports or an incorrect cursor on the second record.
    #[test]
    fn malformed_second_report_preserves_valid_prefix_and_counts_one_failed_batch() -> Result<(), String> {
        let (events, diagnostics) = decode(
            &[3, 0, 0, 1, 2, 3, 4, 5, 6, 0, 0xC6, 5, 0, 6, 5, 4, 3, 2, 1, 0, 0x9E],
            Some(11),
        )?;
        check_eq!(events.len(), 1);
        check_eq!(diagnostics.total, 1);
        check_eq!(
            diagnostics.last,
            Some(ScanFailure {
                kind: ScanErrorKind::InvalidValue,
                revision: 11,
                index: 1,
                total_reports: 3,
                report_bytes: 20,
                remaining_bytes: 10,
                declared_data_len: Some(0),
                at_ms: 1234
            })
        );
        Ok(())
    }

    /// Disabled scan admission suppresses both late valid reports and malformed-batch diagnostics.
    ///
    /// # Errors
    /// Returns an error for an event or diagnostic admitted after scan cancellation.
    #[test]
    fn disabled_scan_revision_discards_late_reports_and_errors() -> Result<(), String> {
        for bytes in [&[1, 0, 0, 1, 2, 3, 4, 5, 6, 0, 0x9E][..], &[1, 5][..]] {
            let (events, diagnostics) = decode(bytes, None)?;
            check!(events.is_empty());
            check_eq!(diagnostics.total, 0);
            check_eq!(diagnostics.last, None);
        }
        Ok(())
    }

    /// Policy filtering is silent, while malformed AD payload bytes remain valid raw HCI evidence.
    ///
    /// # Errors
    /// Returns an error for an incorrectly admitted peer, lost payload or false HCI error.
    #[test]
    fn filtering_and_ad_decode_failures_are_not_hci_parse_failures() -> Result<(), String> {
        for bytes in [
            [1, 3, 0, 1, 2, 3, 4, 5, 6, 0, 0x9E],
            [1, 0, 2, 1, 2, 3, 4, 5, 6, 0, 0x9E],
        ] {
            let (events, diagnostics) = decode(&bytes, Some(1))?;
            check!(events.is_empty());
            check_eq!(diagnostics.total, 0);
        }
        let (events, diagnostics) = decode(&[1, 1, 0, 1, 2, 3, 4, 5, 6, 1, 0xFF, 0x9E], Some(1))?;
        check_eq!(events.len(), 1);
        check_eq!(diagnostics.total, 0);
        Ok(())
    }

    /// Returns one public connectable wire record without a batch count, with RSSI -94 dBm.
    /// `length` sets the one-byte payload length.
    ///
    /// `identity` sets the first wire address byte. Payload bytes are ascending modulo 256.
    fn record(
        length: u8,
        identity: u8,
    ) -> Vec<u8> {
        let mut bytes = vec![0, 0, identity, 2, 3, 4, 5, 6, length];
        bytes.extend(0..length);
        bytes.push(0xA2);
        bytes
    }

    /// Every short header prefix reports its exact size and distinguishes absent length from zero.
    ///
    /// # Errors
    /// Returns an error for incorrect remaining size or an invented payload length in a short prefix.
    #[test]
    fn short_prefixes_distinguish_absent_data_length_from_present_zero() -> Result<(), String> {
        let complete = record(0, 1);
        for length in 0..complete.len() {
            let mut bytes = vec![1];
            bytes.extend(complete.get(..length).checked()?);
            let (events, diagnostics) = decode(&bytes, Some(31))?;
            check!(events.is_empty());
            let failure = diagnostics.last.checked()?;
            check_eq!(failure.kind, ScanErrorKind::InvalidSize);
            check_eq!(
                (failure.report_bytes, failure.remaining_bytes),
                (u16::try_from(length).checked()?, u16::try_from(length).checked()?)
            );
            check_eq!(failure.declared_data_len, (length >= 9).then_some(0));
            check_eq!(
                (failure.revision, failure.index, failure.total_reports, failure.at_ms),
                (31, 0, 1, 1234)
            );
        }
        Ok(())
    }

    /// Payload lengths 0..=31 retain complete bytes; every data/RSSI truncation reports exact context.
    ///
    /// # Errors
    /// Returns an error for a malformed full record or a truncation with the wrong cursor or declared size.
    #[test]
    fn every_legal_data_length_accepts_complete_data_and_explains_every_truncation() -> Result<(), String> {
        for length in 0..=31 {
            let complete = record(length, 1);
            let mut bytes = vec![1];
            bytes.extend(&complete);
            let (events, diagnostics) = decode(&bytes, Some(1))?;
            check_eq!(events.len(), 1);
            check_eq!(diagnostics.total, 0);
            let Event::Report { report, revision: _ } = *events.first().checked()? else {
                return Err("expected a complete report".into());
            };
            check_eq!(
                report.data.as_slice(),
                complete.get(9..).checked()?.get(..usize::from(length)).checked()?
            );
            for retained in 9..complete.len() {
                let mut prefix = vec![1];
                prefix.extend(complete.get(..retained).checked()?);
                let (partial_events, partial_diagnostics) = decode(&prefix, Some(1))?;
                check!(partial_events.is_empty());
                let failure = partial_diagnostics.last.checked()?;
                check_eq!(failure.kind, ScanErrorKind::InvalidSize);
                check_eq!(
                    (failure.report_bytes, failure.remaining_bytes),
                    (u16::try_from(retained).checked()?, u16::try_from(retained).checked()?)
                );
                check_eq!(failure.declared_data_len, Some(length));
            }
        }
        Ok(())
    }

    /// Two valid records remain delivered when a later record fails, with the remaining cursor intact.
    ///
    /// # Errors
    /// Returns an error for a lost valid prefix or incorrect cursor in the third record.
    #[test]
    fn later_failure_retains_multiple_prior_reports_and_exact_remaining_bytes() -> Result<(), String> {
        let mut bytes = vec![4];
        bytes.extend(record(0, 1));
        bytes.extend(record(31, 2));
        bytes.extend(record(7, 3).get(..12).checked()?);
        let (events, diagnostics) = decode(&bytes, Some(42))?;
        check_eq!(events.len(), 2);
        check_eq!(diagnostics.total, 1);
        let failure = diagnostics.last.checked()?;
        check_eq!((failure.report_bytes, failure.remaining_bytes), (63, 12));
        check_eq!(failure.declared_data_len, Some(7));
        check_eq!((failure.index, failure.total_reports), (2, 4));
        Ok(())
    }

    /// Seven records filling the 255-byte HCI parameter limit preserve every address and payload size.
    ///
    /// # Errors
    /// Returns an error for a shifted HCI parameter limit, lost address or incorrect payload length.
    #[test]
    fn maximum_legal_event_batch_preserves_all_records_and_no_failure() -> Result<(), String> {
        let lengths = [31, 31, 31, 31, 31, 28, 0];
        let mut bytes = vec![u8::try_from(lengths.len()).checked()?];
        for (index, length) in lengths.into_iter().enumerate() {
            bytes.extend(record(length, u8::try_from(index).checked()?));
        }
        check_eq!(
            bytes.len().checked_add(1).checked()?,
            255,
            "subevent plus batch fills the HCI parameter limit"
        );
        let (events, diagnostics) = decode(&bytes, Some(1))?;
        check_eq!(events.len(), lengths.len());
        check_eq!(diagnostics.total, 0);
        for (index, event) in events.iter().enumerate() {
            let Event::Report { report, revision: _ } = *event else {
                return Err("missing report".into());
            };
            check_eq!(
                report.data.as_slice().len(),
                usize::from(*lengths.get(index).checked()?)
            );
            check_eq!(*report.peer.address.get(5).checked()?, u8::try_from(index).checked()?);
        }
        Ok(())
    }

    /// A missing declared record fails once at its cursor after preserving earlier reports.
    ///
    /// # Errors
    /// Returns an error for a lost prefix or an incorrect cursor when fewer records arrive than declared.
    #[test]
    fn missing_declared_reports_retain_prefix_and_failure_cursor() -> Result<(), String> {
        for suffix in [Vec::new(), vec![0]] {
            let bytes = [vec![2], record(0, 1), suffix.clone()].concat();
            let (events, diagnostics) = decode(&bytes, Some(1))?;
            check_eq!(events.len(), 1);
            check_eq!(diagnostics.total, 1);
            let failure = diagnostics.last.checked()?;
            check_eq!(failure.kind, ScanErrorKind::InvalidSize);
            check_eq!((failure.index, failure.total_reports), (1, 2));
            check_eq!(failure.remaining_bytes, u16::try_from(suffix.len()).checked()?);
            check_eq!(failure.declared_data_len, None);
        }
        Ok(())
    }

    /// The maximum legal count fits within the event envelope with empty payloads.
    ///
    /// # Errors
    /// Returns an error for a dropped record or a false limit violation at the maximum count.
    #[test]
    fn twenty_five_empty_reports_are_admitted() -> Result<(), String> {
        let mut bytes = vec![25];
        for identity in 0..25 {
            bytes.extend(record(0, identity));
        }
        let (events, diagnostics) = decode(&bytes, Some(1))?;
        check_eq!(events.len(), 25);
        check_eq!(diagnostics.total, 0);
        Ok(())
    }

    /// Reserved report counts never admit records or silently look like an empty healthy batch.
    ///
    /// # Errors
    /// Returns an error for false success or an invented record for a reserved report count.
    #[test]
    fn reserved_report_counts_are_counted_as_invalid_batches() -> Result<(), String> {
        for count in [0, 26, u8::MAX] {
            for suffix in [Vec::new(), record(0, 1)] {
                let bytes = [vec![count], suffix].concat();
                let (events, diagnostics) = decode(&bytes, Some(7))?;
                check!(events.is_empty());
                check_eq!(diagnostics.total, 1, "reserved count {count}");
                check_eq!(diagnostics.invalid_value, 1);
                let failure = diagnostics.last.checked()?;
                check_eq!((failure.index, failure.total_reports), (0, count));
                check_eq!(failure.declared_data_len, None);
            }
        }
        Ok(())
    }

    /// Extra bytes after the declared reports are not transport padding; retain the valid prefix.
    ///
    /// # Errors
    /// Returns an error for a lost prefix or a spurious report decoded from trailing bytes.
    #[test]
    fn trailing_report_bytes_are_counted_without_inventing_another_report() -> Result<(), String> {
        for suffix in [vec![0], vec![0xFF], record(0, 2)] {
            let bytes = [vec![1], record(0, 1), suffix.clone()].concat();
            let (events, diagnostics) = decode(&bytes, Some(7))?;
            check_eq!(events.len(), 1);
            check_eq!(diagnostics.total, 1, "trailing {suffix:?}");
            check_eq!(diagnostics.invalid_size, 1);
            let failure = diagnostics.last.checked()?;
            check_eq!(failure.remaining_bytes, u16::try_from(suffix.len()).checked()?);
            check_eq!((failure.index, failure.total_reports), (1, 1));
            check_eq!(failure.declared_data_len, None);
        }
        Ok(())
    }

    /// Reserved legacy payload lengths fail before publication while valid earlier reports survive.
    ///
    /// # Errors
    /// Returns an error if the decoder accepts an oversized payload or loses the earlier valid report.
    #[test]
    fn oversized_legacy_data_length_is_rejected_after_the_valid_prefix() -> Result<(), String> {
        for length in [32, 64, 255] {
            let bytes = [vec![2], record(0, 1), record(length, 2)].concat();
            let (events, diagnostics) = decode(&bytes, Some(7))?;
            check_eq!(events.len(), 1);
            check_eq!(diagnostics.invalid_value, 1);
            let failure = diagnostics.last.checked()?;
            check_eq!((failure.index, failure.total_reports), (1, 2));
            check_eq!(failure.declared_data_len, Some(length));
        }
        Ok(())
    }

    /// The full-batch callback forwards once to legacy iterator handlers without dropping valid records.
    ///
    /// # Errors
    /// Returns an error for invalid fixture encoding or changed callback and record counts.
    #[test]
    fn full_report_callback_preserves_existing_iterator_only_handlers() -> Result<(), String> {
        use core::cell::Cell;

        use trouble_host::prelude::EventHandler;
        /// Iterator-only handler observing the default full-batch compatibility adapter.
        struct LegacyHandler {
            /// Number of callback invocations.
            calls: Cell<usize>,
            /// Successfully decoded entries in the most recent callback.
            entries: Cell<usize>,
            /// Parse failures across all invocations.
            failures: Cell<usize>,
        }
        impl EventHandler for LegacyHandler {
            /// Consumes `reports`, counting successful entries and recording one callback invocation.
            fn on_adv_reports(
                &self,
                reports: LeAdvReportsIter<'_>,
            ) {
                self.calls.set(self.calls.get().strict_add(1));
                self.entries.set(0);
                for report in reports {
                    let counter = if report.is_ok() { &self.entries } else { &self.failures };
                    counter.set(counter.get().strict_add(1));
                }
            }
        }
        let handler = LegacyHandler {
            calls: Cell::new(0),
            entries: Cell::new(0),
            failures: Cell::new(0),
        };
        let bytes = [vec![2], record(0, 1), record(31, 2)].concat();
        handler.on_adv_report_data(LeAdvReports::from_hci_bytes_complete(&bytes).checked()?);
        check_eq!(handler.calls.get(), 1);
        check_eq!(handler.entries.get(), 2);
        check_eq!(handler.failures.get(), 0);
        Ok(())
    }
}
