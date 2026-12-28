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
//! Packet provenance, repeated GATT instances and bounded standard-read evidence regressions.
#[cfg(test)]
#[path = "../../dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Packet provenance, repeated GATT instances and bounded standard-read evidence regressions.
    use dashboard_core::discovery::*;

    use super::checks::{Checked as _, check, check_eq};

    /// Parses synthetic `value` as a little-endian 16-bit UUID.
    ///
    /// # Errors
    /// Returns the fixture position if a two-byte UUID is rejected.
    fn uuid(value: u16) -> Result<Uuid, String> { Uuid::from_wire(&value.to_le_bytes()).checked() }

    #[test]
    /// Verifies advertisement replacement preserves scan-response bytes/time/RSSI independently.
    ///
    /// # Errors
    /// Replacement changes the response bytes or its timestamp and RSSI, or loses directed-report metadata.
    fn updating_one_packet_does_not_retimestamp_the_other() -> Result<(), String> {
        let peer = Peer {
            address: [1, 2, 3, 4, 5, 6],
            random: false,
        };
        let mut catalog = Catalog::new();
        catalog.observe(Advertisement::new(peer, ReportKind::Connectable, -50, &[2, 1, 6], 10));
        catalog.observe(Advertisement::new(
            peer,
            ReportKind::ScanResponse,
            -60,
            &[2, 9, b'A'],
            20,
        ));
        catalog.observe(Advertisement::new(peer, ReportKind::Directed, 127, &[], 30));
        let device = catalog.devices().first().checked()?;
        check_eq!(device.advertisement_meta.checked()?.at_ms, 30);
        check_eq!(device.advertisement_meta.checked()?.rssi, None);
        check_eq!(device.advertisement_meta.checked()?.kind, ReportKind::Directed);
        check_eq!(device.response_meta.checked()?.at_ms, 20);
        check_eq!(device.response_meta.checked()?.rssi, Some(-60));
        check_eq!(device.response.as_slice(), &[2, 9, b'A']);
        Ok(())
    }

    #[test]
    /// Retains protected-read results separately for repeated DIS instances with exact handles/error/timing.
    ///
    /// # Errors
    /// Repeated Device Information services lose distinct handles, ATT protection or elapsed time.
    fn repeated_dis_instances_retain_separate_handle_values_and_exact_errors() -> Result<(), String> {
        let mut inspection = Inspection::new();
        for start in [1, 10] {
            inspection.accept(InspectionItem::Service(Service {
                start,
                end: start + 5,
                uuid: uuid(0x180A)?,
            }));
            inspection.accept(InspectionItem::Characteristic(Characteristic {
                service_start: start,
                declaration: start + 1,
                handle: start + 2,
                properties: 2,
                uuid: uuid(0x2A29)?,
            }));
            inspection.accept(InspectionItem::Value(InfoValue {
                service_start: start,
                handle: start + 2,
                uuid: 0x2A29,
                value: Payload::empty(),
                result: ReadResult::Protected,
                failure: Some(FailureReason::Att(0x05)),
                elapsed_ms: 37,
            }));
        }
        check_eq!(inspection.values.len(), 2);
        check_eq!(inspection.values.first().checked()?.handle, 3);
        check_eq!(inspection.values.get(1).checked()?.handle, 12);
        check_eq!(inspection.values.get(1).checked()?.failure, Some(FailureReason::Att(5)));
        check_eq!(inspection.values.get(1).checked()?.elapsed_ms, 37);
        Ok(())
    }

    /// A late declaration may follow a descriptor, but must never reassign one.
    /// Both arrival orders reject the conflicting record and keep the first evidence.
    ///
    /// # Errors
    /// Either arrival order reassigns descriptor ownership or corrupts the first characteristic.
    #[test]
    fn descriptor_ownership_is_stable_across_out_of_order_characteristics() -> Result<(), String> {
        let service = Service {
            start: 1,
            end: 12,
            uuid: uuid(0x1801)?,
        };
        let first = Characteristic {
            service_start: 1,
            declaration: 2,
            handle: 3,
            properties: 2,
            uuid: uuid(0x2A05)?,
        };
        let descriptor = Descriptor {
            service_start: 1,
            characteristic_handle: 3,
            handle: 7,
            uuid: uuid(0x2901)?,
        };
        let mut inspection = Inspection::new();
        for (declaration, handle) in [(4, 5), (5, 7), (7, 8), (8, 9)] {
            let next = Characteristic {
                declaration,
                handle,
                ..first
            };
            let conflict = declaration <= descriptor.handle;
            for descriptor_first in [true, false] {
                inspection.clear();
                inspection.accept(InspectionItem::Service(service));
                inspection.accept(InspectionItem::Characteristic(first));
                let mut events = [
                    InspectionItem::Descriptor(descriptor),
                    InspectionItem::Characteristic(next),
                ];
                if !descriptor_first {
                    events.reverse();
                }
                for event in events {
                    inspection.accept(event);
                }
                check_eq!(
                    inspection.malformed,
                    u32::from(conflict),
                    "declaration {declaration}, descriptor first {descriptor_first}"
                );
                check_eq!(
                    inspection.descriptors.contains(&descriptor),
                    !conflict || descriptor_first,
                    "retain only an admitted descriptor"
                );
                check_eq!(
                    inspection.characteristics.contains(&next),
                    !conflict || !descriptor_first,
                    "retain only an admitted declaration"
                );
                check_eq!(inspection.characteristics.first(), Some(&first), "preserve the owner");
            }
        }
        Ok(())
    }

    #[test]
    /// Checks descriptor ranges require complete next-declaration knowledge and never wrap a final handle.
    ///
    /// # Errors
    /// A descriptor crosses a declaration or service boundary, wraps or accepts an invalid owner.
    fn descriptor_ranges_end_before_the_next_declaration_and_never_wrap() -> Result<(), String> {
        let service = Service {
            start: 1,
            end: 0xFFFF,
            uuid: uuid(0x1801)?,
        };
        let rows = [
            Characteristic {
                service_start: 1,
                declaration: 2,
                handle: 3,
                properties: 32,
                uuid: uuid(0x2A05)?,
            },
            Characteristic {
                service_start: 1,
                declaration: 7,
                handle: 8,
                properties: 2,
                uuid: uuid(0x2B2A)?,
            },
        ];
        check_eq!(descriptor_range(service, &rows, 0, true), Some((4, 6)));
        check_eq!(descriptor_range(service, &rows, 1, false), None);
        check_eq!(descriptor_range(service, &rows, 1, true), Some((9, 0xFFFF)));
        let final_row = Characteristic {
            handle: 0xFFFF,
            declaration: 0xFFFE,
            ..rows[1]
        };
        check_eq!(descriptor_range(service, &[final_row], 0, true), None);
        let [owner, following] = rows;
        for invalid in [
            Characteristic {
                declaration: 1,
                ..owner
            },
            Characteristic { handle: 2, ..owner },
            Characteristic { handle: 1, ..owner },
        ] {
            check_eq!(
                descriptor_range(service, &[invalid, following], 0, true),
                None,
                "invalid owner"
            );
        }
        let short = Service { end: 7, ..service };
        check_eq!(
            descriptor_range(short, &rows, 0, true),
            None,
            "next value exceeds service"
        );
        check_eq!(
            descriptor_range(service, &rows, usize::MAX, true),
            None,
            "invalid index"
        );
        check_eq!(
            descriptor_range(
                Service { start: 0, ..service },
                &[Characteristic {
                    service_start: 0,
                    ..owner
                }],
                0,
                true
            ),
            None,
            "zero service handle"
        );
        Ok(())
    }

    #[test]
    /// Checks service/read-property allowlists and exact fixed-width standard characteristic lengths.
    ///
    /// # Errors
    /// A service or property escapes the read policy, or a fixed-length value accepts adjacent sizes.
    fn standard_reads_are_service_scoped_and_binary_lengths_are_validated() -> Result<(), String> {
        check!(may_read(uuid(0x1800)?, uuid(0x2A00)?, 2));
        check!(may_read(uuid(0x1800)?, uuid(0x2A01)?, 2));
        check!(may_read(uuid(0x1800)?, uuid(0x2A04)?, 2));
        check!(may_read(uuid(0x1801)?, uuid(0x2B2A)?, 2));
        for (service, characteristic, props) in [(0xFFF1, 0x2A29, 2), (0x180A, 0x2A00, 2), (0x1800, 0x2A01, 8)] {
            check!(!may_read(uuid(service)?, uuid(characteristic)?, props));
        }
        for (id, length) in [(0x2A01, 2), (0x2A04, 8), (0x2A23, 8), (0x2A50, 7), (0x2B2A, 16)] {
            check!(info_length_valid(id, length));
            check!(!info_length_valid(id, length - 1));
            check!(!info_length_valid(id, length + 1));
        }
        Ok(())
    }

    /// Every byte of the Bluetooth base and both high assigned-number bytes
    /// matter. Return success only when the two assigned-number positions may vary.
    ///
    /// # Errors
    /// Returns the first invalid accepted width or incorrect alias conversion.
    #[test]
    fn short_uuid_requires_the_complete_wire_alias() -> Result<(), &'static str> {
        let wire = [
            0xFB, 0x34, 0x9B, 0x5F, 0x80, 0, 0, 0x80, 0, 0x10, 0, 0, 0x29, 0x2A, 0, 0,
        ];
        for width in 0_usize..=17 {
            let data = [0_u8; 17];
            let input = data.get(..width).ok_or("test width out of bounds")?;
            if Uuid::from_wire(input).is_some() != matches!(width, 2 | 4 | 16) {
                return Err("unsupported UUID width accepted or supported width lost");
            }
        }
        for (index, _) in wire.iter().enumerate() {
            let mut candidate = wire;
            *candidate.get_mut(index).ok_or("missing byte")? ^= 1;
            let short = Uuid::from_wire(&candidate).ok_or("valid alias size rejected")?.short();
            let expected = match index {
                12 => Some(0x2A28),
                13 => Some(0x2B29),
                _ => None,
            };
            if short != expected {
                return Err("non-base alias or wrong assigned number");
            }
        }
        if Uuid::from_wire(&[0xAA, 0xBB, 1, 0]).and_then(Uuid::short).is_some() {
            return Err("32-bit vendor UUID misclassified");
        }
        Ok(())
    }

    /// Returns success when evidence starts reject early or repeated timestamps
    /// without resetting active rows or advancing inventory on malformed updates.
    ///
    /// # Errors
    /// Returns a description of a changed start time, wrong counter or cleanup leak.
    #[test]
    fn evidence_starts_are_ordered_and_bound_to_one_inspection() -> Result<(), &'static str> {
        let mut inspection = Inspection::new();
        let collect = |at_ms| InspectionItem::Collection(collection::Update::Start { at_ms });
        let identify = |at_ms| InspectionItem::Identity(identity::Update::Start { at_ms });
        for start in [collect(10), identify(10)] {
            inspection.accept_ref(&start);
        }
        inspection.started_at_ms = Some(10);
        for start in [
            collect(9),
            identify(9),
            collect(10),
            identify(11),
            collect(12),
            identify(12),
        ] {
            inspection.accept(start);
        }
        if inspection.malformed != 6
            || inspection.omitted != 0
            || inspection
                .collection
                .as_ref()
                .map(|record| record.summary().started_at_ms)
                != Some(10)
            || inspection
                .identity
                .as_ref()
                .map(|record| record.metadata().started_at_ms)
                != Some(11)
        {
            return Err("accepted invalid starts or replaced initial time");
        }
        inspection.malformed = u32::MAX;
        inspection.accept(identify(11));
        if inspection.malformed != u32::MAX || inspection.complete {
            return Err("invalid transition wrapped a counter or completed the inventory");
        }
        inspection.clear();
        if inspection.collection.is_some()
            || inspection.identity.is_some()
            || inspection.started_at_ms.is_some()
            || inspection.malformed != 0
            || inspection.cleanup_complete
        {
            return Err("clear left an active attempt or invented cleanup");
        }
        Ok(())
    }
}
