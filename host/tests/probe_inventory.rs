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
pub mod errors;
#[path = "../../firmware/ble-probe/src/inventory.rs"]
pub mod inventory;

#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Check the revision-seven inventory event stream against the exact ATT procedure trace.
    use core::cell::{Cell, RefCell};
    use core::future::{pending, poll_fn, ready};
    use core::ops::ControlFlow;
    use core::pin::pin;
    use core::sync::atomic::{AtomicUsize, Ordering};
    use core::task::{Context, Poll, Waker};
    use core::time::Duration;
    use std::thread::sleep;

    use dashboard_core::discovery::{
        Event,
        FailureReason,
        FailureStage,
        InfoValue,
        InspectionFailure,
        InspectionItem,
        InventoryStage,
        ReadResult,
        Service,
        Uuid as ProbeUuid,
    };
    use trouble_host::att::AttErrorCode;
    use trouble_host::prelude::Uuid;
    use trouble_host::{BleHostError, Error};

    use super::checks::{Checked as _, check, check_eq};
    use super::inventory::InventoryClient;
    use super::{errors, inventory};

    /// Returns value observations from `events` in original order without inferring completion.
    fn readings(events: &[Event]) -> Vec<InfoValue> {
        events
            .iter()
            .filter_map(|event| {
                if let Event::Item {
                    revision: _,
                    item: InspectionItem::Value(value),
                } = *event
                {
                    Some(value)
                } else {
                    None
                }
            })
            .collect()
    }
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
    ///
    /// # Errors
    /// Returns an error for missing range queries or incomplete discovery when services arrive out of order.
    #[test]
    fn adapter_service_order_keeps_every_descriptor_range() -> Result<(), String> {
        let mut fixture = Fixture::default();
        // Exercise arbitrary adapter order independently of the ATT client.
        for start in [1, 21, 11] {
            fixture.service(start, start + 9, 0xFFF0)?;
            fixture.characteristic(start + 1, 0xFFF1, false)?;
        }
        fixture.descriptors = vec![4, 14, 24];
        let (result, events) = run(&fixture)?;
        check_eq!(result, Ok(false));
        for (from, to) in [(4, 10), (14, 20), (24, 30)] {
            check!(
                fixture.calls.borrow().contains(&Request::Find(from, to)),
                "missing descriptor query {from}..{to}; calls={:?}",
                fixture.calls.borrow()
            );
        }
        check!(complete(&events, InventoryStage::Descriptors));
        Ok(())
    }

    /// All 24 service slots retain independent characteristic slices even with empty services and reverse order.
    ///
    /// # Errors
    /// Returns an error for changed per-service bounds, query order or incomplete descriptor discovery.
    #[test]
    fn all_service_slots_keep_empty_and_multi_characteristic_ranges_separate() -> Result<(), String> {
        let mut fixture = Fixture::default();
        for index in (0_u16..24).rev() {
            let start = 1 + index * 10;
            fixture.service(start, start + 9, 0xFFF0)?;
            if index.is_multiple_of(3) {
                fixture.characteristic(start + 1, 0xFFF1, false)?;
                fixture.characteristic(start + 5, 0xFFF2, false)?;
            }
        }
        let (result, events) = run(&fixture)?;
        check_eq!(result, Ok(false));
        let finds: Vec<_> = fixture
            .calls
            .borrow()
            .iter()
            .filter_map(|call| {
                match *call {
                    Request::Find(from, to) => Some((from, to)),
                    Request::Type(..) | Request::Read(_) => None,
                }
            })
            .collect();
        let expected: Vec<_> = (0_u16..24)
            .rev()
            .filter(|index| index.is_multiple_of(3))
            .flat_map(|index| {
                let start = 1 + index * 10;
                [(start + 3, start + 4), (start + 7, start + 9)]
            })
            .collect();
        check_eq!(finds, expected);
        check!(complete(&events, InventoryStage::Descriptors));
        Ok(())
    }

    /// Hitting 64 characteristics cannot invent descriptor queries for an unvisited later service.
    ///
    /// # Errors
    /// Returns an error for a query for unvisited rows, a missing final range or an incorrect completion bit.
    #[test]
    fn capacity_at_service_boundary_never_queries_unvisited_service_rows() -> Result<(), String> {
        let mut fixture = Fixture::default();
        fixture.service(100, 300, 0xFFF0)?;
        for index in 0_u16..64 {
            fixture.characteristic(101 + index * 3, 0xFFF1, false)?;
        }
        fixture.service(1, 20, 0xFFF0)?;
        fixture.characteristic(2, 0xFFF1, false)?;
        let (result, events) = run(&fixture)?;
        check_eq!(result, Ok(true));
        check!(
            !fixture
                .calls
                .borrow()
                .iter()
                .any(|call| matches!(call, Request::Find(from, _) if *from < 100))
        );
        check!(fixture.calls.borrow().contains(&Request::Find(292, 300)));
        check!(!complete(&events, InventoryStage::Descriptors));
        Ok(())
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
        services_dropped: AtomicUsize,
        /// An unscripted UUID request invalidates the run even if a test expects a protocol error.
        invalid_uuid: Cell<bool>,
        /// Service discovery failure injected before output mutation.
        services_error: Option<FailureReason>,
    }
    impl Fixture {
        /// Appends short `uuid` service over inclusive `start`..=`end`; range validity is deliberately left to the
        /// fixture.
        ///
        /// # Errors
        /// Returns an error if the synthetic two-byte service UUID cannot be decoded.
        fn service(
            &mut self,
            start: u16,
            end: u16,
            uuid: u16,
        ) -> Result<(), String> {
            self.services.push(Service {
                start,
                end,
                uuid: ProbeUuid::from_wire(&uuid.to_le_bytes()).checked()?,
            });
            Ok(())
        }

        /// Appends a declaration at `declaration`, value handle one later, short `uuid` and optional `readable`
        /// property.
        ///
        /// # Errors
        /// Returns an error when `declaration` is the final ATT handle and the next handle would overflow.
        fn characteristic(
            &mut self,
            declaration: u16,
            uuid: u16,
            readable: bool,
        ) -> Result<(), String> {
            let handle = declaration.checked_add(1).checked()?;
            let [lo, hi] = handle.to_le_bytes();
            let [ulo, uhi] = uuid.to_le_bytes();
            self.declarations
                .push((declaration, vec![if readable { 2 } else { 0 }, lo, hi, ulo, uhi]));
            Ok(())
        }

        /// Records `uuid` and inclusive `start`..=`end`, delivering declaration rows to `callback` until it breaks.
        /// Returns a break, exhaustion or ATT 0x0A for an absent hash. Unsupported UUIDs invalidate the fixture.
        /// The hash fixture intentionally forwards its stored handle unfiltered to exercise provenance rejection.
        ///
        /// # Errors
        /// Returns an ATT error for absent hashes or rejects unsupported UUIDs.
        fn scripted_type<TypeCallback>(
            &self,
            start: u16,
            end: u16,
            uuid: &Uuid,
            mut callback: TypeCallback,
        ) -> Result<Option<()>, FailureReason>
        where
            TypeCallback: FnMut(u16, &[u8]) -> ControlFlow<()>,
        {
            let Uuid::Uuid16(raw) = *uuid else {
                self.invalid_uuid.set(true);
                return Err(FailureReason::Unsupported);
            };
            let query = u16::from_le_bytes(raw);
            if !matches!(query, 0x2803 | 0x2B2A) {
                self.invalid_uuid.set(true);
                return Err(FailureReason::Unsupported);
            }
            self.calls.borrow_mut().push(Request::Type(start, end, query));
            if self.unexpected_break {
                return Ok(Some(()));
            }
            let rows = if query == 0x2803 {
                &self.declarations
            } else {
                if let Some(record) = self.hash.as_ref() {
                    return Ok(callback(record.0, &record.1).break_value());
                }
                return Err(FailureReason::Att(0x0A));
            };
            for row in rows {
                let handle = row.0;
                let bytes = &row.1;
                if (start..=end).contains(&handle) && callback(handle, bytes).is_break() {
                    return Ok(Some(()));
                }
            }
            Ok(None)
        }

        /// Records inclusive `start`..=`end` and emits matching descriptor handles/CCCD UUIDs to `callback`.
        /// Returns Some on break, None on exhaustion, or the injected error after delivering its retained prefix.
        ///
        /// # Errors
        /// Returns the injected failure after the configured descriptor prefix.
        fn scripted_find<FindCallback>(
            &self,
            start: u16,
            end: u16,
            mut callback: FindCallback,
        ) -> Result<Option<()>, FailureReason>
        where
            FindCallback: FnMut(u16, Uuid) -> ControlFlow<()>,
        {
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
        ///
        /// # Errors
        /// Propagates the scripted ATT or hardware failure before copying any bytes.
        fn scripted_handle(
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
                .find(|entry| entry.0 == handle)
                .map_or(Ok(&b"x"[..]), |entry| entry.1.as_deref().map_err(|reason| *reason))?;
            let count = value.len().min(bytes.len());
            bytes.split_at_mut(count).0.copy_from_slice(value.split_at(count).0);
            Ok(count)
        }
    }
    /// Replaces `output` with `rows` on first poll unless `suspended` keeps discovery pending.
    ///
    /// Returns success after copying all rows. Injected `failure` precedes any change to the output.
    /// `dropped` counts each started operation exactly once, including cancellation.
    ///
    /// # Errors
    /// Propagates the configured failure before mutation or reports insufficient service capacity.
    async fn discover(
        rows: &[Service],
        suspended: bool,
        dropped: &AtomicUsize,
        failure: Option<FailureReason>,
        output: &mut heapless::Vec<Service, 24>,
    ) -> Result<(), FailureReason> {
        /// Counts poll-started operations when their borrowed guard leaves the future.
        struct Finished<'counter>(
            /// Observation only. This counter synchronizes no test data.
            &'counter AtomicUsize,
        );
        impl Drop for Finished<'_> {
            /// Records the end of one operation, including cancellation before any output.
            ///
            /// # Panics
            /// Fails the test if wraparound could hide duplicate cleanup.
            fn drop(&mut self) {
                assert_ne!(
                    self.0.fetch_add(1, Ordering::Relaxed),
                    usize::MAX,
                    "cleanup counter overflow"
                );
            }
        }
        let _finished = Finished(dropped);
        if suspended {
            pending::<()>().await;
        }
        if let Some(reason) = failure {
            return Err(reason);
        }
        output.clear();
        match output.extend_from_slice(rows) {
            Ok(()) => Ok(()),
            Err(_) => Err(FailureReason::Capacity),
        }
    }
    impl InventoryClient for &Fixture {
        /// Already decoded service rows supplied directly to the production orchestrator.
        type Service = Service;

        /// Replaces `output` from scripted rows and returns success or the configured pre-mutation failure.
        /// Pending mode awaits forever; dropping the operation increments the completion guard exactly once.
        fn services(
            self,
            output: &mut heapless::Vec<Service, 24>,
        ) -> impl Future<Output = Result<(), FailureReason>> {
            discover(
                &self.services,
                self.services_pending.get(),
                &self.services_dropped,
                self.services_error,
                output,
            )
        }

        /// Queries `uuid` over inclusive handles `start` through `end`, calling `callback` synchronously.
        /// Returns a ready future with the scripted stop or exhaustion. Hash reads can inject an unrelated handle.
        ///
        /// # Errors
        /// Reports an unsupported UUID or ATT 0x0A for a missing hash.
        fn read_by_type(
            self,
            start: u16,
            end: u16,
            uuid: &Uuid,
            callback: impl FnMut(u16, &[u8]) -> ControlFlow<()>,
        ) -> impl Future<Output = Result<Option<()>, FailureReason>> {
            ready(self.scripted_type(start, end, uuid, callback))
        }

        /// Delivers descriptors from inclusive `start` through `end` to `callback` synchronously.
        /// Returns a ready future with the stop flag, inverted when the faulty driver is selected.
        ///
        /// # Errors
        /// Reports a scripted response failure after the configured descriptor prefix.
        fn find_information(
            self,
            start: u16,
            end: u16,
            callback: impl FnMut(u16, Uuid) -> ControlFlow<()>,
        ) -> impl Future<Output = Result<Option<()>, FailureReason>> {
            ready(self.scripted_find(start, end, callback))
        }

        /// Copies the scripted value for `handle` into `bytes` before returning a ready future.
        /// Returns the copied count or the injected oversized count without copying.
        ///
        /// # Errors
        /// Propagates the configured ATT or hardware failure before writing.
        fn read_handle(
            self,
            handle: u16,
            bytes: &mut [u8],
        ) -> impl Future<Output = Result<usize, FailureReason>> {
            ready(self.scripted_handle(handle, bytes))
        }
    }

    /// Cancelling suspended service discovery drops its borrowed operation once and emits no events or follow-up
    /// queries.
    ///
    /// # Errors
    /// Returns an error for lost cancellation cleanup, premature publication or an unsuccessful second operation.
    #[test]
    fn cancelled_service_discovery_drops_borrowed_operation_without_publishing_or_querying() -> Result<(), String> {
        let mut fixture = Fixture::default();
        fixture.service(1, 5, 0xFFF0)?;
        fixture.characteristic(2, 0xFFF1, false)?;
        fixture.services_pending.set(true);
        let cancelled_events = RefCell::new(Vec::new());
        let emit = async |event| cancelled_events.borrow_mut().push(event);
        {
            let mut future = pin!(inventory::inventory(&fixture, 7, &emit));
            check!(
                future
                    .as_mut()
                    .poll(&mut Context::from_waker(Waker::noop()))
                    .is_pending()
            );
            check_eq!(fixture.services_dropped.load(Ordering::Relaxed), 0);
            check!(cancelled_events.borrow().is_empty());
            check!(fixture.calls.borrow().is_empty());
        }
        check_eq!(fixture.services_dropped.load(Ordering::Relaxed), 1);
        fixture.services_pending.set(false);
        let (result, events) = run(&fixture)?;
        check_eq!(result, Ok(false));
        check!(complete(&events, InventoryStage::Services));
        check_eq!(fixture.services_dropped.load(Ordering::Relaxed), 2);
        Ok(())
    }

    /// Service hardware failure keeps its original code/stage/timing and prevents all later operations.
    ///
    /// # Errors
    /// Returns an error for changed service error evidence, an unexpected procedure or a missing drop.
    #[test]
    fn service_error_has_original_stage_and_stops_before_later_operations() -> Result<(), String> {
        let fixture = Fixture {
            services_error: Some(FailureReason::Hardware(0xE1)),
            ..Fixture::default()
        };
        let (result, events) = run(&fixture)?;
        let failure = result.err().checked()?;
        check_eq!(failure.stage, FailureStage::Services);
        check_eq!(failure.reason, FailureReason::Hardware(0xE1));
        check!(failure.elapsed_ms.is_some());
        check!(events.is_empty());
        check!(fixture.calls.borrow().is_empty());
        check_eq!(fixture.services_dropped.load(Ordering::Relaxed), 1);
        Ok(())
    }
    /// Polls production inventory once with synchronous `fixture` and revision 7.
    /// Returns capacity-or-failure result plus the emitted prefix.
    ///
    /// # Errors
    /// Returns an error if the scripted operation suspends or requests an unapproved UUID.
    fn run(fixture: &Fixture) -> Result<(Result<bool, InspectionFailure>, Vec<Event>), String> {
        let events = RefCell::new(Vec::new());
        let emit = async |event| events.borrow_mut().push(event);
        let result = {
            let mut future = pin!(inventory::inventory(fixture, 7, &emit));
            match future.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
                Poll::Ready(result) => result,
                Poll::Pending => return Err("synchronous fixture unexpectedly pending".into()),
            }
        };
        check!(!fixture.invalid_uuid.get(), "unapproved UUID query");
        Ok((result, events.into_inner()))
    }
    /// Returns whether `events` contain revision 7's completion marker for `expected` inventory stage.
    fn complete(
        events: &[Event],
        expected: InventoryStage,
    ) -> bool {
        events.iter().any(|event| matches!(event, Event::Item { revision: 7, item: InspectionItem::StageComplete(stage) } if *stage == expected))
    }
    /// Sixteen-read capacity cannot hide later descriptor enumeration or completed characteristic/descriptor stages.
    ///
    /// # Errors
    /// Returns an error for excess reads or incomplete discovery of an unrelated service.
    #[test]
    fn read_capacity_does_not_hide_final_descriptor_ranges_or_completed_discovery() -> Result<(), String> {
        let mut fixture = Fixture::default();
        fixture.service(1, 60, 0x180A)?;
        for index in 0_u16..17 {
            fixture.characteristic(2 + index * 3, 0x2A29, true)?;
        }
        fixture.service(70, 80, 0xFFF0)?;
        fixture.characteristic(71, 0xFFF1, false)?;
        let (result, events) = run(&fixture)?;
        check_eq!(result, Ok(true));
        check!(
            fixture.calls.borrow().contains(&Request::Find(73, 80)),
            "unrelated read-list capacity must not hide the later service's final descriptors"
        );
        check!(complete(&events, InventoryStage::Characteristics));
        check!(complete(&events, InventoryStage::Descriptors));
        check!(!complete(&events, InventoryStage::Reads));
        check_eq!(
            fixture
                .calls
                .borrow()
                .iter()
                .filter(|request| matches!(request, Request::Read(_)))
                .count(),
            16
        );
        Ok(())
    }
    /// Descriptor capacity retains exactly 128 rows without erasing completed characteristic or empty-read stages.
    ///
    /// # Errors
    /// Returns an error for an incorrect descriptor count or a lost characteristic or read completion.
    #[test]
    fn descriptor_capacity_does_not_hide_completed_characteristics_or_empty_reads() -> Result<(), String> {
        let mut fixture = Fixture::default();
        fixture.service(1, 200, 0xFFF0)?;
        fixture.characteristic(2, 0xFFF1, false)?;
        fixture.descriptors = (4..132).collect();
        fixture.service(210, 220, 0xFFF2)?;
        fixture.characteristic(211, 0xFFF3, false)?;
        let (result, events) = run(&fixture)?;
        check_eq!(result, Ok(true));
        check!(complete(&events, InventoryStage::Characteristics));
        check!(!complete(&events, InventoryStage::Descriptors));
        check!(complete(&events, InventoryStage::Reads));
        check_eq!(
            events
                .iter()
                .filter(|event| {
                    matches!(
                        event,
                        Event::Item {
                            item: InspectionItem::Descriptor(_),
                            revision: _
                        }
                    )
                })
                .count(),
            128
        );
        Ok(())
    }
    /// Standard values retain exact ATT outcomes; Database Hash uses the UUID procedure and never direct handle read.
    ///
    /// # Errors
    /// Returns an error for changed raw reads, failure codes or use of a direct handle for Database Hash.
    #[test]
    fn standard_values_preserve_exact_att_outcomes_and_hash_uses_uuid_procedure() -> Result<(), String> {
        let mut fixture = Fixture::default();
        fixture.service(1, 7, 0x1800)?;
        fixture.characteristic(2, 0x2A01, true)?;
        fixture.characteristic(5, 0x2A00, true)?;
        fixture.service(10, 14, 0x1801)?;
        fixture.characteristic(11, 0x2B2A, true)?;
        fixture.values = vec![
            (3, Ok(vec![0xAB])),
            (
                6,
                Err(errors::failure_reason::<()>(BleHostError::BleHost(Error::Att(
                    AttErrorCode::INSUFFICIENT_AUTHENTICATION,
                )))),
            ),
        ];
        fixture.hash = Some((12, (0..16).collect()));
        let (result, events) = run(&fixture)?;
        check_eq!(result, Ok(false));
        let values = readings(&events);
        check_eq!(values.len(), 3);
        check_eq!(values.first().checked()?.value.as_slice(), &[0xAB]);
        check_eq!(values.first().checked()?.result, ReadResult::Ok);
        check_eq!(values.get(1).checked()?.failure, Some(FailureReason::Att(0x05)));
        check_eq!(values.get(1).checked()?.result, ReadResult::Protected);
        check_eq!(values.get(2).checked()?.value.as_slice(), &(0..16).collect::<Vec<_>>());
        check!(fixture.calls.borrow().contains(&Request::Type(1, u16::MAX, 0x2B2A)));
        check!(!fixture.calls.borrow().contains(&Request::Read(12)));
        check!(complete(&events, InventoryStage::Reads));
        Ok(())
    }

    /// Eight-row descriptor batches resume after the last retained handle without loss or duplicate emission.
    ///
    /// # Errors
    /// Returns an error for skipped, duplicated or misordered descriptors or incorrect batch bounds.
    #[test]
    fn descriptor_batches_resume_after_last_retained_handle_without_duplicates() -> Result<(), String> {
        let mut fixture = Fixture::default();
        fixture.service(1, 14, 0xFFF0)?;
        fixture.characteristic(2, 0xFFF1, false)?;
        fixture.descriptors = (4..=12).collect();
        let (result, events) = run(&fixture)?;
        check_eq!(result, Ok(false));
        let retained: Vec<_> = events
            .iter()
            .filter_map(|event| {
                if let Event::Item {
                    revision: _,
                    item: InspectionItem::Descriptor(descriptor),
                } = *event
                {
                    Some(descriptor.handle)
                } else {
                    None
                }
            })
            .collect();
        check_eq!(retained, fixture.descriptors);
        let calls = fixture.calls.borrow();
        check!(calls.contains(&Request::Find(4, 14)));
        check!(calls.contains(&Request::Find(12, 14)));
        check_eq!(
            calls
                .iter()
                .filter(|request| matches!(request, Request::Find(..)))
                .count(),
            2
        );
        Ok(())
    }
    /// Descriptor failure retains emitted prefix/range and completed characteristics, then prevents value reads.
    ///
    /// # Errors
    /// Returns an error for altered failure range or retained prefix, later reads or incorrect completion.
    #[test]
    fn descriptor_error_retains_prefix_and_completed_characteristics_without_reading_values() -> Result<(), String> {
        let mut fixture = Fixture::default();
        fixture.service(1, 20, 0x180A)?;
        fixture.characteristic(2, 0x2A29, true)?;
        fixture.descriptors = vec![4, 5];
        fixture.descriptor_error_after = Some(5);
        let (result, events) = run(&fixture)?;
        let failure = result.err().checked()?;
        check_eq!(failure.stage, FailureStage::Descriptors);
        check_eq!(failure.reason, FailureReason::UnexpectedResponse);
        check_eq!(failure.range, Some((4, 20)));
        check!(complete(&events, InventoryStage::Characteristics));
        check!(!complete(&events, InventoryStage::Descriptors));
        check!(!complete(&events, InventoryStage::Reads));
        check_eq!(
            events
                .iter()
                .filter(|event| {
                    matches!(
                        event,
                        Event::Item {
                            item: InspectionItem::Descriptor(_),
                            revision: _
                        }
                    )
                })
                .count(),
            2
        );
        check!(
            !fixture
                .calls
                .borrow()
                .iter()
                .any(|request| matches!(request, Request::Read(_)))
        );
        Ok(())
    }
    /// A value handle beyond the service end preserves two valid rows plus exact rejected bytes and stops later stages.
    ///
    /// # Errors
    /// Returns an error for missing rejection context, unexpected stages or additional queries.
    #[test]
    fn rejected_terminal_declaration_keeps_two_valid_rows_and_stops_further_work() -> Result<(), String> {
        let mut fixture = Fixture::default();
        fixture.service(1, 6, 0x180A)?;
        fixture.characteristic(2, 0x2A29, true)?;
        fixture.characteristic(4, 0x2A24, true)?;
        fixture.characteristic(6, 0x2A25, true)?;
        let (result, events) = run(&fixture)?;
        let failure = result.err().checked()?;
        check_eq!(failure.reason, FailureReason::DeclarationOrder);
        check_eq!(failure.range, Some((1, 6)));
        check_eq!(failure.last_accepted, Some((4, 5)));
        let rejected = failure.rejected.checked()?;
        check_eq!(rejected.handle(), 6);
        check_eq!(rejected.value_handle(), Some(7));
        check_eq!(rejected.length(), 5);
        check_eq!(rejected.bytes(), &[2, 7, 0, 0x25, 0x2A]);
        check_eq!(
            events
                .iter()
                .filter(|event| {
                    matches!(
                        event,
                        Event::Item {
                            item: InspectionItem::Characteristic(_),
                            revision: _
                        }
                    )
                })
                .count(),
            2
        );
        check!(!complete(&events, InventoryStage::Characteristics));
        check!(!complete(&events, InventoryStage::Descriptors));
        check!(!complete(&events, InventoryStage::Reads));
        check_eq!(fixture.calls.borrow().as_slice(), &[Request::Type(1, 6, 0x2803)]);
        Ok(())
    }

    /// Malformed declaration lengths retain their original size and at most 19 evidence bytes; short values have no
    /// invented handle.
    ///
    /// # Errors
    /// Returns an error for changed retained bytes, original length, decoded handle or characteristic completion.
    #[test]
    fn rejected_length_evidence_is_bounded_and_short_values_are_not_invented() -> Result<(), String> {
        for length in [0, 1, 2, 3, 4, 6, 18, 20, 255, 512] {
            let mut fixture = Fixture::default();
            fixture.service(1, 20, 0x180A)?;
            fixture.declarations.push((2, vec![0xAB; length]));
            let (result, events) = run(&fixture)?;
            let failure = result.err().checked()?;
            check_eq!(failure.reason, FailureReason::DeclarationLength);
            let rejected = failure.rejected.checked()?;
            check_eq!(rejected.handle(), 2);
            check_eq!(rejected.length(), u16::try_from(length).checked()?);
            check_eq!(rejected.bytes(), vec![0xAB; length.min(19)]);
            check_eq!(rejected.value_handle(), (length >= 3).then_some(0xABAB));
            check!(!complete(&events, InventoryStage::Characteristics));
            check_eq!(fixture.calls.borrow().as_slice(), &[Request::Type(1, 20, 0x2803)]);
        }
        Ok(())
    }

    /// Malformed declaration failure preserves valid prefix, service range, last accepted pair and operation timing.
    ///
    /// # Errors
    /// Returns an error for lost failure context, rows, timing or an unexpected query.
    #[test]
    fn malformed_characteristic_preserves_valid_prefix_and_query_context() -> Result<(), String> {
        let mut fixture = Fixture::default();
        fixture.service(1, 20, 0x180A)?;
        fixture.characteristic(2, 0x2A29, true)?;
        fixture.declarations.push((5, vec![2, 6, 0, 0x29]));
        let (result, events) = run(&fixture)?;
        let failure = result.err().checked()?;
        check_eq!(failure.stage, FailureStage::Characteristics);
        check_eq!(failure.range, Some((1, 20)));
        check_eq!(failure.last_accepted, Some((2, 3)));
        check!(failure.elapsed_ms.is_some());
        check_eq!(
            events
                .iter()
                .filter(|event| {
                    matches!(
                        event,
                        Event::Item {
                            item: InspectionItem::Characteristic(_),
                            revision: _
                        }
                    )
                })
                .count(),
            1
        );
        check_eq!(fixture.calls.borrow().as_slice(), &[Request::Type(1, 20, 0x2803)]);
        Ok(())
    }
    /// An incomplete characteristic list cannot reinterpret unknown later declarations as descriptors or claim
    /// completed reads.
    ///
    /// # Errors
    /// Returns an error for invented descriptors, lost accepted rows or falsely completed stages.
    #[test]
    fn incomplete_service_never_assigns_unknown_later_characteristics_as_descriptors() -> Result<(), String> {
        let mut fixture = Fixture::default();
        fixture.service(1, 210, 0xFFF0)?;
        for index in 0_u16..65 {
            fixture.characteristic(2 + index * 3, 0xFFF1, false)?;
        }
        let (result, events) = run(&fixture)?;
        check_eq!(result, Ok(true));
        check!(!complete(&events, InventoryStage::Characteristics));
        check!(!complete(&events, InventoryStage::Descriptors));
        check!(!complete(&events, InventoryStage::Reads));
        check_eq!(
            events
                .iter()
                .filter(|event| {
                    matches!(
                        event,
                        Event::Item {
                            item: InspectionItem::Characteristic(_),
                            revision: _
                        }
                    )
                })
                .count(),
            64
        );
        check!(
            !fixture
                .calls
                .borrow()
                .iter()
                .any(|request| matches!(request, Request::Find(start, _) if *start >= 193))
        );
        Ok(())
    }
    /// A UUID-query hash at another handle records `NotFound` for the discovered row without relabeling foreign bytes.
    ///
    /// # Errors
    /// Returns an error for unexpected success or relabeling of a value from a different handle.
    #[test]
    fn hash_at_unexpected_handle_is_not_relabelled_as_the_discovered_characteristic() -> Result<(), String> {
        let mut fixture = Fixture::default();
        fixture.service(1, 5, 0x1801)?;
        fixture.characteristic(2, 0x2B2A, true)?;
        fixture.hash = Some((9, vec![0xAA; 16]));
        let (result, events) = run(&fixture)?;
        check_eq!(result.err().checked()?.reason, FailureReason::NotFound);
        let values = readings(&events);
        check_eq!(values.len(), 1);
        check!(values.first().checked()?.value.as_slice().is_empty());
        check_eq!(values.first().checked()?.handle, 3);
        check_eq!(values.first().checked()?.failure, Some(FailureReason::NotFound));
        Ok(())
    }
    /// Missing or spurious ATT stops must not advance into standard reads, even
    /// when the last descriptor exactly reaches the end of the service range.
    ///
    /// # Errors
    /// Returns an error for advancement after an unexplained stop or a changed error range.
    #[test]
    fn descriptor_disposition_must_acknowledge_the_exact_stop() -> Result<(), String> {
        for count in [0_u16, 1, 7, 8, 9] {
            let mut fixture = Fixture {
                wrong_descriptor_stop: true,
                descriptors: (4..4 + count).collect(),
                ..Fixture::default()
            };
            let end = if count == 8 { 11 } else { 15 };
            fixture.service(1, end, 0x180A)?;
            fixture.characteristic(2, 0x2A29, true)?;
            let (result, events) = run(&fixture)?;
            check_eq!(
                result.map_err(|failure| (failure.stage, failure.reason, failure.range)),
                Err((
                    FailureStage::Descriptors,
                    FailureReason::UnexpectedResponse,
                    Some((4, end))
                ))
            );
            check!(!complete(&events, InventoryStage::Descriptors));
            check_eq!(fixture.calls.borrow().last(), Some(&Request::Find(4, end)));
        }
        Ok(())
    }

    /// A driver reporting more bytes than it received must publish no data and stop.
    ///
    /// # Errors
    /// Returns an error for retained uninitialized bytes, a follow-up read or a missing driver error.
    #[test]
    fn overreported_count_stops_reads_without_using_uninitialized_bytes() -> Result<(), String> {
        let mut fixture = Fixture {
            oversized_count: true,
            ..Fixture::default()
        };
        fixture.service(1, 7, 0x180A)?;
        fixture.characteristic(2, 0x2A29, true)?;
        fixture.characteristic(5, 0x2A24, true)?;
        let (result, events) = run(&fixture)?;
        check_eq!(
            result.map_err(|failure| failure.reason),
            Err(FailureReason::UnexpectedResponse)
        );
        check!(!fixture.calls.borrow().contains(&Request::Read(6)));
        check!(events.iter().any(|event| {
            matches!(event,
                Event::Item { item: InspectionItem::Value(value), revision:_ }
                if value.handle == 3 && value.value.as_slice().is_empty()
                    && value.failure == Some(FailureReason::UnexpectedResponse)
            )
        }));
        Ok(())
    }

    /// An early successful stop without a callback break cannot prove a complete inventory.
    ///
    /// # Errors
    /// Returns an error for an unexpected completion or missing protocol failure.
    #[test]
    fn unexplained_driver_break_prevents_characteristic_completion() -> Result<(), String> {
        let mut fixture = Fixture {
            unexpected_break: true,
            ..Fixture::default()
        };
        fixture.service(1, 7, 0x180A)?;
        let (result, events) = run(&fixture)?;
        check_eq!(
            result.map_err(|failure| failure.reason),
            Err(FailureReason::UnexpectedResponse)
        );
        check!(!complete(&events, InventoryStage::Characteristics));
        Ok(())
    }

    /// Protected/unavailable ATT reads retain exact codes and continue the allowlist without security requests.
    ///
    /// # Errors
    /// Returns an error for incorrect ATT status classification, a skipped next read or incomplete read stage.
    #[test]
    fn all_protected_att_codes_and_unavailable_reads_continue_without_security_requests() -> Result<(), String> {
        for code in [0x05, 0x08, 0x0C, 0x0F, 0x02, 0x0A] {
            let mut fixture = Fixture::default();
            fixture.service(1, 7, 0x180A)?;
            fixture.characteristic(2, 0x2A29, true)?;
            fixture.characteristic(5, 0x2A24, true)?;
            fixture.values = vec![(3, Err(FailureReason::Att(code))), (6, Ok(vec![1, 2, 3]))];
            let (result, events) = run(&fixture)?;
            check_eq!(result, Ok(false));
            let values = readings(&events);
            check_eq!(values.first().checked()?.failure, Some(FailureReason::Att(code)));
            check_eq!(
                values.first().checked()?.result,
                if [5, 8, 12, 15].contains(&code) {
                    ReadResult::Protected
                } else {
                    ReadResult::Unavailable
                }
            );
            check_eq!(values.get(1).checked()?.value.as_slice(), &[1, 2, 3]);
            check!(complete(&events, InventoryStage::Reads));
        }
        Ok(())
    }
    /// Database invalidation retains the failed read and stops before another discovered handle can be used.
    ///
    /// # Errors
    /// Returns an error for a lost database invalidation or a follow-up read on a stale handle.
    #[test]
    fn database_out_of_sync_stops_inventory_with_original_read_evidence() -> Result<(), String> {
        let mut fixture = Fixture::default();
        fixture.service(1, 7, 0x180A)?;
        fixture.characteristic(2, 0x2A29, true)?;
        fixture.characteristic(5, 0x2A24, true)?;
        fixture.values = vec![(3, Err(FailureReason::Att(0x12))), (6, Ok(vec![1, 2, 3]))];
        let (result, events) = run(&fixture)?;
        let failure = result.err().checked()?;
        check_eq!(failure.stage, FailureStage::DeviceInfo);
        check_eq!(failure.reason, FailureReason::Att(0x12));
        check_eq!(failure.range, Some((3, 3)));
        check!(!fixture.calls.borrow().contains(&Request::Read(6)));
        check!(!complete(&events, InventoryStage::Reads));
        let values = readings(&events);
        check_eq!(values.len(), 1);
        check_eq!(values.first().checked()?.handle, 3);
        check_eq!(values.first().checked()?.result, ReadResult::Error);
        check_eq!(values.first().checked()?.failure, Some(FailureReason::Att(0x12)));
        check!(values.first().checked()?.value.as_slice().is_empty());
        Ok(())
    }

    /// Hardware failure preserves its code/read handle and prevents the next permitted read and completion marker.
    ///
    /// # Errors
    /// Returns an error for lost transport evidence or a follow-up read after hardware failure.
    #[test]
    fn transport_failure_records_failed_read_and_stops_before_next_request() -> Result<(), String> {
        let mut fixture = Fixture::default();
        fixture.service(1, 7, 0x180A)?;
        fixture.characteristic(2, 0x2A29, true)?;
        fixture.characteristic(5, 0x2A24, true)?;
        fixture.values = vec![(3, Err(FailureReason::Hardware(0xF1)))];
        let (result, events) = run(&fixture)?;
        let failure = result.err().checked()?;
        check_eq!(failure.reason, FailureReason::Hardware(0xF1));
        check_eq!(failure.range, Some((3, 3)));
        check!(!fixture.calls.borrow().contains(&Request::Read(6)));
        check!(!complete(&events, InventoryStage::Reads));
        Ok(())
    }

    /// A real 40ms publication suspension cannot inflate frozen read duration or terminal failure timing.
    ///
    /// # Errors
    /// Returns an error for missing suspension, incorrect resumption, or read timing altered by the publication delay.
    #[test]
    fn read_timing_is_frozen_before_event_publication_waits() -> Result<(), String> {
        for outcome in [
            Ok(vec![b'x']),
            Err(FailureReason::Att(0x05)),
            Err(FailureReason::Hardware(0xF1)),
            Err(FailureReason::Timeout),
        ] {
            let mut fixture = Fixture::default();
            fixture.service(1, 5, 0x180A)?;
            fixture.characteristic(2, 0x2A29, true)?;
            fixture.values = vec![(3, outcome)];
            let released = Cell::new(false);
            let observed = Cell::new(None);
            let emit = async |event| {
                if let Event::Item {
                    item: InspectionItem::Value(value),
                    revision: _,
                } = event
                {
                    observed.set(Some(value));
                    poll_fn(|_| if released.get() { Poll::Ready(()) } else { Poll::Pending }).await;
                }
            };
            let mut future = pin!(inventory::inventory(&fixture, 7, &emit));
            let mut context = Context::from_waker(Waker::noop());
            check!(future.as_mut().poll(&mut context).is_pending());
            check!(!fixture.invalid_uuid.get(), "unapproved UUID query");
            let value = observed.get().ok_or("read not finished before publication suspended")?;
            // Exercise a real awaited publication delay with the host's real time driver.
            sleep(Duration::from_millis(40));
            released.set(true);
            let Poll::Ready(result) = future.as_mut().poll(&mut context) else {
                return Err("publication did not resume".into());
            };
            check!(!fixture.invalid_uuid.get(), "unapproved UUID query");
            if value.result == ReadResult::Error {
                let failure = result.err().checked()?;
                check_eq!(failure.reason, value.failure.checked()?);
                check_eq!(failure.elapsed_ms, Some(value.elapsed_ms));
            } else {
                check_eq!(result, Ok(false));
            }
            check_eq!(observed.get().checked()?.elapsed_ms, value.elapsed_ms);
        }
        Ok(())
    }

    /// Exact slot1-style service bounds distinguish rejected value-handle 5 from valid end 5 without silently extending
    /// end 4.
    ///
    /// # Errors
    /// Returns an error for a changed rejection at handle four or incomplete discovery at handle five.
    #[test]
    fn slot1_service_endpoint_is_not_silently_extended_to_accept_rejected_value() -> Result<(), String> {
        for end in [4, 5] {
            let mut fixture = Fixture::default();
            fixture.service(1, end, 0x1800)?;
            fixture.declarations.push((2, vec![2, 3, 0, 0, 0x2A]));
            fixture.declarations.push((4, vec![2, 5, 0, 1, 0x2A]));
            let (result, events) = run(&fixture)?;
            if end == 4 {
                let failure = result.err().checked()?;
                check_eq!(failure.range, Some((1, 4)));
                check_eq!(failure.last_accepted, Some((2, 3)));
                check_eq!(failure.reason, FailureReason::DeclarationOrder);
                check_eq!(failure.rejected.checked()?.bytes(), &[2, 5, 0, 1, 0x2A]);
                check_eq!(fixture.calls.borrow().as_slice(), &[Request::Type(1, 4, 0x2803)]);
                check!(!complete(&events, InventoryStage::Characteristics));
            } else {
                check_eq!(result, Ok(false));
                check!(complete(&events, InventoryStage::Characteristics));
                check!(complete(&events, InventoryStage::Descriptors));
                check!(complete(&events, InventoryStage::Reads));
            }
        }
        Ok(())
    }
}
