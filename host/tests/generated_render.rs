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
    use dashboard_core::acquisition::{AcquisitionModel, DashboardSnapshot};
    use dashboard_core::configured_scene::Layout;
    use dashboard_core::dashboard::{DashboardCache, DashboardScene, Overlay};
    use dashboard_core::display::damage::{DamagePlan, PanelHistory};
    use dashboard_core::display::pipeline::{FrameLease, FrameLifecycle, FrameRequest};
    use dashboard_core::display::telemetry::RenderTrace;
    use dashboard_core::display::{FrameBuffer, St7789Renderer};
    use dashboard_core::presentation::PresentationState;
    use dashboard_core::render::FpsMode;
    use dashboard_core::status_led::{PresentedLed, PresentedScene};
    use dashboard_core::vehicle_status::VehicleStatus;
    use dashboard_core::view_state::WarningPager;
    use dashboard_host_validation::{AlignedFrame, colors};

    use super::checks::{Checked as _, check, check_eq};
    use super::redraw;

    /// Return one oil widget with a one-millisecond warning dwell, fitting both native geometries.
    ///
    /// # Errors
    /// Returns an error if widget insertion or validation fails.
    fn popup_config() -> Result<ValidatedConfig, String> {
        let mut raw = default_config();
        raw.widgets.clear();
        let mut oil = default_widget(
            Channel::Oil,
            1,
            1,
            Placement {
                column: 0,
                row: 0,
                span: Span::OneByOne,
            },
        );
        oil.warning.on_ms = 1;
        raw.widgets.push(oil).checked()?;
        validate(raw).checked()
    }

    /// Return the snapshot of a fresh producer run with the oil warning active at 1 ms in `config`.
    ///
    /// # Errors
    /// Returns an error if either sample batch fails admission.
    fn oil_warning(config: &ValidatedConfig) -> Result<DashboardSnapshot, String> {
        let mut model = AcquisitionModel::demo_configured(config);
        for at in [0, 1] {
            check!(model.ingest_batch([1., 150., 95., 80., 30., 700., 13.8, 1.], at));
        }
        Ok(model.snapshot())
    }

    /// Return a fixed 2 ms Dashboard frame from `layout` and `snapshot`, with the selected foreground `overlay`.
    const fn popup_scene<'frame>(
        layout: Layout<'frame>,
        snapshot: &'frame DashboardSnapshot,
        overlay: Option<Overlay>,
    ) -> DashboardScene<'frame> {
        DashboardScene {
            readings: None,
            layout: Some(layout),
            measurements: snapshot,
            now_ms: 2,
            status: VehicleStatus::Demo,
            blink_on: true,
            boost_psi: false,
            fps_mode: FpsMode::Off,
            fps_instant: 40.,
            fps_average: 39.,
            backgrounds: [colors::BLACK; 8],
            overlay,
        }
    }

    /// Copy only the RGB565 ranges submitted by `request` into the simulated `panel`.
    ///
    /// # Errors
    /// Returns an error if a payload range falls outside either framebuffer.
    fn apply_transfer(
        panel: &mut FrameBuffer,
        request: &FrameRequest<'_>,
    ) -> Result<(), String> {
        for region in request.plan().regions() {
            for range in region.payload_ranges() {
                panel
                    .get_mut(range.clone())
                    .checked()?
                    .copy_from_slice(request.pixels().get(range).checked()?);
            }
        }
        Ok(())
    }

    /// Alternate configured feedback, warnings and clear frames over two independent buffers.
    /// A hit on A can still require a transfer when B owns the last completed panel.
    ///
    /// # Errors
    /// Returns any failed admission, unexpected reuse or divergence from the full frame.
    #[test]
    fn alternating_popup_history_always_reconstructs_the_completed_panel() -> Result<(), String> {
        let config = popup_config()?;
        let snapshot = oil_warning(&config)?;
        let layout = Layout::new(&config, 1, false).checked()?;
        let mut cache = DashboardCache::new();
        let mut first = AlignedFrame::boxed();
        let mut second = AlignedFrame::boxed();
        let [mut render, mut spare] = FrameLease::pair(&mut first.0, &mut second.0);
        let mut lifecycle = FrameLifecycle::new();
        let mut history = PanelHistory::new();
        let mut panel = AlignedFrame::boxed();
        panel.0.fill(0x5A);
        let mut oracle = AlignedFrame::boxed();
        let mut pager = WarningPager::new();
        let warning = Some(Overlay::warnings(
            pager.select(&config, &snapshot, 1, 1, true).checked()?,
        ));
        let feedback = Some(Overlay::Fps(FpsMode::Combined));
        for orientation in [
            Orientation::Landscape,
            Orientation::LandscapeInverted,
            Orientation::Portrait,
            Orientation::PortraitInverted,
        ] {
            let geometry = orientation.geometry();
            let mut required = 0_u32;
            let mut idle = 0_u32;
            let mut partial = 0_u32;
            cache.invalidate(render.id().index());
            cache.invalidate(spare.id().index());
            for (step, overlay) in [
                None, warning, None, warning, feedback, warning, None, None, None, feedback, None,
            ]
            .into_iter()
            .enumerate()
            {
                let scene = popup_scene(layout, &snapshot, overlay);
                let token = lifecycle.begin(render.id()).checked()?;
                history.begin_render_in(token, orientation).checked()?;
                let slot = render.id().index();
                let draw = cache.draw(
                    &mut St7789Renderer::with_geometry(render.buffer(), geometry),
                    slot,
                    &scene,
                );
                lifecycle.ready(token).checked()?;
                oracle.0.fill(0xA5);
                scene.draw_full(&mut St7789Renderer::with_geometry(&mut oracle.0, geometry));
                check!(render.pixels() == &oracle.0);
                let reference = history.reference_for(orientation);
                check_eq!(reference.is_none(), step == 0, "{orientation:?} step {step}");
                let plan = if let Some(base) = reference {
                    check_eq!(base.buffer, spare.id());
                    check!(spare.pixels() == &panel.0);
                    DamagePlan::for_completed(geometry, spare.pixels(), render.pixels())
                } else {
                    DamagePlan::full_in(geometry)
                };
                if step == 0 {
                    check!(plan.is_full() && draw.clear);
                    check_eq!(plan.bytes(), render.pixels().len());
                }
                check_eq!(plan.is_empty(), matches!(step, 7 | 8), "{orientation:?} step {step}");
                if !draw.clear && !draw.header && draw.cells == 0 && !draw.overlay && !plan.is_empty() {
                    required += 1;
                }
                if plan.is_empty() {
                    lifecycle.discard(token).checked()?;
                    check_eq!(history.reference(), reference);
                    check!(panel.0 == oracle.0);
                    idle += 1;
                    continue;
                }
                if !plan.is_full() {
                    partial += 1;
                }
                history
                    .queue(token, if plan.is_full() { None } else { reference })
                    .checked()?;
                lifecycle.queue(token).checked()?;
                let request = render.submit_plan_in(token, RenderTrace::instant(token.sequence), plan, orientation);
                lifecycle.started(token).checked()?;
                check_eq!(request.orientation(), orientation);
                apply_transfer(&mut panel.0, &request)?;
                lifecycle.complete(request.token()).checked()?;
                history.complete(request.token()).checked()?;
                check_eq!(history.reference_for(orientation), Some(token));
                check!(panel.0 == oracle.0);
                render = spare;
                spare = request.into_lease();
            }
            check_eq!(idle, 2, "{orientation:?} repeated idle lease");
            check!(partial > 0, "missing partial transfer for {orientation:?}");
            check!(
                required > 0,
                "missing clean-lease, different-panel case {orientation:?}"
            );
        }
        Ok(())
    }

    /// Paint `snapshot` for `config` on `lease` using the staged `cache` and native `geometry`.
    /// Return the warning identity captured with those prepared readings at 2 ms.
    ///
    /// # Errors
    /// Returns an error for a missing layout, missing warning or difference from a full repaint.
    fn staged_warning(
        config: &ValidatedConfig,
        snapshot: &DashboardSnapshot,
        cache: &mut DashboardCache,
        lease: &mut FrameLease<'_>,
        geometry: Geometry,
    ) -> Result<PresentedScene, String> {
        use embassy_futures::{block_on, yield_now};
        let captured = PresentedScene::paged(config, snapshot, 1, 2, true, &mut WarningPager::new());
        check_eq!(captured.warning.rules, 1);
        check_eq!(captured.warning.run_id, snapshot.warning_run_id().checked()?);
        check_eq!(captured.warning.event_serial, snapshot.warning_event_serial());
        let mut presentation = PresentationState::new();
        let readings = presentation.prepare(config, snapshot, 1, 2, false);
        let mut scene = popup_scene(Layout::new(config, 1, false).checked()?, snapshot, captured.overlay);
        scene.readings = Some(&readings);
        let slot = lease.id().index();
        let mut display = St7789Renderer::with_geometry(lease.buffer(), geometry);
        block_on(cache.draw_staged(&mut display, slot, &scene, yield_now));
        let mut oracle = AlignedFrame::boxed();
        oracle.0.fill(0xA5);
        scene.draw_full(&mut St7789Renderer::with_geometry(&mut oracle.0, geometry));
        check!(lease.pixels() == &oracle.0);
        Ok(captured)
    }

    /// Prepare B while A is in flight. Equal RGB bytes from a new producer must acquire a
    /// distinct completed warning identity before repeated frames become idle.
    ///
    /// # Errors
    /// Returns an error for stale completion, lost lease ownership or premature warning publication.
    #[test]
    fn identical_staged_warnings_wait_for_their_own_completed_transfer() -> Result<(), String> {
        let config = popup_config()?;
        let old = oil_warning(&config)?;
        let new = oil_warning(&config)?;
        check!(old.warning_run_id() != new.warning_run_id());
        for orientation in Orientation::ALL {
            let geometry = orientation.geometry();
            let mut first = AlignedFrame::boxed();
            let mut second = AlignedFrame::boxed();
            let [mut front, mut back] = FrameLease::pair(&mut first.0, &mut second.0);
            let mut lifecycle = FrameLifecycle::new();
            let mut history = PanelHistory::new();
            let mut led = PresentedLed::new();
            let mut cache = DashboardCache::new();
            let initial = lifecycle.begin(front.id()).checked()?;
            history.begin_render_in(initial, orientation).checked()?;
            let previous = staged_warning(&config, &old, &mut cache, &mut front, geometry)?;
            lifecycle.ready(initial).checked()?;
            check_eq!(history.reference_for(orientation), None);
            history.queue(initial, None).checked()?;
            lifecycle.queue(initial).checked()?;
            let pending = front.submit_plan_in(
                initial,
                RenderTrace::instant(1),
                DamagePlan::full_in(geometry),
                orientation,
            );
            check!(led.submit(initial, previous));
            lifecycle.started(initial).checked()?;

            let replacement = lifecycle.begin(back.id()).checked()?;
            history.begin_render_in(replacement, orientation).checked()?;
            let current = staged_warning(&config, &new, &mut cache, &mut back, geometry)?;
            lifecycle.ready(replacement).checked()?;
            check_eq!(current.overlay, previous.overlay);
            check!(current.warning != previous.warning);
            check!(lifecycle.queue(replacement).is_err());
            check!(lifecycle.complete(replacement).is_err());
            check!(history.complete(replacement).is_err());
            check!(!led.complete(replacement));
            check_eq!(led.visible(), PresentedScene::EMPTY);
            check_eq!(history.reference(), None);
            lifecycle.complete(pending.token()).checked()?;
            history.complete(pending.token()).checked()?;
            check!(led.complete(pending.token()));
            let mut returned = pending.into_lease();
            check_eq!(history.reference_for(orientation), Some(initial));
            check_eq!(returned.id(), initial.buffer);
            check_eq!(led.visible(), previous);

            check!(returned.pixels() == back.pixels());
            let pixels = DamagePlan::for_completed(geometry, returned.pixels(), back.pixels());
            check!(pixels.is_empty());
            check!(!led.unchanged(current));
            // Mirror the firmware override when presentation evidence changes without RGB damage.
            let plan = if pixels.is_empty() && !led.equivalent(current) {
                DamagePlan::full_in(geometry)
            } else {
                pixels
            };
            check!(plan.is_full());
            history.queue(replacement, None).checked()?;
            lifecycle.queue(replacement).checked()?;
            let request = back.submit_plan_in(replacement, RenderTrace::instant(2), plan, orientation);
            check!(led.submit(replacement, current));
            lifecycle.started(replacement).checked()?;
            check!(!led.complete(initial));
            check!(history.complete(initial).is_err());
            check_eq!(led.visible(), previous);

            let repeat = lifecycle.begin(returned.id()).checked()?;
            history.begin_render_in(repeat, orientation).checked()?;
            check_eq!(
                staged_warning(&config, &new, &mut cache, &mut returned, geometry)?,
                current
            );
            lifecycle.ready(repeat).checked()?;
            check!(!led.unchanged(current));
            check_eq!(history.reference(), None);
            lifecycle.complete(request.token()).checked()?;
            history.complete(request.token()).checked()?;
            check!(led.complete(request.token()));
            check_eq!(led.visible(), current);
            let completed = request.into_lease();
            check!(completed.pixels() == returned.pixels());
            check!(DamagePlan::for_completed(geometry, completed.pixels(), returned.pixels()).is_empty());
            check!(led.equivalent(current));
            lifecycle.discard(repeat).checked()?;
            check!(led.unchanged(current));
            check_eq!(history.reference_for(orientation), Some(replacement));
        }
        Ok(())
    }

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
