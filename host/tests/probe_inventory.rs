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
//! Real inventory orchestration against a scripted read-only client, including capacity, cancellation and partial
//! evidence.

#[path = "../../firmware/ble-probe/src/errors.rs"]
mod errors;
#[path = "../../firmware/ble-probe/src/inventory.rs"]
mod inventory;

use core::ops::ControlFlow;
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use std::cell::{Cell, RefCell};

use dashboard_core::discovery::{Event, FailureReason, InspectionItem, InventoryStage, Service, Uuid as ProbeUuid};
use trouble_host::prelude::Uuid;

use self::inventory::InventoryClient;

/// Recorded ATT procedure intent; no transport is attached.
#[derive(Debug, PartialEq)]
enum Request {
    /// Read-by-type request with inclusive handle bounds and a short UUID.
    Type(
        /// First requested handle.
        u16,
        /// Last requested handle.
        u16,
        /// 16-bit attribute UUID.
        u16,
    ),
    /// Find-information request over inclusive handles.
    Find(
        /// First requested handle.
        u16,
        /// Last requested handle.
        u16,
    ),
    /// Read of one value handle.
    Read(
        /// Requested attribute handle.
        u16,
    ),
}

/// Arbitrary service adapter order preserves each service's final descriptor range.
#[test]
fn adapter_service_order_keeps_every_descriptor_range() {
    let mut fixture = Fixture::default();
    // Exercise arbitrary adapter order independently of the ATT client.
    for start in [1, 21, 11] {
        fixture.service(start, start + 9, 0xFFF0);
        fixture.characteristic(start + 1, 0xFFF1, false);
    }
    fixture.descriptors = vec![4, 14, 24];
    let (result, events) = run(&fixture);
    assert_eq!(result, Ok(false));
    for (from, to) in [(4, 10), (14, 20), (24, 30)] {
        assert!(
            fixture.calls.borrow().contains(&Request::Find(from, to)),
            "missing descriptor query {from}..{to}; calls={:?}",
            fixture.calls.borrow()
        );
    }
    assert!(complete(&events, InventoryStage::Descriptors));
}

/// All 24 service slots retain independent characteristic slices even with empty services and reverse order.
#[test]
fn all_service_slots_keep_empty_and_multi_characteristic_ranges_separate() {
    let mut fixture = Fixture::default();
    for index in (0..24).rev() {
        let start = 1 + index * 10;
        fixture.service(start, start + 9, 0xFFF0);
        if index % 3 == 0 {
            fixture.characteristic(start + 1, 0xFFF1, false);
            fixture.characteristic(start + 5, 0xFFF2, false);
        }
    }
    let (result, events) = run(&fixture);
    assert_eq!(result, Ok(false));
    let finds: Vec<_> = fixture
        .calls
        .borrow()
        .iter()
        .filter_map(|call| {
            match call {
                Request::Find(from, to) => Some((*from, *to)),
                _ => None,
            }
        })
        .collect();
    let expected: Vec<_> = (0..24)
        .rev()
        .filter(|index| index % 3 == 0)
        .flat_map(|index| {
            let start = 1 + index * 10;
            [(start + 3, start + 4), (start + 7, start + 9)]
        })
        .collect();
    assert_eq!(finds, expected);
    assert!(complete(&events, InventoryStage::Descriptors));
}

/// Hitting 64 characteristics cannot invent descriptor queries for an unvisited later service.
#[test]
fn capacity_at_service_boundary_never_queries_unvisited_service_rows() {
    let mut fixture = Fixture::default();
    fixture.service(100, 300, 0xFFF0);
    for index in 0..64 {
        fixture.characteristic(101 + index * 3, 0xFFF1, false);
    }
    fixture.service(1, 20, 0xFFF0);
    fixture.characteristic(2, 0xFFF1, false);
    let (result, events) = run(&fixture);
    assert_eq!(result, Ok(true));
    assert!(
        !fixture
            .calls
            .borrow()
            .iter()
            .any(|call| matches!(call, Request::Find(from, _) if *from < 100))
    );
    assert!(fixture.calls.borrow().contains(&Request::Find(292, 300)));
    assert!(!complete(&events, InventoryStage::Descriptors));
}
/// Scripted service/declaration/read rows and operation tracing with optional suspension or failure injection.
#[derive(Default)]
struct Fixture {
    /// Service ranges in deliberately unconstrained adapter order.
    services: Vec<Service>,
    /// Declaration handle/raw ATT value pairs, including malformed test bytes.
    declarations: Vec<(u16, Vec<u8>)>,
    /// Descriptor handles returned as CCCD UUIDs.
    descriptors: Vec<u16>,
    /// Per-handle bytes or exact failure returned by reads.
    values: Vec<(u16, Result<Vec<u8>, FailureReason>)>,
    /// Database Hash handle/value returned by its UUID procedure; none is ATT Attribute Not Found.
    hash: Option<(u16, Vec<u8>)>,
    /// Inject a driver violating the bounded read contract, before any follow-up read.
    oversized_count: bool,
    /// Report a callback break that never occurred.
    unexpected_break: bool,
    /// Invert the completion bit from a descriptor walk, without changing its callbacks.
    wrong_descriptor_stop: bool,
    /// Ordered procedure requests observed so far.
    calls: RefCell<Vec<Request>>,
    /// Fail after delivering this descriptor handle; none permits normal completion.
    descriptor_error_after: Option<u16>,
    /// Suspend service discovery indefinitely until the operation is dropped.
    services_pending: Cell<bool>,
    /// Count service-operation guards dropped by normal completion or cancellation.
    services_dropped: Cell<usize>,
    /// Service discovery failure injected before output mutation.
    services_error: Option<FailureReason>,
}
impl Fixture {
    /// Appends short `uuid` service over inclusive `start`..=`end`; range validity is deliberately left to the fixture.
    fn service(
        &mut self,
        start: u16,
        end: u16,
        uuid: u16,
    ) {
        self.services.push(Service {
            start,
            end,
            uuid: ProbeUuid::from_wire(&uuid.to_le_bytes()).unwrap(),
        });
    }

    /// Appends a declaration at `declaration`, value handle one later, short `uuid` and optional `readable` property.
    /// Panics on handle overflow in checked builds; callers provide nonterminal declaration handles.
    fn characteristic(
        &mut self,
        declaration: u16,
        uuid: u16,
        readable: bool,
    ) {
        let handle = declaration + 1;
        let [lo, hi] = handle.to_le_bytes();
        let [ulo, uhi] = uuid.to_le_bytes();
        self.declarations
            .push((declaration, vec![if readable { 2 } else { 0 }, lo, hi, ulo, uhi]));
    }
}
impl InventoryClient for Fixture {
    /// Already decoded service rows supplied directly to the production orchestrator.
    type Service = Service;

    /// Replaces `output` from scripted rows and returns success or the configured pre-mutation failure.
    /// Pending mode awaits forever; dropping the operation increments the completion guard exactly once.
    async fn services(
        &self,
        output: &mut heapless::Vec<Service, 24>,
    ) -> Result<(), FailureReason> {
        /// Counts service-operation cleanup on return and cancellation.
        struct Finished<'a>(
            /// Borrowed cleanup counter; fixture keeps it alive through the future.
            &'a Cell<usize>,
        );
        impl Drop for Finished<'_> {
            /// Increments the fixture cleanup counter on normal return or future cancellation.
            fn drop(&mut self) { self.0.set(self.0.get() + 1); }
        }
        let _finished = Finished(&self.services_dropped);
        if self.services_pending.get() {
            core::future::pending::<()>().await;
        }
        if let Some(reason) = self.services_error {
            return Err(reason);
        }
        output.clear();
        output.extend(self.services.iter().copied());
        Ok(())
    }

    /// Records `uuid` and inclusive `start`..=`end`, delivering declaration rows to `callback` until it breaks.
    /// Returns Some on break, None on exhaustion or ATT0x0A for absent hash; panics for unsupported UUIDs.
    /// The hash fixture intentionally forwards its stored handle unfiltered to exercise provenance rejection.
    async fn read_by_type(
        &self,
        start: u16,
        end: u16,
        uuid: &Uuid,
        mut callback: impl FnMut(u16, &[u8]) -> ControlFlow<()>,
    ) -> Result<Option<()>, FailureReason> {
        let uuid = u16::from_le_bytes(uuid.as_raw().try_into().unwrap());
        self.calls.borrow_mut().push(Request::Type(start, end, uuid));
        if self.unexpected_break {
            return Ok(Some(()));
        }
        let rows = if uuid == 0x2803 {
            &self.declarations
        } else {
            assert_eq!(uuid, 0x2B2A, "no unapproved UUID request");
            if let Some((handle, bytes)) = &self.hash {
                return Ok(callback(*handle, bytes).break_value());
            }
            return Err(FailureReason::Att(0x0A));
        };
        for (handle, bytes) in rows {
            if (start..=end).contains(handle) && callback(*handle, bytes).is_break() {
                return Ok(Some(()));
            }
        }
        Ok(None)
    }

    /// Records inclusive `start`..=`end` and emits matching descriptor handles/CCCD UUIDs to `callback`.
    /// Returns Some on break, None on exhaustion, or the injected error after delivering its retained prefix.
    async fn find_information(
        &self,
        start: u16,
        end: u16,
        mut callback: impl FnMut(u16, Uuid) -> ControlFlow<()>,
    ) -> Result<Option<()>, FailureReason> {
        self.calls.borrow_mut().push(Request::Find(start, end));
        for &handle in &self.descriptors {
            if (start..=end).contains(&handle) {
                if callback(handle, Uuid::new_short(0x2902)).is_break() {
                    return Ok((!self.wrong_descriptor_stop).then_some(()));
                }
                if self.descriptor_error_after == Some(handle) {
                    return Err(FailureReason::UnexpectedResponse);
                }
            }
        }
        Ok(self.wrong_descriptor_stop.then_some(()))
    }

    /// Records `handle`, copying the scripted value (default ASCII x) into bounded `bytes`.
    /// Returns copied prefix length or scripted failure before copying; a full buffer may truncate the value.
    async fn read_handle(
        &self,
        handle: u16,
        bytes: &mut [u8],
    ) -> Result<usize, FailureReason> {
        self.calls.borrow_mut().push(Request::Read(handle));
        if self.oversized_count {
            return Ok(usize::MAX);
        }
        let value = self
            .values
            .iter()
            .find(|(h, _)| *h == handle)
            .map(|(_, v)| v.clone())
            .unwrap_or(Ok(vec![b'x']))?;
        let count = value.len().min(bytes.len());
        bytes[..count].copy_from_slice(&value[..count]);
        Ok(count)
    }
}

/// Cancelling suspended service discovery drops its borrowed operation once and emits no events or follow-up queries.
#[test]
fn cancelled_service_discovery_drops_borrowed_operation_without_publishing_or_querying() {
    let mut fixture = Fixture::default();
    fixture.service(1, 5, 0xFFF0);
    fixture.characteristic(2, 0xFFF1, false);
    fixture.services_pending.set(true);
    let events = RefCell::new(Vec::new());
    let emit = async |event| events.borrow_mut().push(event);
    {
        let mut future = pin!(inventory::inventory(&fixture, 7, &emit));
        assert!(
            future
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
        assert_eq!(fixture.services_dropped.get(), 0);
        assert!(events.borrow().is_empty());
        assert!(fixture.calls.borrow().is_empty());
    }
    assert_eq!(fixture.services_dropped.get(), 1);
    fixture.services_pending.set(false);
    let (result, events) = run(&fixture);
    assert_eq!(result, Ok(false));
    assert!(complete(&events, InventoryStage::Services));
    assert_eq!(fixture.services_dropped.get(), 2);
}

/// Service hardware failure keeps its original code/stage/timing and prevents all later operations.
#[test]
fn service_error_has_original_stage_and_stops_before_later_operations() {
    let fixture = Fixture {
        services_error: Some(FailureReason::Hardware(0xE1)),
        ..Fixture::default()
    };
    let (result, events) = run(&fixture);
    let failure = result.unwrap_err();
    assert_eq!(failure.stage, dashboard_core::discovery::FailureStage::Services);
    assert_eq!(failure.reason, FailureReason::Hardware(0xE1));
    assert!(failure.elapsed_ms.is_some());
    assert!(events.is_empty());
    assert!(fixture.calls.borrow().is_empty());
    assert_eq!(fixture.services_dropped.get(), 1);
}
/// Polls production inventory once with synchronous `fixture` and revision 7.
/// Returns capacity-or-failure result plus emitted prefix; panics if the scripted operation unexpectedly suspends.
fn run(fixture: &Fixture) -> (Result<bool, dashboard_core::discovery::InspectionFailure>, Vec<Event>) {
    let events = RefCell::new(Vec::new());
    let emit = async |event| events.borrow_mut().push(event);
    let result = {
        let mut future = pin!(inventory::inventory(fixture, 7, &emit));
        match future.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(result) => result,
            Poll::Pending => panic!("synchronous fixture unexpectedly pending"),
        }
    };
    (result, events.into_inner())
}
/// Returns whether `events` contain revision 7's completion marker for `expected` inventory stage.
fn complete(
    events: &[Event],
    expected: InventoryStage,
) -> bool {
    events.iter().any(|event| matches!(event, Event::Item { revision: 7, item: InspectionItem::StageComplete(stage) } if *stage == expected))
}
/// Sixteen-read capacity cannot hide later descriptor enumeration or completed characteristic/descriptor stages.
#[test]
fn read_capacity_does_not_hide_final_descriptor_ranges_or_completed_discovery() {
    let mut fixture = Fixture::default();
    fixture.service(1, 60, 0x180A);
    for i in 0..17 {
        fixture.characteristic(2 + i * 3, 0x2A29, true);
    }
    fixture.service(70, 80, 0xFFF0);
    fixture.characteristic(71, 0xFFF1, false);
    let (result, events) = run(&fixture);
    assert_eq!(result, Ok(true));
    assert!(
        fixture.calls.borrow().contains(&Request::Find(73, 80)),
        "unrelated read-list capacity must not hide the later service's final descriptors"
    );
    assert!(complete(&events, InventoryStage::Characteristics));
    assert!(complete(&events, InventoryStage::Descriptors));
    assert!(!complete(&events, InventoryStage::Reads));
    assert_eq!(
        fixture
            .calls
            .borrow()
            .iter()
            .filter(|r| matches!(r, Request::Read(_)))
            .count(),
        16
    );
}
/// Descriptor capacity retains exactly 128 rows without erasing completed characteristic or empty-read stages.
#[test]
fn descriptor_capacity_does_not_hide_completed_characteristics_or_empty_reads() {
    let mut fixture = Fixture::default();
    fixture.service(1, 200, 0xFFF0);
    fixture.characteristic(2, 0xFFF1, false);
    fixture.descriptors = (4..132).collect();
    fixture.service(210, 220, 0xFFF2);
    fixture.characteristic(211, 0xFFF3, false);
    let (result, events) = run(&fixture);
    assert_eq!(result, Ok(true));
    assert!(complete(&events, InventoryStage::Characteristics));
    assert!(!complete(&events, InventoryStage::Descriptors));
    assert!(complete(&events, InventoryStage::Reads));
    assert_eq!(
        events
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    Event::Item {
                        item: InspectionItem::Descriptor(_),
                        ..
                    }
                )
            })
            .count(),
        128
    );
}
/// Standard values retain exact ATT outcomes; Database Hash uses the UUID procedure and never direct handle read.
#[test]
fn standard_values_preserve_exact_att_outcomes_and_hash_uses_uuid_procedure() {
    let mut fixture = Fixture::default();
    fixture.service(1, 7, 0x1800);
    fixture.characteristic(2, 0x2A01, true);
    fixture.characteristic(5, 0x2A00, true);
    fixture.service(10, 14, 0x1801);
    fixture.characteristic(11, 0x2B2A, true);
    fixture.values = vec![
        (3, Ok(vec![0xAB])),
        (
            6,
            Err(errors::failure_reason::<()>(trouble_host::BleHostError::BleHost(
                trouble_host::Error::Att(trouble_host::att::AttErrorCode::INSUFFICIENT_AUTHENTICATION),
            ))),
        ),
    ];
    fixture.hash = Some((12, (0..16).collect()));
    let (result, events) = run(&fixture);
    assert_eq!(result, Ok(false));
    let values: Vec<_> = events
        .iter()
        .filter_map(|e| {
            match e {
                Event::Item {
                    item: InspectionItem::Value(v),
                    ..
                } => Some(v),
                _ => None,
            }
        })
        .collect();
    assert_eq!(values.len(), 3);
    assert_eq!(values[0].value.as_slice(), &[0xAB]);
    assert_eq!(values[0].result, dashboard_core::discovery::ReadResult::Ok);
    assert_eq!(values[1].failure, Some(FailureReason::Att(0x05)));
    assert_eq!(values[1].result, dashboard_core::discovery::ReadResult::Protected);
    assert_eq!(values[2].value.as_slice(), &(0..16).collect::<Vec<_>>());
    assert!(fixture.calls.borrow().contains(&Request::Type(1, u16::MAX, 0x2B2A)));
    assert!(!fixture.calls.borrow().contains(&Request::Read(12)));
    assert!(complete(&events, InventoryStage::Reads));
}

/// Eight-row descriptor batches resume after the last retained handle without loss or duplicate emission.
#[test]
fn descriptor_batches_resume_after_last_retained_handle_without_duplicates() {
    let mut fixture = Fixture::default();
    fixture.service(1, 14, 0xFFF0);
    fixture.characteristic(2, 0xFFF1, false);
    fixture.descriptors = (4..=12).collect();
    let (result, events) = run(&fixture);
    assert_eq!(result, Ok(false));
    let retained: Vec<_> = events
        .iter()
        .filter_map(|e| {
            match e {
                Event::Item {
                    item: InspectionItem::Descriptor(d),
                    ..
                } => Some(d.handle),
                _ => None,
            }
        })
        .collect();
    assert_eq!(retained, fixture.descriptors);
    let calls = fixture.calls.borrow();
    assert!(calls.contains(&Request::Find(4, 14)));
    assert!(calls.contains(&Request::Find(12, 14)));
    assert_eq!(calls.iter().filter(|r| matches!(r, Request::Find(..))).count(), 2);
}
/// Descriptor failure retains emitted prefix/range and completed characteristics, then prevents value reads.
#[test]
fn descriptor_error_retains_prefix_and_completed_characteristics_without_reading_values() {
    let mut fixture = Fixture::default();
    fixture.service(1, 20, 0x180A);
    fixture.characteristic(2, 0x2A29, true);
    fixture.descriptors = vec![4, 5];
    fixture.descriptor_error_after = Some(5);
    let (result, events) = run(&fixture);
    let failure = result.unwrap_err();
    assert_eq!(failure.stage, dashboard_core::discovery::FailureStage::Descriptors);
    assert_eq!(failure.reason, FailureReason::UnexpectedResponse);
    assert_eq!(failure.range, Some((4, 20)));
    assert!(complete(&events, InventoryStage::Characteristics));
    assert!(!complete(&events, InventoryStage::Descriptors));
    assert!(!complete(&events, InventoryStage::Reads));
    assert_eq!(
        events
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    Event::Item {
                        item: InspectionItem::Descriptor(_),
                        ..
                    }
                )
            })
            .count(),
        2
    );
    assert!(!fixture.calls.borrow().iter().any(|r| matches!(r, Request::Read(_))));
}
/// A value handle beyond the service end preserves two valid rows plus exact rejected bytes and stops later stages.
#[test]
fn rejected_terminal_declaration_keeps_two_valid_rows_and_stops_further_work() {
    let mut fixture = Fixture::default();
    fixture.service(1, 6, 0x180A);
    fixture.characteristic(2, 0x2A29, true);
    fixture.characteristic(4, 0x2A24, true);
    fixture.characteristic(6, 0x2A25, true);
    let (result, events) = run(&fixture);
    let failure = result.unwrap_err();
    assert_eq!(failure.reason, FailureReason::DeclarationOrder);
    assert_eq!(failure.range, Some((1, 6)));
    assert_eq!(failure.last_accepted, Some((4, 5)));
    let rejected = failure.rejected.unwrap();
    assert_eq!(rejected.handle(), 6);
    assert_eq!(rejected.value_handle(), Some(7));
    assert_eq!(rejected.length(), 5);
    assert_eq!(rejected.bytes(), &[2, 7, 0, 0x25, 0x2A]);
    assert_eq!(
        events
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    Event::Item {
                        item: InspectionItem::Characteristic(_),
                        ..
                    }
                )
            })
            .count(),
        2
    );
    assert!(!complete(&events, InventoryStage::Characteristics));
    assert!(!complete(&events, InventoryStage::Descriptors));
    assert!(!complete(&events, InventoryStage::Reads));
    assert_eq!(fixture.calls.borrow().as_slice(), &[Request::Type(1, 6, 0x2803)]);
}

/// Malformed declaration lengths retain their original size and at most 19 evidence bytes; short values have no
/// invented handle.
#[test]
fn rejected_length_evidence_is_bounded_and_short_values_are_not_invented() {
    for length in [0, 1, 2, 3, 4, 6, 18, 20, 255, 512] {
        let mut fixture = Fixture::default();
        fixture.service(1, 20, 0x180A);
        fixture.declarations.push((2, vec![0xAB; length]));
        let (result, events) = run(&fixture);
        let failure = result.unwrap_err();
        assert_eq!(failure.reason, FailureReason::DeclarationLength);
        let rejected = failure.rejected.unwrap();
        assert_eq!(rejected.handle(), 2);
        assert_eq!(rejected.length(), length as u16);
        assert_eq!(rejected.bytes(), vec![0xAB; length.min(19)]);
        assert_eq!(rejected.value_handle(), (length >= 3).then_some(0xABAB));
        assert!(!complete(&events, InventoryStage::Characteristics));
        assert_eq!(fixture.calls.borrow().as_slice(), &[Request::Type(1, 20, 0x2803)]);
    }
}

/// Malformed declaration failure preserves valid prefix, service range, last accepted pair and operation timing.
#[test]
fn malformed_characteristic_preserves_valid_prefix_and_query_context() {
    let mut fixture = Fixture::default();
    fixture.service(1, 20, 0x180A);
    fixture.characteristic(2, 0x2A29, true);
    fixture.declarations.push((5, vec![2, 6, 0, 0x29]));
    let (result, events) = run(&fixture);
    let failure = result.unwrap_err();
    assert_eq!(failure.stage, dashboard_core::discovery::FailureStage::Characteristics);
    assert_eq!(failure.range, Some((1, 20)));
    assert_eq!(failure.last_accepted, Some((2, 3)));
    assert!(failure.elapsed_ms.is_some());
    assert_eq!(
        events
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    Event::Item {
                        item: InspectionItem::Characteristic(_),
                        ..
                    }
                )
            })
            .count(),
        1
    );
    assert_eq!(fixture.calls.borrow().as_slice(), &[Request::Type(1, 20, 0x2803)]);
}
/// An incomplete characteristic list cannot reinterpret unknown later declarations as descriptors or claim completed
/// reads.
#[test]
fn incomplete_service_never_assigns_unknown_later_characteristics_as_descriptors() {
    let mut fixture = Fixture::default();
    fixture.service(1, 210, 0xFFF0);
    for i in 0..65 {
        fixture.characteristic(2 + i * 3, 0xFFF1, false);
    }
    let (result, events) = run(&fixture);
    assert_eq!(result, Ok(true));
    assert!(!complete(&events, InventoryStage::Characteristics));
    assert!(!complete(&events, InventoryStage::Descriptors));
    assert!(!complete(&events, InventoryStage::Reads));
    assert_eq!(
        events
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    Event::Item {
                        item: InspectionItem::Characteristic(_),
                        ..
                    }
                )
            })
            .count(),
        64
    );
    assert!(
        !fixture
            .calls
            .borrow()
            .iter()
            .any(|r| matches!(r, Request::Find(start, _) if *start >= 193))
    );
}
/// A UUID-query hash at another handle records NotFound for the discovered row without relabeling foreign bytes.
#[test]
fn hash_at_unexpected_handle_is_not_relabelled_as_the_discovered_characteristic() {
    let mut fixture = Fixture::default();
    fixture.service(1, 5, 0x1801);
    fixture.characteristic(2, 0x2B2A, true);
    fixture.hash = Some((9, vec![0xAA; 16]));
    let (result, events) = run(&fixture);
    assert_eq!(result.unwrap_err().reason, FailureReason::NotFound);
    let values: Vec<_> = events
        .iter()
        .filter_map(|e| {
            match e {
                Event::Item {
                    item: InspectionItem::Value(v),
                    ..
                } => Some(v),
                _ => None,
            }
        })
        .collect();
    assert_eq!(values.len(), 1);
    assert!(values[0].value.as_slice().is_empty());
    assert_eq!(values[0].handle, 3);
    assert_eq!(values[0].failure, Some(FailureReason::NotFound));
}
/// Missing or spurious ATT stops must not advance into standard reads, even
/// when the last descriptor exactly reaches the end of the service range.
#[test]
fn descriptor_disposition_must_acknowledge_the_exact_stop() {
    for count in [0_u16, 1, 7, 8, 9] {
        let mut fixture = Fixture {
            wrong_descriptor_stop: true,
            descriptors: (4..4 + count).collect(),
            ..Fixture::default()
        };
        let end = if count == 8 { 11 } else { 15 };
        fixture.service(1, end, 0x180A);
        fixture.characteristic(2, 0x2A29, true);
        let (result, events) = run(&fixture);
        assert_eq!(
            result.map_err(|failure| (failure.stage, failure.reason, failure.range)),
            Err((
                dashboard_core::discovery::FailureStage::Descriptors,
                FailureReason::UnexpectedResponse,
                Some((4, end))
            ))
        );
        assert!(!complete(&events, InventoryStage::Descriptors));
        assert_eq!(fixture.calls.borrow().last(), Some(&Request::Find(4, end)));
    }
}

/// A driver reporting more bytes than it received must publish no data and stop.
#[test]
fn overreported_count_stops_reads_without_using_uninitialized_bytes() {
    let mut fixture = Fixture {
        oversized_count: true,
        ..Fixture::default()
    };
    fixture.service(1, 7, 0x180A);
    fixture.characteristic(2, 0x2A29, true);
    fixture.characteristic(5, 0x2A24, true);
    let (result, events) = run(&fixture);
    assert_eq!(
        result.map_err(|failure| failure.reason),
        Err(FailureReason::UnexpectedResponse)
    );
    assert!(!fixture.calls.borrow().contains(&Request::Read(6)));
    assert!(events.iter().any(|event| {
        matches!(event,
            Event::Item { item: InspectionItem::Value(value), .. }
            if value.handle == 3 && value.value.as_slice().is_empty()
                && value.failure == Some(FailureReason::UnexpectedResponse)
        )
    }));
}

/// An early successful stop without a callback break cannot prove a complete inventory.
#[test]
fn unexplained_driver_break_prevents_characteristic_completion() {
    let mut fixture = Fixture {
        unexpected_break: true,
        ..Fixture::default()
    };
    fixture.service(1, 7, 0x180A);
    let (result, events) = run(&fixture);
    assert_eq!(
        result.map_err(|failure| failure.reason),
        Err(FailureReason::UnexpectedResponse)
    );
    assert!(!complete(&events, InventoryStage::Characteristics));
}

/// Protected/unavailable ATT reads retain exact codes and continue the allowlist without security requests.
#[test]
fn all_protected_att_codes_and_unavailable_reads_continue_without_security_requests() {
    for code in [0x05, 0x08, 0x0C, 0x0F, 0x02, 0x0A] {
        let mut fixture = Fixture::default();
        fixture.service(1, 7, 0x180A);
        fixture.characteristic(2, 0x2A29, true);
        fixture.characteristic(5, 0x2A24, true);
        fixture.values = vec![(3, Err(FailureReason::Att(code))), (6, Ok(vec![1, 2, 3]))];
        let (result, events) = run(&fixture);
        assert_eq!(result, Ok(false));
        let values: Vec<_> = events
            .iter()
            .filter_map(|e| {
                match e {
                    Event::Item {
                        item: InspectionItem::Value(v),
                        ..
                    } => Some(v),
                    _ => None,
                }
            })
            .collect();
        assert_eq!(values[0].failure, Some(FailureReason::Att(code)));
        assert_eq!(
            values[0].result,
            if [5, 8, 12, 15].contains(&code) {
                dashboard_core::discovery::ReadResult::Protected
            } else {
                dashboard_core::discovery::ReadResult::Unavailable
            }
        );
        assert_eq!(values[1].value.as_slice(), &[1, 2, 3]);
        assert!(complete(&events, InventoryStage::Reads));
    }
}
/// Database invalidation retains the failed read and stops before another discovered handle can be used.
#[test]
fn database_out_of_sync_stops_inventory_with_original_read_evidence() {
    let mut fixture = Fixture::default();
    fixture.service(1, 7, 0x180A);
    fixture.characteristic(2, 0x2A29, true);
    fixture.characteristic(5, 0x2A24, true);
    fixture.values = vec![(3, Err(FailureReason::Att(0x12))), (6, Ok(vec![1, 2, 3]))];
    let (result, events) = run(&fixture);
    let failure = result.unwrap_err();
    assert_eq!(failure.stage, dashboard_core::discovery::FailureStage::DeviceInfo);
    assert_eq!(failure.reason, FailureReason::Att(0x12));
    assert_eq!(failure.range, Some((3, 3)));
    assert!(!fixture.calls.borrow().contains(&Request::Read(6)));
    assert!(!complete(&events, InventoryStage::Reads));
    let values: Vec<_> = events
        .iter()
        .filter_map(|event| {
            match event {
                Event::Item {
                    item: InspectionItem::Value(value),
                    ..
                } => Some(value),
                _ => None,
            }
        })
        .collect();
    assert_eq!(values.len(), 1);
    assert_eq!(values[0].handle, 3);
    assert_eq!(values[0].result, dashboard_core::discovery::ReadResult::Error);
    assert_eq!(values[0].failure, Some(FailureReason::Att(0x12)));
    assert!(values[0].value.as_slice().is_empty());
}

/// Hardware failure preserves its code/read handle and prevents the next permitted read and completion marker.
#[test]
fn transport_failure_records_failed_read_and_stops_before_next_request() {
    let mut fixture = Fixture::default();
    fixture.service(1, 7, 0x180A);
    fixture.characteristic(2, 0x2A29, true);
    fixture.characteristic(5, 0x2A24, true);
    fixture.values = vec![(3, Err(FailureReason::Hardware(0xF1)))];
    let (result, events) = run(&fixture);
    let failure = result.unwrap_err();
    assert_eq!(failure.reason, FailureReason::Hardware(0xF1));
    assert_eq!(failure.range, Some((3, 3)));
    assert!(!fixture.calls.borrow().contains(&Request::Read(6)));
    assert!(!complete(&events, InventoryStage::Reads));
}

/// A real 40ms publication suspension cannot inflate frozen read duration or terminal failure timing.
#[test]
fn read_timing_is_frozen_before_event_publication_waits() {
    for outcome in [
        Ok(vec![b'x']),
        Err(FailureReason::Att(0x05)),
        Err(FailureReason::Hardware(0xF1)),
        Err(FailureReason::Timeout),
    ] {
        let mut fixture = Fixture::default();
        fixture.service(1, 5, 0x180A);
        fixture.characteristic(2, 0x2A29, true);
        fixture.values = vec![(3, outcome)];
        let released = Cell::new(false);
        let observed = Cell::new(None);
        let emit = async |event| {
            if let Event::Item {
                item: InspectionItem::Value(value),
                ..
            } = event
            {
                observed.set(Some(value));
                core::future::poll_fn(|_| if released.get() { Poll::Ready(()) } else { Poll::Pending }).await;
            }
        };
        let mut future = pin!(inventory::inventory(&fixture, 7, &emit));
        let mut context = Context::from_waker(Waker::noop());
        assert!(future.as_mut().poll(&mut context).is_pending());
        let value = observed.get().expect("read finished before publication suspended");
        // Exercise a real awaited publication delay with the host's real time driver.
        std::thread::sleep(std::time::Duration::from_millis(40));
        released.set(true);
        let Poll::Ready(result) = future.as_mut().poll(&mut context) else {
            panic!("publication did not resume");
        };
        if value.result == dashboard_core::discovery::ReadResult::Error {
            let failure = result.unwrap_err();
            assert_eq!(failure.reason, value.failure.unwrap());
            assert_eq!(failure.elapsed_ms, Some(value.elapsed_ms));
        } else {
            assert_eq!(result, Ok(false));
        }
        assert_eq!(observed.get().unwrap().elapsed_ms, value.elapsed_ms);
    }
}

/// Exact slot1-style service bounds distinguish rejected value-handle 5 from valid end 5 without silently extending end
/// 4.
#[test]
fn slot1_service_endpoint_is_not_silently_extended_to_accept_rejected_value() {
    for end in [4, 5] {
        let mut fixture = Fixture::default();
        fixture.service(1, end, 0x1800);
        fixture.declarations.push((2, vec![2, 3, 0, 0, 0x2A]));
        fixture.declarations.push((4, vec![2, 5, 0, 1, 0x2A]));
        let (result, events) = run(&fixture);
        if end == 4 {
            let failure = result.unwrap_err();
            assert_eq!(failure.range, Some((1, 4)));
            assert_eq!(failure.last_accepted, Some((2, 3)));
            assert_eq!(failure.reason, FailureReason::DeclarationOrder);
            assert_eq!(failure.rejected.unwrap().bytes(), &[2, 5, 0, 1, 0x2A]);
            assert_eq!(fixture.calls.borrow().as_slice(), &[Request::Type(1, 4, 0x2803)]);
            assert!(!complete(&events, InventoryStage::Characteristics));
        } else {
            assert_eq!(result, Ok(false));
            assert!(complete(&events, InventoryStage::Characteristics));
            assert!(complete(&events, InventoryStage::Descriptors));
            assert!(complete(&events, InventoryStage::Reads));
        }
    }
}
