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
use std::hint::black_box;
use std::time::Instant;

use dashboard_configurator::build_flash::BuildSelection;
use dashboard_configurator::editor::*;
use dashboard_configurator::helper_client::*;
#[path = "../tests/support/display_fixture.rs"]
/// Shared deterministic maximum-size asset fixture, outside timed operations.
mod fixture;

/// Returns elapsed nanoseconds for `count` real reducer/identity operations, using
/// maximum artwork when `large` and the display cache when `cached`. `workload` must be
/// selection/options/miss/blocked; unknown workload or failed fixture admission panics.
///
/// # Errors
/// Returns editor validation or identity exhaustion before timing starts.
fn run(
    large: bool,
    cached: bool,
    workload: &str,
    count: usize,
) -> Result<u128, EditorError> {
    let mut editor = Editor::try_default()?;
    if large {
        assert_eq!(
            editor.set_artwork_if_current(editor.stamp(), fixture::artwork("performance", 1)),
            Ok(editor.revision())
        );
    }
    let mut selection = BuildSelection::default();
    let mut cache = ArtifactDisplayCache::default();
    // Warm both paths outside timing; every measured action uses the same real reducer.
    let warm_identity = black_box(cache.inspect(&editor, &selection).unwrap());
    assert_eq!(
        warm_identity,
        black_box(PreparedBuild::capture(&editor, &selection, 0).unwrap()).display_identity()
    );
    let widget = editor.preview().config().widgets[0].id;
    let started = Instant::now();
    for index in 0..count {
        match workload {
            "selection" => {
                assert_eq!(
                    editor.select(Selection {
                        view: 1,
                        widget: if index % 2 == 0 { Some(widget) } else { None },
                    }),
                    Ok(editor.revision())
                );
            }
            "options" => selection.options.full_frame = index.is_multiple_of(2).into(),
            "miss" => {
                let mut profile = editor.startup_profile();
                profile.duration_ms = 2501 + (index % 2) as u16;
                assert_eq!(editor.set_startup_profile(profile), Ok(editor.revision()));
            }
            "blocked" => {
                if index % 2 == 0 {
                    assert_eq!(
                        editor.set_startup_number(editor.stamp(), StartupNumber::SplashMilliseconds, "bad"),
                        Ok(editor.revision())
                    );
                } else {
                    assert_eq!(editor.discard_startup_timing(editor.stamp()), Ok(editor.revision()));
                }
            }
            _ => unreachable!(),
        }
        let result = if cached {
            cache.inspect(&editor, &selection)
        } else {
            PreparedBuild::capture(&editor, &selection, 0).map(|p| p.display_identity())
        };
        assert_eq!(black_box(result).is_err(), workload == "blocked" && index % 2 == 0);
    }
    Ok(started.elapsed().as_nanos())
}
/// Prints fixture identities and five alternating cached/uncached native batches per
/// workload/asset size. First CLI argument is 1..=10000 iterations (default100); invalid
/// input and fixture failures panic. Creates no firmware or physical timing evidence.
///
/// # Errors
/// Returns editor initialization failure for the fixture or measured batch.
fn main() -> Result<(), EditorError> {
    let count = std::env::args()
        .nth(1)
        .map(|s| s.parse::<usize>().expect("iteration count"))
        .unwrap_or(100);
    assert!((1..=10000).contains(&count));
    for large in [false, true] {
        let mut editor = Editor::try_default()?;
        if large {
            assert_eq!(
                editor.set_artwork_if_current(editor.stamp(), fixture::artwork("performance", 1)),
                Ok(editor.revision())
            );
        }
        let prepared = PreparedBuild::capture(&editor, &BuildSelection::default(), 0).unwrap();
        println!(
            "fixture,large={large},asset_bytes={},project_bytes={},project_sha256={}",
            editor.startup_artwork().map_or(0, |a| a.converted().len()),
            prepared.bytes().len(),
            dashboard_config_tools::sha256_hex(prepared.bytes())
        );
        for workload in ["selection", "options", "miss", "blocked"] {
            for batch in 0..5 {
                // Alternate order to expose drift; retain every raw sample.
                for cached in if batch % 2 == 0 { [false, true] } else { [true, false] } {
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
