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
//! Capacity and retained-render interleavings, using the public shared scene path.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
/// Retain the seed and case index on panic unwinding.
#[cfg(test)]
#[path = "../../test-support/generated.rs"]
pub mod generated;
#[cfg(test)]
pub mod redraw;
#[cfg(test)]
mod tests {
    //! Capacity and retained-render interleavings, using the public shared scene path.
    use dashboard_config::*;
    use dashboard_core::acquisition::AcquisitionModel;
    use dashboard_core::configured_scene::Layout;
    use dashboard_core::dashboard::{DashboardCache, DashboardScene, Overlay};
    use dashboard_core::display::St7789Renderer;
    use dashboard_core::presentation::PresentationState;
    use dashboard_core::render::FpsMode;
    use dashboard_core::vehicle_status::VehicleStatus;
    use dashboard_core::view_state::WarningPager;
    use dashboard_host_validation::{AlignedFrame, colors};

    use super::checks::{Checked as _, check, check_eq};
    use super::redraw;

    /// Returns 64 widgets across eight views spanning all orientations/styles, with ten-second histories and warnings.
    ///
    /// Enables advanced display features and 250 ms smoothing; fixture construction/validation failure returns an
    /// error.
    ///
    /// # Errors
    /// Returns the first invalid capacity configuration or raster mismatch.
    fn capacity_config() -> Result<ValidatedConfig, String> {
        let mut raw = default_config();
        raw.views.clear();
        raw.widgets.clear();
        raw.history_seconds = [10; 8];
        raw.warnings.mode = WarningMode::ListThree;
        for view in 1_u8..=8 {
            let view_position = usize::from(view.checked_sub(1).checked()?);
            let orientation = *Orientation::ALL
                .get(view_position.checked_rem(4).checked()?)
                .checked()?;
            raw.views
                .push(View {
                    id: view,
                    name: "FULL CAPACITY".try_into().checked()?,
                    orientation: Some(orientation),
                })
                .checked()?;
            for cell in 0_u8..8 {
                let channel = *Channel::ALL.get(usize::from(cell)).checked()?;
                let columns = orientation.geometry().columns();
                let mut widget = default_widget(
                    channel,
                    u16::from(view)
                        .checked_mul(8)
                        .checked()?
                        .checked_add(u16::from(cell))
                        .checked()?,
                    view,
                    Placement {
                        column: cell.checked_rem(columns).checked()?,
                        row: cell.checked_div(columns).checked()?,
                        span: Span::OneByOne,
                    },
                );
                widget.gauge.kind = *GaugeKind::ALL.get(view_position.checked_rem(6).checked()?).checked()?;
                widget.display.decimals = 3;
                widget.display.graph = true;
                widget.display.average = true;
                widget.display.extrema = true;
                widget.display.trend = true.into();
                widget.gauge.expand = true;
                widget.advanced.smoothing_ms = 250;
                widget.warning.enabled = true;
                widget.warning.on_ms = 1;
                if channel != Channel::Lambda {
                    widget.warning.mode = LimitMode::High;
                    let (low, high) = channel.domain();
                    let trigger_delta = (high - low) * 0.25;
                    widget.warning.trigger = low + trigger_delta;
                    let clear_delta = (high - low) * 0.125;
                    widget.warning.clear = low + clear_delta;
                }
                widget.warning.message = "MAXIMUM WARNING TEXT".try_into().checked()?;
                raw.widgets.push(widget).checked()?;
            }
        }
        validate(raw).checked()
    }

    /// Full-capacity randomized view/unit/overlay/staleness changes keep both retained buffers equal to poisoned full
    /// repaint.
    ///
    /// # Errors
    /// Returns the first invalid capacity configuration or raster mismatch.
    #[test]
    fn maximum_configuration_stays_coherent_after_view_warning_and_geometry_changes() -> Result<(), String> {
        // Mutation targets: cache keys missing view/geometry/unit/overlay/data age,
        // stale graph backgrounds and one retained buffer missing a repaint.
        let config = capacity_config()?;
        check_eq!(config.config().widgets.len(), 64, "full-capacity fixture");
        let mut model = AcquisitionModel::demo_configured(&config);
        // Wrap all channel rings before beginning the view-switch sequence.
        for sample in 0_u16..400 {
            let phase = f32::from(sample.checked_rem(31).checked()?);
            let values = Channel::ALL.map(|channel| {
                let (min, max) = channel.domain();
                min + (max - min) * phase / 30.
            });
            check!(model.ingest_batch(values, u64::from(sample) * 50));
        }
        let mut presentation = PresentationState::new();
        let mut pager = WarningPager::new();
        let mut cache = DashboardCache::new();
        let mut buffers = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        let mut oracle = AlignedFrame::boxed();
        let mut rng = 0x1723_5001_u32;
        let mut warning_frames = 0;
        for step in 0_u8..96 {
            super::generated::Case::run("render", 0x1723_5001, usize::from(step), || {
                rng ^= rng << 13_i32;
                rng ^= rng >> 17_i32;
                rng ^= rng << 5_i32;
                let view = 1 + (rng.to_le_bytes()[0] & 7);
                let geometry = config
                    .config()
                    .view_orientation(view)
                    .ok_or_else(|| format!("view={view}: missing orientation"))?
                    .geometry();
                let now = 20_000 + u64::from(step) * 100;
                // Include missing/stale periods without inventing replacement samples.
                if step.checked_rem(17).checked()? < 11 {
                    let values = Channel::ALL.map(|channel| channel.domain().1);
                    check!(model.ingest_batch(values, now), "view={view} sample rejected");
                }
                let snapshot = model.snapshot();
                let psi = rng & 16 != 0;
                let readings = presentation.prepare(&config, &snapshot, view, now, psi);
                let warnings = pager.select(&config, &snapshot, view, now, rng & 32 != 0);
                warning_frames += usize::from(warnings.is_some());
                let overlay = if step.is_multiple_of(5) {
                    Some(Overlay::Fps(FpsMode::Combined))
                } else if step.is_multiple_of(3) {
                    warnings.map(Overlay::warnings)
                } else {
                    None
                };
                let scene = DashboardScene {
                    readings: Some(&readings),
                    layout: Layout::new(&config, view, false),
                    measurements: &snapshot,
                    status: VehicleStatus::Demo,
                    now_ms: now,
                    blink_on: rng & 32 != 0,
                    boost_psi: psi,
                    fps_mode: FpsMode::Combined,
                    fps_instant: 70.,
                    fps_average: 69.5,
                    backgrounds: [colors::BLACK; 8],
                    overlay,
                };
                // Full repaint is the independent cache oracle; poison it first so a
                // shared failure to clear does not compare two identical stale frames.
                oracle.0.fill(0xA5);
                scene.draw_full(&mut St7789Renderer::with_geometry(&mut oracle.0, geometry));
                for (index, buffer) in buffers.iter_mut().enumerate() {
                    let redraw = cache.draw(
                        &mut St7789Renderer::with_geometry(&mut buffer.0, geometry),
                        index,
                        &scene,
                    );
                    redraw::check(redraw, &scene);
                    check!(
                        buffer.0 == oracle.0,
                        "seed=17235001 step={step} view={view} buffer={index}"
                    );
                }
                Ok(())
            })?;
        }
        check!(warning_frames > 48, "the generated run must actually exercise warnings");
        Ok(())
    }
}
