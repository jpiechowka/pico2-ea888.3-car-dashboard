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
/// Fill/scene/diagnostic/history workloads shared with Criterion benches.
#[path = "../benches/coverage/mod.rs"]
mod coverage;
/// Shared live or catalogue destination for the Criterion fixtures.
#[path = "../benches/registration/mod.rs"]
mod registration;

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
    coverage::benchmarks(&mut suite);
    let (_, names) = suite.parts();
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
