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
//! Readiness cost with admitted immutable artwork. Host time, not device FPS.
/// Keep setup failures and benchmark assertions visible to the caller.
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;
use core::hint::black_box;
use std::env::args;
use std::thread::Builder;

use dashboard_config_tools::sha256_hex;
use dashboard_configurator::preview::Preview;

use self::fixture_checks::{Checked as _, check, check_eq};
extern crate alloc;
use alloc::sync::Arc;
use std::time::Instant;

use dashboard_config_tools::project;
use dashboard_configurator::editor::Editor;
use dashboard_startup_tools::{Fit, Options, Sheet, SourceKind};

/// Return admitted artwork converted from the supplied `source` bytes using `options`.
///
/// Fixture callers use GIF/contain or sprite-sheet/stretch with logical GIF background. Recipe
/// mapping is limited to those combinations.
///
/// # Errors
/// Returns unsupported settings, conversion failures or rejected artwork.
fn artwork(
    source: &[u8],
    options: Options,
) -> Result<Arc<project::Artwork>, String> {
    let converted = dashboard_startup_tools::convert(source, &options).checked()?;
    let recipe = project::Recipe {
        version: 2,
        converter: project::CONVERTER.into(),
        label: "Readiness benchmark".into(),
        source_kind: match options.kind {
            SourceKind::Gif => project::SourceKind::Gif,
            SourceKind::SpriteSheet => project::SourceKind::SpriteSheet,
            SourceKind::Png => return Err("unsupported benchmark PNG".to_owned()),
        },
        source_sha256: project::digest(source),
        source_length: u32::try_from(source.len()).checked()?,
        original_included: true,
        asset_sha256: project::digest(&converted.asset),
        geometry: options.geometry,
        fit: match options.fit {
            Fit::Stretch => project::Fit::Stretch,
            Fit::Contain => project::Fit::Contain,
            Fit::Cover => return Err("unsupported cover benchmark".to_owned()),
        },
        matte_rgb: options.matte_rgb,
        sample_fps: options.sample_fps,
        trim_start_ms: options.trim_start_ms,
        trim_end_ms: options.trim_end_ms,
        sheet: options.sheet.map(|sheet| {
            project::Sheet {
                columns: sheet.columns,
                rows: sheet.rows,
                frame_ms: sheet.frame_ms,
            }
        }),
        gif_background: project::GifBackground::Logical,
    };
    Ok(Arc::new(
        project::Artwork::new(converted.asset.into(), recipe, Some(Arc::from(source))).checked()?,
    ))
}
/// Builds tiny/maximum artwork outside timing, then prints seven raw native batches
/// of readiness and save-status queries.
///
/// Passing --preview measures shared startup drawing.
///
/// # Errors
/// Returns setup, fixture size, query consistency and rendering failures.
fn run() -> Result<(), String> {
    let tiny = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x44\x01\x00\x3b";
    let small = artwork(
        tiny,
        Options {
            kind: SourceKind::Gif,
            trim_end_ms: 100,
            ..Default::default()
        },
    )?;
    let maximum = artwork(
        include_bytes!("fixtures/capacity-sprite.png"),
        Options {
            kind: SourceKind::SpriteSheet,
            fit: Fit::Stretch,
            sample_fps: 10,
            trim_end_ms: 400,
            sheet: Some(Sheet {
                columns: 2,
                rows: 2,
                frame_ms: 100,
            }),
            ..Default::default()
        },
    )?;
    check_eq!(maximum.converted().len(), 512 * 1024);
    check!(
        sha256_hex(maximum.converted()) == "6e8cc35a33e7000ec3ccacf8ecbe31a830d1dffd70353879c39ebd80b4420e0b",
        "maximum asset differs from the documented readiness benchmark"
    );
    if args().any(|arg| arg == "--preview") {
        preview("small", &small)?;
        preview("maximum", &maximum)?;
        return Ok(());
    }
    println!("case,asset_bytes,asset_sha256,batch,iterations,ns_per_readiness_and_save_status");
    for (name, asset) in [("none", None), ("small", Some(small)), ("maximum", Some(maximum))] {
        let mut editor = Editor::try_default().checked()?;
        if let Some(art) = asset {
            check_eq!(
                editor.set_artwork_if_current(editor.stamp(), art),
                Ok(editor.revision())
            );
        }
        let (bytes, hash) = editor.startup_artwork().map_or((0, String::new()), |admitted| {
            (admitted.converted().len(), sha256_hex(admitted.converted()))
        });
        let query = || {
            (
                black_box(black_box(&editor).action_readiness()),
                black_box(black_box(&editor).save_status()),
            )
        };
        let expected = query();
        for _ in 1_u8..16 {
            check_eq!(query(), expected);
        }
        for batch in 0_u8..7 {
            let iterations: u32 = if bytes > 100_000 { 128 } else { 16 * 1024 };
            let start = Instant::now();
            let mut observed = None;
            for _ in 0..iterations {
                observed = Some(query());
            }
            let elapsed = start.elapsed();
            check_eq!(observed, Some(expected));
            println!(
                "{name},{bytes},{hash},{batch},{iterations},{:.3}",
                elapsed.as_secs_f64() * 1.0e9_f64 / f64::from(iterations)
            );
        }
    }
    Ok(())
}
/// Prints seven 128-frame native render batches for `artwork` under fixture label
/// `name`, after warmup, cycling four sample times.
///
/// # Errors
/// Returns an invalid configuration, a render error or an incorrect pixel count.
fn preview(
    name: &str,
    artwork: &project::Artwork,
) -> Result<(), String> {
    use dashboard_config::startup::{StartupProfile, StartupStatus, StartupTheme};
    let config = dashboard_config::validate(dashboard_config::default_config()).checked()?;
    let profile = StartupProfile {
        theme: StartupTheme::Custom,
        status: StartupStatus::Off,
        duration_ms: 10000,
        ..Default::default()
    };
    let mut preview = Preview::default();
    let mut render = |time| {
        preview
            .render_startup_validated(&config, 1, profile, time, false, Some(artwork.asset()))
            .map(|pixels| black_box(pixels).len())
            .checked()
    };
    for time in (0..800).step_by(100) {
        check_eq!(render(time)?, 320 * 240 * 4);
    }
    println!(
        "preview,{name},bytes={},sha256={}",
        artwork.converted().len(),
        sha256_hex(artwork.converted())
    );
    for batch in 0_u8..7 {
        let start = Instant::now();
        let mut bytes = None;
        for time in [0, 100, 200, 300].into_iter().cycle().take(128) {
            bytes = Some(render(time)?);
        }
        let elapsed = start.elapsed();
        check_eq!(bytes, Some(320 * 240 * 4));
        println!(
            "preview,{name},{batch},128,{:.3}",
            elapsed.as_secs_f64() * 1.0e9_f64 / 128.0_f64
        );
    }
    Ok(())
}
/// Returns success after the benchmark thread finishes reporting host timings.
/// Its 2 MiB stack and timings do not establish RP2350 throughput.
///
/// # Errors
/// Returns thread startup errors, panics or benchmark failures.
fn main() -> Result<(), String> {
    Builder::new()
        .name("readiness-benchmark".into())
        .stack_size(2 * 1024 * 1024)
        .spawn(run)
        .checked()?
        .join()
        .checked()?
}
