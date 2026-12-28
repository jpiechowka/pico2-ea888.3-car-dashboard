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
//! Actual probe operation admission prevents flash maintenance from parking a live connection.
#[path = "../../firmware/ble-probe/src/operation_gate.rs"]
pub mod bridge;
#[path = "../../firmware/ble-probe/src/event_delivery.rs"]
pub mod events;
#[path = "../../firmware/ble-probe/src/terminal_latch.rs"]
pub mod session;

#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Exercise exclusive admission, terminal host failure and concurrent lease release.
    use core::cell::Cell;
    use core::future::{pending, poll_fn};
    use core::pin::pin;
    use core::sync::atomic::Ordering;
    use core::task::{Context, Poll, Waker};
    use std::sync::Barrier;
    use std::thread;

    use dashboard_core::discovery::Event;
    use embassy_futures::select::{Either, select};

    use super::checks::{Checked as _, check, check_eq};
    use super::{bridge, events, session};

    /// A full real event queue cannot hide HCI death or admit mutation after canceled work releases its lease.
    ///
    /// # Errors
    /// Returns an error for early publication, lost fatal visibility, missing cancellation or reopened admission.
    #[test]
    fn stopped_host_latches_before_operation_drop_and_blocked_terminal_publication() -> Result<(), String> {
        let stopped = Cell::new(false);
        let dropped = Cell::new(false);
        let revision = 1;
        let terminal = Event::InspectionEnd {
            revision,
            at_ms: 1,
            cleanup_complete: false,
            disconnect_reason: None,
        };
        bridge::RADIO_READY.store(true, Ordering::Release);
        for _ in 0_u8..8 {
            events::EVENTS.try_send(terminal).checked()?;
        }
        let hci = poll_fn(|_| if stopped.get() { Poll::Ready(()) } else { Poll::Pending });
        let work = async {
            let lease = bridge::OPERATION_GATE.connection().checked()?;
            let guard = Released(&dropped);
            pending::<()>().await;
            drop((lease, guard));
            Ok::<(), String>(())
        };
        let mut host = pin!(async {
            let runner = pin!(hci);
            check!(matches!(
                select(session::latch_completion(runner, bridge::latch_radio_fault), work).await,
                Either::First(())
            ));
            events::emit_event(terminal).await;
            Ok::<(), String>(())
        });
        let mut cx = Context::from_waker(Waker::noop());
        check!(host.as_mut().poll(&mut cx).is_pending());
        check!(bridge::OPERATION_GATE.mutation().is_none());
        stopped.set(true);
        check!(host.as_mut().poll(&mut cx).is_pending());
        check!(dropped.get());
        check!(
            bridge::RADIO_FATAL.load(Ordering::Acquire),
            "fatal visibility waits behind full EVENTS"
        );
        check!(!bridge::RADIO_READY.load(Ordering::Acquire));
        check!(
            bridge::OPERATION_GATE.mutation().is_none(),
            "cancellation released unconfirmed link admission"
        );
        check!(bridge::OPERATION_GATE.connection().is_none());
        for _ in 0_u8..8 {
            check!(events::EVENTS.try_receive().is_ok());
        }
        check!(events::EVENTS.try_receive().is_err());
        check_eq!(host.as_mut().poll(&mut cx), Poll::Ready(Ok(())));
        check!(bridge::OPERATION_GATE.mutation().is_none());
        Ok(())
    }

    /// Test observation of operation future destruction.
    struct Released<'witness>(
        /// Set on destruction before any terminal publication can complete.
        &'witness Cell<bool>,
    );
    impl Drop for Released<'_> {
        /// Verifies fatal visibility already exists while the losing operation is being destroyed.
        ///
        /// # Panics
        /// Detects release before the fatal publication or before readiness is cleared.
        fn drop(&mut self) {
            assert!(
                bridge::RADIO_FATAL.load(Ordering::Acquire),
                "fatal must precede release"
            );
            assert!(
                !bridge::RADIO_READY.load(Ordering::Acquire),
                "ready must clear before release"
            );
            self.0.set(true);
        }
    }

    /// Fatal closure is irreversible for idle gates and both kinds of outstanding lease.
    ///
    /// # Errors
    /// Returns an error if the gate admits new work after permanent closure, even after lease release.
    #[test]
    fn terminal_closure_survives_every_owner_release() -> Result<(), String> {
        for owner in 0_u8..3 {
            let gate = bridge::OperationGate::new();
            let lease = match owner {
                0 => None,
                1 => gate.connection(),
                _ => gate.mutation(),
            };
            gate.close();
            check!(gate.connection().is_none());
            check!(gate.mutation().is_none());
            drop(lease);
            gate.close();
            check!(gate.connection().is_none());
            check!(gate.mutation().is_none());
        }
        Ok(())
    }

    /// Cross-core fatal closure racing lease release cannot restore idle admission.
    ///
    /// # Errors
    /// Returns an error for failed race setup, worker failure or renewed admission after terminal closure.
    #[test]
    fn terminal_closure_wins_concurrent_release() -> Result<(), String> {
        for _ in 0_u8..64 {
            let gate = bridge::OperationGate::new();
            let lease = gate.connection().checked()?;
            let barrier = Barrier::new(2);
            thread::scope(|scope| {
                let close = scope.spawn(|| {
                    let role = barrier.wait();
                    gate.close();
                    role.is_leader()
                });
                let release = scope.spawn(|| {
                    let role = barrier.wait();
                    drop(lease);
                    role.is_leader()
                });
                let closed = close.join();
                let released = release.join();
                check!(closed.checked()? != released.checked()?);
                Ok::<(), String>(())
            })?;
            check!(gate.connection().is_none());
            check!(gate.mutation().is_none());
        }
        Ok(())
    }

    /// Either admission order excludes the other owner until its unique lease is dropped.
    ///
    /// # Errors
    /// Returns an error for incorrect initial acquisition, simultaneous ownership or failed lease release.
    #[test]
    fn connection_and_mutation_are_mutually_exclusive() -> Result<(), String> {
        let gate = bridge::OperationGate::new();
        let connection = gate.connection().ok_or("idle connection refused")?;
        check!(gate.mutation().is_none());
        check!(gate.connection().is_none());
        drop(connection);
        let mutation = gate.mutation().ok_or("cleanup failed to release connection")?;
        check!(gate.connection().is_none());
        check!(gate.mutation().is_none());
        drop(mutation);
        check!(gate.connection().is_some());
        Ok(())
    }

    /// Simultaneous cores cannot both acquire the idle gate; losing admission performs no work.
    ///
    /// # Errors
    /// Returns an error for a worker failure, overlapping leases or failure to restore admission.
    #[test]
    fn simultaneous_admission_has_one_owner() -> Result<(), String> {
        let gate = bridge::OperationGate::new();
        let barrier = Barrier::new(2);
        thread::scope(|scope| {
            let first = scope.spawn(|| {
                let lease = gate.connection();
                let ready = barrier.wait().is_leader();
                let admitted = lease.is_some();
                let finish = barrier.wait().is_leader();
                (ready, admitted, finish)
            });
            let second = scope.spawn(|| {
                let lease = gate.mutation();
                let ready = barrier.wait().is_leader();
                let admitted = lease.is_some();
                let finish = barrier.wait().is_leader();
                (ready, admitted, finish)
            });
            let first_result = first.join();
            let second_result = second.join();
            let (ready, admitted, finish) = first_result.checked()?;
            check_eq!(second_result.checked()?, (!ready, !admitted, !finish));
            Ok::<(), String>(())
        })?;
        check!(gate.mutation().is_some());
        Ok(())
    }
}
