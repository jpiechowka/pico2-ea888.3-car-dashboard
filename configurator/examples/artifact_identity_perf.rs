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
//! Run alone in release mode; prints raw same-workload native timings, not browser/Pico FPS.
use core::hint::black_box;
use std::env::args;

use dashboard_config_tools::sha256_hex;
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;
use std::time::Instant;

use dashboard_configurator::build_flash::BuildSelection;
use dashboard_configurator::editor::{Editor, Selection, StartupNumber};
use dashboard_configurator::helper_client::{ArtifactDisplayCache, PreparedBuild};

use self::fixture_checks::{Checked as _, check, check_eq};
#[path = "../tests/support/display_fixture.rs"]
/// Shared deterministic maximum-size asset fixture, outside timed operations.
pub mod fixture;

/// Returns elapsed nanoseconds for `count` real reducer/identity operations, using
/// maximum artwork when `large` and the display cache when `cached`.
///
/// `workload` must be
/// selection/options/miss/blocked; each iteration checks the expected admission state.
///
/// # Errors
/// Returns invalid workloads, setup failures or unexpected admission results.
fn run(
    large: bool,
    cached: bool,
    workload: &str,
    count: usize,
) -> Result<u128, String> {
    let mut editor = Editor::try_default().checked()?;
    if large {
        check_eq!(
            editor.set_artwork_if_current(editor.stamp(), fixture::artwork("performance", 1)?),
            Ok(editor.revision())
        );
    }
    let mut selection = BuildSelection::default();
    let mut cache = ArtifactDisplayCache::default();
    // Warm both paths outside timing; every measured action uses the same real reducer.
    let warm_identity = black_box(cache.inspect(&editor, &selection).checked()?);
    check_eq!(
        warm_identity,
        black_box(PreparedBuild::capture(&editor, &selection, 0).checked()?).display_identity()
    );
    let widget = editor.preview().config().widgets.first().checked()?.id;
    let started = Instant::now();
    for index in 0..count {
        match workload {
            "selection" => {
                check_eq!(
                    editor.select(Selection {
                        view: 1,
                        widget: index.is_multiple_of(2).then_some(widget),
                    }),
                    Ok(editor.revision())
                );
            }
            "options" => selection.options.full_frame = index.is_multiple_of(2).into(),
            "miss" => {
                let mut profile = editor.startup_profile();
                profile.duration_ms = if index.is_multiple_of(2) { 2501 } else { 2502 };
                check_eq!(editor.set_startup_profile(profile), Ok(editor.revision()));
            }
            "blocked" => {
                if index.is_multiple_of(2) {
                    check_eq!(
                        editor.set_startup_number(editor.stamp(), StartupNumber::SplashMilliseconds, "bad"),
                        Ok(editor.revision())
                    );
                } else {
                    check_eq!(editor.discard_startup_timing(editor.stamp()), Ok(editor.revision()));
                }
            }
            _ => return Err(format!("unknown workload {workload}")),
        }
        let result = if cached {
            cache.inspect(&editor, &selection)
        } else {
            PreparedBuild::capture(&editor, &selection, 0).map(|prepared| prepared.display_identity())
        };
        check_eq!(
            black_box(result).is_err(),
            workload == "blocked" && index.is_multiple_of(2)
        );
    }
    Ok(started.elapsed().as_nanos())
}
/// Prints fixture identities and five alternating cached/uncached native batches per
/// workload/asset size.
///
/// First CLI argument is `1..=10_000` iterations (default 100); invalid
/// input stops the run. Creates no firmware or physical timing evidence.
///
/// # Errors
/// Returns count, fixture and measured operation failures.
fn main() -> Result<(), String> {
    let count = args()
        .nth(1)
        .map(|argument| argument.parse::<usize>())
        .transpose()
        .checked()?
        .unwrap_or(100);
    check!((1..=10_000).contains(&count));
    for large in [false, true] {
        let mut editor = Editor::try_default().checked()?;
        if large {
            check_eq!(
                editor.set_artwork_if_current(editor.stamp(), fixture::artwork("performance", 1)?),
                Ok(editor.revision())
            );
        }
        let prepared = PreparedBuild::capture(&editor, &BuildSelection::default(), 0).checked()?;
        println!(
            "fixture,large={large},asset_bytes={},project_bytes={},project_sha256={}",
            editor.startup_artwork().map_or(0, |artwork| artwork.converted().len()),
            prepared.bytes().len(),
            sha256_hex(prepared.bytes())
        );
        for workload in ["selection", "options", "miss", "blocked"] {
            for batch in 0_u8..5 {
                // Alternate order to expose drift; retain every raw sample.
                for cached in if batch.is_multiple_of(2) {
                    [false, true]
                } else {
                    [true, false]
                } {
                    println!(
                        "sample,large={large},workload={workload},cached={cached},batch={batch},iterations={count},\
                         ns={}",
                        run(large, cached, workload, count)?
                    );
                }
            }
        }
    }
    Ok(())
}
