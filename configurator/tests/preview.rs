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
//! Shared-renderer, candidate isolation and submitted-pixel ownership regressions.
//! Host raster equality does not establish physical display timing or scanout.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Shared-renderer, candidate isolation and submitted-pixel ownership regressions.
    use core::array::from_fn as array_from_fn;
    use std::env::var_os;
    use std::fs::File;
    use std::path::PathBuf;

    use dashboard_configurator::config::*;
    use dashboard_configurator::editor::Editor;
    use dashboard_configurator::preview::*;
    use dashboard_configurator::simulator::{ControlSimulator, InputOutcome};
    use dashboard_core::alarms::{RuleIndex, Status};
    use dashboard_core::animations::blink_on;
    use dashboard_core::colors::{BLACK, RED};
    use dashboard_core::configured_scene::Layout;
    use dashboard_core::dashboard::{DashboardScene, Overlay};
    use dashboard_core::demo::values as demo_values;
    use dashboard_core::display::{FrameBuffer, St7789Renderer};
    use dashboard_core::render::FpsMode;
    use dashboard_core::samples::{DataMode, Quality, SensorId, Source};
    use dashboard_core::ui::{LABEL_FONT, RIGHT_ALIGNED};
    use dashboard_core::vehicle_status::VehicleStatus;
    use dashboard_core::view_state::PopupText;
    use dashboard_core::warning_state::Attention;

    use super::fixture_checks::{Checked as _, check, check_eq};

    #[test]
    /// Switching build outlines must affect the next frame and preserve the frozen pending pixels.
    ///
    /// # Errors
    /// Returns failed projection, stale-token acceptance or an outline that silently stayed fixed.
    fn build_outline_follows_all_gauges_and_waits_for_pending_bytes() -> Result<(), String> {
        use dashboard_configurator::event_adapters::{RenderIssue, complete_simulation_pixels};
        use dashboard_core::display::pipeline::{BufferId, FrameToken};
        use dashboard_helper_protocol::OutlineStyle;
        let mut preview = Preview::new();
        for kind in GaugeKind::ALL {
            let mut raw = default_config();
            for widget in &mut raw.widgets {
                widget.colors.background = Color(0x2104);
                widget.gauge.kind = kind;
            }
            let config = validate(raw).checked()?;
            preview.select_outline(OutlineStyle::Simple);
            check_eq!(
                preview.render(&config, 1, PreviewOptions::default()).checked()?.len(),
                320 * 240 * 4
            );
            let simple = preview.rgb565().to_vec();
            preview.select_outline(OutlineStyle::Detailed);
            check_eq!(
                preview.render(&config, 1, PreviewOptions::default()).checked()?.len(),
                320 * 240 * 4
            );
            check!(preview.rgb565() != simple, "outline unavailable for {kind:?}");
            preview.select_outline(OutlineStyle::Simple);
            check_eq!(
                preview.render(&config, 1, PreviewOptions::default()).checked()?.len(),
                320 * 240 * 4
            );
            check!(preview.rgb565() == simple);
        }
        // Hold the source and clock fixed. Dark grey exposes both outlines on this same sample.
        let mut raw = default_config();
        for widget in &mut raw.widgets {
            widget.colors.background = Color(0x2104);
        }
        let mut sim = ControlSimulator::new(validate(raw).checked()?);
        sim.scenario_step(sim.now_ms()).checked()?;
        let token = FrameToken {
            buffer: BufferId::First,
            sequence: 1,
        };
        let held = preview.render_simulation_submitted(&mut sim, token).checked()?.to_vec();
        let next = FrameToken {
            buffer: BufferId::Second,
            sequence: 2,
        };
        preview.select_outline(OutlineStyle::Detailed);
        check_eq!(
            complete_simulation_pixels(&mut sim, &mut preview, token, |_| Err(RenderIssue::CanvasDraw)),
            Err(RenderIssue::CanvasDraw)
        );
        preview.select_outline(OutlineStyle::Simple);
        preview.select_outline(OutlineStyle::Detailed);
        check_eq!(
            preview.render_simulation_submitted(&mut sim, next).err(),
            Some(PreviewError::PendingFrame)
        );
        check_eq!(preview.pending_frame(), Some(token));
        check!(preview.pending_pixels(&sim, token).checked()? == held);
        check_eq!(sim.completed_frame(), None);
        let mut retried = false;
        complete_simulation_pixels(&mut sim, &mut preview, token, |pixels| {
            retried = pixels == held;
            Ok(())
        })
        .checked()?;
        check!(retried);
        check_eq!(sim.completed_frame(), Some(token));
        check_eq!(preview.pending_frame(), None);
        check!(preview.pending_pixels(&sim, token).is_none());
        let mut reference = Preview::new();
        reference.select_outline(OutlineStyle::Detailed);
        let detailed = reference.render_simulation(&sim).checked()?;
        check!(detailed != held);
        check!(preview.render_simulation_submitted(&mut sim, next).checked()? == detailed);
        check_eq!(sim.completed_frame(), Some(token));
        check_eq!(preview.pending_frame(), Some(next));
        check!(preview.pending_pixels(&sim, token).is_none());
        complete_simulation_pixels(&mut sim, &mut preview, next, |_| Ok(())).checked()?;
        check_eq!(sim.completed_frame(), Some(next));
        check_eq!(preview.pending_frame(), None);
        preview.select_outline(OutlineStyle::Simple);
        check!(preview.render_simulation(&sim).checked()? == held);
        Ok(())
    }

    #[test]
    /// Normal playback uses one relative signal clock but absolute receipt times, including wrap.
    ///
    /// # Errors
    /// Returns any failed scenario step, stale value or mismatch against the firmware generator.
    fn normal_ignition_uses_the_same_signal_origin_as_scalar_demo() -> Result<(), String> {
        use dashboard_core::demo::ignition_values;
        use dashboard_core::ignition::Cylinder;
        let mut sim = ControlSimulator::new(fixture()?);
        let origin = sim.now_ms();
        for elapsed in [0_u64, 1, 1999, 2000, 4000, 5999, 6000, 7999, 8000, 8001, 65_000] {
            let now = origin.checked_add(elapsed).checked()?;
            sim.scenario_step(now).checked()?;
            let ignition = sim.snapshot().ignition();
            for (cylinder, expected) in Cylinder::ALL.into_iter().zip(ignition_values(elapsed)) {
                check_eq!(ignition.received_at_ms(cylinder), Some(now));
                check_eq!(
                    ignition.value_at(cylinder, DataMode::Demo, now).map(f32::to_bits),
                    Some(expected.to_bits())
                );
            }
        }
        let before = sim.snapshot();
        check!(sim.scenario_step(origin).is_err());
        check_eq!(sim.snapshot(), before);
        Ok(())
    }

    #[test]
    /// Candidate widget positions read live sensor values without borrowing accepted rule peaks, latches or warning
    /// state.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn candidate_observation_readings_never_address_accepted_rule_peaks_or_warnings() -> Result<(), String> {
        use dashboard_core::acquisition::AcquisitionModel;
        use dashboard_core::presentation::PresentationState;
        let mut raw = default_config();
        raw.widgets.truncate(1);
        raw.widgets.first_mut().checked()?.warning.enabled = true;
        raw.widgets.first_mut().checked()?.warning.on_ms = 1;
        raw.widgets.first_mut().checked()?.warning.advanced.latch = true;
        raw.widgets.first_mut().checked()?.advanced.peak_mode = PeakSelection::Maximum;
        raw.controls.screens[0].buttons[0].tap = ControlAction::AcknowledgeWarnings;
        let accepted = validate(raw.clone()).checked()?;
        let mut model = AcquisitionModel::demo_configured(&accepted);
        check!(model.ingest_batch([3., 90., 95., 80., 30., 700., 13.8, 1.], 1000));
        check!(model.ingest_batch([4., 90., 95., 80., 30., 700., 13.8, 1.], 1001));
        let snapshot = model.snapshot();
        let before = snapshot;
        let mut ordinary = PresentationState::new();
        let readings = ordinary.prepare(&accepted, &snapshot, 1, 1001, false);
        check!(readings.widget(0).checked()?.warning.visible());
        check!(readings.widget(0).checked()?.peak.is_some());
        let ordinary_warning = readings.widget(0).checked()?.warning;
        // Candidate index zero is now an Oil widget, not the accepted Boost rule.
        *raw.widgets.first_mut().checked()? =
            default_widget(Channel::Oil, 77, 1, raw.widgets.first().checked()?.placement);
        let candidate = validate(raw).checked()?;
        let mut scratch = PresentationState::new();
        let candidate_readings = scratch
            .prepare(&candidate, &snapshot, 1, 1001, false)
            .without_rule_state();
        let widget = candidate_readings.widget(0).checked()?;
        check_eq!(widget.value, Some(90.));
        check_eq!(widget.peak, None);
        check_eq!(widget.warning.status, Status::Disabled);
        check!(!widget.warning.latched);
        check!(!widget.warning.cleared);
        check!(!widget.warning.acknowledged);
        check_eq!(widget.warning.attention_gate, Attention::Enabled);
        check!(!widget.warning.visible());
        check!(!widget.warning.attention());
        check_eq!(snapshot, before);
        check_eq!(
            snapshot.quality(SensorId::Oil, 1001),
            before.quality(SensorId::Oil, 1001)
        );
        check_eq!(snapshot.publication_identity(), before.publication_identity());
        check_eq!(
            ordinary
                .prepare(&accepted, &snapshot, 1, 1001, false)
                .widget(0)
                .checked()?
                .warning,
            ordinary_warning
        );

        Ok(())
    }

    #[test]
    /// Canvas failures preserve exact pending pixels and completion state; intervening rendering and replacement
    /// simulator ownership cannot consume them.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn canvas_failures_retry_exact_pending_bytes_and_never_complete_new_scratch() -> Result<(), String> {
        use dashboard_configurator::event_adapters::{
            RenderIssue,
            complete_simulation_pixels,
            consume_simulation_pixels,
        };
        use dashboard_core::display::pipeline::{BufferId, FrameToken};
        let mut sim = ControlSimulator::new(fixture()?);
        let mut preview = Preview::new();
        let token = FrameToken {
            buffer: BufferId::First,
            sequence: 1,
        };
        check_eq!(
            preview.render_simulation_submitted(&mut sim, token).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        let retained = preview.rgba().to_vec();
        let old = sim.completed_warning();
        for failure in [
            RenderIssue::CanvasAllocation,
            RenderIssue::CanvasContext,
            RenderIssue::CanvasDraw,
        ] {
            let mut same_pixels = false;
            check_eq!(
                consume_simulation_pixels(&sim, &preview, token, |pixels| {
                    same_pixels = pixels == retained;
                    Err(failure)
                }),
                Err(failure)
            );
            check!(same_pixels);
            check_eq!(sim.completed_warning(), old);
        }
        sim.advance_to(sim.now_ms() + 250, Some([3., 150., 150., 150., 80., 1000., 10., 1.4]));
        check_eq!(preview.render_simulation(&sim).err(), Some(PreviewError::PendingFrame));
        check_eq!(
            preview
                .render_appearance(sim.config(), 1, PreviewOptions::default())
                .err(),
            Some(PreviewError::PendingFrame)
        );
        let mut same_pixels = false;
        complete_simulation_pixels(&mut sim, &mut preview, token, |pixels| {
            same_pixels = pixels == retained;
            Ok(())
        })
        .checked()?;
        check!(same_pixels);
        check!(complete_simulation_pixels(&mut sim, &mut preview, token, |_| Ok(())).is_err());
        let next = FrameToken {
            buffer: BufferId::First,
            sequence: 2,
        };
        check_eq!(
            preview.render_simulation_submitted(&mut sim, next).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        sim.restart(fixture()?);
        let mut called = false;
        check!(
            consume_simulation_pixels(&sim, &preview, next, |_| {
                called = true;
                Ok(())
            })
            .is_err()
        );
        check!(!called);

        Ok(())
    }

    #[test]
    /// A new simulator with equal configuration cannot consume pixels submitted by another owner.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn same_content_new_simulator_cannot_consume_previous_owners_pending_pixels() -> Result<(), String> {
        use dashboard_configurator::event_adapters::consume_simulation_pixels;
        use dashboard_core::display::pipeline::{BufferId, FrameToken};
        let mut old = ControlSimulator::new(fixture()?);
        let mut preview = Preview::new();
        let token = FrameToken {
            buffer: BufferId::First,
            sequence: 1,
        };
        check_eq!(
            preview.render_simulation_submitted(&mut old, token).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        let replacement = ControlSimulator::new(fixture()?);
        let mut called = false;
        check!(
            consume_simulation_pixels(&replacement, &preview, token, |_| {
                called = true;
                Ok(())
            })
            .is_err()
        );
        check!(!called);

        Ok(())
    }

    #[test]
    /// Min/max acquisition retains raw extrema while a persistent preview uses its separate elapsed-time smoothing
    /// trajectory.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn scenario_minmax_retains_raw_extrema_while_elapsed_display_is_smoothed() -> Result<(), String> {
        use dashboard_configurator::simulator::{ControlSimulator, Scenario, SimulationInput};
        let mut raw = default_config();
        raw.widgets.truncate(1);
        raw.widgets.first_mut().checked()?.warning.enabled = false;
        raw.widgets.first_mut().checked()?.advanced.smoothing_ms = 5000;
        let mut sim = ControlSimulator::new(validate(raw).checked()?);
        sim.set_scenario(Scenario::MinMax).checked()?;
        let start = sim.now_ms();
        let mut preview = Preview::new();
        sim.scenario_step(start).checked()?;
        check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        check_eq!(
            sim.inject(SimulationInput::Channel {
                channel: Channel::Boost,
                value: 10.,
                at_ms: start + 250,
            }),
            InputOutcome::Accepted
        );
        check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        let snap = sim.snapshot();
        check_eq!(snap.sensor(SensorId::Boost).minimum(), Some(-1.));
        check_eq!(snap.sensor(SensorId::Boost).maximum(), Some(10.));
        let mut fresh = Preview::new();
        check_eq!(fresh.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        check!(
            preview.rgb565() != fresh.rgb565(),
            "retained elapsed smoothing must differ from a fresh raw display"
        );

        Ok(())
    }

    #[test]
    /// Page round trips match fresh rendering; invalid inspection borrows live samples without changing accepted
    /// acquisition or warning state.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn all_page_round_trips_equal_fresh_full_raster_and_inspection_reads_live_samples() -> Result<(), String> {
        use dashboard_configurator::editor::{Editor, RawField};
        let mut sim = ControlSimulator::new(fixture()?);
        sim.advance_to(sim.now_ms() + 1, Some([2., 90., 95., 80., 30., 700., 13.8, 1.]));
        let snapshot = sim.snapshot();
        let mut reused = Preview::new();
        for _ in 0_i32..6_i32 {
            check_eq!(reused.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
            let mut full = Preview::new();
            check_eq!(full.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
            check!(reused.rgb565() == full.rgb565());
            sim.tap(ButtonId::YGp15);
        }
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::ControlHoldMilliseconds, "bad".into()),
            Ok(editor.revision())
        );
        sim.inspect_invalid(editor.preview().config().controls);
        let accepted = sim.snapshot();
        let mut scratch = Preview::new();
        check_eq!(
            scratch
                .render_inspection(&sim, editor.diagnostic().as_ref())
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check_eq!(
            scratch.snapshot().checked()?.sensor(SensorId::Boost).value(),
            snapshot.sensor(SensorId::Boost).value()
        );
        check_eq!(sim.snapshot(), accepted);
        check!(scratch.warning_page().is_none());
        sim.resume_accepted_bindings();
        check_eq!(reused.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        let mut full = Preview::new();
        check_eq!(full.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        check!(reused.rgb565() == full.rgb565());
        Ok(())
    }

    #[test]
    /// Candidate Off masks every diagnostic pixel; protected recovery restores inspection while accepted session,
    /// samples and pending frame remain unchanged.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn invalid_dashboard_off_masks_diagnostics_and_recovery_preserves_accepted_pending_pixels() -> Result<(), String> {
        use dashboard_configurator::editor::{Editor, RawField};
        use dashboard_configurator::event_adapters::complete_simulation_pixels;
        use dashboard_core::backlight::Brightness;
        use dashboard_core::display::pipeline::{BufferId, FrameToken};

        let mut editor = Editor::new(default_config()).checked()?;
        let mut sim = ControlSimulator::new(editor.preview().clone());
        sim.advance_to(sim.now_ms() + 1, Some([2., 90., 95., 80., 30., 700., 13.8, 1.]));
        let accepted_snapshot = sim.snapshot();
        let accepted_source = sim.source_key();
        let accepted_now = sim.now_ms();
        let accepted_compare = sim.session().backlight().compare();
        let accepted_completed = sim.completed_frame();
        let accepted_warning = sim.completed_warning();
        let mut timing = Preview::new();
        let token = FrameToken {
            buffer: BufferId::First,
            sequence: 55,
        };
        let pending_bytes = timing.render_simulation_submitted(&mut sim, token).checked()?.to_vec();

        check_eq!(
            editor.set_raw(editor.field_token(), RawField::ControlHoldMilliseconds, "bad".into()),
            Ok(editor.revision())
        );
        let mut draft = editor.diagnostic().checked()?;
        // Also exercise the optional warning-palette paint after the widget pass.
        draft.config.warning_colors.foreground = Color(0x07E0);
        draft.config.warning_colors.background = Color(0x001F);
        sim.inspect_invalid(draft.config.controls);
        let mut scratch = Preview::new();
        check_eq!(
            scratch.render_inspection(&sim, Some(&draft)).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check_eq!(
            scratch.rgb565().get(..2).checked()?,
            &[0xF8, 0x00],
            "visible invalid watermark before Off"
        );

        sim.hold(ButtonId::XGp14); // Full -> Dim
        sim.hold(ButtonId::XGp14); // Dim -> Off, with feedback still visible
        check_eq!(sim.display_session().page(), ControlPage::Dashboard);
        check_eq!(sim.display_session().backlight().brightness(), Brightness::Off);
        check!(sim.display_session().backlight().compare() > 0);
        sim.advance(2100);
        check_eq!(sim.display_session().backlight().compare(), 0);
        check_eq!(
            scratch.render_inspection(&sim, Some(&draft)).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check!(
            scratch.rgb565().iter().all(|byte| *byte == 0),
            "Off must mask widgets, palette and watermark"
        );
        check!(
            scratch
                .rgba()
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| *pixel == [0, 0, 0, 255])
        );

        sim.recover(); // Protected held Y restores candidate Full.
        check_eq!(sim.display_session().backlight().brightness(), Brightness::Full);
        check!(sim.display_session().backlight().compare() > 0);
        check_eq!(
            scratch.render_inspection(&sim, Some(&draft)).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check_eq!(
            scratch.rgb565().get(..2).checked()?,
            &[0xF8, 0x00],
            "recovery restores invalid diagnostic pixels"
        );

        check_eq!(sim.session().page(), ControlPage::Dashboard);
        check_eq!(sim.session().backlight().brightness(), Brightness::Full);
        check_eq!(sim.session().backlight().compare(), accepted_compare);
        check_eq!(sim.now_ms(), accepted_now);
        check_eq!(sim.source_key(), accepted_source);
        check_eq!(sim.snapshot(), accepted_snapshot);
        check_eq!(sim.completed_frame(), accepted_completed);
        check_eq!(sim.completed_warning(), accepted_warning);
        check_eq!(timing.pending_frame(), Some(token));
        check_eq!(timing.pending_pixels(&sim, token), Some(pending_bytes.as_slice()));
        check!(
            !sim.complete_frame(token),
            "candidate cannot complete the accepted pending frame"
        );
        sim.resume_accepted_bindings();
        let mut completed_pixels = None;
        complete_simulation_pixels(&mut sim, &mut timing, token, |pixels| {
            completed_pixels = Some(pixels.to_vec());
            Ok(())
        })
        .checked()?;
        check_eq!(completed_pixels.as_deref(), Some(pending_bytes.as_slice()));
        check_eq!(sim.completed_frame(), Some(token));

        Ok(())
    }

    /// Returns the validated default configuration; returns an error if repository defaults fail validation.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn fixture() -> Result<ValidatedConfig, String> { validate(default_config()).checked() }

    #[test]
    /// Every simulator FPS header mode renders unavailable markers in both orientations rather than inventing device
    /// transfer measurements.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn simulator_fps_modes_show_unavailable_without_device_transfer_measurements() -> Result<(), String> {
        use dashboard_configurator::editor::{Edit, Editor};
        use dashboard_core::colors::WHITE;
        use embedded_graphics::mono_font::MonoTextStyle;
        use embedded_graphics::mono_font::ascii::FONT_4X6;
        use embedded_graphics::prelude::*;
        use embedded_graphics::primitives::Rectangle;
        use embedded_graphics::text::Text;

        for orientation in [Orientation::Landscape, Orientation::Portrait] {
            let mut editor = Editor::try_default().checked()?;
            check_eq!(editor.apply(Edit::SetOrientation(orientation)), Ok(editor.revision()));
            let mut sim = ControlSimulator::new(editor.preview().clone());
            let mut preview = Preview::new();
            let geometry = orientation.geometry();
            let portrait = geometry == Geometry::Portrait;
            let area = if portrait {
                Rectangle::new(Point::new(180, 0), Size::new(56, 10))
            } else {
                Rectangle::new(Point::new(236, 0), Size::new(80, 26))
            };
            for (mode, label) in [
                (FpsMode::Instant, "-- FPS"),
                (FpsMode::Average, "-- AVG"),
                (FpsMode::Combined, "--/-- AVG"),
                (FpsMode::Off, ""),
            ] {
                sim.tap(ButtonId::XGp14);
                sim.advance(2100);
                check_eq!(sim.session().fps(), mode);
                check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
                check_eq!(preview.geometry(), geometry);
                let mut expected = Box::new(FrameBuffer::new());
                let mut display = St7789Renderer::with_geometry(&mut expected, geometry);
                display.fill_solid(&area, RED).checked()?;
                check_eq!(
                    Text::with_text_style(
                        label,
                        if portrait {
                            Point::new(235, 7)
                        } else {
                            Point::new(315, 17)
                        },
                        MonoTextStyle::new(if portrait { &FONT_4X6 } else { LABEL_FONT }, WHITE,),
                        RIGHT_ALIGNED,
                    )
                    .draw(&mut display.clipped(&area))
                    .map(|cursor| cursor.y),
                    Ok(if portrait { 7_i32 } else { 17_i32 })
                );
                for point in area.points() {
                    let index = usize::try_from(point.y)
                        .checked()?
                        .checked_mul(usize::from(geometry.width()))
                        .checked()?
                        .checked_add(usize::try_from(point.x).checked()?)
                        .checked()?
                        .checked_mul(2)
                        .checked()?;
                    check_eq!(
                        preview.rgb565().get(index..index.checked_add(2).checked()?).checked()?,
                        expected.get(index..index.checked_add(2).checked()?).checked()?,
                        "{orientation:?}/{mode:?} at {point:?}: missing device observation must not become zero"
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    /// Unapplied candidate rendering uses its own view membership, controls and time while preserving accepted
    /// acquisition and pending frame ownership.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn unapplied_candidate_simulation_matches_control_units_popup_fps_view_and_time() -> Result<(), String> {
        use dashboard_core::display::pipeline::{BufferId, FrameToken};
        use dashboard_core::popup::Popup;

        let mut raw = default_config();
        raw.views
            .push(View {
                orientation: None,
                id: 2,
                name: "SECOND".try_into().checked()?,
            })
            .checked()?;
        for widget in &mut raw.widgets {
            widget.warning.enabled = false;
        }
        let mut extra = raw.widgets.first().checked()?.clone();
        extra.id = 99;
        extra.view = 2;
        raw.widgets.push(extra).checked()?;
        let accepted = validate(raw.clone()).checked()?;
        let mut sim = ControlSimulator::new(accepted);
        sim.advance_to(sim.now_ms() + 1, Some([2., 90., 95., 80., 30., 700., 13.8, 1.]));
        let accepted_snapshot = sim.snapshot();
        let accepted_source = sim.source_key();
        let accepted_now = sim.now_ms();
        let accepted_session = (sim.session().page(), sim.session().boost_psi(), sim.session().popup());
        let accepted_warning = sim.completed_warning();
        let mut timing = Preview::new();
        let token = FrameToken {
            buffer: BufferId::First,
            sequence: 41,
        };
        let pending = timing.render_simulation_submitted(&mut sim, token).checked()?.to_vec();
        raw.views.first_mut().checked()?.name = "TRACK".try_into().checked()?;
        raw.views.get_mut(1).checked()?.name = "CANDIDATE".try_into().checked()?;
        // Replace membership/order too: pixels and controls must share this actual
        // admitted JSON candidate, rather than only testing renamed accepted IDs.
        raw.views.first_mut().checked()?.id = 9;
        raw.views.get_mut(1).checked()?.id = 4;
        raw.views.swap(0, 1);
        raw.boot_view = 9;
        for w in &mut raw.widgets {
            w.view = if w.view == 2 { 4 } else { 9 };
        }
        let mut editor = Editor::try_default().checked()?;
        let handle = editor.open_json().checked()?;
        let parse = editor
            .set_json_text(handle, serde_json::to_string(&raw).checked()?)
            .checked()?;
        editor.finish_json_parse(parse).checked()?;
        let proof = editor.json_draft().checked()?.preview_proof().checked()?;
        let candidate = proof.config();
        sim.inspect_candidate(proof.clone());
        check_eq!(sim.display_session().view_id(), 9);
        sim.tap(ButtonId::YGp15);
        sim.tap(ButtonId::YGp15);
        sim.tap(ButtonId::YGp15);
        sim.tap(ButtonId::AGp12);
        check!(sim.display_session().boost_psi());
        check!(matches!(sim.display_session().popup(), Some(Popup::BoostUnit(_))));
        let mut scratch = Preview::new();
        for transition in 0_i32..5_i32 {
            match transition {
                1_i32 => sim.advance(2100),        // Unit popup expires; PSI still applies.
                2_i32 => sim.tap(ButtonId::XGp14), // Candidate FPS feedback/header.
                3_i32 => sim.rotate(1),            // Candidate selected view/name feedback.
                4_i32 => sim.advance(3100),        // View popup expires; time remains candidate time.
                _ => {}
            }
            check_eq!(
                scratch.render_candidate_simulation(&sim, &proof).map(<[u8]>::len),
                Ok(320 * 240 * 4)
            );
            check_candidate_scene(&sim, candidate, &scratch, transition)?;
            check_eq!(scratch.snapshot(), Some(&accepted_snapshot));
            check!(scratch.warning_page().is_none());
            check_eq!(sim.snapshot(), accepted_snapshot);
            check_eq!(sim.source_key(), accepted_source);
            check_eq!(sim.now_ms(), accepted_now);
            check_eq!(
                (sim.session().page(), sim.session().boost_psi(), sim.session().popup()),
                accepted_session
            );
            check_eq!(sim.completed_warning(), accepted_warning);
            check_eq!(sim.completed_frame(), None);
            check_eq!(timing.pending_pixels(&sim, token), Some(pending.as_slice()));
        }
        check!(!sim.complete_frame(token));
        let next_parse = editor
            .set_json_text(handle, serde_json::to_string(&raw).checked()?)
            .checked()?;
        editor.finish_json_parse(next_parse).checked()?;
        let replacement = editor.json_draft().checked()?.preview_proof().checked()?;
        check_eq!(
            scratch.render_candidate_simulation(&sim, &replacement),
            Err(PreviewError::InspectionOnly)
        );
        Ok(())
    }

    #[test]
    /// Debug rendering borrows supplied observations/control mappings and reuses the existing framebuffer with exact
    /// shared-page parity.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn borrowed_debug_data_and_actual_map_draw_into_existing_preview_without_simulator_submission() -> Result<(), String>
    {
        use dashboard_core::debug_view::{DebugData, DebugPage};
        let mut map = ControlMap::default();
        map.screens.get_mut(ControlPage::Debug.index()).checked()?.buttons[0].tap = ControlAction::Logs;
        let data = DebugData {
            source_status: Some("synthetic"),
            config_fault: Some(false),
            ..Default::default()
        };
        let mut preview = Preview::new();
        let storage = preview.rgb565().as_ptr();
        let rgba = preview.render_debug(&data, &map);
        check_eq!(rgba.len(), 320 * 240 * 4);
        check_eq!(preview.rgb565().as_ptr(), storage, "one persistent framebuffer");
        let mut wanted = Box::new(FrameBuffer::new());
        DebugPage::new(&data, &map).draw(&mut St7789Renderer::new(&mut wanted));
        check_eq!(preview.rgb565(), &wanted[..]);

        Ok(())
    }

    #[test]
    /// Dense gauge bands/readouts match shared rendering for every kind; optionally writes PPM evidence into
    /// `GAUGE_EVIDENCE_DIR`, returning an error on I/O failure.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn dense_gauge_markers_and_legends_reach_the_browser_with_shared_framebuffer_parity() -> Result<(), String> {
        for kind in GaugeKind::ALL {
            let mut raw = default_config();
            raw.widgets.clear();
            let mut widget = default_widget(
                Channel::Lambda,
                1,
                1,
                Placement {
                    column: 0,
                    row: 0,
                    span: Span::TwoByTwo,
                },
            );
            widget.gauge.kind = kind;
            widget.display.graph = false;
            widget.display.average = true;
            widget.display.extrema = true;
            widget.advanced.readout = Readout::LambdaAndAfr;
            widget.advanced.reference_mode = ReferenceMode::Manual;
            widget.advanced.reference = 1.;
            widget.advanced.peak_mode = PeakSelection::Minimum;
            widget
                .advanced
                .set_bands(&[
                    Band::new(0.7, 0.9, Color(0x07E0), "ABCDE").checked()?,
                    Band::new(0.9, 1.1, Color(0x07FF), "FGHIJ").checked()?,
                    Band::new(1.1, 1.3, Color(0xF81F), "KLMNO").checked()?,
                ])
                .checked()?;
            raw.widgets.push(widget).checked()?;
            let config = validate(raw).checked()?;
            let mut preview = Preview::new();
            let options = PreviewOptions {
                values: Some([1., 90., 80., 80., 30., 600., 12., 0.95]),
                ..Default::default()
            };
            check_eq!(
                preview.render_appearance(&config, 1, options).map(<[u8]>::len),
                Ok(320 * 240 * 4)
            );
            assert_exact_shared_scene(&preview, &config, 1, options)?;
            for color in [0x07E0_u16, 0x07FF, 0xF81F] {
                check_eq!(
                    preview
                        .rgb565()
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .any(|pixel| *pixel == color.to_be_bytes()),
                    !kind.is_numeric()
                );
            }
            if let Some(dir) = var_os("GAUGE_EVIDENCE_DIR") {
                use std::io::Write as _;
                let mut file = File::create(PathBuf::from(dir).join(format!("dense-{kind:?}.ppm"))).checked()?;
                file.write_all(b"P6\n320 240\n255\n").checked()?;
                for pixel in preview.rgb565().as_chunks::<2>().0 {
                    file.write_all(&Color(u16::from_be_bytes([pixel[0], pixel[1]])).rgb888())
                        .checked()?;
                }
            }
        }

        Ok(())
    }

    #[test]
    /// Appearance extrema expand across forward samples and reset when time/source changes establish a new trajectory.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn preview_observed_extrema_only_expand_until_rewind_or_sample_source_changes() -> Result<(), String> {
        let config = fixture()?;
        let mut preview = Preview::new();
        let mut bounds = [(f32::INFINITY, f32::NEG_INFINITY); 8];
        for sample_ms in (0..240_000).step_by(3_001) {
            check_eq!(
                preview
                    .render(
                        &config,
                        1,
                        PreviewOptions {
                            sample_ms,
                            ..Default::default()
                        },
                    )
                    .map(<[u8]>::len),
                Ok(320 * 240 * 4)
            );
            for (i, id) in SensorId::ALL.into_iter().enumerate() {
                let sensor = preview.snapshot().checked()?.sensor(id);
                let current = (sensor.minimum().checked()?, sensor.maximum().checked()?);
                check!(
                    current.0 <= bounds.get(i).checked()?.0 && current.1 >= bounds.get(i).checked()?.1,
                    "preview shrank {id:?} at {sample_ms}"
                );
                *bounds.get_mut(i).checked()? = current;
            }
        }
        check_eq!(
            preview
                .render(
                    &config,
                    1,
                    PreviewOptions {
                        sample_ms: 0,
                        values: Some([1.0; 8]),
                        ..Default::default()
                    },
                )
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check_eq!(
            preview.snapshot().checked()?.sensor(SensorId::Boost).maximum(),
            Some(1.0)
        );

        Ok(())
    }

    #[test]
    /// Appearance samples match the shared demo generator at actual rendered timestamps, including long durations and
    /// near-overflow inputs.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn browser_samples_match_the_firmware_demo_generator_at_the_actual_rendered_time() -> Result<(), String> {
        let config = fixture()?;
        let mut preview = Preview::new();
        for sample_ms in [
            0,
            1,
            118_000,
            6_283_184,
            6_283_185,
            30 * 24 * 60 * 60 * 1000,
            u64::MAX - 118_001,
        ] {
            check_eq!(
                preview
                    .render(
                        &config,
                        1,
                        PreviewOptions {
                            sample_ms,
                            ..Default::default()
                        },
                    )
                    .map(<[u8]>::len),
                Ok(320 * 240 * 4)
            );
            let now = preview.rendered_at_ms().checked()?;
            let expected = demo_values(now);
            for (sensor, value) in SensorId::ALL.into_iter().zip(expected) {
                check_eq!(
                    preview.snapshot().checked()?.sensor(sensor).value(),
                    Some(value),
                    "{sample_ms}, {sensor:?}"
                );
            }
        }

        Ok(())
    }

    #[test]
    /// Each stress sample set renders with shared-scene parity in both Boost units, including return to generated demo
    /// values.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn stress_sets_have_bounded_values_and_recover_to_the_shared_demo() -> Result<(), String> {
        let config = fixture()?;
        let mut preview = Preview::new();
        for set in [
            SampleSet::Minimum,
            SampleSet::Maximum,
            SampleSet::WidthStress,
            SampleSet::Zero,
            SampleSet::Demo,
        ] {
            for psi in [false, true] {
                let options = PreviewOptions {
                    values: set.values(),
                    boost_psi: psi,
                    ..Default::default()
                };
                check_eq!(preview.render(&config, 1, options).map(<[u8]>::len), Ok(320 * 240 * 4));
                assert_exact_shared_scene(&preview, &config, 1, options)?;
            }
        }

        Ok(())
    }

    #[test]
    /// Big-endian RGB565 channels expand to expected eight-bit RGBA values with opaque alpha.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn rgb565_is_big_endian_and_expands_every_channel_to_full_rgba_range() -> Result<(), String> {
        let words = [0xF800_u16, 0x07E0, 0x001F, 0, 0xFFFF, 0x4208, 0x028A];
        let source: Vec<u8> = words.into_iter().flat_map(u16::to_be_bytes).collect();
        let mut output = vec![99; 28];
        rgb565_to_rgba(&source, &mut output).checked()?;
        check_eq!(
            output,
            [
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 0, 0, 0, 255, 255, 255, 255, 255, 66, 65, 66, 255, 0,
                81, 82, 255,
            ]
        );

        Ok(())
    }

    #[test]
    /// Malformed RGB565/RGBA lengths leave output untouched; empty-to-empty conversion succeeds.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn bad_conversion_lengths_reject_without_partial_writes() -> Result<(), String> {
        for (input, output_len) in [(vec![0; 1], 4), (vec![0; 4], 7), (vec![0; 4], 9), (vec![0; 2], 0)] {
            let mut output = vec![77; output_len];
            check_eq!(rgb565_to_rgba(&input, &mut output), Err(PreviewError::BufferLength));
            check_eq!(output, vec![77; output_len]);
        }
        check_eq!(rgb565_to_rgba(&[], &mut []), Ok(()));

        Ok(())
    }

    #[test]
    /// Preview reuses framebuffer allocations, produces opaque pixels and bounded synthetic histories with Demo
    /// provenance.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn preview_reuses_complete_buffers_and_populates_only_demo_histories() -> Result<(), String> {
        let mut preview = Preview::new();
        let config = fixture()?;
        let rgba_ptr = preview.rgba().as_ptr();
        let frame_ptr = preview.rgb565().as_ptr();
        for sample_ms in [0, 3500] {
            let rgba = preview
                .render(
                    &config,
                    1,
                    PreviewOptions {
                        sample_ms,
                        ..Default::default()
                    },
                )
                .checked()?;
            check_eq!(rgba.len(), 320 * 240 * 4);
            check!(rgba.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255));
            check_eq!(rgba.as_ptr(), rgba_ptr);
            check_eq!(preview.rgb565().len(), 320 * 240 * 2);
            check_eq!(preview.rgb565().as_ptr(), frame_ptr);
            check!(preview.rgb565().iter().any(|&byte| byte != 0));
            let snapshot = preview.snapshot().checked()?;
            let now = preview.rendered_at_ms().checked()?;
            check_eq!(snapshot.mode(), DataMode::Demo);
            check_eq!(
                snapshot.sequence(),
                122,
                "work is 60 history points plus one final point, each with one scalar and one cylinder batch"
            );
            for (lane, sensor) in SensorId::ALL.into_iter().enumerate() {
                check_eq!(snapshot.metadata().get(lane).checked()?.source, Source::Demo);
                check_eq!(snapshot.quality(sensor, now), Quality::Valid);
                let state = snapshot.sensors().get(lane).checked()?;
                check_eq!(
                    state.history().count(),
                    if sensor.stale_after_ms() < 2000 { 1 } else { 60 }
                );
                check!(state.get_average().is_some());
                check!(state.minimum().is_some());
                check!(state.maximum().is_some());
            }
            check_eq!(preview.warning_page(), None);
        }

        Ok(())
    }

    /// Checks `preview` against a freshly drawn shared scene for `config`, view ID `view` and `options`, including RGBA
    /// conversion; returns an error on missing fixture observations or pixel mismatch.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn assert_exact_shared_scene(
        preview: &Preview,
        config: &ValidatedConfig,
        view: u8,
        options: PreviewOptions,
    ) -> Result<(), String> {
        let snapshot = preview.snapshot().checked()?;
        let now = preview.rendered_at_ms().checked()?;
        let layout = Layout::new(config, view, false).checked()?;
        let blink = options.warnings && blink_on(options.sample_ms);
        let scene = DashboardScene {
            readings: None,
            layout: Some(layout),
            measurements: snapshot,
            status: VehicleStatus::Demo,
            now_ms: now,
            blink_on: blink,
            boost_psi: options.boost_psi,
            fps_mode: FpsMode::Off,
            fps_instant: 0.0,
            fps_average: 0.0,
            backgrounds: array_from_fn(|slot| {
                if blink && layout.alarm_active(slot, snapshot, now) {
                    RED
                } else {
                    BLACK
                }
            }),
            overlay: preview.warning_page().map(Overlay::warnings),
        };
        let mut expected = Box::new(FrameBuffer::new());
        scene.draw_full(&mut St7789Renderer::new(&mut expected));
        check_eq!(
            preview.rgb565(),
            &expected[..],
            "preview must draw the production scene, including header, fonts, graph and overlay"
        );
        let mut rgba = vec![0; 320 * 240 * 4];
        rgb565_to_rgba(&expected[..], &mut rgba).checked()?;
        check_eq!(preview.rgba(), &rgba);

        Ok(())
    }

    #[test]
    /// Appearance pixels match shared rendering across Boost units and warning blink phases.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn pixels_match_the_shared_renderer_for_both_units_and_warning_phases() -> Result<(), String> {
        let config = fixture()?;
        let mut preview = Preview::new();
        for options in [
            PreviewOptions::default(),
            PreviewOptions {
                boost_psi: true,
                ..Default::default()
            },
            PreviewOptions {
                warnings: true,
                ..Default::default()
            },
            PreviewOptions {
                warnings: true,
                sample_ms: 500,
                ..Default::default()
            },
        ] {
            check_eq!(preview.render(&config, 1, options).map(<[u8]>::len), Ok(320 * 240 * 4));
            assert_exact_shared_scene(&preview, &config, 1, options)?;
        }

        Ok(())
    }

    #[test]
    /// The PSI toggle changes only Boost tile pixels while canonical custom samples and acquisition snapshot remain
    /// unchanged.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn psi_only_changes_boost_presentation_and_custom_samples_remain_canonical() -> Result<(), String> {
        let config = fixture()?;
        let mut preview = Preview::new();
        let options = PreviewOptions {
            values: Some([1.8, 97.0, 89.0, 90.0, 32.0, 700.0, 13.8, 0.91]),
            ..Default::default()
        };
        check_eq!(preview.render(&config, 1, options).map(<[u8]>::len), Ok(320 * 240 * 4));
        let bar = preview.rgba().to_vec();
        let snapshot = *preview.snapshot().checked()?;
        check_eq!(
            preview
                .render(
                    &config,
                    1,
                    PreviewOptions {
                        boost_psi: true,
                        ..options
                    },
                )
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check!(preview.rgba() != bar);
        check_eq!(preview.snapshot().checked()?, &snapshot);
        check_eq!(
            snapshot.value_at(SensorId::Boost, preview.rendered_at_ms().checked()?),
            Some(1.8)
        );
        for (index, (old, new)) in bar
            .as_chunks::<4>()
            .0
            .iter()
            .zip(preview.rgba().as_chunks::<4>().0)
            .enumerate()
        {
            if old != new {
                check!(
                    index.checked_rem(320).checked()? < 80 && (26..133).contains(&index.checked_div(320).checked()?),
                    "unit change escaped the boost cell"
                );
            }
        }

        Ok(())
    }

    #[test]
    /// Unknown view, nonfinite/oversized samples and overflowing time fail without replacing either pixel buffer or
    /// snapshot metadata.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn invalid_view_samples_and_time_preserve_the_last_complete_preview() -> Result<(), String> {
        let config = fixture()?;
        let mut preview = Preview::new();
        check_eq!(
            preview.render(&config, 1, PreviewOptions::default()).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        let bytes = preview.rgba().to_vec();
        let frame = preview.rgb565().to_vec();
        let snapshot = *preview.snapshot().checked()?;
        let time = preview.rendered_at_ms();
        check_eq!(
            preview
                .render(&config, 200, PreviewOptions::default())
                .err()
                .checked()?,
            PreviewError::UnknownView(200)
        );
        for value in [f32::NAN, f32::INFINITY, 1_000_001.0] {
            let mut values = [1.0; 8];
            values[3] = value;
            check_eq!(
                preview
                    .render(
                        &config,
                        1,
                        PreviewOptions {
                            values: Some(values),
                            ..Default::default()
                        }
                    )
                    .err()
                    .checked()?,
                PreviewError::InvalidSample(Channel::Dsg)
            );
        }
        check_eq!(
            preview
                .render(
                    &config,
                    1,
                    PreviewOptions {
                        sample_ms: u64::MAX,
                        ..Default::default()
                    }
                )
                .err()
                .checked()?,
            PreviewError::TimeOverflow
        );
        check_eq!(preview.rgba(), bytes);
        check_eq!(preview.rgb565(), frame);
        check_eq!(preview.snapshot().checked()?, &snapshot);
        check_eq!(preview.rendered_at_ms(), time);

        Ok(())
    }

    /// Returns four named Oil warning widgets occupying the top row; returns an error if fixture capacities are
    /// exceeded.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn warnings_config() -> Result<Config, String> {
        let mut config = default_config();
        config.widgets.clear();
        for index in 0..4 {
            let mut widget = default_widget(
                Channel::Oil,
                u16::from(index) + 1,
                1,
                Placement {
                    column: index,
                    row: 0,
                    span: Span::OneByOne,
                },
            );
            widget.warning.message = format!("Warning {}", index.checked_add(1).checked()?)
                .as_str()
                .try_into()
                .checked()?;
            config.widgets.push(widget).checked()?;
        }
        Ok(config)
    }

    #[test]
    /// Appearance warning demonstration compresses dwell using bounded synthetic observations without modifying
    /// accepted thresholds or timing.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn immediate_warning_demo_compresses_dwell_without_changing_the_export_document() -> Result<(), String> {
        let mut config = warnings_config()?;
        for widget in &mut config.widgets {
            widget.warning.on_ms = 30_000;
        }
        for source in &mut config.sources {
            source.freshness_ms = 1;
        }
        let validated = validate(config).checked()?;
        let before = validated.clone();
        let mut preview = Preview::new();
        check_eq!(
            preview
                .render(
                    &validated,
                    1,
                    PreviewOptions {
                        warnings: true,
                        ..Default::default()
                    },
                )
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        let snapshot = preview.snapshot().checked()?;
        let now = preview.rendered_at_ms().checked()?;
        for index in 0..4 {
            check_eq!(
                snapshot.rule_status_at(RuleIndex::new(index).checked()?, now),
                Status::Active
            );
        }
        let page = preview.warning_page().checked()?;
        check_eq!(page.lines().first().checked()?.as_str(), "Warning 1");
        check_eq!((page.number(), page.total()), (1, 4));
        check_eq!(snapshot.sequence(), 122);
        check_eq!(validated, before);

        Ok(())
    }

    #[test]
    /// Warning pagination honors configured messages, list size, interval and current-view filtering.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn warning_pages_use_configured_messages_modes_intervals_and_scope() -> Result<(), String> {
        let mut config = warnings_config()?;
        config.warnings.mode = WarningMode::ListThree;
        config.warnings.page_ms = 500;
        config
            .views
            .push(View {
                orientation: None,
                id: 2,
                name: "Other".try_into().checked()?,
            })
            .checked()?;
        config.widgets.get_mut(3).checked()?.view = 2;
        let mut validated = validate(config).checked()?;
        let mut preview = Preview::new();
        for (sample_ms, number, names) in [
            (0, 1, vec!["Warning 1", "Warning 2", "Warning 3"]),
            (500, 2, vec!["Warning 4"]),
        ] {
            check_eq!(
                preview
                    .render(
                        &validated,
                        1,
                        PreviewOptions {
                            sample_ms,
                            warnings: true,
                            ..Default::default()
                        },
                    )
                    .map(<[u8]>::len),
                Ok(320 * 240 * 4)
            );
            let page = preview.warning_page().checked()?;
            check_eq!((page.number(), page.total()), (number, 2));
            check_eq!(page.lines().iter().map(PopupText::as_str).collect::<Vec<_>>(), names);
        }
        let mut edit = validated.config().clone();
        edit.warnings.scope = WarningScope::CurrentView;
        validated = validate(edit).checked()?;
        check_eq!(
            preview
                .render(
                    &validated,
                    1,
                    PreviewOptions {
                        sample_ms: 501,
                        warnings: true,
                        ..Default::default()
                    },
                )
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        let page = preview.warning_page().checked()?;
        check_eq!((page.number(), page.total(), page.lines().len()), (1, 1, 3));
        check_eq!(
            preview
                .render(
                    &validated,
                    2,
                    PreviewOptions {
                        sample_ms: 502,
                        warnings: true,
                        ..Default::default()
                    },
                )
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check_eq!(
            preview.warning_page().checked()?.lines().first().checked()?.as_str(),
            "Warning 4"
        );

        Ok(())
    }

    #[test]
    /// Immediate warning demonstration still honors enabled rules, thresholds and the explicit synthetic load gate.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn warning_demo_preserves_threshold_enablement_and_synthetic_context_gates() -> Result<(), String> {
        let mut config = default_config();
        for widget in &mut config.widgets {
            widget.warning.enabled = widget.channel == WidgetChannel::Oil || widget.channel == WidgetChannel::Lambda;
            if widget.channel == WidgetChannel::Oil {
                widget.warning.trigger = 170.0;
            }
            if widget.channel == WidgetChannel::Lambda {
                widget.warning.min_load_percent = 90.0;
            }
        }
        let validated = validate(config).checked()?;
        let mut preview = Preview::new();
        check_eq!(
            preview
                .render(
                    &validated,
                    1,
                    PreviewOptions {
                        warnings: true,
                        ..Default::default()
                    },
                )
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check_eq!(
            preview.warning_page(),
            None,
            "Oil synthetic 150 is below trigger; Lambda synthetic context load is 80%"
        );

        Ok(())
    }

    #[test]
    /// Disabling/re-enabling warnings, rewinding time or replacing configuration restarts warning pagination.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn warning_toggle_rewind_and_document_replacement_restart_paging() -> Result<(), String> {
        let config = validate(warnings_config()?).checked()?;
        let mut preview = Preview::new();
        for (sample_ms, warnings, expected) in [
            (0, true, Some(1)),
            (2000, true, Some(2)),
            (2001, false, None),
            (2002, true, Some(1)),
            (4002, true, Some(2)),
            (0, true, Some(1)),
        ] {
            check_eq!(
                preview
                    .render(
                        &config,
                        1,
                        PreviewOptions {
                            sample_ms,
                            warnings,
                            ..Default::default()
                        },
                    )
                    .map(<[u8]>::len),
                Ok(320 * 240 * 4)
            );
            check_eq!(preview.warning_page().map(|page| page.number()), expected);
        }
        let mut changed = config.config().clone();
        changed.widgets.first_mut().checked()?.warning.message = "New message".try_into().checked()?;
        let validated_change = validate(changed).checked()?;
        check_eq!(
            preview
                .render(
                    &validated_change,
                    1,
                    PreviewOptions {
                        sample_ms: 2000,
                        warnings: true,
                        ..Default::default()
                    },
                )
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check_eq!(
            preview.warning_page().checked()?.lines().first().checked()?.as_str(),
            "New message"
        );

        Ok(())
    }

    #[test]
    /// Removing all widgets clears stale pixels; mixed wide spans retain exact shared-scene parity.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn clearing_view_removes_old_pixels_and_wide_layout_uses_exact_shared_scene() -> Result<(), String> {
        let mut preview = Preview::new();
        let config = fixture()?;
        check_eq!(
            preview.render(&config, 1, PreviewOptions::default()).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        let mut empty = config.config().clone();
        empty.widgets.clear();
        let validated_empty = validate(empty).checked()?;
        check_eq!(
            preview
                .render(&validated_empty, 1, PreviewOptions::default())
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check!(
            preview
                .rgb565()
                .get(26 * 320 * 2..)
                .checked()?
                .iter()
                .all(|&byte| byte == 0)
        );
        assert_exact_shared_scene(&preview, &validated_empty, 1, PreviewOptions::default())?;
        let mut wide = validated_empty.config().clone();
        wide.widgets
            .push(default_widget(
                Channel::Lambda,
                64,
                1,
                Placement {
                    column: 0,
                    row: 0,
                    span: Span::TwoByTwo,
                },
            ))
            .checked()?;
        wide.widgets
            .push(default_widget(
                Channel::Oil,
                4,
                1,
                Placement {
                    column: 2,
                    row: 0,
                    span: Span::TwoByOne,
                },
            ))
            .checked()?;
        let validated_wide = validate(wide).checked()?;
        check_eq!(
            preview
                .render(&validated_wide, 1, PreviewOptions::default())
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        assert_exact_shared_scene(&preview, &validated_wide, 1, PreviewOptions::default())?;

        Ok(())
    }

    #[test]
    /// Session-level cache exhaustion deduplication survives preview/simulator replacement and visible-history
    /// clearing; a new session reports anew.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn session_reporting_survives_replacement_failed_preview_and_clear() -> Result<(), String> {
        use dashboard_configurator::cache_reporting::report;
        use dashboard_core::cache_diagnostics::{
            CacheExhaustionCause as Cause,
            CacheExhaustionSeen,
            CacheExhaustionStatus as Status,
        };
        let mut seen = CacheExhaustionSeen::new();
        let mut visible = Vec::new();
        let mut console_calls = 0_i32;
        for iteration in 0_i32..3_i32 {
            let config = fixture()?;
            let mut preview = Preview::new();
            check!(preview.render(&config, 255, PreviewOptions::default()).is_err());
            let mut simulator = ControlSimulator::new(config.clone());
            simulator.restart(config);
            for status in [
                preview.cache_exhaustion_status(),
                simulator.cache_exhaustion_status(),
                Status::from_cause(Cause::ConfigIssuer),
                Status::from_cause(Cause::GraphRevision(Channel::Egt)),
            ] {
                report(
                    &mut seen,
                    status,
                    |cause| visible.push(cause),
                    |_| console_calls += 1_i32,
                );
            }
            // Clearing visible diagnostic history cannot reset the mounted Ui mask.
            if iteration == 0_i32 {
                check_eq!(visible, [Cause::ConfigIssuer, Cause::GraphRevision(Channel::Egt)]);
            } else {
                check!(visible.is_empty());
            }
            visible.clear();
        }
        check_eq!(console_calls, 2_i32);
        let mut new_session = CacheExhaustionSeen::new();
        report(
            &mut new_session,
            Status::from_cause(Cause::ConfigIssuer),
            |_| {},
            |_| console_calls += 1_i32,
        );
        check_eq!(console_calls, 3_i32);

        Ok(())
    }

    #[test]
    /// Simulation rendering uses persistent acquisition and real configured dwell, ages missing samples without
    /// catch-up ingestion, and can return to Appearance.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn simulation_preview_borrows_persistent_samples_and_uses_real_dwell() -> Result<(), String> {
        let mut raw = default_config();
        raw.widgets.first_mut().checked()?.warning.enabled = true;
        raw.widgets.first_mut().checked()?.warning.trigger = 1.5;
        raw.widgets.first_mut().checked()?.warning.clear = 1.;
        raw.widgets.first_mut().checked()?.warning.on_ms = 500;
        let mut sim = ControlSimulator::new(validate(raw).checked()?);
        let start = sim.now_ms();
        let mut preview = Preview::new();
        for (elapsed, expected) in [(0, Status::Pending), (250, Status::Pending), (500, Status::Active)] {
            sim.advance_to(start + elapsed, Some([2., 90., 95., 80., 30., 700., 13.8, 1.]));
            check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
            check_eq!(preview.mode(), PreviewMode::Simulation);
            check_eq!(preview.snapshot(), Some(&sim.snapshot()));
            check_eq!(
                preview
                    .snapshot()
                    .checked()?
                    .rule_status_at(RuleIndex::new(0).checked()?, sim.now_ms()),
                expected
            );
        }
        check!(preview.warning_page().is_some());
        check_eq!(preview.snapshot().checked()?.sensors()[0].history().count(), 1);
        sim.advance_to(start + 1_000_000, None);
        check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        check_eq!(preview.snapshot().checked()?.sequence(), 6);
        check_eq!(preview.warning_page(), None);
        check_eq!(
            preview
                .render_appearance(sim.config(), 1, PreviewOptions::default())
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check_eq!(preview.mode(), PreviewMode::Appearance);

        Ok(())
    }

    #[test]
    /// Every tested history duration uses 60 synthetic points plus one dwell observation with distinct graph identity
    /// and preserved sparse gaps.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn appearance_history_stays_fixed_work_for_every_duration_and_has_its_own_origin() -> Result<(), String> {
        use dashboard_core::acquisition::AcquisitionModel;
        for seconds in [10, 30, 60, 120, 300, 600, 900, 137] {
            let mut raw = default_config();
            raw.history_seconds = [seconds; 8];
            let cfg = validate(raw).checked()?;
            let mut live = AcquisitionModel::demo_configured(&cfg);
            check!(live.ingest_batch([1.; 8], 0));
            let live_snapshot = live.snapshot();
            let mut preview = Preview::new();
            check_eq!(
                preview
                    .render_appearance(&cfg, 1, PreviewOptions::default())
                    .map(<[u8]>::len),
                Ok(320 * 240 * 4)
            );
            check_eq!(preview.mode(), PreviewMode::Appearance);
            let generated = preview.snapshot().checked()?;
            check_eq!(generated.sequence(), 122, "fixed 60+1 scalar and cylinder batches");
            for i in 0..8 {
                let history = generated.sensors().get(i).checked()?.history();
                check_eq!(history.duration_seconds(), seconds);
                check!(history.iter().count() <= 60);
                check!(history.iter().any(|(_, value)| value.is_some()));
                check!(
                    generated.sensors().get(i).checked()?.graph_cache_identity()
                        != live_snapshot.sensors().get(i).checked()?.graph_cache_identity()
                );
            }
            if seconds == 10 {
                check!(
                    generated.sensors()[1]
                        .history()
                        .iter()
                        .any(|(_, value)| value.is_none()),
                    "sparse synthetic readings are not backfilled"
                );
            }
        }

        Ok(())
    }

    #[test]
    /// Appearance smoothing survives reconstruction, rejects invalid samples atomically, preserves equal-time output
    /// and resets on time reversal.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn appearance_smoothing_continues_across_synthetic_owners_and_rejection_is_atomic() -> Result<(), String> {
        let mut raw = default_config();
        raw.widgets.first_mut().checked()?.advanced.smoothing_ms = 1000;
        let config = validate(raw).checked()?;
        let mut preview = Preview::new();
        let mut options = PreviewOptions {
            values: Some([0., 90., 80., 80., 30., 600., 12., 1.]),
            ..Default::default()
        };
        check_eq!(
            preview.render_appearance(&config, 1, options).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        options.sample_ms = 100;
        options.values.as_mut().checked()?[0] = 1.;
        check_eq!(
            preview.render_appearance(&config, 1, options).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        let smooth = preview.rgb565().to_vec();
        let mut fresh = Preview::new();
        check_eq!(
            fresh.render_appearance(&config, 1, options).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check!(smooth != fresh.rgb565(), "appearance reconstruction reset the filter");
        let rgba = preview.rgba().to_vec();
        let before_revision = preview.snapshot().checked()?.publication_identity();
        let mut bad = options;
        bad.sample_ms = 200;
        bad.values.as_mut().checked()?[0] = f32::NAN;
        check!(preview.render_appearance(&config, 1, bad).is_err());
        check!(preview.rgb565() == smooth);
        check!(preview.rgba() == rgba);
        check_eq!(preview.snapshot().checked()?.publication_identity(), before_revision);
        // Duplicate-time successful rendering is still the same prepared value.
        check_eq!(
            preview.render_appearance(&config, 1, options).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check!(preview.rgb565() == smooth);
        // Backward visual time starts a new trajectory at the fresh input.
        options.sample_ms = 50;
        check_eq!(
            preview.render_appearance(&config, 1, options).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check_eq!(
            fresh.render_appearance(&config, 1, options).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check!(preview.rgb565() == fresh.rgb565());

        Ok(())
    }

    #[test]
    /// Simulator restart, render-mode changes and immutable configuration replacement cannot inherit an old smoothing
    /// trajectory.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn simulation_owner_replacement_and_mode_config_view_reset_never_adopt_old_filters() -> Result<(), String> {
        use dashboard_configurator::simulator::{ControlSimulator, SAMPLE_START_MS};
        let mut raw = default_config();
        raw.widgets.first_mut().checked()?.advanced.smoothing_ms = 1000;
        let cfg = validate(raw.clone()).checked()?;
        let mut sim = ControlSimulator::new(cfg.clone());
        let mut preview = Preview::new();
        sim.advance_to(SAMPLE_START_MS + 1, Some([0., 90., 80., 80., 30., 600., 12., 1.]));
        check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        sim.advance_to(SAMPLE_START_MS + 101, Some([1., 90., 80., 80., 30., 600., 12., 1.]));
        check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        let filtered = preview.rgb565().to_vec();
        let mut fresh = Preview::new();
        check_eq!(fresh.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        check!(filtered != fresh.rgb565());
        sim.restart(cfg.clone());
        sim.advance_to(SAMPLE_START_MS + 101, Some([1., 90., 80., 80., 30., 600., 12., 1.]));
        check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        check_eq!(fresh.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        check!(preview.rgb565() == fresh.rgb565());
        // Switching through appearance cannot lend its trajectory back to Simulation.
        check_eq!(
            preview
                .render_appearance(
                    &cfg,
                    1,
                    PreviewOptions {
                        values: Some([0., 90., 80., 80., 30., 600., 12., 1.]),
                        ..Default::default()
                    },
                )
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        check!(preview.rgb565() == fresh.rgb565());
        // Changing immutable config at the same time also starts at raw current.
        raw.widgets.first_mut().checked()?.advanced.readout = Readout::Kpa;
        let changed = validate(raw).checked()?;
        let options = PreviewOptions {
            sample_ms: 100,
            values: Some([1., 90., 80., 80., 30., 600., 12., 1.]),
            ..Default::default()
        };
        check_eq!(
            preview.render_appearance(&changed, 1, options).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        fresh = Preview::new();
        check_eq!(
            fresh.render_appearance(&changed, 1, options).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check!(preview.rgb565() == fresh.rgb565());

        Ok(())
    }

    #[test]
    /// Leaving and returning to Dashboard resets hidden widget smoothing even when no intermediate page was rendered.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn hidden_control_page_round_trip_without_intermediate_render_snaps_same_view() -> Result<(), String> {
        use dashboard_configurator::simulator::{ControlSimulator, SAMPLE_START_MS};
        use dashboard_core::pages::Page;
        let mut raw = default_config();
        raw.widgets.first_mut().checked()?.advanced.smoothing_ms = 5000;
        let mut sim = ControlSimulator::new(validate(raw).checked()?);
        let mut preview = Preview::new();
        sim.advance_to(SAMPLE_START_MS + 1, Some([0., 90., 80., 80., 30., 600., 12., 1.]));
        check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        sim.advance_to(SAMPLE_START_MS + 101, Some([1., 90., 80., 80., 30., 600., 12., 1.]));
        check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        sim.tap(ButtonId::YGp15);
        check_eq!(sim.session().page(), Page::Debug);
        sim.tap(ButtonId::YGp15);
        check_eq!(sim.session().page(), Page::Logs);
        sim.tap(ButtonId::YGp15);
        check_eq!(sim.session().page(), Page::Dashboard);
        check_eq!(sim.session().view_id(), 1);
        check!(sim.now_ms() - SAMPLE_START_MS < 5000);
        sim.advance_to(sim.now_ms() + 1, Some([1., 90., 80., 80., 30., 600., 12., 1.]));
        check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        let mut fresh = Preview::new();
        check_eq!(fresh.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        check!(
            preview.rgb565() == fresh.rgb565(),
            "hidden cells resumed their old trajectory"
        );

        Ok(())
    }

    #[test]
    /// Leaving and returning to a view resets its smoothing even when intermediate view pixels were never rendered.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn hidden_view_round_trip_without_intermediate_render_snaps_original_widgets() -> Result<(), String> {
        use dashboard_configurator::simulator::{ControlSimulator, SAMPLE_START_MS};
        let mut raw = default_config();
        raw.widgets.first_mut().checked()?.advanced.smoothing_ms = 5000;
        raw.views
            .push(View {
                orientation: None,
                id: 2,
                name: "Other".try_into().checked()?,
            })
            .checked()?;
        let mut widget = raw.widgets.first().checked()?.clone();
        widget.id = 100;
        widget.view = 2;
        raw.widgets.push(widget).checked()?;
        let mut sim = ControlSimulator::new(validate(raw).checked()?);
        let mut preview = Preview::new();
        sim.advance_to(SAMPLE_START_MS + 1, Some([0., 90., 80., 80., 30., 600., 12., 1.]));
        check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        sim.advance_to(SAMPLE_START_MS + 101, Some([1., 90., 80., 80., 30., 600., 12., 1.]));
        check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        sim.rotate(1);
        check_eq!(sim.session().view_id(), 2);
        sim.rotate(-1);
        check_eq!(sim.session().view_id(), 1);
        sim.advance_to(sim.now_ms() + 1, Some([1., 90., 80., 80., 30., 600., 12., 1.]));
        check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        let mut fresh = Preview::new();
        check_eq!(fresh.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        check!(
            preview.rgb565() == fresh.rgb565(),
            "hidden widgets resumed an old trajectory"
        );

        Ok(())
    }

    #[test]
    /// Two view changes in one encoder batch reset smoothing while preserving sensor values, extrema, history and graph
    /// identity.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn same_batch_view_round_trip_snaps_existing_trajectory_without_changing_acquisition() -> Result<(), String> {
        use dashboard_configurator::simulator::{ControlSimulator, SAMPLE_START_MS};
        let mut raw = default_config();
        raw.widgets.first_mut().checked()?.advanced.smoothing_ms = 5000;
        raw.controls.screens[0].encoder_click = ControlAction::NextView;
        raw.views
            .push(View {
                orientation: None,
                id: 2,
                name: "Other".try_into().checked()?,
            })
            .checked()?;
        let mut widget = raw.widgets.first().checked()?.clone();
        widget.id = 100;
        widget.view = 2;
        raw.widgets.push(widget).checked()?;
        let mut sim = ControlSimulator::new(validate(raw).checked()?);
        let mut preview = Preview::new();
        sim.advance_to(SAMPLE_START_MS + 1, Some([0., 90., 80., 80., 30., 600., 12., 1.]));
        check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        sim.advance_to(SAMPLE_START_MS + 101, Some([1., 90., 80., 80., 30., 600., 12., 1.]));
        check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        let mut fresh = Preview::new();
        check_eq!(fresh.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        check!(
            preview.rgb565() != fresh.rgb565(),
            "must establish a filtered trajectory"
        );
        let before = sim.snapshot();
        let ignored = sim.ignored();
        sim.encoder(0, 2);
        check_eq!(sim.session().view_id(), 1);
        check_eq!(sim.ignored(), ignored, "both NextView actions must be accepted");
        let after = sim.snapshot();
        check_eq!(before.sequence(), after.sequence());
        check_eq!(before.reset_generation(), after.reset_generation());
        for (old_sensor, new_sensor) in before.sensors().iter().zip(after.sensors().iter()) {
            check_eq!(
                old_sensor.value().map(f32::to_bits),
                new_sensor.value().map(f32::to_bits)
            );
            check_eq!(
                old_sensor.minimum().map(f32::to_bits),
                new_sensor.minimum().map(f32::to_bits)
            );
            check_eq!(
                old_sensor.maximum().map(f32::to_bits),
                new_sensor.maximum().map(f32::to_bits)
            );
            check_eq!(
                old_sensor.get_average().map(f32::to_bits),
                new_sensor.get_average().map(f32::to_bits)
            );
            check_eq!(old_sensor.graph_cache_identity(), new_sensor.graph_cache_identity());
            check_eq!(
                old_sensor.history().iter().collect::<Vec<_>>(),
                new_sensor.history().iter().collect::<Vec<_>>()
            );
        }
        check!(sim.now_ms() - SAMPLE_START_MS < 5000);
        check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        check_eq!(fresh.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        check!(
            preview.rgb565() == fresh.rgb565(),
            "same-batch view round trip retained smoothing"
        );

        Ok(())
    }

    #[test]
    /// Appearance and Simulation warning phases agree with the shared blink function at exact boundaries.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn shared_blink_boundaries_match_appearance_simulation_and_palette() -> Result<(), String> {
        let mut raw = warnings_config()?;
        for w in &mut raw.widgets {
            w.warning.on_ms = 1;
        }
        let config = validate(raw).checked()?;
        let mut preview = Preview::new();
        let mut sim = ControlSimulator::new(config.clone());
        let start = sim.now_ms();
        sim.advance_to(start, Some(WARNING_VALUES));
        for elapsed in [1, 199, 200, 201, 399, 400, 401, 599, 600] {
            let expected = blink_on(elapsed);
            sim.advance_to(start + elapsed, Some(WARNING_VALUES));
            check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
            check_eq!(preview.warning_page().checked()?.blink(), expected);
            check_eq!(
                preview
                    .render_appearance(
                        &config,
                        1,
                        PreviewOptions {
                            sample_ms: elapsed,
                            warnings: true,
                            ..Default::default()
                        },
                    )
                    .map(<[u8]>::len),
                Ok(320 * 240 * 4)
            );
            check_eq!(preview.warning_page().checked()?.blink(), expected);
            assert_exact_shared_scene(
                &preview,
                &config,
                1,
                PreviewOptions {
                    sample_ms: elapsed,
                    warnings: true,
                    ..Default::default()
                },
            )?;
        }
        check_eq!(
            preview
                .render_appearance(
                    &config,
                    1,
                    PreviewOptions {
                        warnings: false,
                        sample_ms: 400,
                        ..Default::default()
                    },
                )
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check!(preview.warning_page().is_none());

        Ok(())
    }

    #[test]
    /// Diagnostic warning palette selects the shared elapsed-time phase across boundaries and long skipped intervals.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn diagnostic_palette_uses_shared_phase_at_boundaries_and_long_skip() -> Result<(), String> {
        use dashboard_configurator::diagnostic::Draft;
        use dashboard_configurator::editor::EditorError;
        let config = validate(default_config()).checked()?;
        let mut raw = config.config().clone();
        raw.warning_colors.foreground = Color(0x07E0);
        raw.warning_colors.background = Color(0x001F);
        let colors = raw.warning_colors;
        let draft = Draft {
            config: raw,
            raw: Vec::new(),
            error: EditorError::InvalidDraft,
        };
        let mut preview = Preview::new();
        for elapsed in [199, 200, 399, 400, 120_599, 120_600] {
            check_eq!(
                preview
                    .render_diagnostic(
                        &config,
                        &draft,
                        1,
                        PreviewOptions {
                            sample_ms: elapsed,
                            ..Default::default()
                        },
                    )
                    .map(<[u8]>::len),
                Ok(320 * 240 * 4)
            );
            let color = if blink_on(elapsed) {
                colors.background
            } else {
                colors.foreground
            };
            let at = (60 * 320 + 60) * 2;
            check_eq!(preview.rgb565().get(at..at + 2).checked()?, &color.0.to_be_bytes());
        }

        Ok(())
    }

    #[test]
    /// At feedback expiry the next simulation preparation immediately selects an eligible warning page.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn simulation_feedback_expiry_selects_warning_in_the_same_preparation() -> Result<(), String> {
        let mut raw = warnings_config()?;
        for w in &mut raw.widgets {
            w.warning.on_ms = 1;
        }
        let mut sim = ControlSimulator::new(validate(raw).checked()?);
        let start = sim.now_ms();
        sim.advance_to(start, Some(WARNING_VALUES));
        sim.advance_to(start + 1, Some(WARNING_VALUES));
        sim.tap(ButtonId::AGp12);
        let expires = sim.session().popup().checked()?.start_time() + 3000;
        sim.advance_to(expires, Some(WARNING_VALUES));
        sim.advance_to(expires + 1, Some(WARNING_VALUES));
        // A second action creates feedback with all alarms freshly active.
        sim.tap(ButtonId::AGp12);
        let next_expiry = sim.session().popup().checked()?.start_time() + 3000;
        for now in (sim.now_ms() + 100..next_expiry).step_by(100) {
            sim.advance_to(now, Some(WARNING_VALUES));
        }
        sim.advance_to(next_expiry, Some(WARNING_VALUES));
        check!(sim.session().popup().is_none());
        let mut preview = Preview::new();
        check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        check!(preview.warning_page().is_some());

        Ok(())
    }

    /// Compare `scratch` pixels and time with a fresh `candidate` scene from `sim` at step `transition`.
    ///
    /// # Errors
    /// Returns different scene bytes or presentation time.
    fn check_candidate_scene(
        sim: &ControlSimulator,
        candidate: &ValidatedConfig,
        scratch: &Preview,
        transition: i32,
    ) -> Result<(), String> {
        use dashboard_core::presentation::PresentationState;
        let session = sim.display_session();
        let snapshot = sim.snapshot();
        let now = sim.display_now_ms();
        let mut presentation = PresentationState::new();
        let readings = presentation.prepare(candidate, &snapshot, session.view_id(), now, session.boost_psi());
        let scene = DashboardScene {
            readings: Some(&readings),
            layout: Layout::new(candidate, session.view_id(), false),
            measurements: &snapshot,
            status: VehicleStatus::Demo,
            now_ms: now,
            blink_on: blink_on(now),
            boost_psi: session.boost_psi(),
            fps_mode: session.fps(),
            fps_instant: f32::NAN,
            fps_average: f32::NAN,
            backgrounds: [BLACK; 8],
            overlay: Overlay::configured_for_page(session.page(), session.overlay(candidate), None),
        };
        let mut wanted = Box::new(FrameBuffer::new());
        scene.draw_full(&mut St7789Renderer::new(&mut wanted));
        check!(
            scratch.rgb565() == &wanted[..],
            "shared candidate scene at transition {transition}"
        );
        check_eq!(scratch.rendered_at_ms(), Some(now));
        Ok(())
    }
}
