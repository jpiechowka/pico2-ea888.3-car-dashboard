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
//! Deferred vehicle construction preserves immutable configuration and exclusive port ownership without I/O.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
extern crate alloc;

#[cfg(test)]
mod tests {
    //! Check initial readings, ownership or port activity against the recorded scenarios.
    use core::cell::Cell;
    use core::ptr;
    use core::task::{Context, Poll, Waker};

    use dashboard_config::Channel;
    use dashboard_host_validation::diagnostics::client::TransactionError;
    use dashboard_host_validation::diagnostics::service::{Fault, IoError, LinkState, Port, Profile, Vehicle};
    use dashboard_host_validation::diagnostics::session::SessionError;
    use dashboard_host_validation::samples::SensorId;

    use super::alloc::rc::Rc;
    use super::checks::{Checked as _, check, check_eq};

    /// Shared ownership/I/O observations for one sequential constructor regression.
    #[derive(Default)]
    struct Counts {
        /// Number of owned test ports destroyed, expected exactly once per owner.
        drops: Cell<u32>,
        /// All port polls/status/discard calls, including calls that make no progress.
        io: Cell<u32>,
    }
    /// Nonprogressing owned port; any unexpected setup I/O remains observable.
    struct OwnedPort(
        /// Shared counters survive each individual port's destruction.
        Rc<Counts>,
    );
    impl Drop for OwnedPort {
        /// Records destruction once; no real peripheral/resource is released by this test double.
        fn drop(&mut self) { self.0.drops.set(self.0.drops.get().strict_add(1)); }
    }
    impl Port for OwnedPort {
        /// Counts the read attempt and returns `Pending` without changing the
        /// unnamed destination or registering the unnamed context's waker; setup must never poll it.
        fn poll_read(
            &mut self,
            _: &mut Context<'_>,
            _: &mut [u8],
        ) -> Poll<Result<usize, IoError>> {
            self.0.io.set(self.0.io.get().strict_add(1));
            Poll::Pending
        }

        /// Counts the write attempt and returns `Pending` without consuming the
        /// unnamed source or using the unnamed context; no completion wake is scheduled.
        fn poll_write(
            &mut self,
            _: &mut Context<'_>,
            _: &[u8],
        ) -> Poll<Result<usize, IoError>> {
            self.0.io.set(self.0.io.get().strict_add(1));
            Poll::Pending
        }

        /// Counts the flush attempt and returns `Pending`, intentionally ignoring
        /// the unnamed task context because this is an unexpected-I/O witness.
        fn poll_flush(
            &mut self,
            _: &mut Context<'_>,
        ) -> Poll<Result<(), IoError>> {
            self.0.io.set(self.0.io.get().strict_add(1));
            Poll::Pending
        }

        /// Counts the status read and returns false; no physical UART is represented.
        fn busy(&self) -> bool {
            self.0.io.set(self.0.io.get().strict_add(1));
            false
        }

        /// Counts the error-status read and returns `None` for the fault-free fixture.
        fn rx_error(&self) -> Option<IoError> {
            self.0.io.set(self.0.io.get().strict_add(1));
            None
        }

        /// Counts the discard request and returns `Ok(())`; the fixture stores no received bytes.
        fn discard_rx(&mut self) -> Result<(), IoError> {
            self.0.io.set(self.0.io.get().strict_add(1));
            Ok(())
        }
    }

    /// One sequential construction trace checks deferred origin issuance, identical
    /// bound state, no setup I/O, invalid-profile drops and exactly-once port destruction.
    ///
    /// # Errors
    /// Returns unexpected port use, destruction count, configuration identity or initial state.
    #[test]
    fn prepared_construction_preserves_bound_configuration_time_and_port_ownership() -> Result<(), String> {
        let mut document = dashboard_config::default_config();
        *document.history_seconds.get_mut(Channel::Lambda.index()).checked()? = 10;
        let config = dashboard_config::validate(document).checked()?;
        let counts = Rc::new(Counts::default());
        let first = Vehicle::configured(OwnedPort(Rc::clone(&counts)), Profile::UNQUALIFIED, 42, &config).checked()?;
        let first_origin = first.snapshot().warning_run_id().checked()?;
        let prepared =
            Vehicle::prepare_configured(OwnedPort(Rc::clone(&counts)), Profile::UNQUALIFIED, 42, &config).checked()?;
        let unused =
            Vehicle::prepare_configured(OwnedPort(Rc::clone(&counts)), Profile::UNQUALIFIED, 42, &config).checked()?;
        drop(unused);
        check_eq!(counts.drops.get(), 1);
        check_eq!(counts.io.get(), 0);
        let mut assembled = prepared.assemble();
        check_eq!(assembled.snapshot().warning_run_id(), Some(first_origin + 1));
        check_eq!(first.snapshot(), assembled.snapshot());
        check_eq!(first.link(), assembled.link());
        check_eq!(first.telemetry(), assembled.telemetry());
        check!(ptr::eq(assembled.configuration().checked()?, ptr::from_ref(&config)));
        check_eq!(
            assembled
                .snapshot()
                .sensor(SensorId::Lambda)
                .history()
                .duration_seconds(),
            10
        );
        check_eq!(assembled.link().state, LinkState::Recovering);
        check_eq!(counts.io.get(), 0);

        let error = Vehicle::prepare_configured(
            OwnedPort(Rc::clone(&counts)),
            Profile {
                responder: 0,
                ..Profile::UNQUALIFIED
            },
            42,
            &config,
        )
        .err()
        .checked()?;
        check_eq!(error, SessionError::Client(TransactionError::Address));
        check_eq!(counts.drops.get(), 2);
        check_eq!(counts.io.get(), 0);
        assembled.step(&mut Context::from_waker(Waker::noop()), 41);
        check_eq!(assembled.link().last_fault, Some(Fault::Clock));
        drop(first);
        drop(assembled);
        check_eq!(counts.drops.get(), 4);

        let legacy = Vehicle::new(OwnedPort(Rc::clone(&counts)), Profile::UNQUALIFIED, 42).checked()?;
        check_eq!(legacy.snapshot().warning_run_id(), Some(first_origin + 2));
        check!(legacy.configuration().is_none());
        check_eq!(legacy.link().state, LinkState::Recovering);
        check_eq!(legacy.telemetry().at_ms, 0);
        drop(legacy);
        check_eq!(counts.drops.get(), 5);
        Ok(())
    }
}
