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
//! Histogram quantile intervals checked against sorted exact samples and compact overflow buckets.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Check approximate quantiles against sorted data and explicit overflow.
    use dashboard_host_validation::metrics::Histogram;

    use super::checks::{Checked as _, check, check_eq};

    /// All percentiles contain the exact nearest-rank value across power-of-two edges and deterministic random samples.
    ///
    /// # Errors
    /// Returns an error on a histogram interval that excludes its exact sorted quantile.
    #[test]
    fn quantile_bounds_cover_exact_sorted_reference_and_all_integer_edges() -> Result<(), String> {
        let mut values = vec![0, 1, 15, 16, 31, 32, u64::MAX];
        for bit in 0_i32..64_i32 {
            let value = 1_u64 << bit;
            values.extend([value - 1, value, value.saturating_add(1)]);
        }
        let mut seed = 91_u64;
        for _ in 0_i32..10_000_i32 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            values.push(seed);
        }
        let mut histogram = Histogram::<976>::new();
        for &value in &values {
            check!(histogram.record(value));
        }
        values.sort_unstable();
        for percentile in 1..=100 {
            let bounds = histogram.quantile(percentile).checked()?;
            let exact = *values
                .get(
                    values
                        .len()
                        .checked_mul(usize::from(percentile))
                        .checked()?
                        .div_ceil(100)
                        .checked_sub(1)
                        .checked()?,
                )
                .checked()?;
            check!(
                bounds.lower <= exact && exact <= bounds.upper,
                "p{percentile}: {bounds:?} vs {exact}"
            );
        }
        let summary = histogram.summary();
        check_eq!(summary.samples, u32::try_from(values.len()).checked()?);
        check_eq!(
            (summary.min, summary.max, summary.overflow),
            (Some(0), Some(u64::MAX), 0)
        );
        Ok(())
    }

    /// Empty/invalid quantiles stay absent; compact overflow contributes an explicit unbounded upper bucket.
    ///
    /// # Errors
    /// Returns an error on an invalid estimate for an empty or overflowed histogram.
    #[test]
    fn compact_histograms_expose_overflow_and_empty_quantiles() -> Result<(), String> {
        let mut histogram = Histogram::<160>::new();
        check!(histogram.quantile(50).is_none());
        check!(histogram.quantile(0).is_none());
        check!(histogram.quantile(101).is_none());
        for value in [0, 8191, 8192, u64::MAX] {
            check!(histogram.record(value));
        }
        let summary = histogram.summary();
        check_eq!((summary.samples, summary.overflow), (4, 2));
        check_eq!(summary.p95.checked()?.lower, 8192);
        check_eq!(summary.p95.checked()?.upper, u64::MAX);
        check_eq!(summary.p50.checked()?.upper, 8191);
        Ok(())
    }
}
