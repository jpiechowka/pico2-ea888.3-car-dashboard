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
    unsafe_code
)]
//! Command-line adapter for fixed vendor checks and bounded manifest-on-stdin tree verification.
use std::path::Path;

use dashboard_provenance::{check_hal, check_radio, read_manifest_bytes, verify_tree};
/// Parse exact OS-argument command shapes and return a verification or help message.
///
/// Tree mode reads at most `MANIFEST_LIMIT + 1` stdin bytes. All commands are local.
///
/// # Errors
///
/// Missing, reordered or unknown arguments, failed reads and rejected evidence return diagnostics.
fn run() -> Result<String, String> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let usage = "usage: dashboard-provenance hal --vendor-root PATH [--archive FILE] | radio --vendor-root PATH | \
                 tree --root PATH (manifest JSON on stdin)";
    match args.as_slice() {
        [kind, flag, root] if kind == "hal" && flag == "--vendor-root" => check_hal(Path::new(root), None),
        [kind, flag, root, option, archive] if kind == "hal" && flag == "--vendor-root" && option == "--archive" => {
            check_hal(Path::new(root), Some(Path::new(archive)))
        }
        [kind, flag, root] if kind == "radio" && flag == "--vendor-root" => check_radio(Path::new(root)),
        [kind, flag, root] if kind == "tree" && flag == "--root" => {
            let bytes = read_manifest_bytes(std::io::stdin().lock()).map_err(|error| format!("stdin: {error}"))?;
            verify_tree(Path::new(root), &bytes, true)?;
            Ok("Source tree verified".into())
        }
        [help] if help == "--help" => Ok(usage.into()),
        _ => Err(usage.into()),
    }
}
/// Print successful verification/help to stdout; print prefixed failure to stderr and exit with 1.
fn main() {
    match run() {
        Ok(message) => println!("{message}"),
        Err(error) => {
            eprintln!("provenance: {error}");
            std::process::exit(1);
        }
    }
}
