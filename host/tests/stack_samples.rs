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
//! Descending-stack samples validate bounds and retain the largest observed usage only.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Descending-stack samples validate bounds and retain the largest observed usage only.
    use dashboard_host_validation::stack_samples::StackSamples;

    use super::checks::{Checked as _, check, check_eq};

    /// Empty/reversed ranges and out-of-range SPs fail; valid boundary samples update a monotonic observed maximum.
    ///
    /// # Errors
    /// Returns an error on invalid bounds, acceptance of an out-of-range pointer or an incorrect sampled maximum.
    #[test]
    fn stack_samples_are_checked_and_only_an_observed_lower_bound() -> Result<(), String> {
        check!(StackSamples::new(100, 99).is_none());
        check!(StackSamples::new(100, 100).is_none());
        let mut stack = StackSamples::new(100, 200).checked()?;
        check_eq!(stack.observe(200), Some(0));
        check_eq!(stack.observe(150), Some(50));
        check_eq!(stack.observe(190), Some(50));
        check_eq!(stack.observe(99), None);
        check_eq!(stack.observe(201), None);
        check_eq!(stack.observe(120), Some(80));
        check_eq!(stack.observe(100), Some(100));
        let mut huge = StackSamples::new(0, u32::MAX).checked()?;
        check_eq!(huge.observe(0), Some(u32::MAX));
        Ok(())
    }
}
