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
//! Retained framebuffer/cache parity against complete renders across timed state, navigation and identity changes.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
pub mod redraw;
#[cfg(test)]
mod tests {
    //! Retained framebuffer/cache parity against complete renders across timed state, navigation and identity changes.
    use dashboard_host_validation::acquisition::AcquisitionModel;
    use dashboard_host_validation::backlight::Brightness;
    use dashboard_host_validation::dashboard::{DashboardCache, DashboardScene, Overlay};
    use dashboard_host_validation::display::St7789Renderer;
    use dashboard_host_validation::display::damage::DamagePlan;
    use dashboard_host_validation::render::FpsMode;
    use dashboard_host_validation::samples::SensorId;
    use dashboard_host_validation::vehicle_status::VehicleStatus;
    use dashboard_host_validation::{AlignedFrame, colors};

    use super::checks::{Checked as _, check, check_eq};
    use super::redraw;

    /// Debug/Logs repaint arbitrary prior buffers, preserve footer counters and leave no diagnostic glyphs on
    /// Dashboard.
    ///
    /// # Errors
    /// Returns an error for old diagnostic content or overwritten log counters.
    #[test]
    fn diagnostic_screens_clear_both_prior_histories_and_logs_hints_preserve_counters() -> Result<(), String> {
        use dashboard_host_validation::debug_view::{DebugData, DebugLine, DebugPage};
        use dashboard_host_validation::logging::{Level, LogStore};
        use dashboard_host_validation::logging_view::LogPage;
        use embassy_sync::blocking_mutex::raw::NoopRawMutex;
        let mut map = dashboard_config::ControlMap::default();
        map.screens
            .get_mut(dashboard_config::ControlPage::Debug.index())
            .checked()?
            .buttons
            .get_mut(dashboard_config::ButtonId::AGp12.index())
            .checked()?
            .hold = dashboard_config::ControlAction::Logs;
        let logs = LogStore::<NoopRawMutex>::new();
        logs.push(Level::Fault, 1, format_args!("separate latest fault"));
        for n in 0..150 {
            logs.push(Level::Info, n, format_args!("{}", "X".repeat(41)));
        }
        let page = LogPage::capture(&logs, None);
        let mut reference = AlignedFrame::boxed();
        page.draw_full(&mut St7789Renderer::new(&mut reference.0));
        let counters = reference.0.get(219 * 320 * 2..).checked()?.to_vec();
        page.draw_hint(&mut St7789Renderer::new(&mut reference.0), &map);
        check_eq!(reference.0.get(219 * 320 * 2..).checked()?, counters.as_slice());
        check!(
            reference
                .0
                .get(205 * 320 * 2..215 * 320 * 2)
                .checked()?
                .iter()
                .any(|byte| *byte != 0)
        );
        let mut histories = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        histories[0].0.fill(0x55);
        histories[1].0.fill(0xCC);
        let model = AcquisitionModel::demo();
        let measurements = model.snapshot();
        let dashboard = DashboardScene {
            readings: None,
            layout: None,
            measurements: &measurements,
            now_ms: 0,
            status: VehicleStatus::Demo,
            blink_on: true,
            boost_psi: false,
            fps_mode: FpsMode::Off,
            fps_instant: 0.,
            fps_average: 0.,
            backgrounds: [colors::BLACK; 8],
            overlay: None,
        };
        let mut dashboard_reference = AlignedFrame::boxed();
        dashboard.draw_full(&mut St7789Renderer::new(&mut dashboard_reference.0));
        let base_debug = DebugData {
            source_status: Some("long source status survives until replaced"),
            config_fault: Some(true),
            config_fault_label: Some("long configuration error label"),
            ..Default::default()
        };
        for brightness in [Brightness::Full, Brightness::Dim, Brightness::Off] {
            for frame in &mut histories {
                dashboard.draw_full(&mut St7789Renderer::new(&mut frame.0));
                let long = DebugData {
                    brightness: Some(brightness),
                    ..base_debug
                };
                DebugPage::new(&long, &map).draw(&mut St7789Renderer::new(&mut frame.0));
                let short = DebugData {
                    source_status: Some(""),
                    config_fault: Some(false),
                    brightness: Some(brightness),
                    ..Default::default()
                };
                for line in [DebugLine::SourceStatus, DebugLine::ConfigFault] {
                    DebugPage::new(&short, &map).draw_line(&mut St7789Renderer::new(&mut frame.0), line);
                }
                let mut clean = AlignedFrame::boxed();
                DebugPage::new(&short, &map).draw(&mut St7789Renderer::new(&mut clean.0));
                check!(frame.0 == clean.0);
                page.draw_header(&mut St7789Renderer::new(&mut frame.0));
                for row in 0..=12 {
                    logs.push(Level::Info, 200, format_args!("producer changes between operations"));
                    page.draw_row(&mut St7789Renderer::new(&mut frame.0), row);
                }
                page.draw_hint(&mut St7789Renderer::new(&mut frame.0), &map);
                page.draw_footer(&mut St7789Renderer::new(&mut frame.0));
                check!(frame.0 == reference.0);
                dashboard.draw_full(&mut St7789Renderer::new(&mut frame.0));
                check!(
                    frame.0 == dashboard_reference.0,
                    "diagnostic glyphs cannot survive the return to Dashboard"
                );
            }
        }
        Ok(())
    }

    /// Extreme/shortened boost text stays within its cell and erases all previously longer glyphs.
    ///
    /// # Errors
    /// Returns an error for a damaged neighbor or stale glyph.
    #[test]
    fn extreme_cell_text_cannot_overwrite_a_neighbor_or_leave_old_glyphs() -> Result<(), String> {
        let mut model = AcquisitionModel::demo();
        check!(model.ingest_batch([-12345.5, 90.0, 95.0, 80.0, 30.0, 750.0, 13.8, 1.0], 0));
        let snapshot = model.snapshot();
        let scene = DashboardScene {
            readings: None,
            layout: None,
            measurements: &snapshot,
            now_ms: 0,
            status: VehicleStatus::Demo,
            blink_on: true,
            boost_psi: false,
            fps_mode: FpsMode::Off,
            fps_instant: 0.0,
            fps_average: 0.0,
            backgrounds: [colors::BLACK; 8],
            overlay: None,
        };
        let mut frame = AlignedFrame::boxed();
        frame.0.fill(0x5A);
        scene.draw_cell(&mut St7789Renderer::new(&mut frame.0), 0);
        for y in 0..240 {
            for x in 80..320 {
                check_eq!(frame.pixel(x, y), 0x5A5A, "neighbor pixel {x},{y}");
            }
        }
        // Reuse the actual pixels, then shorten both current and maximum text.
        check!(model.ingest_batch([0.0, 90.0, 95.0, 80.0, 30.0, 750.0, 13.8, 1.0], 1));
        check!(model.reset_statistics(1));
        let shortened = model.snapshot();
        let updated = DashboardScene {
            readings: None,
            layout: None,
            measurements: &shortened,
            now_ms: 1,
            ..scene
        };
        let mut clean = AlignedFrame::boxed();
        clean.0.fill(0x5A);
        updated.draw_cell(&mut St7789Renderer::new(&mut frame.0), 0);
        updated.draw_cell(&mut St7789Renderer::new(&mut clean.0), 0);
        check!(frame.0 == clean.0, "long glyphs must not survive a shorter value");
        Ok(())
    }

    /// Peak/trend deadlines dirty the oil cell with an unchanged snapshot and preserve full-render parity.
    ///
    /// # Errors
    /// Returns an error for a retained peak or trend past expiry.
    #[test]
    fn retained_peak_and_trend_expire_without_a_new_snapshot() -> Result<(), String> {
        let mut model = AcquisitionModel::demo();
        for sample in 0_u8..30 {
            let oil = 90.0 + f32::from(sample);
            check!(model.ingest_batch([1.0, oil, 95.0, 80.0, 30.0, 750.0, 13.8, 1.0], u64::from(sample) * 200));
        }
        let snapshot = model.snapshot();
        let mut scene = DashboardScene {
            readings: None,
            layout: None,
            measurements: &snapshot,
            now_ms: 5800,
            status: VehicleStatus::Demo,
            blink_on: true,
            boost_psi: false,
            fps_mode: FpsMode::Off,
            fps_instant: 0.0,
            fps_average: 0.0,
            backgrounds: [colors::BLACK; 8],
            overlay: None,
        };
        check!(snapshot.sensors()[1].is_new_peak_at(scene.now_ms));
        check!(snapshot.sensors()[1].get_trend_at(scene.now_ms).is_some());
        let mut cache = DashboardCache::new();
        let mut retained = AlignedFrame::boxed();
        let mut reference = AlignedFrame::boxed();
        let initial = cache.draw(&mut St7789Renderer::new(&mut retained.0), 0, &scene);
        redraw::check(initial, &scene);
        for now in [6550, 7801] {
            scene.now_ms = now;
            let redraw = cache.draw(&mut St7789Renderer::new(&mut retained.0), 0, &scene);
            check!(
                redraw.cells & (1 << 4_i32) != 0,
                "oil's timed state must invalidate at {now}"
            );
            scene.draw_full(&mut St7789Renderer::new(&mut reference.0));
            check!(retained.0 == reference.0);
        }
        Ok(())
    }

    /// Both buffer caches ignore rounded-away precision but dirty boost for a unit change; invalid buffer IDs fail
    /// open.
    ///
    /// # Errors
    /// Returns an error for visible drift or repaint caused by hidden precision.
    #[test]
    fn each_buffer_retains_exact_visible_values_and_ignores_hidden_precision() -> Result<(), String> {
        let mut model = AcquisitionModel::demo();
        check!(model.ingest_batch([1.0001, 90.0, 95.0, 80.0, 30.0, 750.0, 13.8, 1.0], 0));
        let first = model.snapshot();
        let mut scene = DashboardScene {
            readings: None,
            layout: None,
            measurements: &first,
            now_ms: 0,
            status: VehicleStatus::Demo,
            blink_on: true,
            boost_psi: false,
            fps_mode: FpsMode::Off,
            fps_instant: 40.0,
            fps_average: 39.0,
            backgrounds: [colors::BLACK; 8],
            overlay: None,
        };
        let mut cache = DashboardCache::new();
        for buffer in [0, 1] {
            check_eq!(cache.prepare(buffer, &scene).cells, 0xFF);
            check_eq!(cache.prepare(buffer, &scene).cells, 0);
        }
        // Only boost changes here; its two unit strings and peak stay identical.
        check!(model.ingest_batch(
            [
                1.0002,
                f32::NAN,
                f32::NAN,
                f32::NAN,
                f32::NAN,
                f32::NAN,
                f32::NAN,
                f32::NAN,
            ],
            1,
        ));
        let next = model.snapshot();
        scene.measurements = &next;
        scene.now_ms = 1;
        for buffer in [0, 1] {
            check_eq!(cache.prepare(buffer, &scene).cells & 1, 0);
        }
        scene.boost_psi = true;
        for buffer in [0, 1] {
            check_eq!(cache.prepare(buffer, &scene).cells & 1, 1);
        }
        check!(cache.prepare(99, &scene).clear); // invalid caller fails open
        Ok(())
    }

    /// Replays 240 changing frames through both retained buffers and sparse panel patches, comparing every completed
    /// image.
    ///
    /// # Errors
    /// Returns an error for panel or retained pixels differing from the full redraw.
    #[test]
    fn alternating_retained_frames_and_partial_panel_equal_full_redraw_after_every_change() -> Result<(), String> {
        let mut model = AcquisitionModel::demo();
        let mut cache = DashboardCache::new();
        let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        let mut panel = AlignedFrame::boxed();
        let mut reference = AlignedFrame::boxed();
        for step in 0_u8..240 {
            let now = u64::from(step) * 100;
            if step.is_multiple_of(3) {
                let wave = f32::from(step.checked_rem(30).checked()?);
                // Keep the fixture's rounded products separate from each channel offset.
                let twice = wave * 2.0;
                let triple = wave * 3.0;
                let five = wave * 5.0;
                let one_and_half = wave * 1.5;
                check!(model.ingest_batch(
                    [
                        wave / 12.0,
                        -15.0 + five,
                        79.4 + one_and_half,
                        90.0 + twice,
                        -20.0 + triple,
                        970.0 + triple,
                        11.0 + wave / 8.0,
                        (10.0 + wave / 3.0) / 14.7,
                    ],
                    now,
                ));
            }
            if step == 121 {
                check!(model.reset_statistics(1));
            }
            let snapshot = model.snapshot();
            let overlay = match step.checked_rem(37).checked()? {
                3..=5 => Some(Overlay::Reset),
                6 => Some(Overlay::Brightness(Brightness::Full)),
                7 => Some(Overlay::Brightness(Brightness::Dim)),
                8 => Some(Overlay::Brightness(Brightness::Off)),
                9..=11 => Some(Overlay::Fps(FpsMode::Combined)),
                12..=14 => Some(Overlay::BoostUnit(step.is_multiple_of(2))),
                15..=20 => Some(Overlay::Critical(SensorId::Egt, step.is_multiple_of(2))),
                _ => None,
            };
            let scene = DashboardScene {
                readings: None,
                layout: None,
                measurements: &snapshot,
                now_ms: now,
                status: VehicleStatus::Demo,
                blink_on: step.is_multiple_of(2),
                boost_psi: step.checked_rem(7).checked()? < 3,
                fps_mode: if step.is_multiple_of(11) {
                    FpsMode::Combined
                } else {
                    FpsMode::Off
                },
                fps_instant: {
                    let offset = f32::from(step.checked_rem(3).checked()?) * 0.3;
                    40.0 + offset
                },
                fps_average: 39.0,
                backgrounds: if step.is_multiple_of(4) {
                    [colors::ORANGE; 8]
                } else {
                    [colors::BLACK; 8]
                },
                overlay,
            };
            let buffer = if step.is_multiple_of(5) {
                0
            } else {
                usize::from(step & 1)
            };
            let active = frames.get_mut(buffer).checked()?;
            // Simulate another page overwriting a buffer; cache must be invalidated.
            if step.is_multiple_of(41) {
                active.0.fill(0x5A);
                cache.invalidate(buffer);
            }
            let redraw = cache.draw(&mut St7789Renderer::new(&mut active.0), buffer, &scene);
            redraw::check(redraw, &scene);
            scene.draw_full(&mut St7789Renderer::new(&mut reference.0));
            check!(active.0 == reference.0, "retained scene step {step}");
            let plan = DamagePlan::between(&panel.0, &active.0);
            for region in plan.regions() {
                for range in region.payload_ranges() {
                    panel
                        .0
                        .get_mut(range.clone())
                        .checked()?
                        .copy_from_slice(active.0.get(range).checked()?);
                }
            }
            check!(panel.0 == reference.0, "panel step {step}");
        }
        Ok(())
    }

    /// Publicly constructed snapshots without origin proof force all eight cells dirty on every physical buffer.
    ///
    /// # Errors
    /// Returns an error for an untracked snapshot incorrectly treated as clean.
    #[test]
    fn public_untracked_snapshots_force_each_physical_buffer_dirty() -> Result<(), String> {
        use dashboard_host_validation::acquisition::DashboardSnapshot;
        use dashboard_host_validation::samples::{DataMode, Quality, SampleMeta, Source};
        use dashboard_host_validation::sensor_state::{PeakMode, SensorState};
        let mut sensor = SensorState::new();
        check!(sensor.ingest(90.0, 0, PeakMode::Maximum));
        let mut snapshot = DashboardSnapshot::EMPTY;
        snapshot.set_mode(DataMode::Demo);
        *snapshot.sensors_mut() = [sensor.snapshot(); 8];
        *snapshot.metadata_mut() = [SampleMeta {
            received_at_ms: Some(0),
            status_at_ms: 0,
            sequence: 1,
            source: Source::Demo,
            quality: Quality::Valid,
        }; 8];
        let scene = DashboardScene {
            readings: None,
            layout: None,
            measurements: &snapshot,
            now_ms: 0,
            status: VehicleStatus::Demo,
            blink_on: false,
            boost_psi: false,
            fps_mode: FpsMode::Off,
            fps_instant: 0.0,
            fps_average: 0.0,
            backgrounds: [colors::BLACK; 8],
            overlay: None,
        };
        let mut cache = DashboardCache::new();
        let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        let mut reference = AlignedFrame::boxed();
        scene.draw_full(&mut St7789Renderer::new(&mut reference.0));
        for _ in 0_i32..2_i32 {
            for (buffer, frame) in frames.iter_mut().enumerate() {
                let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), buffer, &scene);
                check_eq!(redraw.cells, 255);
                check!(frame.0 == reference.0);
            }
        }
        Ok(())
    }

    /// Independent histories, reassigned channels, changed configuration and statistics reset cannot reuse stale raster
    /// identity.
    ///
    /// # Errors
    /// Returns an error for reused pixels from another history, channel or configuration.
    #[test]
    fn identities_cover_independent_histories_channel_reassignment_and_config_republication() -> Result<(), String> {
        use dashboard_host_validation::configured_scene::Layout;
        use dashboard_host_validation::view_config::{self, GraphRange};
        let mut original = view_config::default_config();
        let first_config = view_config::validate(original.clone()).checked()?;
        original.widgets.get_mut(1).checked()?.display.graph_range = GraphRange::Fixed { min: 0.7, max: 1.3 };
        original.widgets.get_mut(1).checked()?.colors.value = view_config::Color(0xFFFF);
        // Use a known valid alternate visual configuration with unchanged IDs.
        let changed_config = view_config::validate(original).checked()?;
        let mut first_model = AcquisitionModel::demo_configured(&first_config);
        let mut second_model = AcquisitionModel::demo_configured(&first_config);
        check!(first_model.ingest_batch([1.0, 70.0, 95.0, 80.0, 30.0, 750.0, 13.8, 1.0], 0));
        check!(second_model.ingest_batch([1.0, 80.0, 95.0, 80.0, 30.0, 750.0, 13.8, 1.0], 0));
        check!(first_model.ingest_batch([1.0, 90.0, 95.0, 80.0, 30.0, 750.0, 13.8, 1.0], 2000));
        check!(second_model.ingest_batch([1.0, 90.0, 95.0, 80.0, 30.0, 750.0, 13.8, 1.0], 2000));
        let first = first_model.snapshot();
        let second = second_model.snapshot();
        let mut reassigned = second;
        reassigned.sensors_mut().swap(1, 2);
        check!(first_model.reset_statistics(1));
        check!(first_model.ingest_batch([1.0, 90.0, 95.0, 80.0, 30.0, 750.0, 13.8, 1.0], 4000));
        let reset = first_model.snapshot();
        let mut cache = DashboardCache::new();
        let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        let mut reference = AlignedFrame::boxed();
        for (snapshot, config, now) in [
            (&first, &first_config, 2000),
            (&second, &first_config, 2000),
            (&reassigned, &first_config, 2000),
            (&second, &changed_config, 2000),
            (&reset, &first_config, 4000),
        ] {
            let scene = DashboardScene {
                readings: None,
                layout: Layout::new(config, config.config().boot_view, false),
                measurements: snapshot,
                now_ms: now,
                status: VehicleStatus::Demo,
                blink_on: false,
                boost_psi: false,
                fps_mode: FpsMode::Off,
                fps_instant: 0.0,
                fps_average: 0.0,
                backgrounds: [colors::BLACK; 8],
                overlay: None,
            };
            scene.draw_full(&mut St7789Renderer::new(&mut reference.0));
            for (buffer, frame) in frames.iter_mut().enumerate() {
                let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), buffer, &scene);
                redraw::check(redraw, &scene);
                check!(frame.0 == reference.0);
                check_eq!(cache.prepare(buffer, &scene).cells, 0);
            }
        }
        Ok(())
    }
}
