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
//! Configuration CLI: bounded import, canonical encoding and explicit output publication.

use std::env::args_os;
use std::path::Path;
use std::process::ExitCode;
use std::thread::Builder;

use dashboard_config::{default_config, to_json, validate};
use dashboard_config_tools::{build_options, compile, import, sha256_hex};
pub mod publication;

/// Dispatch process arguments; return diagnostics for usage, admission or filesystem errors.
///
/// `default`/`compile` replace only the explicitly selected output after complete
/// encoding; `inspect`/profile/options commands write stdout. Invalid inputs never
/// silently become defaults. The worker turns panics into a failed exit status.
///
/// # Errors
///
/// Return usage, validation, serialization and publication errors without replacing
/// a destination if validation failed.
///
/// # Panics
///
/// A closed standard output can interrupt reporting after publication.
fn run() -> Result<(), String> {
    let mut args = args_os().skip(1);
    let usage = "usage: dashboard-config default <output.json|output.eav> | compile <input.json|input.eav> \
                 <output.eav> | inspect <input.json|input.eav> | profiles | build-options <fixed options> | \
                 capture-options <fixed options>";
    let action = args.next().ok_or(usage)?;
    let inputs = args.collect::<Vec<_>>();
    let rest = inputs.as_slice();
    match (action.to_str(), rest.len()) {
        (Some("profiles"), 0) => {
            let bytes = build_options::profiles_json()?;
            println!("{}", String::from_utf8(bytes).map_err(|error| error.to_string())?);
        }
        (Some(command @ ("build-options" | "capture-options")), _) => {
            let bytes = if command == "build-options" {
                let options = build_options::build_options(rest)?;
                build_options::normalized_json(&options)?
            } else {
                let options = build_options::capture_options(rest)?;
                build_options::bounded_json(&options, build_options::CAPTURE_LIMIT)?
            };
            println!("{}", String::from_utf8(bytes).map_err(|error| error.to_string())?);
        }
        (Some("default"), 1) => {
            let output = rest.first().ok_or(usage)?;
            let config = validate(default_config()).map_err(|error| format!("invalid default: {error:?}"))?;
            let bytes = if Path::new(output)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
            {
                to_json(&config).map_err(|error| format!("{error:?}"))?.into_bytes()
            } else {
                compile(&config).map_err(|error| error.to_string())?
            };
            publication::publish(Path::new(output), &bytes).map_err(|error| error.to_string())?;
            println!("{} bytes; SHA-256 {}", bytes.len(), sha256_hex(&bytes));
        }
        (Some("compile"), 2) => {
            let input = rest.first().ok_or(usage)?;
            let output = rest.last().ok_or(usage)?;
            let config = import(Path::new(input)).map_err(|error| error.to_string())?;
            let bytes = compile(&config).map_err(|error| error.to_string())?;
            publication::publish(Path::new(output), &bytes).map_err(|error| error.to_string())?;
            println!("{} bytes; SHA-256 {}", bytes.len(), sha256_hex(&bytes));
        }
        (Some("inspect"), 1) => {
            let input = rest.first().ok_or(usage)?;
            let config = import(Path::new(input)).map_err(|error| error.to_string())?;
            let bytes = compile(&config).map_err(|error| error.to_string())?;
            println!(
                "{} views; {} widgets; boot view {}; {} binary bytes; SHA-256 {}",
                config.config().views.len(),
                config.config().widgets.len(),
                config.config().boot_view,
                bytes.len(),
                sha256_hex(&bytes)
            );
            println!("{}", to_json(&config).map_err(|error| format!("{error:?}"))?);
        }
        _ => return Err(usage.into()),
    }
    Ok(())
}

/// Host CLI worker reserve, bytes; unoptimized migration exceeds Windows' 1 MiB default.
/// Firmware stack bounds are independent of this host-only allowance.
const CLI_STACK_BYTES: usize = 2 * 1024 * 1024;

/// Return success after the CLI completes, or print failures and return exit code 1.
///
/// Spawn failures and unwind panics become diagnostics. Process-aborting faults,
/// including stack overflow/abort panic builds, cannot be recovered by `join`.
///
/// # Panics
///
/// Standard error writes can panic if the error stream is unavailable.
fn main() -> ExitCode {
    let result = Builder::new()
        .name("dashboard-config-cli".into())
        .stack_size(CLI_STACK_BYTES)
        .spawn(run)
        .map_err(|error| format!("cannot start configuration worker: {error}"))
        .and_then(|worker| {
            worker
                .join()
                .unwrap_or_else(|_| Err("configuration worker panicked".into()))
        });
    if let Err(error) = result {
        eprintln!("{error}");
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
