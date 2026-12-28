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
//! Per-poll active cycle segments exclude yield gaps and preserve state after invalid transitions.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Check cycle attribution across suspension, rollover and invalid segments.
    use dashboard_host_validation::cycle_segments::{CycleError, CycleSegments};

    use super::checks::{Checked as _, check, check_eq};

    /// Only running intervals contribute cycles; duplicate pause/resume requests report their exact state error.
    ///
    /// # Errors
    /// Returns an error on cycle counts that include work performed during suspension.
    #[test]
    fn cycle_segments_exclude_other_tasks_between_yields() -> Result<(), String> {
        let mut meter = CycleSegments::new(100, 1000);
        meter.pause(150).checked()?;
        check!(meter.total() == 50, "first segment measured {} cycles", meter.total());
        check_eq!(meter.pause(160), Err(CycleError::Paused));
        meter.resume(900).checked()?;
        check_eq!(meter.resume(910), Err(CycleError::Running));
        meter.pause(950).checked()?;
        check_eq!(meter.total(), 100);
        Ok(())
    }

    /// One u32 counter wrap contributes the correct delta; an overlong segment fails without losing the retryable
    /// interval.
    ///
    /// # Errors
    /// Returns an error on an invalid wrap calculation or acceptance of an overlong segment.
    #[test]
    fn cycle_wrap_is_supported_and_excessive_segments_fail_without_mutation() -> Result<(), String> {
        let mut meter = CycleSegments::new(u32::MAX - 9, 500);
        meter.pause(10).checked()?;
        check_eq!(meter.total(), 20);
        meter.resume(100).checked()?;
        check_eq!(meter.pause(601), Err(CycleError::TooLong));
        check_eq!(meter.total(), 20);
        meter.pause(600).checked()?;
        check_eq!(meter.total(), 520);
        Ok(())
    }
}
