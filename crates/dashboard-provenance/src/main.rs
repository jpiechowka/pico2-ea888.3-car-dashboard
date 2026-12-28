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
use core::array::from_fn;
use std::env::args_os;
use std::io::stdin;
use std::path::Path;
use std::process::ExitCode;

use dashboard_provenance::{check_hal, check_radio, read_manifest_bytes, verify_tree};
/// Parse exact OS-argument command shapes and return a verification or help message.
///
/// The test [`cli_checks_real_sources_and_rejects_unknown_or_missing_options`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-provenance/tests/cli.rs)
/// checks `hal --vendor-root PATH` and rejects `hal --vendor-root` with no path.
/// Tree mode reads at most `MANIFEST_LIMIT + 1` stdin bytes. All commands are local.
///
/// # Errors
///
/// Missing, reordered or unknown arguments, failed reads and rejected evidence return diagnostics.
fn run() -> Result<String, String> {
    // Five words cover the longest command. A sixth rejects any trailing arguments.
    let mut args = args_os().skip(1);
    let usage = "usage: dashboard-provenance hal --vendor-root PATH [--archive FILE] | radio --vendor-root PATH | \
                 tree --root PATH (manifest JSON on stdin)";
    match from_fn(|_| args.next()) {
        [Some(kind), Some(flag), Some(root), None, None, None] if kind == "hal" && flag == "--vendor-root" => {
            check_hal(Path::new(&root), None)
        }
        [Some(kind), Some(flag), Some(root), Some(option), Some(archive), None]
            if kind == "hal" && flag == "--vendor-root" && option == "--archive" =>
        {
            check_hal(Path::new(&root), Some(Path::new(&archive)))
        }
        [Some(kind), Some(flag), Some(root), None, None, None] if kind == "radio" && flag == "--vendor-root" => {
            check_radio(Path::new(&root))
        }
        [Some(kind), Some(flag), Some(root), None, None, None] if kind == "tree" && flag == "--root" => {
            let bytes = read_manifest_bytes(stdin().lock()).map_err(|error| format!("stdin: {error}"))?;
            verify_tree(Path::new(&root), &bytes, true)?;
            Ok("Source tree verified".into())
        }
        [Some(help), None, None, None, None, None] if help == "--help" => Ok(usage.into()),
        _ => Err(usage.into()),
    }
}
/// Return success after writing the report to stdout, or failure after a prefixed stderr diagnostic.
///
/// See the [`cli_checks_real_sources_and_rejects_unknown_or_missing_options`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-provenance/tests/cli.rs)
/// for a rejected `radio --archive x` and the observed failure code.
///
/// # Panics
/// Printing fails if the selected stream cannot be written.
fn main() -> ExitCode {
    match run() {
        Ok(message) => {
            println!("{message}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("provenance: {error}");
            ExitCode::FAILURE
        }
    }
}
