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
//! Independent progress deadlines, latched failures and finite flash-maintenance watchdog exemptions.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Check the deadline, progress counters or maintenance state against the recorded scenarios.
    use dashboard_host_validation::health::{Fault, Progress, ProgressMonitor};

    use super::checks::{Checked as _, check, check_eq};

    /// Returns synthetic active-display progress with all observed counters set
    /// to `sequence`, unchanged submission count and a pending transfer.
    fn progress(sequence: u32) -> Progress {
        Progress {
            acquisition: sequence,
            rendering: sequence,
            input: sequence,
            completed: sequence,
            submitted: 0,
            display_pending: true,
        }
    }

    /// Regular progress remains healthy across wrapping u32 counters; counters are change tokens, not ordered
    /// timestamps.
    ///
    /// # Panics
    /// An observation rejected fresh work across a wrapping owner counter.
    #[test]
    fn healthy_progress_and_counter_wrap_keep_watchdog_eligible() {
        let mut monitor = ProgressMonitor::new(0, progress(u32::MAX));
        for step in 0..1000 {
            assert_eq!(monitor.observe(u64::from(step).strict_mul(50), progress(step)), Ok(()));
        }
    }

    /// Returns success if each stalled owner latches its own deadline fault despite subsequent progress by
    /// other owners.
    ///
    /// # Errors
    /// Reports an unexpected stall classification or an owner fault that cleared without reset.
    #[test]
    fn stopped_acquisition_display_and_rendering_are_independent_faults() -> Result<(), String> {
        for expected in [Fault::Acquisition, Fault::Display, Fault::Rendering, Fault::Input] {
            let mut monitor = ProgressMonitor::new(0, progress(0));
            let mut result = Ok(());
            for step in 1..=10 {
                let mut current = progress(step);
                match expected {
                    Fault::Acquisition => current.acquisition = 0,
                    Fault::Display => current.completed = 0,
                    Fault::Rendering => current.rendering = 0,
                    Fault::Input => current.input = 0,
                    Fault::Clock | Fault::Supervisor | Fault::Maintenance => {
                        return Err(format!("invalid stalled owner {expected:?}"));
                    }
                }
                result = monitor.observe(u64::from(step).strict_mul(50), current);
                if result.is_err() {
                    break;
                }
            }
            check_eq!(result, Err(expected));
            check_eq!(
                monitor.observe(1000, progress(100)),
                Err(expected),
                "fault must latch until reset"
            );
        }
        Ok(())
    }

    /// An idle display needs no completions, while newly pending work gets its own finite completion deadline.
    ///
    /// # Panics
    /// The idle interval triggered a fault or the resumed transfer missed its timeout.
    #[test]
    fn idle_display_still_requires_render_and_acquisition_progress() {
        let mut initial = progress(0);
        initial.display_pending = false;
        let mut monitor = ProgressMonitor::new(0, initial);
        for step in 1..=100 {
            let mut current = progress(step);
            current.completed = 0;
            current.display_pending = false;
            assert_eq!(monitor.observe(u64::from(step).strict_mul(50), current), Ok(()));
        }
        let mut resumed = progress(101);
        resumed.completed = 0;
        assert_eq!(
            monitor.observe(5050, resumed),
            Ok(()),
            "new work gets a completion deadline"
        );
        resumed.acquisition += 1;
        resumed.rendering += 1;
        assert_eq!(monitor.observe(5300, resumed), Err(Fault::Display));
    }

    /// Clock reversal, exact display timeout and a missed supervisor interval fail distinctly even near `u64::MAX`.
    ///
    /// # Panics
    /// The clock, supervisor and exact display deadline must yield distinct faults.
    #[test]
    fn clock_regression_and_deadline_edges_are_checked() {
        let mut monitor = ProgressMonitor::new(100, progress(0));
        assert_eq!(monitor.observe(99, progress(1)), Err(Fault::Clock));
        let mut deadline = ProgressMonitor::new(u64::MAX - 250, progress(0));
        let mut current = progress(1);
        current.completed = 0;
        assert_eq!(deadline.observe(u64::MAX - 1, current), Ok(()));
        assert_eq!(deadline.observe(u64::MAX, current), Err(Fault::Display));
        let mut late_supervisor = ProgressMonitor::new(0, progress(0));
        assert_eq!(late_supervisor.observe(251, progress(1)), Err(Fault::Supervisor));
    }

    /// A changed submission generation, including wrap, starts a new completion deadline even when idle was never
    /// sampled.
    ///
    /// # Panics
    /// A replacement submission failed to receive a separate deadline.
    #[test]
    fn a_new_queue_generation_starts_its_deadline_even_if_idle_was_not_sampled() {
        let mut initial = progress(0);
        initial.submitted = u32::MAX;
        let mut monitor = ProgressMonitor::new(0, initial);
        let mut current = progress(1);
        current.submitted = u32::MAX;
        assert_eq!(monitor.observe(50, current), Ok(())); // previous job completed
        current.acquisition += 1;
        current.rendering += 1;
        current.input += 1;
        assert_eq!(monitor.observe(210, current), Ok(()));
        // Idle -> queued happened between observations, with no new completion yet.
        current.submitted = 0;
        current.acquisition += 1;
        current.rendering += 1;
        current.input += 1;
        assert_eq!(monitor.observe(300, current), Ok(()));
        current.acquisition += 1;
        current.rendering += 1;
        current.input += 1;
        assert_eq!(monitor.observe(549, current), Ok(()));
        assert_eq!(monitor.observe(550, current), Err(Fault::Display));
    }

    /// Returns owner progress `sequence` with no display work pending or completed.
    fn idle(sequence: u32) -> Progress {
        Progress {
            display_pending: false,
            completed: 0,
            ..progress(sequence)
        }
    }

    /// Returns success if a single bounded maintenance window suspends feeding and rebases progress
    /// deadlines on exit.
    ///
    /// # Errors
    /// Watchdog feeding remained enabled or the acquisition deadline failed to rebase.
    #[test]
    fn maintenance_is_one_finite_window_without_watchdog_feeds() -> Result<(), String> {
        let mut monitor = ProgressMonitor::new(0, idle(0));
        let ticket = monitor.begin_maintenance(50, idle(1)).checked()?;
        check!(!monitor.feeding_allowed());
        // Intentional flash stalls may exceed the normal supervisor/task limits.
        check_eq!(monitor.observe(900, idle(1)), Ok(()));
        check_eq!(monitor.end_maintenance(ticket, 1050, idle(1)), Ok(()));
        check!(monitor.feeding_allowed());
        check_eq!(monitor.observe(1250, idle(1)), Ok(()));
        check_eq!(monitor.observe(1450, idle(1)), Ok(()));
        check_eq!(monitor.observe(1550, idle(1)), Err(Fault::Acquisition));
        Ok(())
    }

    /// Returns success if expiry or nesting faults the monitor permanently and neither late completion nor
    /// another begin restores permission.
    ///
    /// # Errors
    /// A nested or expired permit allowed further feeding or completion.
    #[test]
    fn expired_or_nested_maintenance_latches_and_cannot_be_renewed() -> Result<(), String> {
        let mut monitor = ProgressMonitor::new(0, idle(0));
        let ticket = monitor.begin_maintenance(0, idle(0)).checked()?;
        check_eq!(monitor.observe(1001, idle(100)), Err(Fault::Maintenance));
        check_eq!(
            monitor.end_maintenance(ticket, 1001, idle(100)),
            Err(Fault::Maintenance)
        );
        check!(!monitor.feeding_allowed());
        check!(monitor.begin_maintenance(1001, idle(100)).is_err());

        let mut nested = ProgressMonitor::new(0, idle(0));
        let nested_ticket = nested.begin_maintenance(0, idle(0)).checked()?;
        check!(nested.begin_maintenance(1, idle(1)).is_err());
        check_eq!(
            nested.end_maintenance(nested_ticket, 2, idle(2)),
            Err(Fault::Maintenance)
        );
        Ok(())
    }

    /// Returns success if only healthy idle owners can enter and separate permits require fresh
    /// acquisition, rendering and input progress.
    ///
    /// # Errors
    /// An unhealthy owner acquired a permit or a new window reused the previous generation.
    #[test]
    fn maintenance_requires_healthy_idle_owners_and_fresh_progress_between_windows() -> Result<(), String> {
        let mut monitor = ProgressMonitor::new(0, idle(0));
        check!(monitor.begin_maintenance(251, idle(1)).is_err());
        check_eq!(monitor.observe(251, idle(1)), Err(Fault::Supervisor));
        let mut busy = ProgressMonitor::new(0, progress(0));
        check!(busy.begin_maintenance(1, progress(1)).is_err());
        check_eq!(busy.observe(2, idle(2)), Err(Fault::Display));
        for stuck in 0_i32..3_i32 {
            let mut stalled = ProgressMonitor::new(0, idle(0));
            let ticket = stalled.begin_maintenance(0, idle(0)).checked()?;
            stalled.end_maintenance(ticket, 100, idle(1)).checked()?;
            let mut next = idle(2);
            match stuck {
                0_i32 => next.acquisition = 1,
                1_i32 => next.rendering = 1,
                _ => next.input = 1,
            }
            check!(stalled.begin_maintenance(150, next).is_err());
            check!(!stalled.feeding_allowed());
        }
        let mut renewed = ProgressMonitor::new(0, idle(0));
        let first = renewed.begin_maintenance(0, idle(0)).checked()?;
        let first_id = first.generation();
        renewed.end_maintenance(first, 1000, idle(1)).checked()?;
        let second = renewed.begin_maintenance(1050, idle(2)).checked()?;
        check!(second.generation() > first_id);
        renewed.end_maintenance(second, 1051, idle(2)).checked()?;
        Ok(())
    }

    /// Returns success if display activity or reversed exit time faults maintenance while the exact maximum
    /// duration remains valid.
    ///
    /// # Errors
    /// An active display or reversed clock was accepted, or the inclusive maximum was rejected.
    #[test]
    fn maintenance_detects_clock_and_unexpected_display_activity() -> Result<(), String> {
        for mutation in 0_i32..3_i32 {
            let mut monitor = ProgressMonitor::new(100, idle(0));
            let ticket = monitor.begin_maintenance(100, idle(0)).checked()?;
            let mut current = idle(0);
            match mutation {
                0_i32 => current.display_pending = true,
                1_i32 => current.submitted = 1,
                _ => current.completed = 1,
            }
            check_eq!(monitor.end_maintenance(ticket, 101, current), Err(Fault::Display));
        }
        let mut monitor = ProgressMonitor::new(100, idle(0));
        let ticket = monitor.begin_maintenance(100, idle(0)).checked()?;
        check_eq!(monitor.end_maintenance(ticket, 99, idle(0)), Err(Fault::Clock));
        let mut near_max = ProgressMonitor::new(u64::MAX - 1000, idle(0));
        let near_max_ticket = near_max.begin_maintenance(u64::MAX - 1000, idle(0)).checked()?;
        check_eq!(near_max.end_maintenance(near_max_ticket, u64::MAX, idle(0)), Ok(()));
        Ok(())
    }
}
