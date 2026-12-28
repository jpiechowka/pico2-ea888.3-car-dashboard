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
//! Instrumented work arithmetic uses actual clock Hz, including fractional-MHz profiles.
#[cfg(test)]
mod tests {
    //! Instrumented work arithmetic uses actual clock Hz, including fractional-MHz profiles.
    use dashboard_host_validation::cpu_math::{sanity_cycles, utilization};

    /// Verifies tenths-percent at three actual clocks, saturation, zero metadata and overflow-safe legacy fallback.
    ///
    /// # Panics
    /// Panics if clock scaling, the two-second sanity ceiling or saturation changes.
    #[test]
    fn actual_low_and_legacy_clocks_control_utilization() {
        for (hz, cycles, wanted) in [
            (50_000_000, 25_000_000, 500),
            (290_400_000, 145_200_000, 500),
            (300_000_000, 300_000_000, 1000),
        ] {
            assert_eq!(utilization(hz, cycles, 1_000_000), wanted);
            assert_eq!(sanity_cycles(hz), hz.checked_mul(2));
        }
        assert_eq!(sanity_cycles(0), None);
        assert_eq!(sanity_cycles(u32::MAX), Some(u32::MAX));
        assert_eq!(utilization(0, u32::MAX, 1), 0);
        assert_eq!(utilization(u32::MAX, u32::MAX, u32::MAX), 0);
        assert_eq!(utilization(50_000_000, u32::MAX, 1), 1000);
        assert_eq!(utilization(50_000_000, 1, 0), 0);
    }
}
