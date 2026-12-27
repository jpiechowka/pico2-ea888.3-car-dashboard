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
//! Whole-document boot publication and fault-preserving fallback.
use dashboard_config::*;

#[test]
/// A valid boot publishes its whole document; truncation publishes reviewed demo-only defaults plus a fault.
fn startup_loads_one_whole_document_or_persists_the_default_fault() {
    let mut config = default_config();
    config.views[0].name = "Track".try_into().unwrap();
    let valid = validate(config).unwrap();
    let mut out = [0; MAX_FILE_BYTES];
    let bytes = encode(&valid, &mut out).unwrap();
    let loaded = load_at_boot(bytes);
    assert_eq!(loaded.config, valid);
    assert_eq!(loaded.fault, None);
    for cut in [0, 4, 11, bytes.len() - 1] {
        let fallback = load_at_boot(&bytes[..cut]);
        assert!(fallback.fault.is_some());
        assert_eq!(fallback.config.config(), &default_config());
        assert!(
            fallback
                .config
                .config()
                .widgets
                .iter()
                .all(|w| w.warning.applicability == Applicability::DemoOnly)
        );
    }
}
