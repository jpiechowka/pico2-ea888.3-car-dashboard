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
#![deny(unsafe_code)]
//! Standalone catalogue and setup checks for the same workloads timed by dashboard_perf.
mod registration;
#[path = "workloads/config_perf.rs"]
mod workloads;

/// Check the exact number of distinct workload names after exercising fixture setup.
///
/// # Panics
///
/// A lost, duplicate or empty registration fails before any statistical benchmark is needed.
#[test]
fn workload_registration() {
    let mut suite = registration::Series::new(None);
    workloads::benchmarks(&mut suite);
    let (_, names) = suite.parts();
    assert_eq!(names.len(), 13, "registered workloads {names:?}");
    assert!(names.iter().all(|name| !name.is_empty()), "nonempty identifiers");
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), 13, "unique benchmark identifiers");
}
