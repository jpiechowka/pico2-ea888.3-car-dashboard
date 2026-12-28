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
//! Producer-owned history under watch coalescing, display stalls and timed retained rendering.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
pub mod redraw;
#[cfg(test)]
mod tests {
    //! Producer-owned history under watch coalescing, display stalls and timed retained rendering.
    use dashboard_host_validation::acquisition::{AcquisitionModel, DashboardSnapshot};
    use dashboard_host_validation::dashboard::{DashboardCache, DashboardScene};
    use dashboard_host_validation::display::St7789Renderer;
    use dashboard_host_validation::render::FpsMode;
    use dashboard_host_validation::samples::SensorId;
    use dashboard_host_validation::sensor_state::SensorState;
    use dashboard_host_validation::vehicle_status::VehicleStatus;
    use dashboard_host_validation::{AlignedFrame, colors};
    use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
    use embassy_sync::watch::Watch;

    use super::checks::{Checked as _, check, check_eq};
    use super::redraw;

    /// Reader cadence and a 124-second paint gap cannot alter literal producer history; both old buffers converge to
    /// its pixels.
    ///
    /// # Errors
    /// Returns an error for lost producer points or stale pixels after a display stall.
    #[test]
    fn coalesced_graph_history_and_both_buffers_match_literal_points_after_a_long_display_stall() -> Result<(), String>
    {
        for periods in [
            &[14_u64][..],
            &[16, 17, 17],
            &[25],
            &[50],
            &[3, 250, 7, 1000],
            &[130_000],
        ] {
            let watch = Watch::<CriticalSectionRawMutex, DashboardSnapshot, 1>::new();
            let mut reader = watch.receiver().checked()?;
            let mut model = AcquisitionModel::demo();
            let mut displayed = DashboardSnapshot::EMPTY;
            let mut next_read = 0;
            let mut intervals = periods.iter().copied().cycle();
            let mut cache = DashboardCache::new();
            let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
            for tick in 0_u16..=12_400 {
                let now = u64::from(tick) * 10;
                // One sample per 100 ms; each two-second bucket keeps its last real observation.
                if now.is_multiple_of(100) {
                    check!(model.ingest_batch([1.0, f32::from(tick) / 100.0, 95.0, 80.0, 30.0, 750.0, 14.0, 1.0], now));
                    watch.sender().send(model.snapshot());
                }
                if now >= next_read || now == 124_000 {
                    if let Some(latest) = reader.try_changed() {
                        check!(displayed.accept(latest));
                    }
                    next_read = now + intervals.next().checked()?;
                }
                // Keep real retained pixels from before wrap in both buffers.
                // Readers continue coalescing independently until the next paint.
                if now == 0 || now == 124_000 {
                    let scene = DashboardScene {
                        readings: None,
                        layout: None,
                        measurements: &displayed,
                        status: VehicleStatus::Demo,
                        now_ms: now,
                        blink_on: true,
                        boost_psi: false,
                        fps_mode: FpsMode::Off,
                        fps_instant: 0.0,
                        fps_average: 0.0,
                        backgrounds: [colors::BLACK; 8],
                        overlay: None,
                    };
                    for (buffer, frame) in frames.iter_mut().enumerate() {
                        let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), buffer, &scene);
                        redraw::check(redraw, &scene);
                    }
                }
            }
            let history = displayed.sensor(SensorId::Oil).history();
            check_eq!((history.count(), history.bounds()), (60, Some((7.9, 124.0))));
            let actual: Vec<_> = history.iter().filter_map(|(_, value)| value).collect();
            let mut expected: Vec<_> = (6_u8..124_u8).step_by(2).map(|value| f32::from(value) + 1.9).collect();
            expected.push(124.0);
            check_eq!(actual, expected);
            check!(frames[0].0 == frames[1].0, "both old buffers must converge after stall");
            // Independent pixel oracle: oil cell starts at (0,133), its center
            // is y=186 and graph starts at (8,190). The newest maximum is (69,192).
            check_eq!(frames[0].pixel(69, 192), 0xFFFF);
        }
        Ok(())
    }

    /// Irregular real samples choose bucket endpoints while missing time remains gaps rather than synthesized values.
    ///
    /// # Errors
    /// Returns an error for invented samples or history tied to paint cadence.
    #[test]
    fn irregular_acquisition_selects_real_samples_without_backfill_or_fps_ticks() -> Result<(), String> {
        let mut state = SensorState::new();
        for (at, value) in [
            (0, 1.0),
            (1990, 2.0),
            (2010, 3.0),
            (4000, 4.0),
            (4020, 5.0),
            (100_000, 9.0),
        ] {
            check!(state.update_at(value, false, at));
            state.tick(at);
        }
        check!(!state.update_at(99.0, false, 100_000));
        let actual: Vec<_> = state.history().iter().filter_map(|(_, value)| value).collect();
        check_eq!(actual, [2.0, 3.0, 5.0, 9.0]);
        check!(state.history().iter().any(|(_, value)| value.is_none()));
        Ok(())
    }

    /// Accepted history changes and statistics reset change graph identity; a duplicate timestamp cannot do so.
    ///
    /// # Errors
    /// Returns an error for a missed history update or a repaint on an idle tick.
    #[test]
    fn graph_identity_tracks_only_history_changes_and_reset_not_display_ticks() -> Result<(), String> {
        let mut model = AcquisitionModel::demo();
        check!(model.ingest_batch([1.0; 8], 0));
        let first = model.snapshot().sensors()[0].graph_cache_identity();
        check!(model.ingest_batch([2.0; 8], 1000));
        check!(model.snapshot().sensors()[0].graph_cache_identity() != first);
        check!(model.ingest_batch([3.0; 8], 2000));
        let sampled = model.snapshot().sensors()[0].graph_cache_identity();
        check!(sampled != first);
        check!(!model.ingest_batch([4.0; 8], 2000));
        check_eq!(model.snapshot().sensors()[0].graph_cache_identity(), sampled);
        check!(model.reset_statistics(1));
        check!(model.snapshot().sensors()[0].graph_cache_identity() != sampled);
        Ok(())
    }

    /// Adjacent valid buckets connect, missing/faulted buckets break segments, and isolated newest samples remain
    /// visible.
    ///
    /// # Errors
    /// Returns an error for a line crossing a gap or a missing isolated point.
    #[test]
    fn timed_graph_connects_only_adjacent_buckets_and_draws_isolated_points() -> Result<(), String> {
        use dashboard_host_validation::history::History;
        use dashboard_host_validation::widgets::primitives::draw_history_graph;
        use embedded_graphics::geometry::{Point, Size};
        use embedded_graphics::primitives::Rectangle;
        let mut history = History::new(10);
        history.observe(1.0, 9500); // bucket57
        history.observe(1.0, 9667); // bucket58
        check_eq!(history.advance(9834), 1); // bucket59, absent
        let mut frame = AlignedFrame::boxed();
        draw_history_graph(
            &mut St7789Renderer::new(&mut frame.0),
            Rectangle::new(Point::new(0, 0), Size::new(240, 30)),
            history.view(),
            history.view().bounds(),
            |_| colors::WHITE,
        );
        // Width236, 59 intervals: quotient/remainder positions 229,233,237. y=11.
        check_eq!(frame.pixel(229, 11), 0xFFFF);
        check_eq!(frame.pixel(231, 11), 0xFFFF, "adjacent buckets form a segment");
        check_eq!(frame.pixel(236, 11), 0, "missing newest bucket is blank");
        history.invalidate(9835);
        history.observe(1.0, 9836); // recovery leaves bucket58 blank
        let mut gap = AlignedFrame::boxed();
        draw_history_graph(
            &mut St7789Renderer::new(&mut gap.0),
            Rectangle::new(Point::new(0, 0), Size::new(240, 30)),
            history.view(),
            history.view().bounds(),
            |_| colors::WHITE,
        );
        check_eq!(gap.pixel(229, 11), 0xFFFF);
        check_eq!(gap.pixel(233, 11), 0, "fault breaks connectivity");
        check_eq!(gap.pixel(237, 11), 0xFFFF, "single newest point remains visible");
        Ok(())
    }

    /// Producer time advances graph gaps in both retained buffers while current value and sample sequence stay
    /// unchanged.
    ///
    /// # Errors
    /// Returns an error for a graph that fails to scroll repeated values on time.
    #[test]
    fn timer_scrolls_repeated_values_in_both_retained_buffers() -> Result<(), String> {
        let mut model = AcquisitionModel::demo();
        check!(model.ingest_batch([1.0; 8], 0));
        check!(model.ingest_batch([1.0; 8], 2000));
        let mut cache = DashboardCache::new();
        let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        let before = model.snapshot();
        for now in [2000, 4000] {
            model.tick(now);
            let snapshot = model.snapshot();
            let scene = DashboardScene {
                readings: None,
                layout: None,
                measurements: &snapshot,
                status: VehicleStatus::Demo,
                now_ms: now,
                blink_on: true,
                boost_psi: false,
                fps_mode: FpsMode::Off,
                fps_instant: 0.0,
                fps_average: 0.0,
                backgrounds: [colors::BLACK; 8],
                overlay: None,
            };
            for (buffer, frame) in frames.iter_mut().enumerate() {
                let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), buffer, &scene);
                redraw::check(redraw, &scene);
            }
            check!(frames[0].0 == frames[1].0);
            // Oil's newest graph point moves left when the new bucket is absent.
            check_eq!(frames[0].pixel(69, 196), if now == 2000 { 0xFFFF } else { 0 });
            check_eq!(snapshot.sequence(), before.sequence());
            check_eq!(snapshot.sensor(SensorId::Oil).value(), Some(1.0));
        }
        Ok(())
    }
}
