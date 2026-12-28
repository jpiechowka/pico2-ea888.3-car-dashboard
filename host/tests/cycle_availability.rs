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
//! DWT availability requires register enablement and observed counter progress.
#[cfg(test)]
mod tests {
    //! DWT availability requires register enablement and observed counter progress.
    use dashboard_host_validation::cpu_math::cycle_counter_available;

    /// Wraparound counts as progress; disabled, absent, trace-disabled or static counters do not.
    ///
    /// # Panics
    /// Panics if counter progress, wraparound or a DWT enablement flag is misclassified.
    #[test]
    fn progress_requires_enabled_implemented_counter_and_trace() {
        assert!(cycle_counter_available(1, 1 << 24, 10, 74));
        assert!(cycle_counter_available(1, 1 << 24, u32::MAX, 0));
        assert!(!cycle_counter_available(1, 1 << 24, 10, 10));
        assert!(!cycle_counter_available(0, 1 << 24, 10, 74));
        assert!(!cycle_counter_available(1, 0, 10, 74));
        assert!(!cycle_counter_available(1 | (1 << 25), 1 << 24, 10, 74));
    }
}
