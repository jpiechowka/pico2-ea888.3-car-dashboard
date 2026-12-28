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
//! Acceptance gates for the exact shared benchmark fixtures, without collecting timings.
#[path = "../benches/registration/batch.rs"]
pub mod batch;
#[path = "../benches/coverage/cases.rs"]
pub mod coverage;
#[path = "../benches/registration/cases.rs"]
pub mod registration;

#[cfg(test)]
mod tests {
    //! Exercise the same synthetic traces as the Criterion harness.
    use core::mem::take;

    use super::{batch, coverage, registration};
    /// Fill output matches every coordinate while visible pixels and source iterator consumption remain exact.
    #[test]
    fn fill_workloads_match_coordinate_reference_and_record_work_counts() { coverage::fills::verify(); }

    /// Retained scene transitions and replayed damage ranges reconstruct every full-render pixel.
    #[test]
    fn scene_transitions_and_damage_replay_match_every_full_pixel() { coverage::scenes::verify(); }

    /// Negative, malformed, timeout and pending-then-negative fixtures terminate without late partial results.
    #[test]
    fn diagnostic_terminal_fixtures_have_exact_outcomes_and_no_partial_result() {
        coverage::diagnostics::verify_terminals();
    }

    /// Split/burst response replay retains expected quality ages, solicited extrema and complete framebuffer equality.
    #[test]
    fn slow_bursty_diagnostics_preserve_quality_ages_peaks_and_pixels() { coverage::diagnostics::verify_replay(); }

    /// Constant history draws its exact expected row and repeated no-sample ticks preserve sensor state.
    #[test]
    fn constant_history_and_no_new_sample_workloads_have_fixed_outputs() { coverage::verify_history(); }

    /// Every verified fixture registers once with stable names.
    ///
    /// # Panics
    ///
    /// A duplicate ID, missing category or empty catalogue invalidates the smoke workload.
    #[test]
    fn benchmark_fixtures_register_once() {
        let mut suite = registration::Series::new(None);
        let mut report = Vec::new();
        coverage::benchmarks(&mut suite, &mut report);
        let mut names = take(suite.parts().1);
        drop(suite);
        let details = String::from_utf8_lossy(&report);
        assert_eq!(details.lines().count(), 20, "complete work reports");
        assert_eq!(
            details
                .matches("WORK fill clipped_four_edges: written_pixels=76800 contiguous_source_elements=79612")
                .count(),
            2,
            "both fill modes"
        );
        assert!(
            details.contains("WORK damage disjoint_sparse_cells: bytes=1024 regions=2 transfers=32"),
            "sparse damage accounting"
        );
        assert!(
            details.contains("WORK scene cold_cache_one_frame step=0: dirty_cells=8 clear=true header=true"),
            "cold cache accounting"
        );
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), count, "unique benchmark identities");
        for prefix in [
            "fill_solid/",
            "fill_contiguous/",
            "scene_transition/",
            "damage/",
            "client_terminal/",
            "replay/",
        ] {
            assert!(names.iter().any(|name| name.starts_with(prefix)), "missing {prefix}");
        }
    }

    /// A failed ordinary callback must stop before Criterion can consume an iteration.
    ///
    /// # Panics
    /// This test requires the injected iteration diagnostic.
    #[test]
    #[should_panic(expected = "injected iteration error")]
    fn failed_iteration_cannot_supply_a_sample() {
        registration::measured(|| Err::<u32, _>("injected iteration error".to_owned()));
    }

    /// The batch adapter must report the original error before passing a slot to Criterion.
    ///
    /// # Panics
    /// This test requires the injected setup diagnostic before any payload is returned.
    #[test]
    #[should_panic(expected = "injected setup error")]
    fn failed_setup_cannot_supply_a_batch() {
        let setup = batch::batched(|| Err::<Box<u32>, _>("injected setup error".to_owned()));
        assert!(setup.is_none(), "failure cannot produce a payload");
    }

    /// Verify that the actual allocation survives a successful setup and remains owned until consumed.
    ///
    /// # Panics
    /// The batch must preserve both allocation identity and contents.
    #[test]
    fn batch_retains_ownership_and_value() {
        let payload = vec![3_u8, 1, 4];
        let original = payload.as_ptr();
        let delivered = batch::batched(|| Ok(payload));
        assert_eq!(
            delivered.as_ref().map(Vec::as_ptr),
            Some(original),
            "batch keeps storage"
        );
        assert_eq!(delivered.as_deref(), Some([3_u8, 1, 4].as_slice()), "batch keeps bytes");
    }
}
