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
//! Generation-bound owner parking/resume and finite flash-write permission across cancellation/fault paths.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Drive generation, deadline and acknowledgement transitions without flash access.
    use dashboard_host_validation::health::{Progress, ProgressMonitor};
    use dashboard_host_validation::maintenance::{Command, Error, Gate, Owner};

    use super::checks::{Checked as _, check, check_eq};

    /// Returns idle-display progress with acquisition/render/input generation `n`
    /// and no submitted/completed transfers, suitable for maintenance admission.
    fn progress(n: u32) -> Progress {
        Progress {
            acquisition: n,
            rendering: n,
            input: n,
            completed: 0,
            submitted: 0,
            display_pending: false,
        }
    }

    /// Optional-radio gates require radio park/resume acknowledgments exactly when that owner was configured.
    ///
    /// # Errors
    /// Returns an error on a radio requirement inconsistent with the selected owner set.
    #[test]
    fn radio_is_a_required_owner_only_in_the_radio_gate() -> Result<(), String> {
        for radio in [false, true] {
            let mut health = ProgressMonitor::new(0, progress(0));
            let ticket = health.begin_maintenance(0, progress(0)).checked()?;
            let mut gate = Gate::with_radio(radio);
            let request = gate.begin(&ticket).checked()?;
            let park = Command::Park(request);
            for owner in [Owner::Acquisition, Owner::Input] {
                check!(gate.acknowledge(park, owner, true));
            }
            check_eq!(gate.ready(1), Ok(!radio));
            check_eq!(gate.acknowledge(park, Owner::Radio, true), radio);
            check_eq!(gate.begin_write(2), Ok(()));
            check_eq!(gate.writing(request, 3), Ok(()));
            gate.release(request).checked()?;
            check!(!gate.acknowledge(park, Owner::Radio, true));
            for owner in [Owner::Input, Owner::Acquisition] {
                check!(gate.acknowledge(Command::Resume(request), owner, true));
            }
            check_eq!(gate.resumed(4), Ok(!radio));
            check_eq!(gate.acknowledge(Command::Resume(request), Owner::Radio, true), radio);
            check_eq!(gate.finish(request, 5), Ok(()));
        }
        Ok(())
    }

    /// Other owners cannot hide failed/missing radio parking; explicit resume cleanup remains possible after rejected
    /// preparation.
    ///
    /// # Errors
    /// Returns an error on a write grant despite a failed or missing radio acknowledgement.
    #[test]
    fn radio_failure_or_missing_ack_cannot_be_masked_by_other_owners() -> Result<(), String> {
        for success in [None, Some(false)] {
            let mut health = ProgressMonitor::new(0, progress(0));
            let ticket = health.begin_maintenance(0, progress(0)).checked()?;
            let mut gate = Gate::with_radio(true);
            let request = gate.begin(&ticket).checked()?;
            for owner in [Owner::Acquisition, Owner::Input] {
                check!(gate.acknowledge(Command::Park(request), owner, true));
            }
            if let Some(ok) = success {
                check!(gate.acknowledge(Command::Park(request), Owner::Radio, ok));
            }
            check!(gate.begin_write(400).is_err());
            check!(gate.begin_write(401).is_err());
            gate.release(request).checked()?;
            for owner in [Owner::Radio, Owner::Input, Owner::Acquisition] {
                check!(gate.acknowledge(Command::Resume(request), owner, true));
            }
            check_eq!(gate.finish(request, 402), Ok(()));
        }
        Ok(())
    }

    /// Both owners must acknowledge each phase once for the current generation; health exits only after matching resume
    /// completion.
    ///
    /// # Errors
    /// Returns an error on admission without all required owners in the same generation.
    #[test]
    fn both_owners_must_park_and_resume_for_the_same_generation() -> Result<(), String> {
        for owners in [[Owner::Acquisition, Owner::Input], [Owner::Input, Owner::Acquisition]] {
            let mut health = ProgressMonitor::new(0, progress(0));
            let ticket = health.begin_maintenance(0, progress(0)).checked()?;
            let mut gate = Gate::new();
            let request = gate.begin(&ticket).checked()?;
            let park = Command::Park(request);
            check_eq!(gate.command(), Some(park));
            check_eq!(gate.ready(0), Ok(false));
            check!(gate.acknowledge(park, owners[0], true));
            check!(!gate.acknowledge(park, owners[0], true));
            check_eq!(gate.ready(100), Ok(false));
            check!(gate.acknowledge(park, owners[1], true));
            check_eq!(gate.ready(400), Ok(true));
            gate.release(request).checked()?;
            check_eq!(gate.ready(401), Err(Error::State));
            check!(gate.finish(request, 401).is_err());
            check!(!gate.acknowledge(park, owners[0], true));
            check!(gate.acknowledge(Command::Resume(request), owners[0], true));
            check_eq!(gate.resumed(500), Ok(false));
            check!(gate.acknowledge(Command::Resume(request), owners[1], true));
            check_eq!(gate.resumed(1000), Ok(true));
            gate.finish(request, 1000).checked()?;
            health.end_maintenance(ticket, 1000, progress(0)).checked()?;
            check_eq!(gate.command(), None);
            check!(gate.finish(request, 1000).is_err());
        }
        Ok(())
    }

    /// Failed, duplicate, old and timed-out acknowledgments never authorize writes, and expiry remains sticky across
    /// clock rollback.
    ///
    /// # Errors
    /// Returns an error on an obsolete acknowledgement that advances the current barrier.
    #[test]
    fn late_duplicate_failed_and_old_acknowledgements_cannot_authorize_a_write() -> Result<(), String> {
        let mut health = ProgressMonitor::new(0, progress(0));
        let ticket = health.begin_maintenance(0, progress(0)).checked()?;
        let mut gate = Gate::new();
        let first = gate.begin(&ticket).checked()?;
        check!(gate.begin(&ticket).is_err());
        let park = Command::Park(first);
        check!(gate.acknowledge(park, Owner::Input, false));
        check!(!gate.acknowledge(park, Owner::Input, true));
        check!(gate.acknowledge(park, Owner::Acquisition, true));
        check_eq!(gate.ready(100), Err(Error::Owner));
        gate.release(first).checked()?;
        for owner in [Owner::Input, Owner::Acquisition] {
            check!(gate.acknowledge(Command::Resume(first), owner, true));
        }
        gate.finish(first, 101).checked()?;
        check!(gate.begin(&ticket).is_err());
        health.end_maintenance(ticket, 101, progress(0)).checked()?;
        let next = health.begin_maintenance(102, progress(1)).checked()?;
        let second = gate.begin(&next).checked()?;
        check!(!gate.acknowledge(park, Owner::Input, true));
        check!(gate.release(first).is_err());
        for owner in [Owner::Input, Owner::Acquisition] {
            check!(gate.acknowledge(Command::Park(second), owner, true));
        }
        check_eq!(gate.ready(503), Err(Error::Timeout));
        check_eq!(gate.ready(502), Err(Error::Timeout)); // expiry stays rejected
        gate.release(second).checked()?; // cleanup still possible after rejected preparation
        check_eq!(gate.resumed(1103), Err(Error::Timeout));
        check_eq!(gate.resumed(1102), Err(Error::Timeout));
        Ok(())
    }

    /// Cancellation still requires resume acknowledgments; clock or resume-owner failure prevents a clean finish.
    ///
    /// # Errors
    /// Returns an error on a write or unsafe resume after cancellation or invalid time.
    #[test]
    fn cancelled_preparation_and_clock_failure_still_require_resume_acknowledgements() -> Result<(), String> {
        let mut health = ProgressMonitor::new(100, progress(0));
        let ticket = health.begin_maintenance(100, progress(0)).checked()?;
        let mut gate = Gate::new();
        let request = gate.begin(&ticket).checked()?;
        check_eq!(gate.ready(99), Err(Error::Clock));
        check_eq!(gate.ready(100), Err(Error::Clock));
        gate.release(request).checked()?;
        check_eq!(gate.resumed(100), Err(Error::Clock));
        for owner in [Owner::Input, Owner::Acquisition] {
            check!(gate.acknowledge(Command::Resume(request), owner, true));
        }
        check!(gate.finish(request, 101).is_err());

        let mut cancel_gate = Gate::new();
        let cancel_request = cancel_gate.begin(&ticket).checked()?;
        cancel_gate.release(cancel_request).checked()?; // cancellation before either owner parks
        check_eq!(cancel_gate.resumed(100), Ok(false));
        check!(cancel_gate.acknowledge(Command::Resume(cancel_request), Owner::Input, true));
        check!(cancel_gate.acknowledge(Command::Resume(cancel_request), Owner::Acquisition, false));
        check_eq!(cancel_gate.resumed(101), Err(Error::Owner));
        check!(cancel_gate.finish(cancel_request, 101).is_err());
        Ok(())
    }

    /// The write phase starts only once after all park acknowledgments and cannot extend its absolute maintenance
    /// deadline.
    ///
    /// # Errors
    /// Returns an error on a write window started twice or without the required acknowledgements.
    #[test]
    fn write_window_starts_once_after_both_acks_and_retains_absolute_limit() -> Result<(), String> {
        let mut health = ProgressMonitor::new(0, progress(0));
        let ticket = health.begin_maintenance(0, progress(0)).checked()?;
        let mut gate = Gate::new();
        let request = gate.begin(&ticket).checked()?;
        check_eq!(gate.begin_write(1), Err(Error::Pending));
        for owner in [Owner::Input, Owner::Acquisition] {
            check!(gate.acknowledge(Command::Park(request), owner, true));
        }
        gate.begin_write(400).checked()?;
        check_eq!(gate.ready(400), Err(Error::State));
        check_eq!(gate.begin_write(401), Err(Error::State));
        check_eq!(gate.writing(request, 900), Ok(()));
        check_eq!(gate.writing(request, 901), Err(Error::Timeout));
        check_eq!(gate.writing(request, 900), Err(Error::Timeout));
        gate.release(request).checked()?;
        check_eq!(gate.writing(request, 902), Err(Error::Timeout));
        for owner in [Owner::Input, Owner::Acquisition] {
            check!(gate.acknowledge(Command::Resume(request), owner, true));
        }
        check_eq!(gate.finish(request, 999), Err(Error::Timeout));
        Ok(())
    }

    /// Clock reversal in park/write/resume permanently poisons completion even after releasing owners.
    ///
    /// # Errors
    /// Returns an error on an active ticket that survives an in-window clock reversal.
    #[test]
    fn regression_inside_each_window_is_fatal_even_after_release() -> Result<(), String> {
        for phase in 0_i32..3_i32 {
            let mut health = ProgressMonitor::new(100, progress(0));
            let ticket = health.begin_maintenance(100, progress(0)).checked()?;
            let mut gate = Gate::new();
            let request = gate.begin(&ticket).checked()?;
            for owner in [Owner::Input, Owner::Acquisition] {
                check!(gate.acknowledge(Command::Park(request), owner, true));
            }
            match phase {
                0_i32 => {
                    check_eq!(gate.ready(200), Ok(true));
                    check_eq!(gate.ready(199), Err(Error::Clock));
                    gate.release(request).checked()?;
                }
                1_i32 => {
                    gate.begin_write(200).checked()?;
                    check_eq!(gate.writing(request, 300), Ok(()));
                    check_eq!(gate.writing(request, 299), Err(Error::Clock));
                    gate.release(request).checked()?;
                }
                _ => {
                    check_eq!(gate.ready(200), Ok(true));
                    gate.release(request).checked()?;
                    check_eq!(gate.resumed(199), Err(Error::Clock));
                }
            }
            for owner in [Owner::Input, Owner::Acquisition] {
                check!(gate.acknowledge(Command::Resume(request), owner, true));
            }
            check_eq!(gate.finish(request, 400), Err(Error::Clock));
        }
        Ok(())
    }
}
