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
//! Polled connection supervision and cleanup publication ordering using real production futures with scripted
//! readiness.

#[path = "../../firmware/ble-probe/src/session.rs"]
pub mod session;
/// Production disconnect reporting for standard inspection.
#[path = "../../firmware/ble-probe/src/standard_cleanup.rs"]
pub mod standard_cleanup;

#[cfg(test)]
mod tests {
    //! Poll startup, event, cancellation and terminal paths through real supervision futures.
    use core::cell::{Cell, RefCell};
    use core::future::{pending, poll_fn, ready};
    use core::pin::pin;
    use core::task::{Context, Poll, Waker};
    use core::{hint, ptr};

    use super::{session, standard_cleanup};

    /// Non-Copy client large enough to expose ownership transfers across async states.
    struct LargeClient<'observations> {
        /// Initialized payload retained by the supervisor for the whole callback.
        bytes: [u8; 4096],
        /// Drop sequence shared with the borrower and event consumer.
        drops: &'observations RefCell<Vec<&'static str>>,
    }
    impl Drop for LargeClient<'_> {
        /// Records owner release after every active borrower has been destroyed.
        fn drop(&mut self) { self.drops.borrow_mut().push("client"); }
    }

    /// Borrow held across suspension; its destructor accesses the still-live owner.
    struct ClientBorrow<'borrow, 'observations>(
        /// Supervisor-owned client whose lifetime covers the borrowing future.
        &'borrow LargeClient<'observations>,
    );
    impl Drop for ClientBorrow<'_, '_> {
        /// Checks retained bytes and records borrower release before client destruction.
        fn drop(&mut self) {
            assert!(self.0.bytes.iter().all(|&byte| byte == 0xA5));
            self.0.drops.borrow_mut().push("borrow");
        }
    }

    /// Lending keeps one stable non-Copy client alive until completion, event failure or outer cancellation.
    ///
    /// # Panics
    /// Fails if the borrower moves, outlives its client or releases twice.
    #[test]
    fn large_client_is_borrowed_until_work_drop_then_released_once() {
        for outcome in 0_u8..3 {
            let drops = RefCell::new(Vec::new());
            let finish = Cell::new(false);
            let address = Cell::new(0_usize);
            {
                let mut supervisor = pin!(session::inspect_with_events(
                    ready(Ok::<_, &str>(LargeClient {
                        bytes: [0xA5; 4096],
                        drops: &drops
                    })),
                    async |client: &LargeClient<'_>| {
                        let _borrow = ClientBorrow(client);
                        address.set(ptr::from_ref(client).addr());
                        poll_fn(|_| {
                            assert_eq!(ptr::from_ref(client).addr(), address.get());
                            assert!(client.bytes.iter().all(|&byte| byte == 0xA5));
                            if finish.get() && outcome == 0 {
                                Poll::Ready(Ok(true))
                            } else {
                                Poll::Pending
                            }
                        })
                        .await
                    },
                    poll_fn(|_| {
                        if finish.get() && outcome == 1 {
                            Poll::Ready("event failed")
                        } else {
                            Poll::Pending
                        }
                    }),
                ));
                let mut cx = Context::from_waker(Waker::noop());
                assert_eq!(supervisor.as_mut().poll(&mut cx), Poll::Pending);
                assert_ne!(address.get(), 0);
                assert!(drops.borrow().is_empty());
                finish.set(true);
                if outcome != 2 {
                    assert_eq!(
                        supervisor.as_mut().poll(&mut cx),
                        Poll::Ready(if outcome == 0 { Ok(true) } else { Err("event failed") })
                    );
                    assert_eq!(&*drops.borrow(), &["borrow", "client"]);
                }
            }
            assert_eq!(&*drops.borrow(), &["borrow", "client"]);
        }
    }

    /// Pending or canceled HCI work is not completion; a real result latches synchronously once.
    ///
    /// # Panics
    /// Fails if the completion latch fires early, twice or after cancellation.
    #[test]
    fn host_completion_latch_runs_only_after_runner_result() {
        let latched = Cell::new(0_usize);
        {
            let pending_runner = pin!(pending::<()>());
            let mut runner = pin!(session::latch_completion(pending_runner, || {
                latched.set(latched.get() + 1);
            }));
            assert!(
                runner
                    .as_mut()
                    .poll(&mut Context::from_waker(Waker::noop()))
                    .is_pending()
            );
        }
        assert_eq!(latched.get(), 0);
        let ready_runner = pin!(ready(Err::<(), _>(42_u8)));
        let mut runner = pin!(session::latch_completion(ready_runner, || {
            latched.set(latched.get() + 1);
        }));
        assert_eq!(
            runner.as_mut().poll(&mut Context::from_waker(Waker::noop())),
            Poll::Ready(Err(42_u8))
        );
        assert_eq!(latched.get(), 1);
    }

    /// Connection-event failure remains observable while MTU startup waits and prevents inventory creation.
    ///
    /// # Panics
    /// Fails if an event failure allows discovery while MTU startup is pending.
    #[test]
    fn connection_event_failure_is_observed_while_mtu_is_still_pending() {
        let run_called = Cell::new(false);
        let mut session = pin!(session::inspect_with_events(
            pending::<Result<(), &str>>(),
            async |&()| {
                run_called.set(true);
                Ok::<_, &str>(true)
            },
            ready("connection parameters rejected"),
        ));
        assert_eq!(
            session.as_mut().poll(&mut Context::from_waker(Waker::noop())),
            Poll::Ready(Err("connection parameters rejected"))
        );
        assert!(!run_called.get());
    }

    /// Event work progresses during startup and inventory; completed startup is never repolled or recreated.
    ///
    /// # Panics
    /// Fails if startup restarts, inventory stalls or event polling loses progress.
    #[test]
    fn event_work_progresses_during_startup_and_inventory_without_restarting_startup() {
        let stage = Cell::new(0_usize);
        let startup_polls = Cell::new(0_usize);
        let event_polls = Cell::new(0_usize);
        let client_runs = Cell::new(0_usize);
        let mut session = pin!(session::inspect_with_events(
            poll_fn(|_| {
                startup_polls.set(startup_polls.get() + 1);
                if stage.get() == 0 {
                    Poll::Pending
                } else {
                    Poll::Ready(Ok::<_, &str>(42_u8))
                }
            }),
            async |client| {
                assert_eq!(*client, 42_u8);
                client_runs.set(client_runs.get() + 1);
                poll_fn(|_| {
                    if stage.get() < 2 {
                        Poll::Pending
                    } else {
                        Poll::Ready(Ok(true))
                    }
                })
                .await
            },
            poll_fn(|_| {
                event_polls.set(event_polls.get() + 1);
                Poll::<&str>::Pending
            }),
        ));
        let mut cx = Context::from_waker(Waker::noop());
        assert_eq!(session.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!((startup_polls.get(), event_polls.get(), client_runs.get()), (1, 1, 0));
        stage.set(1);
        assert_eq!(session.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!((startup_polls.get(), event_polls.get(), client_runs.get()), (2, 2, 1));
        stage.set(2);
        assert_eq!(session.as_mut().poll(&mut cx), Poll::Ready(Ok(true)));
        assert_eq!(startup_polls.get(), 2);
        assert_eq!(client_runs.get(), 1);
    }

    /// Simultaneously ready startup/event failures preserve the startup error and do not invoke discovery.
    ///
    /// # Panics
    /// Fails if simultaneous event failure masks the MTU error or starts discovery.
    #[test]
    fn immediate_mtu_failure_keeps_stage_error_and_never_starts_discovery() {
        let called = Cell::new(false);
        let mut session = pin!(session::inspect_with_events(
            ready(Err::<(), _>("MTU error")),
            async |&()| {
                called.set(true);
                Ok(true)
            },
            ready("disconnect notification"),
        ));
        assert_eq!(
            session.as_mut().poll(&mut Context::from_waker(Waker::noop())),
            Poll::Ready(Err("MTU error"))
        );
        assert!(!called.get(), "failed startup must not discover");
    }

    /// Marks when a future-owned guard is released.
    struct DropFlag<'flag>(
        /// Borrowed flag set on drop; must outlive the owning future.
        &'flag Cell<bool>,
    );
    impl Drop for DropFlag<'_> {
        /// Marks the borrowed flag true on normal completion or cancellation.
        fn drop(&mut self) { self.0.set(true); }
    }

    /// Connection failure drops both active work and event future before supervision returns in either phase.
    ///
    /// # Panics
    /// Fails if link cleanup observes either active future still held.
    #[test]
    fn connection_failure_drops_the_active_work_before_returning() {
        for during_startup in [true, false] {
            let work_dropped = Cell::new(false);
            let events_dropped = Cell::new(false);
            let work_guard = DropFlag(&work_dropped);
            let events_guard = DropFlag(&events_dropped);
            let mut session = pin!(session::inspect_with_events(
                async move {
                    let guard = work_guard;
                    if during_startup {
                        pending::<()>().await;
                    }
                    Ok::<_, &str>(guard)
                },
                async |guard: &DropFlag<'_>| {
                    assert!(!guard.0.get(), "work owner must outlive the borrowed operation");
                    pending::<Result<bool, &str>>().await
                },
                async move {
                    let _guard = events_guard;
                    "disconnect"
                },
            ));
            assert_eq!(
                session.as_mut().poll(&mut Context::from_waker(Waker::noop())),
                Poll::Ready(Err("disconnect"))
            );
            assert!(work_dropped.get(), "active work must be gone before link cleanup");
            assert!(events_dropped.get());
        }
    }

    /// Successful inventory drops the losing pending event consumer before returning its result.
    ///
    /// # Panics
    /// Fails if successful inventory retains its losing event consumer.
    #[test]
    fn completed_inventory_drops_event_consumer_before_returning() {
        let events_dropped = Cell::new(false);
        let events_guard = DropFlag(&events_dropped);
        let mut session = pin!(session::inspect_with_events(
            ready(Ok::<_, &str>(42_u8)),
            async |client| Ok(*client),
            async move {
                let _guard = events_guard;
                pending::<&str>().await
            },
        ));
        assert_eq!(
            session.as_mut().poll(&mut Context::from_waker(Waker::noop())),
            Poll::Ready(Ok(42_u8))
        );
        assert!(events_dropped.get());
    }

    /// Dropping the outer pending supervisor releases both work and event guards during startup or discovery.
    ///
    /// # Panics
    /// Fails if a canceled supervisor retains either pending operation.
    #[test]
    fn outer_cancellation_drops_both_waits_in_mtu_and_discovery_phases() {
        for during_startup in [true, false] {
            let work_dropped = Cell::new(false);
            let events_dropped = Cell::new(false);
            {
                let work_guard = DropFlag(&work_dropped);
                let events_guard = DropFlag(&events_dropped);
                let mut session = pin!(session::inspect_with_events(
                    async move {
                        let guard = work_guard;
                        if during_startup {
                            pending::<()>().await;
                        }
                        Ok::<_, &str>(guard)
                    },
                    async |guard: &DropFlag<'_>| {
                        assert!(!guard.0.get(), "work owner must outlive the borrowed operation");
                        pending::<Result<bool, &str>>().await
                    },
                    async move {
                        let _guard = events_guard;
                        pending::<&str>().await
                    },
                ));
                assert_eq!(
                    session.as_mut().poll(&mut Context::from_waker(Waker::noop())),
                    Poll::Pending
                );
            }
            assert!(work_dropped.get());
            assert!(events_dropped.get());
        }
    }

    /// Borrowed pinned operations must leave their owning scope before outer cleanup; guards prove both are dropped
    /// first.
    ///
    /// # Panics
    /// Fails if outer cleanup runs before dropping the owned waiters.
    #[test]
    fn borrowed_startup_and_event_futures_are_dropped_before_outer_cleanup() {
        for during_startup in [true, false] {
            let work_dropped = Cell::new(false);
            let events_dropped = Cell::new(false);
            let mut inspection = pin!(async {
                let result = {
                    let work_guard = DropFlag(&work_dropped);
                    let events_guard = DropFlag(&events_dropped);
                    let startup = pin!(async move {
                        let guard = work_guard;
                        if during_startup {
                            pending::<()>().await;
                        }
                        Ok::<_, &str>(guard)
                    });
                    let events = pin!(async move {
                        let _guard = events_guard;
                        "disconnect"
                    });
                    session::inspect_with_events(
                        startup,
                        async |guard: &DropFlag<'_>| {
                            assert!(!guard.0.get(), "work owner must outlive the borrowed operation");
                            pending::<Result<bool, &str>>().await
                        },
                        events,
                    )
                    .await
                };
                // Cleanup starts outside the scope owning the pinned operations.
                assert!(work_dropped.get());
                assert!(events_dropped.get());
                result
            });
            assert_eq!(
                inspection.as_mut().poll(&mut Context::from_waker(Waker::noop())),
                Poll::Ready(Err("disconnect"))
            );
        }
    }

    /// Every attempt awaits cleanup acknowledgment, then samples context and publishes it before End, including failed
    /// connects.
    ///
    /// # Panics
    /// Fails if cleanup or context order, end time, revision or terminal reason differs.
    #[test]
    fn every_attempt_publishes_end_after_cleanup_ack_including_failed_connect() {
        use dashboard_core::discovery::{ConnectionFailureContext, Event, FailureReason};
        for (connected, cleanup_ok, reason) in [
            (false, true, None),
            (true, true, Some(0x13)),
            (true, true, Some(0x16)),
            (true, true, Some(0x22)),
            (true, true, None),
            (false, false, None),
            (true, false, None),
        ] {
            let ack = Cell::new(false);
            let events = RefCell::new(Vec::new());
            let mut finish = pin!(standard_cleanup::finish_cleanup(
                77,
                poll_fn(|_| {
                    if ack.get() {
                        Poll::Ready(cleanup_ok)
                    } else {
                        Poll::Pending
                    }
                }),
                || 1234,
                || {
                    assert!(ack.get(), "sample terminal/local context after the wait resolves");
                    connected.then_some(ConnectionFailureContext {
                        local_error: Some(FailureReason::Codec),
                        disconnect_reason: reason,
                    })
                },
                async |event| events.borrow_mut().push(event)
            ));
            let mut cx = Context::from_waker(Waker::noop());
            assert_eq!(finish.as_mut().poll(&mut cx), Poll::Pending);
            assert!(
                events.borrow().is_empty(),
                "no successful End before actual cleanup acknowledgement"
            );
            ack.set(true);
            assert_eq!(finish.as_mut().poll(&mut cx), Poll::Ready(cleanup_ok));
            let published = events.borrow();
            assert_eq!(published.len(), if connected { 2 } else { 1 });
            if connected {
                assert!(
                    matches!(published.first(), Some(Event::FailureContext { revision: 77, context })
                if context.local_error == Some(FailureReason::Codec) && context.disconnect_reason == reason)
                );
            }
            assert!(
                matches!(published.last(), Some(Event::InspectionEnd { revision: 77, at_ms: 1234, cleanup_complete, disconnect_reason })
            if *cleanup_complete == cleanup_ok && *disconnect_reason == reason)
            );
        }
    }

    /// Terminal-latch metadata must borrow a large suspended runner without embedding its payload.
    ///
    /// # Panics
    /// Fails if the latch stores the runner payload instead of borrowing it.
    #[test]
    fn terminal_latch_does_not_duplicate_runner_storage() {
        let runner = async {
            let payload = [0xA5_u8; 4096];
            pending::<()>().await;
            assert_eq!(hint::black_box(payload), [0xA5; 4096]);
        };
        assert!(size_of_val(&runner) >= 4096);
        let pinned = pin!(runner);
        let latch = session::latch_completion(pinned, || {});
        assert!(size_of_val(&latch) < 256, "latch duplicates runner storage");
    }

    /// The caller releases its runner once on Ready or cancellation; only actual Ready runs the latch.
    ///
    /// # Panics
    /// Fails if the runner is released late or completion latches on an unready poll.
    #[test]
    fn borrowed_latch_keeps_runner_owner_until_race_scope_ends() {
        for complete in [false, true] {
            for poll in [false, true] {
                let dropped = Cell::new(false);
                let latched = Cell::new(0_usize);
                {
                    let owner = DropFlag(&dropped);
                    let runner = pin!(async move {
                        let _owner = owner;
                        if !complete {
                            pending::<()>().await;
                        }
                    });
                    let mut latch = pin!(session::latch_completion(runner, || latched.set(latched.get() + 1)));
                    if poll {
                        assert_eq!(
                            latch.as_mut().poll(&mut Context::from_waker(Waker::noop())).is_ready(),
                            complete
                        );
                    }
                    assert_eq!(latched.get(), usize::from(poll && complete));
                }
                assert!(dropped.get(), "runner owner must be gone before outer cleanup");
                assert_eq!(latched.get(), usize::from(poll && complete));
            }
        }
    }
}
