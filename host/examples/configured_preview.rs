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
//! Shared-renderer synthetic raster export: `cargo run --example configured_preview -- out.ppm [config.eav] [view-id]`.
//! Displayed FPS values are fixture inputs, not hardware observations.
use std::io::{BufWriter, Write as _};
use std::{env, fs};

use dashboard_config::Color;
use dashboard_host_validation::acquisition::AcquisitionModel;
use dashboard_host_validation::configured_scene::Layout;
use dashboard_host_validation::dashboard::DashboardScene;
use dashboard_host_validation::display::St7789Renderer;
use dashboard_host_validation::presentation::PresentationState;
use dashboard_host_validation::render::FpsMode;
use dashboard_host_validation::vehicle_status::VehicleStatus;
use dashboard_host_validation::view_config::{decode, default_config, validate};
use dashboard_host_validation::{AlignedFrame, colors, demo};

/// Write a P6 snapshot after sixty synthetic scalar and group batches.
///
/// # Errors
/// Returns argument, admission or sample errors before modifying the output.
/// A later write failure can leave a partially replaced image.
fn main() -> Result<(), String> {
    let mut args = env::args_os().skip(1);
    let output = args.next().ok_or("expected output.ppm [config.eav] [view-id]")?;
    let config = match args.next() {
        Some(path) => {
            decode(&fs::read(path).map_err(|error| error.to_string())?).map_err(|error| format!("config: {error:?}"))?
        }
        None => validate(default_config()).map_err(|error| format!("defaults: {error:?}"))?,
    };
    let view = match args.next() {
        Some(id) => {
            id.to_str()
                .ok_or("non-UTF-8 view id")?
                .parse()
                .map_err(|error| format!("invalid view id: {error}"))?
        }
        None => config.config().boot_view,
    };
    let layout = Layout::new(&config, view, false).ok_or("unknown configured view ID")?;
    let geometry = config
        .config()
        .view_orientation(view)
        .ok_or("missing view orientation")?
        .geometry();
    let mut model = AcquisitionModel::demo_configured(&config);
    let mut presentation = PresentationState::new();
    for now in (0..120_000).step_by(2000) {
        if !model.ingest_batch(demo::values(now), now) || !model.ingest_ignition_demo(demo::ignition_values(now), now) {
            return Err(format!("rejected sample at {now} ms"));
        }
        if presentation
            .prepare(&config, &model.snapshot(), view, now, false)
            .widget(0)
            .is_some()
            != layout.widget(0).is_some()
        {
            return Err(format!("inconsistent widget layout at {now} ms"));
        }
    }
    let snapshot = model.snapshot();
    let readings = presentation.prepare(&config, &snapshot, view, 118_000, false);
    let scene = DashboardScene {
        readings: Some(&readings),
        layout: Some(layout),
        measurements: &snapshot,
        now_ms: 118_000,
        status: VehicleStatus::Demo,
        blink_on: false,
        boost_psi: false,
        fps_mode: FpsMode::Combined,
        fps_instant: 70.0,
        fps_average: 69.0,
        backgrounds: [colors::BLACK; 8],
        overlay: None,
    };
    let mut frame = AlignedFrame::boxed();
    scene.draw_full(&mut St7789Renderer::with_geometry(&mut frame.0, geometry));
    let mut file = BufWriter::new(fs::File::create(output).map_err(|error| error.to_string())?);
    write!(file, "P6\n{} {}\n255\n", geometry.width(), geometry.height()).map_err(|error| error.to_string())?;
    for pixel in frame.0.as_chunks::<2>().0 {
        file.write_all(&Color(u16::from_be_bytes(*pixel)).rgb888())
            .map_err(|error| error.to_string())?;
    }
    file.flush().map_err(|error| error.to_string())
}
