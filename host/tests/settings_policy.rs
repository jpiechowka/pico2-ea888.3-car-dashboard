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
//! Save debounce, affine in-flight snapshots, retry limits and uncertain persistence state.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Exercise debounce and snapshot ownership without persistent writes.
    use dashboard_host_validation::render::FpsMode;
    use dashboard_host_validation::settings::Settings;
    use dashboard_host_validation::settings::policy::{Policy, PolicyError, Status};

    use super::checks::{Checked as _, check, check_eq};

    /// Returns valid preferences with brightness percent `n`, 100% restore brightness,
    /// BAR and hidden FPS.
    ///
    /// # Errors
    /// Reports an invalid brightness percentage.
    fn choice(n: u8) -> Result<Settings, String> { Settings::new(n, 100, false, FpsMode::Off).checked() }

    /// Equal settings do not extend debounce; only one save ticket exists and clean state never writes periodically.
    ///
    /// # Errors
    /// Returns an error on a misplaced debounce boundary or a periodic write without a change.
    #[test]
    fn changes_debounce_without_periodic_rewrites_or_overlapping_tickets() -> Result<(), String> {
        let mut policy = Policy::new(choice(100)?, 0);
        check_eq!(policy.status(), Status::Clean);
        check!(policy.begin(10000).checked()?.is_none());
        policy.set(choice(50)?, 10000).checked()?;
        policy.set(choice(50)?, 11000).checked()?; // same value must not extend debounce
        check!(policy.begin(11999).checked()?.is_none());
        let ticket = policy.begin(12000).checked()?.checked()?;
        check_eq!(ticket.settings(), choice(50)?);
        check_eq!(policy.status(), Status::Saving);
        check!(policy.begin(13000).checked()?.is_none());
        policy.finish(ticket, true, 13000).checked()?;
        check_eq!(policy.status(), Status::Clean);
        check!(policy.begin(u64::MAX).checked()?.is_none());
        Ok(())
    }

    /// Completing an old save cannot acknowledge newer/reverted preferences; the next write still obeys rate limiting.
    ///
    /// # Errors
    /// Returns an error on a stale completion incorrectly clearing a newer pending edit.
    #[test]
    fn in_flight_snapshot_cannot_mark_newer_settings_saved_even_when_reverting() -> Result<(), String> {
        let mut policy = Policy::new(choice(100)?, 0);
        policy.set(choice(50)?, 0).checked()?;
        let ticket = policy.begin(2000).checked()?.checked()?;
        policy.set(choice(100)?, 2001).checked()?;
        policy.finish(ticket, true, 2100).checked()?;
        check_eq!(policy.status(), Status::Dirty);
        check!(policy.begin(31999).checked()?.is_none());
        let reverted = policy.begin(32000).checked()?.checked()?;
        check_eq!(reverted.settings(), choice(100)?);
        policy.finish(reverted, true, 32001).checked()?;
        check_eq!(policy.status(), Status::Clean);
        Ok(())
    }

    /// Uncertain failed writes need persistence even after reversion; three retries exhaust until a new preference
    /// edit.
    ///
    /// # Errors
    /// Returns an error on excess retry attempts or an incorrect persistence state after failure.
    #[test]
    fn failures_retry_three_times_at_most_and_do_not_assume_flash_unchanged() -> Result<(), String> {
        let mut policy = Policy::new(choice(100)?, 0);
        policy.set(choice(50)?, 0).checked()?;
        let ticket = policy.begin(2000).checked()?.checked()?;
        // Hardware might have committed before a readback error. Reverting to the
        // previously acknowledged value must still perform a save.
        policy.set(choice(100)?, 2001).checked()?;
        policy.finish(ticket, false, 2100).checked()?;
        check_eq!(policy.status(), Status::Failed);
        for now in [32000, 62000, 92000] {
            let retry = policy.begin(now).checked()?.checked()?;
            policy.finish(retry, false, now + 1).checked()?;
        }
        check!(policy.begin(1_000_000).checked()?.is_none());
        check_eq!(policy.status(), Status::Failed);
        policy.set(choice(99)?, 1_000_001).checked()?;
        check!(policy.begin(1_002_001).checked()?.is_some());
        Ok(())
    }

    /// Clock reversal disables further persistence, while explicitly disabled policy still permits live preference
    /// changes.
    ///
    /// # Errors
    /// Returns an error on a ticket granted with invalid time or persistence disabled.
    #[test]
    fn corrupt_clock_and_disabled_persistence_never_start_or_renew_writes() -> Result<(), String> {
        let mut policy = Policy::new(choice(100)?, 100);
        policy.set(choice(50)?, 100).checked()?;
        check_eq!(policy.begin(99).err(), Some(PolicyError::Clock));
        check_eq!(policy.status(), Status::Disabled);
        check!(policy.begin(10000).is_err());
        let mut disabled = Policy::disabled(choice(100)?, 0);
        disabled.set(choice(50)?, 100).checked()?; // allow the live UI preference
        check_eq!(disabled.status(), Status::Disabled);
        check!(disabled.begin(10000).checked()?.is_none());
        Ok(())
    }
}
