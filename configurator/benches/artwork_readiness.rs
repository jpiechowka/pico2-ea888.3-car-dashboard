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
use std::hint::black_box;
use std::sync::Arc;
use std::time::Instant;

use dashboard_config_tools::project as p;
use dashboard_configurator::editor::Editor;
use dashboard_startup_tools::{Fit, Options, Sheet, SourceKind};

/// Returns admitted shared artwork converted from `source` with `options`; fixture
/// callers use GIF/contain or sprite-sheet/stretch with logical GIF background. Recipe
/// mapping is limited to those combinations; conversion/admission failures panic.
fn artwork(
    source: &[u8],
    options: Options,
) -> Arc<p::Artwork> {
    let converted = dashboard_startup_tools::convert(source, &options).unwrap();
    let recipe = p::Recipe {
        version: 2,
        converter: p::CONVERTER.into(),
        label: "Readiness benchmark".into(),
        source_kind: match options.kind {
            SourceKind::Gif => p::SourceKind::Gif,
            _ => p::SourceKind::SpriteSheet,
        },
        source_sha256: p::digest(source),
        source_length: source.len() as u32,
        original_included: true,
        asset_sha256: p::digest(&converted.asset),
        geometry: options.geometry,
        fit: match options.fit {
            Fit::Stretch => p::Fit::Stretch,
            _ => p::Fit::Contain,
        },
        matte_rgb: options.matte_rgb,
        sample_fps: options.sample_fps,
        trim_start_ms: options.trim_start_ms,
        trim_end_ms: options.trim_end_ms,
        sheet: options.sheet.map(|s| {
            p::Sheet {
                columns: s.columns,
                rows: s.rows,
                frame_ms: s.frame_ms,
            }
        }),
        gif_background: p::GifBackground::Logical,
    };
    Arc::new(p::Artwork::new(converted.asset.into(), recipe, Some(Arc::from(source))).unwrap())
}
/// Builds tiny/maximum artwork outside timing, then prints seven raw native batches
/// of readiness/save-status queries; --preview instead measures shared startup drawing.
/// Fixture size, conversion and editor admission failures panic.
///
/// # Errors
/// Returns a default editor initialization error before readiness timing.
fn run() -> Result<(), dashboard_configurator::editor::EditorError> {
    let tiny = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x44\x01\x00\x3b";
    let small = artwork(
        tiny,
        Options {
            kind: SourceKind::Gif,
            trim_end_ms: 100,
            ..Default::default()
        },
    );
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
    );
    assert_eq!(maximum.converted().len(), 524288);
    if std::env::args().any(|arg| arg == "--preview") {
        preview("small", &small);
        preview("maximum", &maximum);
        return Ok(());
    }
    println!("case,asset_bytes,asset_sha256,batch,iterations,ns_per_readiness_and_save_status");
    for (name, art) in [("none", None), ("small", Some(small)), ("maximum", Some(maximum))] {
        let mut editor = Editor::try_default()?;
        if let Some(art) = art {
            assert_eq!(
                editor.set_artwork_if_current(editor.stamp(), art),
                Ok(editor.revision())
            );
        }
        let (bytes, hash) = editor.startup_artwork().map_or((0, String::new()), |a| {
            (a.converted().len(), dashboard_config_tools::sha256_hex(a.converted()))
        });
        let query = || {
            (
                black_box(black_box(&editor).action_readiness()),
                black_box(black_box(&editor).save_status()),
            )
        };
        let expected = query();
        for _ in 1..16 {
            assert_eq!(query(), expected);
        }
        for batch in 0..7 {
            let iterations = if bytes > 100000 { 128 } else { 16384 };
            let start = Instant::now();
            let observed = (0..iterations).map(|_| query()).last();
            let elapsed = start.elapsed();
            assert_eq!(observed, Some(expected));
            println!(
                "{name},{bytes},{hash},{batch},{iterations},{:.3}",
                elapsed.as_nanos() as f64 / f64::from(iterations)
            );
        }
    }
    Ok(())
}
/// Prints seven 128-frame native render batches for `artwork` under fixture label
/// `name`, after warmup; uses four sample times and panics on shared-render failure.
fn preview(
    name: &str,
    artwork: &p::Artwork,
) {
    use dashboard_config::startup::{StartupProfile, StartupStatus, StartupTheme};
    let config = dashboard_config::validate(dashboard_config::default_config()).unwrap();
    let profile = StartupProfile {
        theme: StartupTheme::Custom,
        status: StartupStatus::Off,
        duration_ms: 10000,
        ..Default::default()
    };
    let mut preview = dashboard_configurator::preview::Preview::default();
    let mut render = |time| {
        black_box(
            preview
                .render_startup_validated(&config, 1, profile, time, false, Some(artwork.asset()))
                .unwrap(),
        )
        .len()
    };
    for at in 0..8 {
        assert_eq!(render(at * 100), 320 * 240 * 4);
    }
    println!(
        "preview,{name},bytes={},sha256={}",
        artwork.converted().len(),
        dashboard_config_tools::sha256_hex(artwork.converted())
    );
    for batch in 0..7 {
        let start = Instant::now();
        let bytes = (0..128).map(|frame| render((frame % 4) * 100)).last();
        let elapsed = start.elapsed();
        assert_eq!(bytes, Some(320 * 240 * 4));
        println!("preview,{name},{batch},128,{:.3}", elapsed.as_nanos() as f64 / 128.0);
    }
}
/// Returns success after the benchmark thread finishes reporting host timings.
/// Its 2 MiB stack and timings do not establish RP2350 throughput.
///
/// # Errors
/// Propagates an editor initialization error from the benchmark thread.
///
/// # Panics
/// Panics if the thread cannot start or its fixture setup or measurements panic.
fn main() -> Result<(), dashboard_configurator::editor::EditorError> {
    std::thread::Builder::new()
        .name("readiness-benchmark".into())
        .stack_size(2 * 1024 * 1024)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap()
}
