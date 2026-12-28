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
//! Real identity flow against synthetic I/O seams; no device or private capture input.

#[path = "../../firmware/ble-probe/src/errors.rs"]
pub mod errors;
#[path = "../../firmware/ble-probe/src/identity_flow.rs"]
pub mod identity_flow;

#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Drive identity operations one poll at a time and inspect retained evidence on cancellation.
    extern crate alloc;
    use core::cell::{Cell, RefCell};
    use core::future::{pending, poll_fn};
    use core::marker::PhantomPinned;
    use core::pin::{Pin, pin};
    use core::ptr::from_ref;
    use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use core::task::{Context, Poll, Waker};
    use std::sync::Mutex;

    use dashboard_core::ble::canyonero::{
        CleanupResult,
        DecodeError,
        Epoch,
        Event as SessionEvent,
        InfoRequest,
        Outcome,
        Reason,
        Rejected,
        Session,
        Stage,
        TransportDomain,
        TransportFault,
    };
    use dashboard_core::discovery::identity::{ChannelParameters, Evidence, Update};
    use dashboard_core::discovery::{
        Action,
        Characteristic,
        FailureReason,
        Inspection,
        InspectionItem,
        Payload,
        ReadResult,
        Service,
        Uuid,
    };
    use trouble_host::att::AttErrorCode;

    use self::alloc::collections::VecDeque;
    use self::alloc::sync::Arc;
    use super::checks::{Checked as _, check, check_eq};
    use super::identity_flow::{Clock, FreshEndpoints, Publication, Transport, VendorClient};
    use super::{errors, identity_flow};

    /// Synthetic epoch with no private peer identifier.
    const EPOCH: Epoch = Epoch {
        connection: 1,
        operation: 1,
        maintenance: 0,
    };

    /// Boot-relative milliseconds, including deliberate backward jumps to test rejection.
    #[derive(Default)]
    struct Time(
        /// Test-selected boot-relative milliseconds.
        AtomicU64,
    );

    impl Time {
        /// Set the synthetic clock to `time_ms` milliseconds. The test drives every poll on this thread.
        fn set(
            &self,
            time_ms: u64,
        ) {
            self.0.store(time_ms, Ordering::Relaxed);
        }
    }
    impl Clock for Time {
        /// Returns the test-selected clock reading in milliseconds.
        fn now_ms(&self) -> u64 { self.0.load(Ordering::Relaxed) }

        /// Waits for test time to reach `deadline_ms`, with no real sleep.
        async fn until(
            &self,
            deadline_ms: u64,
        ) {
            poll_fn(|_| {
                if self.0.load(Ordering::Relaxed) >= deadline_ms {
                    Poll::Ready(())
                } else {
                    Poll::Pending
                }
            })
            .await;
        }
    }

    /// Synthetic vendor read script; requested handles prove the real flow's scoped routing.
    #[derive(Default)]
    struct Vendor {
        /// Actual requested handles in call order.
        reads: Mutex<Vec<u16>>,
        /// First read error, when configured.
        error: Option<FailureReason>,
        /// First read remains pending when true.
        blocked: bool,
        /// First successful value fills its 64-byte buffer when true.
        full: bool,
        /// Override first copied count, including zero or an invalid oversize result.
        first_len: Option<usize>,
    }

    impl VendorClient for &Vendor {
        /// Record `handle` and fill `bytes` before any suspension. Return one copied byte normally or the
        /// scripted first-read count.
        ///
        /// The log lock ends before the pending point. On cancellation the buffer retains its
        /// partial bytes. A scripted oversized count exercises rejection by the production flow.
        ///
        /// # Errors
        /// Report a poisoned log, the selected first-read fault or missing byte capacity.
        async fn read(
            self,
            handle: u16,
            bytes: &mut [u8],
        ) -> Result<usize, FailureReason> {
            let first = {
                let mut reads = self.reads.lock().map_err(|_poisoned| FailureReason::InvalidState)?;
                let initial = reads.is_empty();
                reads.push(handle);
                initial
            };
            // Real reads may modify the destination before cancellation or an error.
            bytes.fill(0xA5);
            if first && self.blocked {
                pending::<()>().await;
            }
            if first && let Some(error) = self.error {
                return Err(error);
            }
            if first && self.full {
                return Ok(bytes.len());
            }
            if first && let Some(len) = self.first_len {
                return Ok(len);
            }
            *bytes.first_mut().ok_or(FailureReason::Capacity)? = 0x42;
            Ok(1)
        }
    }

    /// Complete synthetic SDU whose drop proves the pool owner can be released before publication.
    struct OwnedSdu {
        /// Complete application bytes supplied by this synthetic packet.
        bytes: Vec<u8>,
        /// Count incremented on owner release.
        drops: Arc<AtomicUsize>,
    }

    impl AsRef<[u8]> for OwnedSdu {
        /// Returns the complete owned synthetic packet bytes without a second copy.
        fn as_ref(&self) -> &[u8] { &self.bytes }
    }

    impl Drop for OwnedSdu {
        /// Records release of this packet owner.
        fn drop(&mut self) { let _previous = self.drops.fetch_add(1, Ordering::Relaxed); }
    }

    /// Scripted channel seam; all sequencing and admission is real production flow code.
    #[derive(Default)]
    struct Link {
        /// Number of candidate-channel open calls.
        opens: usize,
        /// Exact outbound application SDUs.
        sent: Vec<Vec<u8>>,
        /// Complete inbound SDUs, never private captures.
        received: VecDeque<Vec<u8>>,
        /// Exact peer channel refusal when configured.
        open_error: Option<TransportFault>,
        /// Optional transport error after the outgoing bytes were handed to the adapter.
        send_error: Option<TransportFault>,
        /// Optional receive failure before a complete packet is owned.
        receive_error: Option<TransportFault>,
        /// Block open (1), send (2) or receive (3). Zero keeps all phases ready.
        blocked: u8,
        /// Count of released receive owners.
        drops: Arc<AtomicUsize>,
    }

    impl Transport for Link {
        /// Owned complete fixture packet, tracking release timing.
        type Sdu = OwnedSdu;

        /// Opens once and returns synthetic actual limits or the scripted refusal.
        async fn open(&mut self) -> Result<ChannelParameters, TransportFault> {
            self.opens = self.opens.strict_add(1);
            if self.blocked == 1 {
                pending::<()>().await;
            }
            if let Some(error) = self.open_error {
                return Err(error);
            }
            Ok(ChannelParameters {
                local_mtu: Some(245),
                local_mps: Some(247),
                peer_mtu: Some(245),
                peer_mps: Some(23),
                ..identity_flow::offered_parameters()
            })
        }

        /// Record the INFO `request` before possible suspension and return success only for a completed
        /// local submission.
        ///
        /// # Errors
        /// A scripted send error retains the submitted bytes and whether the effect was partial.
        async fn send(
            &mut self,
            request: InfoRequest,
        ) -> Result<(), TransportFault> {
            self.sent.push(request.bytes().to_vec());
            if self.blocked == 2 {
                pending::<()>().await;
            }
            self.send_error.map_or(Ok(()), Err)
        }

        /// Returns the next complete packet or remains pending without inventing EOF.
        ///
        /// # Errors
        /// A scripted receive fault leaves the next complete packet untouched.
        async fn receive(&mut self) -> Result<Self::Sdu, TransportFault> {
            if self.blocked == 3 {
                pending::<()>().await;
            }
            if let Some(error) = self.receive_error {
                return Err(error);
            }
            if self.received.is_empty() {
                pending::<()>().await;
            }
            Ok(OwnedSdu {
                bytes: self
                    .received
                    .pop_front()
                    .ok_or_else(|| identity_flow::transport_fault(FailureReason::InvalidState, false))?,
                drops: Arc::clone(&self.drops),
            })
        }
    }

    /// Check `counter` when the emitter first blocks on the received chunk.
    ///
    /// # Panics
    /// The affine packet must have been dropped exactly once before publication.
    fn verify_release(counter: &AtomicUsize) {
        assert_eq!(
            counter.load(Ordering::Relaxed),
            1,
            "received owner released before publication"
        );
    }

    /// Returns a session after a fully completed synthetic standard inventory at 0 ms.
    ///
    /// # Errors
    /// A refused start, connection or inventory transition prevents transport setup.
    fn admitted() -> Result<Session, String> {
        let mut session = Session::new();
        check_eq!(session.start(EPOCH, 0), Ok(Stage::Connecting));
        check_eq!(session.event(EPOCH, 0, SessionEvent::Connected), Ok(Stage::Discovering));
        check_eq!(
            session.event(EPOCH, 0, SessionEvent::Discovered),
            Ok(Stage::TransportParameters)
        );
        Ok(session)
    }

    /// Poll `future` once without scheduling another wake and return its ready output.
    ///
    /// # Errors
    /// A pending result indicates an unexpected wait in a ready-only fixture.
    fn ready<T>(future: impl Future<Output = T>) -> Result<T, String> {
        let mut operation = pin!(future);
        match operation.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(value) => Ok(value),
            Poll::Pending => Err("synthetic immediate flow unexpectedly pending".to_owned()),
        }
    }

    /// Returns success if queue backpressure is bounded and canceled starts resume exactly once before
    /// cleanup.
    ///
    /// # Errors
    /// The initial publication exceeded its deadline, duplicated Start or lost cancellation.
    #[test]
    fn initial_publication_obeys_connect_deadline_and_cancellation() -> Result<(), String> {
        for scenario in 0_u8..3 {
            let clock = Time(AtomicU64::new(17));
            let mut session = Session::new();
            check_eq!(session.start(EPOCH, clock.now_ms()), Ok(Stage::Connecting));
            let mut publication = Publication::new(clock.now_ms());
            let updates = RefCell::new(Vec::new());
            let connected = Cell::new(false);
            let emit = async |update| {
                if scenario != 2 {
                    pending::<()>().await;
                }
                updates.borrow_mut().push(update);
            };
            let deadline = session.deadline_ms().checked()?;
            {
                let mut work = pin!(identity_flow::connect(
                    &clock,
                    deadline,
                    &mut publication,
                    &emit,
                    async {
                        connected.set(true);
                        pending::<()>().await;
                    }
                ));
                let mut cx = Context::from_waker(Waker::noop());
                check!(work.as_mut().poll(&mut cx).is_pending());
                if scenario == 0 {
                    clock.set(deadline);
                    check_eq!(work.as_mut().poll(&mut cx), Poll::Ready(Err(FailureReason::Timeout)));
                }
            }
            check_eq!(connected.get(), scenario == 2);
            if scenario == 0 {
                identity_flow::fail(&mut session, EPOCH, &clock, FailureReason::Timeout);
            } else {
                clock.set(18);
                check_eq!(
                    session.event(EPOCH, clock.now_ms(), SessionEvent::Cancel),
                    Ok(Stage::Closing)
                );
            }
            check_eq!(session.stage(), Stage::Closing);
            check_eq!(
                session.fault().checked()?.reason,
                if scenario == 0 {
                    Reason::TimedOut
                } else {
                    Reason::Cancelled
                }
            );
            let flush = async |update| {
                updates.borrow_mut().push(update);
            };
            ready(identity_flow::publish_progress(
                &mut publication,
                &session,
                &clock,
                &flush,
            ))?;
            ready(identity_flow::publish_progress(
                &mut publication,
                &session,
                &clock,
                &flush,
            ))?;
            let published = updates.into_inner();
            check!(matches!(published.first(), Some(Update::Start { at_ms: 17 })));
            check_eq!(
                published
                    .iter()
                    .filter(|observation| matches!(observation, Update::Start { at_ms: _ }))
                    .count(),
                1
            );
            let mut inspection = Inspection::new();
            inspection.started_at_ms = Some(17);
            for update in published {
                inspection.accept(InspectionItem::Identity(update));
            }
            check_eq!(inspection.malformed, 0);
            let evidence = inspection.identity.checked()?;
            check_eq!(evidence.metadata().started_at_ms, 17);
            check_eq!(evidence.metadata().stage, Stage::Closing);
        }
        Ok(())
    }

    /// Returns the literal synthetic five-field INFO frame, never a device capture.
    fn info() -> Vec<u8> { b"\x1f\x91\0\x09A\nB\nC\nD\nE".to_vec() }

    /// Returns success if the real flow issues four scoped reads, one open and one INFO SDU and waits for
    /// cleanup to qualify the result.
    ///
    /// # Errors
    /// The handle order, INFO bytes, release count or cleanup qualification differed.
    #[test]
    fn real_flow_preserves_raw_identity_and_waits_for_cleanup() -> Result<(), String> {
        let mut session = admitted()?;
        let clock = Time::default();
        let vendor = Vendor::default();
        let mut link = Link::default();
        link.received.push_back(info());
        let mut publication = Publication::default();
        let updates = RefCell::new(Vec::new());
        let emit = async |update| {
            updates.borrow_mut().push(update);
        };
        check_eq!(
            ready(identity_flow::run_connected(
                &mut session,
                &clock,
                &vendor,
                &mut link,
                (10, [12, 14, 16, 18]),
                &mut publication,
                &emit
            ))?,
            Ok(false)
        );
        check_eq!(*vendor.reads.lock().checked()?, [12, 14, 16, 18]);
        check_eq!(link.opens, 1);
        check_eq!(link.sent, [vec![0x1F, 0x11, 0, 0]]);
        check_eq!(link.drops.load(Ordering::Relaxed), 1);
        check_eq!(session.stage(), Stage::Closing);
        check_eq!(session.outcome(), None);
        let mut evidence = Evidence::new(0);
        for update in updates.into_inner() {
            check!(evidence.apply(update));
        }
        check_eq!(evidence.raw(), info());
        check!(!evidence.successful());
        check_eq!(
            session.event(EPOCH, 1, SessionEvent::CleanupComplete(CleanupResult::Clean)),
            Ok(Stage::Finished)
        );
        check_eq!(session.outcome(), Some(Outcome::Success));
        check!(evidence.apply(Update::End {
            at_ms: 1,
            cleanup: session.cleanup()
        }));
        check!(evidence.successful());
        Ok(())
    }

    /// Returns success if protected, unavailable or full vendor reads remain visible and limit INFO without
    /// triggering extra commands.
    ///
    /// # Errors
    /// An ATT limitation was misclassified or prompted an extra command.
    #[test]
    fn vendor_limitations_do_not_trigger_security_or_other_commands() -> Result<(), String> {
        for (error, full, expected) in [
            (Some(FailureReason::Att(5)), false, ReadResult::Protected),
            (Some(FailureReason::Att(10)), false, ReadResult::Unavailable),
            (None, true, ReadResult::Ok),
        ] {
            let mut session = admitted()?;
            let clock = Time::default();
            let vendor = Vendor {
                error,
                full,
                ..Default::default()
            };
            let mut link = Link::default();
            link.received.push_back(info());
            let updates = RefCell::new(Vec::new());
            check_eq!(
                ready(identity_flow::run_connected(
                    &mut session,
                    &clock,
                    &vendor,
                    &mut link,
                    (10, [12, 14, 16, 18]),
                    &mut Publication::default(),
                    &async |update| {
                        updates.borrow_mut().push(update);
                    }
                ))?,
                Ok(true)
            );
            let values: Vec<_> = updates
                .into_inner()
                .into_iter()
                .filter_map(|observation| {
                    if let Update::Vendor(reading) = observation {
                        Some(reading)
                    } else {
                        None
                    }
                })
                .collect();
            check_eq!(values.len(), 4);
            check_eq!(values.first().checked()?.result, expected);
            check_eq!(values.first().checked()?.failure, error);
            check_eq!(values.first().checked()?.value.truncated, full);
            check_eq!(link.sent, [vec![0x1F, 0x11, 0, 0]]);
        }
        Ok(())
    }

    /// Returns success if local vendor failure preserves the failed read and prevents channel opening.
    ///
    /// # Errors
    /// A failed read opened the candidate channel or lost the original read error.
    #[test]
    fn failed_vendor_read_prevents_channel_open() -> Result<(), String> {
        for error in [
            FailureReason::Disconnected,
            FailureReason::InvalidValue,
            FailureReason::Capacity,
        ] {
            let mut session = admitted()?;
            let clock = Time::default();
            let vendor = Vendor {
                error: Some(error),
                ..Default::default()
            };
            let mut link = Link::default();
            let updates = RefCell::new(Vec::new());
            check_eq!(
                ready(identity_flow::run_connected(
                    &mut session,
                    &clock,
                    &vendor,
                    &mut link,
                    (10, [12, 14, 16, 18]),
                    &mut Publication::default(),
                    &async |update| {
                        updates.borrow_mut().push(update);
                    }
                ))?,
                Err(error)
            );
            check_eq!(link.opens, 0);
            check!(link.sent.is_empty());
            check!(session.fault().is_some());
            check!(
                updates
                    .borrow()
                    .iter()
                    .any(|observation| matches!(observation, Update::Vendor(reading) if reading.failure==Some(error)))
            );
        }
        Ok(())
    }

    /// Returns success if database invalidation stops further reads and channel work and clean teardown
    /// preserves the ATT fault.
    ///
    /// # Errors
    /// Database invalidation allowed more reads or cleanup erased the ATT code.
    #[test]
    fn database_out_of_sync_stops_identity_before_other_handles_or_info() -> Result<(), String> {
        let mut session = admitted()?;
        let clock = Time::default();
        let vendor = Vendor {
            error: Some(FailureReason::Att(0x12)),
            ..Default::default()
        };
        let mut link = Link::default();
        link.received.push_back(info());
        let mut publication = Publication::default();
        let updates = RefCell::new(Vec::new());
        let emit = async |update| {
            updates.borrow_mut().push(update);
        };
        let result = ready(identity_flow::run_connected(
            &mut session,
            &clock,
            &vendor,
            &mut link,
            (10, [12, 14, 16, 18]),
            &mut publication,
            &emit,
        ))?;
        check_eq!(result, Err(FailureReason::Att(0x12)));
        check_eq!(*vendor.reads.lock().checked()?, [12]);
        check_eq!(link.opens, 0);
        check!(link.sent.is_empty());
        check_eq!(session.stage(), Stage::Closing);
        let first_fault = session.fault().checked()?;
        check_eq!(first_fault.stage, Stage::TransportParameters);
        check_eq!(
            first_fault.reason,
            Reason::Transport(TransportFault {
                domain: TransportDomain::Att,
                code: Some(0x12),
                partial_send: false,
            })
        );
        check_eq!(
            session.event(EPOCH, 1, SessionEvent::CleanupComplete(CleanupResult::Clean)),
            Ok(Stage::Finished)
        );
        clock.set(1);
        ready(identity_flow::publish_progress(
            &mut publication,
            &session,
            &clock,
            &emit,
        ))?;
        let mut evidence = Evidence::new(0);
        for update in updates.into_inner() {
            check!(evidence.apply(update));
        }
        check!(evidence.apply(Update::End {
            at_ms: 1,
            cleanup: session.cleanup()
        }));
        check_eq!(session.outcome(), Some(Outcome::Failed(first_fault)));
        check_eq!(evidence.metadata().fault, Some(first_fault));
        let value = evidence.metadata().vendor_values.first().checked()?.checked()?;
        check_eq!(value.handle, 12);
        check_eq!(value.result, ReadResult::Error);
        check_eq!(value.failure, Some(FailureReason::Att(0x12)));
        check_eq!(value.value, Payload::empty());
        check!(evidence.metadata().vendor_values[1..].iter().all(Option::is_none));
        check!(evidence.metadata().channel.is_none());
        check!(evidence.metadata().request_submitted_at_ms.is_none());
        check!(!evidence.successful());
        Ok(())
    }

    /// Only successfully copied prefixes may escape; failed or oversized reads discard partial bytes.
    ///
    /// # Errors
    /// Unused storage leaked partial bytes or the returned length was misclassified.
    #[test]
    fn vendor_publication_bounds_and_clears_unacknowledged_bytes() -> Result<(), String> {
        for (first_len, error, expected_len, expected_result) in [
            (Some(0), None, 0, ReadResult::Ok),
            (Some(63), None, 63, ReadResult::Ok),
            (Some(64), None, 64, ReadResult::Ok),
            (Some(65), None, 0, ReadResult::Error),
            (None, Some(FailureReason::Att(5)), 0, ReadResult::Protected),
            (None, Some(FailureReason::Disconnected), 0, ReadResult::Error),
        ] {
            let mut session = admitted()?;
            let clock = Time::default();
            let vendor = Vendor {
                error,
                first_len,
                ..Default::default()
            };
            let mut link = Link::default();
            link.received.push_back(info());
            let updates = RefCell::new(Vec::new());
            let result = ready(identity_flow::run_connected(
                &mut session,
                &clock,
                &vendor,
                &mut link,
                (10, [12, 14, 16, 18]),
                &mut Publication::default(),
                &async |update| {
                    updates.borrow_mut().push(update);
                },
            ))?;
            let values: Vec<_> = updates
                .into_inner()
                .into_iter()
                .filter_map(|observation| {
                    if let Update::Vendor(reading) = observation {
                        Some(reading)
                    } else {
                        None
                    }
                })
                .collect();
            let first = values.first().checked()?;
            check_eq!(first.result, expected_result);
            check_eq!(usize::from(first.value.len), expected_len);
            check!(
                first
                    .value
                    .bytes
                    .get(..expected_len)
                    .checked()?
                    .iter()
                    .all(|&byte| byte == 0xA5)
            );
            check!(
                first
                    .value
                    .bytes
                    .get(expected_len..)
                    .checked()?
                    .iter()
                    .all(|&byte| byte == 0)
            );
            check_eq!(first.value.truncated, expected_len == 64);
            if expected_result == ReadResult::Error {
                check_eq!(result, Err(error.unwrap_or(FailureReason::InvalidValue)));
                check_eq!(values.len(), 1);
                check_eq!(link.opens, 0);
            } else {
                check_eq!(result, Ok(expected_len == 64 || error.is_some()));
                check_eq!(values.len(), 4);
                check_eq!(values.get(1).checked()?.value.as_slice(), [0x42]);
                check!(
                    values
                        .get(1)
                        .checked()?
                        .value
                        .bytes
                        .get(1..)
                        .checked()?
                        .iter()
                        .all(|&byte| byte == 0)
                );
            }
        }
        Ok(())
    }

    /// Returns success if cancellation publishes no partial read and timeout publishes an empty error.
    ///
    /// # Errors
    /// A canceled read published data or a timeout carried an unconfirmed prefix.
    #[test]
    fn partial_vendor_read_cancellation_and_timeout_never_publish_payload() -> Result<(), String> {
        for timeout in [false, true] {
            let mut session = admitted()?;
            let clock = Time::default();
            let vendor = Vendor {
                blocked: true,
                ..Default::default()
            };
            let mut link = Link::default();
            let mut publication = Publication::default();
            let updates = RefCell::new(Vec::new());
            let emit = async |update| {
                updates.borrow_mut().push(update);
            };
            {
                let mut work = pin!(identity_flow::run_connected(
                    &mut session,
                    &clock,
                    &vendor,
                    &mut link,
                    (10, [12, 14, 16, 18]),
                    &mut publication,
                    &emit,
                ));
                let mut cx = Context::from_waker(Waker::noop());
                check!(work.as_mut().poll(&mut cx).is_pending());
                if timeout {
                    clock.set(3_000);
                    check_eq!(work.as_mut().poll(&mut cx), Poll::Ready(Err(FailureReason::Timeout)));
                }
            }
            ready(identity_flow::publish_pending(&mut publication, &session, &emit))?;
            ready(identity_flow::publish_pending(&mut publication, &session, &emit))?;
            let values: Vec<_> = updates
                .into_inner()
                .into_iter()
                .filter_map(|observation| {
                    if let Update::Vendor(reading) = observation {
                        Some(reading)
                    } else {
                        None
                    }
                })
                .collect();
            check_eq!(values.len(), usize::from(timeout));
            if let Some(value) = values.first() {
                check_eq!(value.result, ReadResult::Error);
                check_eq!(value.failure, Some(FailureReason::Timeout));
                check_eq!(value.value, Payload::empty());
                check_eq!(value.elapsed_ms, 3_000);
            }
            check_eq!(link.opens, 0);
            check!(link.sent.is_empty());
        }
        Ok(())
    }

    /// Returns success if peer rejection retains its 16-bit L2CAP code and prevents any application bytes
    /// from being sent.
    ///
    /// # Errors
    /// The channel refusal code changed or INFO was attempted after refusal.
    #[test]
    fn channel_refusal_preserves_exact_code() -> Result<(), String> {
        let mut session = admitted()?;
        let clock = Time::default();
        let refusal = TransportFault {
            domain: TransportDomain::L2cap,
            code: Some(0x0005),
            partial_send: false,
        };
        let mut link = Link {
            open_error: Some(refusal),
            ..Default::default()
        };
        check_eq!(
            ready(identity_flow::run_connected(
                &mut session,
                &clock,
                &Vendor::default(),
                &mut link,
                (10, [12, 14, 16, 18]),
                &mut Publication::default(),
                &async |_| {}
            ))?,
            Err(FailureReason::Other)
        );
        check_eq!(session.fault().checked()?.reason, Reason::Transport(refusal));
        check!(link.sent.is_empty());
        Ok(())
    }

    /// Returns success if every complete-SDU split preserves the raw stream and malformed replies fail
    /// decoding.
    ///
    /// # Errors
    /// A valid split lost bytes or a malformed reply produced the wrong terminal reason.
    #[test]
    fn split_sdus_and_malformed_frames_use_production_decoder() -> Result<(), String> {
        for split in 1..info().len() {
            let mut session = admitted()?;
            let clock = Time::default();
            let mut link = Link::default();
            link.received.push_back(info().get(..split).checked()?.to_vec());
            link.received.push_back(info().get(split..).checked()?.to_vec());
            check_eq!(
                ready(identity_flow::run_connected(
                    &mut session,
                    &clock,
                    &Vendor::default(),
                    &mut link,
                    (10, [12, 14, 16, 18]),
                    &mut Publication::default(),
                    &async |_| {}
                ))?,
                Ok(false)
            );
            check_eq!(session.decoder().raw(), info());
            check_eq!(link.drops.load(Ordering::Relaxed), 2);
        }
        for (bytes, reason) in [
            (vec![], Reason::UnexpectedEmptySdu),
            (b"\x1f\xe5\0\0".to_vec(), Reason::Protocol(DecodeError::Remote(0xE5))),
            ([info(), info()].concat(), Reason::Protocol(DecodeError::TrailingData)),
        ] {
            let mut session = admitted()?;
            let clock = Time::default();
            let mut link = Link::default();
            link.received.push_back(bytes);
            check_eq!(
                ready(identity_flow::run_connected(
                    &mut session,
                    &clock,
                    &Vendor::default(),
                    &mut link,
                    (10, [12, 14, 16, 18]),
                    &mut Publication::default(),
                    &async |_| {}
                ))?,
                Err(FailureReason::InvalidValue)
            );
            check_eq!(session.fault().checked()?.reason, reason);
            check_eq!(link.drops.load(Ordering::Relaxed), 1);
        }
        Ok(())
    }

    /// Returns success if the received packet is released before publication and cleanup resumes the
    /// interrupted prefix at its exact offset.
    ///
    /// # Errors
    /// The received owner survived publication or cleanup lost or duplicated a retained prefix.
    #[test]
    fn cancelled_chunk_publication_can_flush_exact_evidence_during_cleanup() -> Result<(), String> {
        let mut session = admitted()?;
        let clock = Time::default();
        let vendor = Vendor::default();
        let mut link = Link::default();
        link.received.push_back(info());
        let dropped = Arc::clone(&link.drops);
        let mut publication = Publication::default();
        let updates = RefCell::new(Vec::new());
        let emit = async |update| {
            if matches!(update, Update::Chunk { offset: _, bytes: _ }) {
                verify_release(&dropped);
                pending::<()>().await;
            }
            updates.borrow_mut().push(update);
        };
        {
            let mut work = pin!(identity_flow::run_connected(
                &mut session,
                &clock,
                &vendor,
                &mut link,
                (10, [12, 14, 16, 18]),
                &mut publication,
                &emit
            ));
            check!(work.as_mut().poll(&mut Context::from_waker(Waker::noop())).is_pending());
        }
        check_eq!(session.event(EPOCH, 1, SessionEvent::Cancel), Ok(Stage::Closing));
        ready(identity_flow::publish_pending(
            &mut publication,
            &session,
            &async |update| {
                updates.borrow_mut().push(update);
            },
        ))?;
        let mut evidence = Evidence::new(0);
        for update in updates.into_inner() {
            check!(evidence.apply(update));
        }
        check_eq!(evidence.raw(), info());
        check_eq!(evidence.metadata().sdu_count, 1);
        check!(!evidence.raw_incomplete());
        check_eq!(
            session.event(EPOCH, 2, SessionEvent::CleanupComplete(CleanupResult::Clean)),
            Ok(Stage::Finished)
        );
        check!(matches!(session.outcome(), Some(Outcome::Failed(_))));
        Ok(())
    }

    /// Returns success if final INFO backpressure stays within its reply deadline even under collector
    /// policy.
    ///
    /// # Errors
    /// A blocked final publication extended the INFO deadline or lost the reply during cleanup.
    #[test]
    fn final_info_publication_cannot_consume_the_collection_window() -> Result<(), String> {
        for collector in [false, true] {
            let mut session = if collector {
                Session::new_for_collection()
            } else {
                Session::new()
            };
            check_eq!(session.start(EPOCH, 0), Ok(Stage::Connecting));
            check_eq!(session.event(EPOCH, 0, SessionEvent::Connected), Ok(Stage::Discovering));
            check_eq!(
                session.event(EPOCH, 0, SessionEvent::Discovered),
                Ok(Stage::TransportParameters)
            );
            let clock = Time::default();
            let vendor = Vendor::default();
            let mut link = Link::default();
            link.received.push_back(info());
            let drops = Arc::clone(&link.drops);
            let mut publication = Publication::default();
            let updates = RefCell::new(Vec::new());
            let blocked = async |update| {
                if matches!(update, Update::Chunk { offset: _, bytes: _ }) {
                    verify_release(&drops);
                    pending::<()>().await;
                }
                updates.borrow_mut().push(update);
            };
            {
                let mut work = pin!(identity_flow::run_connected(
                    &mut session,
                    &clock,
                    &vendor,
                    &mut link,
                    (10, [12, 14, 16, 18]),
                    &mut publication,
                    &blocked,
                ));
                let mut cx = Context::from_waker(Waker::noop());
                check!(work.as_mut().poll(&mut cx).is_pending());
                clock.set(2_000);
                check_eq!(work.as_mut().poll(&mut cx), Poll::Ready(Err(FailureReason::Timeout)));
            }
            check_eq!(link.sent, [vec![0x1F, 0x11, 0, 0]]);
            check!(session.fault().is_some());
            check!(session.outcome().is_none());
            session.begin_link_cleanup(EPOCH, clock.now_ms()).checked()?;
            check!(session.deadline_ms().checked()? <= 7_000);
            ready(identity_flow::publish_progress(
                &mut publication,
                &session,
                &clock,
                &async |update| {
                    updates.borrow_mut().push(update);
                },
            ))?;
            let mut evidence = Evidence::new(0);
            for update in updates.into_inner() {
                check!(evidence.apply(update));
            }
            check_eq!(evidence.raw(), info());
            check_eq!(evidence.metadata().sdu_count, 1);
            check!(!evidence.raw_incomplete());
        }
        Ok(())
    }

    /// Returns success if late or reversed queue-completion clocks preserve evidence while preventing
    /// collector handoff.
    ///
    /// # Errors
    /// A late or reversed completion advanced the collector or changed the retained raw evidence.
    #[test]
    fn final_info_publication_rechecks_completion_time_before_returning_success() -> Result<(), String> {
        for completion_ms in [2_099, 2_100, 99] {
            let mut session = Session::new_for_collection();
            check_eq!(session.start(EPOCH, 100), Ok(Stage::Connecting));
            check_eq!(
                session.event(EPOCH, 100, SessionEvent::Connected),
                Ok(Stage::Discovering)
            );
            check_eq!(
                session.event(EPOCH, 100, SessionEvent::Discovered),
                Ok(Stage::TransportParameters)
            );
            let clock = Time::default();
            clock.set(100);
            let mut link = Link::default();
            link.received.push_back(info());
            let updates = RefCell::new(Vec::new());
            let result = ready(identity_flow::run_connected(
                &mut session,
                &clock,
                &Vendor::default(),
                &mut link,
                (10, [12, 14, 16, 18]),
                &mut Publication::default(),
                &async |update| {
                    if matches!(update, Update::Chunk { offset: _, bytes: _ }) {
                        clock.set(completion_ms);
                    }
                    updates.borrow_mut().push(update);
                },
            ))?;
            check_eq!(
                result,
                if completion_ms == 2_099 {
                    Ok(false)
                } else {
                    Err(FailureReason::Timeout)
                }
            );
            check_eq!(
                updates
                    .borrow()
                    .iter()
                    .filter(|observation| matches!(observation, Update::Chunk { offset: _, bytes: _ }))
                    .count(),
                1
            );
            check_eq!(link.sent.len(), 1);
            check_eq!(session.fault().is_some(), completion_ms != 2_099);
            if completion_ms == 99 {
                check_eq!(session.fault().checked()?.reason, Reason::TimeReversed);
            }
        }
        Ok(())
    }

    /// Returns success if per-read and whole-stage deadlines release blocked I/O and prevent further sends.
    ///
    /// # Errors
    /// A blocked operation failed to suspend or did not expire at the exact deadline.
    #[test]
    fn blocked_io_times_out_at_its_fixed_deadline() -> Result<(), String> {
        for blocked in 0..=3 {
            let mut session = admitted()?;
            let clock = Time::default();
            let vendor = Vendor {
                blocked: blocked == 0,
                ..Default::default()
            };
            let mut link = Link {
                blocked,
                ..Default::default()
            };
            let mut publication = Publication::default();
            let mut work = pin!(identity_flow::run_connected(
                &mut session,
                &clock,
                &vendor,
                &mut link,
                (10, [12, 14, 16, 18]),
                &mut publication,
                &async |_| {}
            ));
            let mut cx = Context::from_waker(Waker::noop());
            check!(work.as_mut().poll(&mut cx).is_pending());
            clock.set(match blocked {
                0 => 3_000,
                1 => 5_000,
                _ => 2_000,
            });
            check_eq!(work.as_mut().poll(&mut cx), Poll::Ready(Err(FailureReason::Timeout)));
        }
        Ok(())
    }

    /// Returns success if capture and export preserve unknown completion after timeout or cancellation
    /// without repeating the submission.
    ///
    /// # Errors
    /// The interrupted write was retried or exported as confirmed or never attempted.
    #[test]
    fn interrupted_send_exports_unconfirmed_completion_without_retry() -> Result<(), String> {
        for timeout in [false, true] {
            let mut session = admitted()?;
            let clock = Time::default();
            let vendor = Vendor::default();
            let mut link = Link {
                blocked: 2,
                ..Default::default()
            };
            let mut publication = Publication::default();
            let updates = RefCell::new(Vec::new());
            let emit = async |update| {
                updates.borrow_mut().push(update);
            };
            {
                let mut work = pin!(identity_flow::run_connected(
                    &mut session,
                    &clock,
                    &vendor,
                    &mut link,
                    (10, [12, 14, 16, 18]),
                    &mut publication,
                    &emit,
                ));
                let mut cx = Context::from_waker(Waker::noop());
                check!(work.as_mut().poll(&mut cx).is_pending());
                if timeout {
                    clock.set(2_000);
                    check_eq!(work.as_mut().poll(&mut cx), Poll::Ready(Err(FailureReason::Timeout)));
                }
            }
            // The synthetic transport recorded every byte before its completion suspended.
            check_eq!(link.sent, [vec![0x1F, 0x11, 0, 0]]);
            if !timeout {
                clock.set(1);
                check_eq!(
                    session.event(EPOCH, clock.now_ms(), SessionEvent::Cancel),
                    Ok(Stage::Closing)
                );
            }
            ready(identity_flow::publish_progress(
                &mut publication,
                &session,
                &clock,
                &emit,
            ))?;
            ready(identity_flow::publish_progress(
                &mut publication,
                &session,
                &clock,
                &emit,
            ))?;
            check_eq!(session.fault().checked()?.stage, Stage::SendingInfo);
            check_eq!(
                session.take_request(EPOCH, clock.now_ms()).err(),
                Some(Rejected::Faulted)
            );
            check_eq!(link.sent.len(), 1);
            check!(
                !updates
                    .borrow()
                    .iter()
                    .any(|observation| matches!(observation, Update::RequestSubmitted { at_ms: _ }))
            );

            verify_interrupted_export(updates.into_inner(), clock.now_ms())?;
        }
        Ok(())
    }

    /// Pinned, non-Copy operation used to observe address stability and exclusive owner destruction.
    struct BorrowedWork<'owner> {
        /// Readiness is changed by the test between polls.
        ready: &'owner Cell<bool>,
        /// First polled address; subsequent polls must keep the same owner location.
        address: &'owner Cell<usize>,
        /// Destruction count, independent of timer or borrowed wrapper destruction.
        drops: &'owner Cell<usize>,
        /// Prevent movement after pinning, matching address-sensitive async owners.
        _pinned: PhantomPinned,
    }

    impl Future for BorrowedWork<'_> {
        /// Completion carries one test value; no resource ownership is returned.
        type Output = u8;

        /// Polls `self` at its fixed address; `_cx` is unused. Returns Pending until
        /// externally ready, then Ready(42); asserts that prior polls used this address.
        fn poll(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<u8> {
            let address = from_ref(self.as_ref().get_ref()).addr();
            if self.address.get() == 0 {
                self.address.set(address);
            }
            assert_eq!(self.address.get(), address, "pinned operation moved");
            if self.ready.get() {
                Poll::Ready(42)
            } else {
                Poll::Pending
            }
        }
    }

    impl Drop for BorrowedWork<'_> {
        /// Records the owning scope's release; dropping a pinned borrow must not invoke this.
        fn drop(&mut self) { self.drops.set(self.drops.get().strict_add(1)); }
    }

    /// Returns success if readiness, timeout and outer cancellation preserve the pinned owner until scope
    /// exit and release it before subsequent work.
    ///
    /// # Errors
    /// The borrowed future moved, resolved at the wrong deadline or was dropped by the timer.
    #[test]
    fn borrowed_deadline_work_stays_pinned_until_its_owner_scope_ends() -> Result<(), String> {
        for scenario in 0_u8..3 {
            let clock = Time::default();
            let complete = Cell::new(false);
            let address = Cell::new(0);
            let drops = Cell::new(0);
            {
                let mut operation = pin!(BorrowedWork {
                    ready: &complete,
                    address: &address,
                    drops: &drops,
                    _pinned: PhantomPinned,
                });
                {
                    let mut timed = pin!(identity_flow::before(&clock, 10, operation.as_mut()));
                    let mut cx = Context::from_waker(Waker::noop());
                    check!(timed.as_mut().poll(&mut cx).is_pending());
                    check!(timed.as_mut().poll(&mut cx).is_pending());
                    if scenario < 2 {
                        complete.set(true);
                        if scenario == 1 {
                            clock.set(10);
                        }
                        check_eq!(
                            timed.as_mut().poll(&mut cx),
                            Poll::Ready(if scenario == 0 {
                                Ok(42_u8)
                            } else {
                                Err(FailureReason::Timeout)
                            })
                        );
                    }
                }
                check_eq!(drops.get(), 0, "the timer owns a borrow, not the operation");
            }
            check_eq!(drops.get(), 1, "owner ended before cleanup/next operation");
        }
        Ok(())
    }

    /// Returns success if duplicate services, unreadable declarations, missing values and aliased handles
    /// all fail endpoint admission.
    ///
    /// # Errors
    /// An ambiguous endpoint set passed fresh-peer admission.
    #[test]
    fn endpoint_ambiguity_is_rejected_before_proprietary_work() -> Result<(), String> {
        for scenario in 0_u8..4 {
            let mut endpoints = FreshEndpoints::default();
            let service = Service {
                start: 10,
                end: 30,
                uuid: uuid(0xFFF1)?,
            };
            endpoints.observe(&InspectionItem::Service(service));
            if scenario == 0 {
                endpoints.observe(&InspectionItem::Service(Service {
                    start: 40,
                    end: 60,
                    ..service
                }));
            }
            for (index, value) in [0x0081, 0x0082, 0xFFF2, 0xFFF3].into_iter().enumerate() {
                if scenario == 2 && index == 3 {
                    continue;
                }
                endpoints.observe(&InspectionItem::Characteristic(Characteristic {
                    service_start: 10,
                    declaration: 11_u16.strict_add(u16::try_from(index).checked()?.strict_mul(2)),
                    handle: if scenario == 3 {
                        12
                    } else {
                        12_u16.strict_add(u16::try_from(index).checked()?.strict_mul(2))
                    },
                    properties: if scenario == 1 { 0 } else { 2 },
                    uuid: uuid(value)?,
                }));
            }
            check_eq!(
                endpoints.finish(),
                Err(if scenario == 2 {
                    FailureReason::NotFound
                } else {
                    FailureReason::InvalidValue
                }),
                "inventory scenario {scenario}"
            );
        }
        Ok(())
    }

    /// Returns success if the error adapter preserves the ATT namespace and exact status code.
    ///
    /// # Errors
    /// The adapter lost the ATT status namespace or raw error code.
    #[test]
    fn read_error_mapping_preserves_att_namespace() -> Result<(), String> {
        check_eq!(
            errors::failure_reason::<()>(trouble_host::BleHostError::BleHost(trouble_host::Error::Att(
                AttErrorCode::new(5)
            ))),
            FailureReason::Att(5)
        );
        Ok(())
    }

    /// Returns success if cleanup publishes completed reads, channel opens and INFO writes exactly once
    /// after publication is canceled.
    ///
    /// # Errors
    /// Cleanup lost, reordered or repeated a completed observation.
    #[test]
    fn cancelled_irreversible_observations_are_flushed_once_during_cleanup() -> Result<(), String> {
        for phase in 0_u8..3 {
            let mut session = admitted()?;
            let clock = Time::default();
            clock.set(1);
            let vendor = Vendor::default();
            let mut link = Link::default();
            link.received.push_back(info());
            let mut publication = Publication::default();
            let updates = RefCell::new(Vec::new());
            let emit = async |update| {
                let block = match update {
                    Update::Vendor(_) => phase == 0,
                    Update::Channel(parameters) => phase == 1 && parameters.local_mtu.is_some(),
                    Update::RequestSubmitted { at_ms: _ } => phase == 2,
                    Update::Start { at_ms: _ }
                    | Update::Stage {
                        stage: _,
                        at_ms: _,
                        fault: _,
                    }
                    | Update::Sdu { length: _ }
                    | Update::Chunk { offset: _, bytes: _ }
                    | Update::End { at_ms: _, cleanup: _ } => false,
                };
                if block {
                    pending::<()>().await;
                }
                updates.borrow_mut().push(update);
            };
            {
                let mut work = pin!(identity_flow::run_connected(
                    &mut session,
                    &clock,
                    &vendor,
                    &mut link,
                    (10, [12, 14, 16, 18]),
                    &mut publication,
                    &emit
                ));
                check!(work.as_mut().poll(&mut Context::from_waker(Waker::noop())).is_pending());
            }
            clock.set(2);
            check_eq!(session.event(EPOCH, 2, SessionEvent::Cancel), Ok(Stage::Closing));
            ready(identity_flow::publish_progress(
                &mut publication,
                &session,
                &clock,
                &async |update| {
                    updates.borrow_mut().push(update);
                },
            ))?;
            ready(identity_flow::publish_progress(
                &mut publication,
                &session,
                &clock,
                &async |update| {
                    updates.borrow_mut().push(update);
                },
            ))?;
            let published = updates.into_inner();
            let mut evidence = Evidence::new(0);
            for &update in &published {
                check!(
                    evidence.apply(update),
                    "out-of-order retained update in phase {phase}: {update:?}"
                );
            }
            let expected_count = match phase {
            0 => {
                published
                    .iter()
                    .filter(|observation| matches!(observation, Update::Vendor(reading) if reading.handle == 12 && reading.result == ReadResult::Ok))
                    .count()
            }
            1 => {
                published
                    .iter()
                    .filter(|observation| matches!(observation, Update::Channel(parameters) if parameters.local_mtu == Some(245)))
                    .count()
            }
            _ => {
                published
                    .iter()
                    .filter(|observation| matches!(observation, Update::RequestSubmitted {at_ms:_}))
                    .count()
            }
        };
            check_eq!(expected_count, 1, "completed operation evidence lost in phase {phase}");
            if phase == 2 {
                check!(
                    published
                        .iter()
                        .any(|observation| matches!(observation, Update::RequestSubmitted { at_ms: 1 }))
                );
            }
        }
        Ok(())
    }

    /// Returns a synthetic short UUID from `value` in Bluetooth little-endian order.
    ///
    /// # Errors
    /// The two-byte Bluetooth UUID was not admitted by the wire decoder.
    fn uuid(value: u16) -> Result<Uuid, String> { Uuid::from_wire(&value.to_le_bytes()).checked() }

    /// Returns success if an operation completing at expiry retains its observation without authorizing the
    /// next stage.
    ///
    /// # Errors
    /// The scheduler failed to retain the observed value or allowed further authority at expiry.
    #[test]
    fn completion_at_deadline_retains_value_without_advancing_session() -> Result<(), String> {
        let mut session = admitted()?;
        let clock = Time::default();
        let deadline = session.deadline_ms().checked()?;
        check_eq!(
            ready(identity_flow::before(&clock, deadline, async {
                clock.set(deadline);
                42_i32
            }))?,
            Ok(42_i32)
        );
        check_eq!(
            session.event(EPOCH, clock.now_ms(), SessionEvent::ParametersReady),
            Err(Rejected::Faulted)
        );
        check_eq!(session.stage(), Stage::Closing);
        check_eq!(session.fault().checked()?.reason, Reason::TimedOut);
        Ok(())
    }

    /// Fresh endpoint collection must retain only the scoped service and ordered value handles.
    ///
    /// # Errors
    /// The unique readable inventory returned the wrong service or handle order.
    #[test]
    fn fresh_inventory_qualifies_four_unique_readable_vendor_handles() -> Result<(), String> {
        let mut endpoints = FreshEndpoints::default();
        endpoints.observe(&InspectionItem::Service(Service {
            start: 10,
            end: 30,
            uuid: uuid(0xFFF1)?,
        }));
        for (index, value) in [0x0081, 0x0082, 0xFFF2, 0xFFF3].into_iter().enumerate() {
            endpoints.observe(&InspectionItem::Characteristic(Characteristic {
                service_start: 10,
                declaration: 11_u16.strict_add(u16::try_from(index).checked()?.strict_mul(2)),
                handle: 12_u16.strict_add(u16::try_from(index).checked()?.strict_mul(2)),
                properties: 2,
                uuid: uuid(value)?,
            }));
        }
        check_eq!(endpoints.finish(), Ok((10, [12, 14, 16, 18])));
        Ok(())
    }

    /// Returns success if replaying `updates` and exporting at `now_ms` milliseconds since boot leaves
    /// submission effects unknown in JSON.
    ///
    /// # Errors
    /// Reports invalid synthetic inventory, rejected capture bytes or a false completion in JSON.
    fn verify_interrupted_export(
        updates: Vec<Update>,
        now_ms: u64,
    ) -> Result<(), String> {
        use dashboard_core::discovery::capture::{self, BuildIdentity, BuildProfile};
        use dashboard_core::discovery::{Advertisement, Input, Peer, Probe, RadioPhase, ReportKind};
        use dashboard_host_validation::probe_captures::decode_json;

        let mut probe = Probe::new();
        probe.state_mut().identity_mode = true;
        probe.state_mut().catalog.observe(Advertisement::new(
            Peer {
                address: [1, 2, 3, 4, 5, 6],
                random: false,
            },
            ReportKind::Connectable,
            -50,
            b"\x06\x09Label",
            0,
        ));
        check!(matches!(
            probe.input(Input::Click, 0).map(|request| request.action),
            Some(Action::Inspect(_))
        ));
        probe.state_mut().phase = RadioPhase::Paused;
        probe
            .state_mut()
            .inspection
            .accept(InspectionItem::Identity(Update::Start { at_ms: 0 }));
        probe.state_mut().inspection.accept(InspectionItem::Service(Service {
            start: 10,
            end: 30,
            uuid: uuid(0xFFF1)?,
        }));
        for (index, value) in [0x0081, 0x0082, 0xFFF2, 0xFFF3].into_iter().enumerate() {
            probe
                .state_mut()
                .inspection
                .accept(InspectionItem::Characteristic(Characteristic {
                    service_start: 10,
                    declaration: 11_u16.strict_add(u16::try_from(index).checked()?.strict_mul(2)),
                    handle: 12_u16.strict_add(u16::try_from(index).checked()?.strict_mul(2)),
                    properties: 2,
                    uuid: uuid(value)?,
                }));
        }
        probe.state_mut().inspection.stages = [true; 4];
        for update in updates {
            probe.state_mut().inspection.accept(InspectionItem::Identity(update));
        }
        check_eq!(probe.state().inspection.malformed, 0);
        check!(
            probe
                .state()
                .inspection
                .identity
                .as_ref()
                .checked()?
                .metadata()
                .request_submitted_at_ms
                .is_none()
        );
        let mut bytes = vec![0; 8192];
        let length = capture::encode(
            &probe,
            BuildIdentity {
                source_digest: [0x55; 32],
                cpu_hz: 150_000_000,
                spi_hz: 37_500_000,
                profile: BuildProfile::Stock,
                source_identity_available: true,
            },
            now_ms,
            &mut bytes,
        )
        .checked()?;
        let value = decode_json(bytes.get(..length).checked()?)?;
        check_eq!(value.get("schema").checked()?, &5_u8);
        let request = value.pointer("/ngm_identity/request").checked()?;
        check_eq!(
            request.get("submitted").checked()?,
            &false,
            "legacy field records completion only"
        );
        check!(request.get("submitted_at_boot_ms").checked()?.is_null());
        check_eq!(request.get("local_completion_confirmed").checked()?, &false);
        check_eq!(
            request.get("outcome").checked()?,
            "unconfirmed",
            "recorded bytes must never be called unsent"
        );
        Ok(())
    }
    /// Returns success if a stale failure at expiry leaves the live owner's clock, deadline and authority
    /// intact.
    ///
    /// # Errors
    /// A stale operation changed the live session or its deadline before the current owner reported failure.
    #[test]
    fn stale_failure_does_not_consume_the_live_epoch() -> Result<(), String> {
        let mut session = Session::new();
        check_eq!(session.start(EPOCH, 100), Ok(Stage::Connecting));
        let deadline = session.deadline_ms().checked()?;
        let clock = Time(AtomicU64::new(deadline));
        let stale = Epoch { operation: 2, ..EPOCH };
        identity_flow::fail(&mut session, stale, &clock, FailureReason::Disconnected);
        check_eq!(session.epoch(), Some(EPOCH));
        check_eq!(session.stage(), Stage::Connecting);
        check_eq!(session.deadline_ms(), Some(deadline));
        check_eq!(session.fault(), None);
        check_eq!(
            session.event(EPOCH, 101, SessionEvent::Connected),
            Ok(Stage::Discovering)
        );
        Ok(())
    }

    /// Returns success if reversal or exact expiry takes priority over a simultaneous transport failure and
    /// remains the first cause after teardown.
    ///
    /// # Errors
    /// The first cause, observed time or cleanup deadline changed after another fault or clean teardown.
    #[test]
    fn transport_failure_preserves_the_first_time_fault() -> Result<(), String> {
        for expected in [Reason::TimeReversed, Reason::TimedOut] {
            let mut session = Session::new();
            check_eq!(session.start(EPOCH, 100), Ok(Stage::Connecting));
            let expires = session.deadline_ms().checked()?;
            let observed = if expected == Reason::TimeReversed { 99 } else { expires };
            let clock = Time(AtomicU64::new(observed));
            identity_flow::fail(&mut session, EPOCH, &clock, FailureReason::Att(5));
            let cause = session.fault().checked()?;
            check_eq!(cause.stage, Stage::Connecting);
            check_eq!(cause.reason, expected);
            check_eq!(cause.at_ms, observed);
            check_eq!(session.stage(), Stage::Closing);
            let cleanup = observed.max(100).checked_add(5000).checked()?;
            check_eq!(session.deadline_ms(), Some(cleanup));
            clock.set(observed.max(100).checked_add(1).checked()?);
            identity_flow::fail(&mut session, EPOCH, &clock, FailureReason::Hci(8));
            check_eq!(session.fault(), Some(cause));
            check_eq!(session.deadline_ms(), Some(cleanup));
            check_eq!(
                session.event(
                    EPOCH,
                    clock.now_ms(),
                    SessionEvent::CleanupComplete(CleanupResult::Clean)
                ),
                Ok(Stage::Finished)
            );
            check_eq!(session.outcome(), Some(Outcome::Failed(cause)));
        }
        Ok(())
    }

    /// Returns success if a partial send and a failed receive retain distinct effects without retrying or
    /// claiming complete INFO.
    ///
    /// # Errors
    /// The caller lost the transport code, emitted an invented receipt or replaced the first failure.
    #[test]
    fn failed_info_io_preserves_stage_partial_effects_and_first_cause() -> Result<(), String> {
        for failed_send in [true, false] {
            let fault = TransportFault {
                domain: TransportDomain::Hci,
                code: Some(0x13),
                partial_send: failed_send,
            };
            let mut session = admitted()?;
            let clock = Time::default();
            let vendor = Vendor::default();
            let mut link = Link {
                send_error: failed_send.then_some(fault),
                receive_error: (!failed_send).then_some(fault),
                received: VecDeque::from([info()]),
                ..Link::default()
            };
            let mut publication = Publication::default();
            let observations = RefCell::new(Vec::new());
            let emit = async |update| {
                observations.borrow_mut().push(update);
            };
            let result = ready(identity_flow::run_connected(
                &mut session,
                &clock,
                &vendor,
                &mut link,
                (10, [12, 14, 16, 18]),
                &mut publication,
                &emit,
            ))?;
            check_eq!(result, Err(FailureReason::Other));
            check_eq!(link.opens, 1);
            check_eq!(link.sent, [vec![0x1F, 0x11, 0, 0]]);
            check_eq!(link.received, VecDeque::from([info()]));
            check_eq!(link.drops.load(Ordering::Relaxed), 0);
            let first = session.fault().checked()?;
            check_eq!(
                first.stage,
                if failed_send {
                    Stage::SendingInfo
                } else {
                    Stage::AwaitingInfo
                }
            );
            check_eq!(first.reason, Reason::Transport(fault));
            check_eq!(session.stage(), Stage::Closing);
            check_eq!(session.take_request(EPOCH, 0).err(), Some(Rejected::Faulted));
            clock.set(1);
            identity_flow::fail(&mut session, EPOCH, &clock, FailureReason::Disconnected);
            ready(identity_flow::publish_progress(
                &mut publication,
                &session,
                &clock,
                &emit,
            ))?;
            ready(identity_flow::publish_progress(
                &mut publication,
                &session,
                &clock,
                &emit,
            ))?;
            let mut evidence = Evidence::new(0);
            let mut receipts = 0_usize;
            for observation in observations.into_inner() {
                if matches!(observation, Update::RequestSubmitted { at_ms: _ }) {
                    receipts = receipts.strict_add(1);
                }
                check!(evidence.apply(observation), "failed I/O observation {observation:?}");
            }
            check_eq!(receipts, usize::from(!failed_send));
            check_eq!(evidence.metadata().request_submitted_at_ms, (!failed_send).then_some(0));
            check_eq!(evidence.metadata().fault, Some(first));
            check!(evidence.raw().is_empty());
            check_eq!(
                session.event(EPOCH, 2, SessionEvent::CleanupComplete(CleanupResult::Clean)),
                Ok(Stage::Finished)
            );
            check_eq!(session.outcome(), Some(Outcome::Failed(first)));
            check!(!evidence.successful());
        }
        Ok(())
    }
}
