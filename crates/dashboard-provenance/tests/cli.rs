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
#![deny(
    clippy::big_endian_bytes,
    clippy::float_arithmetic,
    clippy::little_endian_bytes,
    clippy::print_stderr,
    clippy::print_stdout,
    unsafe_code
)]
//! Real CLI entry-point verification and strict option-shape regression.
use std::path::Path;
use std::process::Command;
#[test]
/// HAL/radio commands verify the current checked-in tree; unknown/incomplete forms fail with stderr.
fn cli_checks_real_sources_and_rejects_unknown_or_missing_options() {
    let exe = env!("CARGO_BIN_EXE_dashboard-provenance");
    let vendor = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../firmware/vendor");
    for kind in ["hal", "radio"] {
        let output = Command::new(exe)
            .arg(kind)
            .arg("--vendor-root")
            .arg(&vendor)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("verified")
                || String::from_utf8_lossy(&output.stdout).contains("Verified")
        );
    }
    for args in [
        vec![],
        vec!["other"],
        vec!["hal", "--vendor-root"],
        vec!["radio", "--archive", "x"],
    ] {
        let output = Command::new(exe).args(args).output().unwrap();
        assert!(!output.status.success());
        assert!(!output.stderr.is_empty());
    }
}
