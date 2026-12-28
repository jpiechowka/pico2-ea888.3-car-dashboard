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
//! Acceptance check for the exact prepared/live workload used by scene benchmarks.
/// Fixed replay shared with measured workloads; no timing assertion is made here.
#[path = "../benches/scene_replay/cases.rs"]
pub mod scene_replay;

#[cfg(test)]
mod tests {
    //! Exercise the same synthetic traces as the Criterion harness.
    use super::scene_replay;
    /// All channels and history timestamps advance while retained and complete raster paths remain pixel-identical.
    #[test]
    fn fixed_timestamped_benchmark_replay_changes_all_channels_and_matches_every_pixel() { scene_replay::verify(); }
}
