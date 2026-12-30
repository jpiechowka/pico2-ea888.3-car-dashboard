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
//! Synthetic input, acquisition ownership and completed-presentation state regressions.
//! These host fixtures do not establish GPIO, DMA, radio or physical display behavior.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Synthetic input, acquisition ownership and completed-presentation state regressions.
    use dashboard_configurator::config::*;
    use dashboard_configurator::editor::Editor;
    use dashboard_configurator::simulator::ControlSimulator;
    use dashboard_core::backlight::Brightness;
    use dashboard_core::demo::ignition_values;
    use dashboard_core::popup::Popup;
    use dashboard_core::samples::{DataMode, SensorId};
    use dashboard_core::warning_state::WarningFeedback;

    use super::fixture_checks::{Checked as _, check, check_eq};

    #[test]
    /// Candidate controls follow candidate view membership/order and proof identity while accepted session and
    /// acquisition remain unchanged.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn unapplied_json_controls_use_candidate_view_membership_and_order() -> Result<(), String> {
        let accepted = validate(default_config()).checked()?;
        let mut sim = ControlSimulator::new(accepted.clone());
        let source = sim.source_key();
        let snapshot = sim.snapshot();
        let accepted_view = sim.session().view_id();
        let mut raw = accepted.config().clone();
        raw.views.clear();
        for id in [9, 4, 7] {
            raw.views
                .push(View {
                    orientation: None,
                    id,
                    name: format!("VIEW {id}").as_str().try_into().checked()?,
                })
                .checked()?;
        }
        raw.boot_view = 4;
        for w in &mut raw.widgets {
            w.view = 4;
        }
        let mut editor = Editor::try_default().checked()?;
        let handle = editor.open_json().checked()?;
        let token = editor
            .set_json_text(handle, serde_json::to_string(&raw).checked()?)
            .checked()?;
        editor.finish_json_parse(token).checked()?;
        let candidate = editor.json_draft().checked()?.preview_proof().checked()?;
        sim.inspect_candidate(candidate.clone());
        check_eq!(
            sim.display_session().view_id(),
            4,
            "candidate boot view replaces removed accepted view"
        );
        for wanted in [7, 9, 4] {
            sim.rotate(1);
            check_eq!(sim.display_session().view_id(), wanted, "candidate declared view order");
        }
        check_eq!(sim.source_key(), source);
        check_eq!(sim.snapshot(), snapshot);
        check_eq!(sim.session().view_id(), accepted_view);
        sim.inspect_candidate(candidate.clone());
        check_eq!(
            sim.display_session().view_id(),
            4,
            "same current proof preserves inspection"
        );
        sim.rotate(1);
        sim.inspect_candidate(candidate);
        check_eq!(sim.display_session().view_id(), 7);
        raw.views.swap(0, 2);
        raw.boot_view = 9;
        let next_token = editor
            .set_json_text(handle, serde_json::to_string(&raw).checked()?)
            .checked()?;
        editor.finish_json_parse(next_token).checked()?;
        let revised = editor.json_draft().checked()?.preview_proof().checked()?;
        sim.inspect_candidate(revised);
        check_eq!(
            sim.display_session().view_id(),
            9,
            "changed owned candidate with unchanged controls installs current proof"
        );
        sim.rotate(1);
        check_eq!(sim.display_session().view_id(), 7);
        sim.inspect_invalid(raw.controls);
        check!(sim.inspection_candidate().is_none());
        check_eq!(
            sim.display_session().view_id(),
            accepted_view,
            "invalid/unparsed fallback retires former candidate even with identical bindings"
        );
        check_eq!(sim.snapshot(), snapshot);
        Ok(())
    }

    #[test]
    /// Scenario injection uses shared sample admission, leaves unrelated channels missing, and distinguishes UI
    /// test-range limits from diagnostic admission.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn scenarios_use_real_gate_without_refreshing_unselected_channels() -> Result<(), String> {
        use dashboard_configurator::simulator::{InputOutcome, Scenario, SimulationInput};
        use dashboard_core::samples::{SampleError, SensorId};
        let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
        for scenario in Scenario::ALL {
            sim.set_scenario(scenario).checked()?;
            let start = sim.now_ms();
            sim.scenario_step(start + 50).checked()?;
            check_eq!(sim.projection().scenario, scenario);
            check_eq!(sim.snapshot().mode(), DataMode::Demo);
        }
        sim.set_scenario(Scenario::Missing).checked()?;
        let start = sim.now_ms();
        check_eq!(
            sim.inject(SimulationInput::Channel {
                channel: Channel::Water,
                value: 95.,
                at_ms: start + 1
            }),
            InputOutcome::Accepted
        );
        check_eq!(sim.snapshot().sensor(SensorId::Oil).value(), None);
        let good = sim.snapshot().sensor(SensorId::Water).value();
        check_eq!(
            sim.inject(SimulationInput::Channel {
                channel: Channel::Water,
                value: f32::NAN,
                at_ms: start + 2
            }),
            InputOutcome::Rejected(SampleError::InvalidValue)
        );
        check_eq!(sim.snapshot().sensor(SensorId::Water).value(), good);
        check_eq!(
            sim.inject(SimulationInput::Channel {
                channel: Channel::Water,
                value: 99.,
                at_ms: start
            }),
            InputOutcome::Rejected(SampleError::OutOfOrder)
        );
        check_eq!(
            sim.inject(SimulationInput::Channel {
                channel: Channel::Boost,
                value: 11.,
                at_ms: start + 3
            }),
            InputOutcome::Accepted
        );
        check_eq!(sim.custom_input(Channel::Boost, "11"), InputOutcome::TestingRange);
        check_eq!(sim.diagnostic_input(Channel::Boost, "11"), InputOutcome::Accepted);
        check_eq!(
            sim.diagnostic_input(Channel::Boost, "Infinity"),
            InputOutcome::Rejected(SampleError::InvalidValue)
        );
        check_eq!(sim.custom_input(Channel::Boost, "NaN"), InputOutcome::NotFinite);

        Ok(())
    }

    #[test]
    /// Cancelling held inputs produces no release action; inspection-only acknowledgment/reset cannot dispatch to
    /// accepted acquisition.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn held_input_cancel_never_synthesizes_tap_hold_or_accepted_candidate_ack() -> Result<(), String> {
        use dashboard_core::input_model::EncoderBatch;
        let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
        let start = sim.now_ms();
        sim.physical_at([true, false, false, false], EncoderBatch::default(), start + 1);
        sim.physical_at([true, false, false, false], EncoderBatch::default(), start + 51);
        sim.cancel_inputs();
        sim.physical_at([false; 4], EncoderBatch::default(), start + 5000);
        check!(!sim.session().boost_psi());
        let mut map = ControlMap::default();
        map.screens[0].buttons[0].tap = ControlAction::AcknowledgeWarnings;
        map.screens[0].buttons[1].tap = ControlAction::ResetStatistics;
        sim.inspect_invalid(map);
        sim.tap(ButtonId::AGp12);
        sim.tap(ButtonId::BGp13);
        check_eq!(sim.inspection_outcome(), Some("Inspection only; reset not dispatched"));
        check!(!sim.reset_pending());
        check!(sim.pending_warning_command().is_none());

        Ok(())
    }

    #[test]
    /// Reset acknowledgment requires the pending token and applies its statistics reset only once.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn reset_ack_requires_exact_latest_token_and_only_resets_once() -> Result<(), String> {
        let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
        sim.tap(ButtonId::BGp13);
        let token = sim.pending_reset_token().checked()?;
        check!(!sim.acknowledge_reset_token(token + 1));
        check!(sim.reset_pending());
        check!(sim.acknowledge_reset_token(token));
        check!(!sim.acknowledge_reset_token(token));
        check_eq!(sim.snapshot().reset_generation(), token);

        Ok(())
    }

    #[test]
    /// Restart preserves reset-token monotonicity so an old acknowledgment cannot reset the new acquisition owner.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn source_restart_does_not_recycle_old_reset_acknowledgment_tokens() -> Result<(), String> {
        let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
        sim.tap(ButtonId::BGp13);
        let old = sim.pending_reset_token().checked()?;
        sim.restart(sim.config().clone());
        sim.tap(ButtonId::BGp13);
        let current = sim.pending_reset_token().checked()?;
        check!(current > old);
        check!(!sim.acknowledge_reset_token(old));
        check_eq!(sim.snapshot().reset_generation(), 0);
        check!(sim.acknowledge_reset_token(current));
        check_eq!(sim.snapshot().reset_generation(), current);

        Ok(())
    }

    #[test]
    /// Strict browser completion mode requires feedback and clear frame completions before Off, including before any
    /// earlier submission and after restart.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn strict_browser_transport_requires_pixels_even_before_first_submission_and_after_restart() -> Result<(), String> {
        use dashboard_configurator::preview::Preview;
        use dashboard_core::display::pipeline::{BufferId, FrameToken};
        let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
        sim.require_frame_completion();
        for restart in [false, true] {
            if restart {
                sim.restart(sim.config().clone());
            }
            sim.hold(ButtonId::XGp14);
            sim.hold(ButtonId::XGp14);
            sim.advance(2500);
            check!(sim.session().backlight().compare() > 0);
            let mut preview = Preview::new();
            let feedback = FrameToken {
                buffer: BufferId::First,
                sequence: 1,
            };
            check_eq!(
                preview.render_simulation_submitted(&mut sim, feedback).map(<[u8]>::len),
                Ok(320 * 240 * 4)
            );
            check!(sim.complete_frame(feedback));
            sim.advance(2500);
            check!(sim.session().backlight().compare() > 0);
            let clear = FrameToken {
                buffer: BufferId::First,
                sequence: 2,
            };
            check_eq!(
                preview.render_simulation_submitted(&mut sim, clear).map(<[u8]>::len),
                Ok(320 * 240 * 4)
            );
            check!(sim.complete_frame(clear));
            check_eq!(sim.session().backlight().compare(), 0);
            check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
            check!(preview.rgb565().iter().all(|byte| *byte == 0));
        }

        Ok(())
    }

    #[test]
    /// Synthetic warning fixtures cross configured thresholds only after real dwell and leave context-dependent rules
    /// unavailable when unsupported.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn warning_scenario_crosses_configured_threshold_with_real_dwell_and_context_limits() -> Result<(), String> {
        use dashboard_configurator::simulator::{Scenario, WarningFixture};
        use dashboard_core::alarms::{RuleIndex, Status};
        let mut raw = default_config();
        raw.widgets.truncate(1);
        raw.widgets.first_mut().checked()?.warning.enabled = true;
        raw.widgets.first_mut().checked()?.warning.trigger = 4.;
        raw.widgets.first_mut().checked()?.warning.clear = 3.;
        raw.widgets.first_mut().checked()?.warning.on_ms = 500;
        let mut sim = ControlSimulator::new(validate(raw).checked()?);
        sim.set_scenario(Scenario::Warnings).checked()?;
        let start = sim.now_ms();
        for elapsed in [0, 250] {
            sim.scenario_step(start + elapsed).checked()?;
        }
        check_eq!(
            sim.snapshot()
                .rule_status_at(RuleIndex::new(0).checked()?, sim.now_ms()),
            Status::Pending
        );
        sim.scenario_step(start + 500).checked()?;
        check_eq!(
            sim.snapshot()
                .rule_status_at(RuleIndex::new(0).checked()?, sim.now_ms()),
            Status::Active
        );
        check_eq!(sim.snapshot().sensor(SensorId::Boost).maximum(), Some(10.));
        let mut next_config = default_config();
        next_config.widgets.clear();
        let mut widget = default_widget(
            Channel::Battery,
            1,
            1,
            Placement {
                column: 0,
                row: 0,
                span: Span::OneByOne,
            },
        );
        widget.warning.enabled = true;
        next_config.widgets.push(widget).checked()?;
        let mut contextual = ControlSimulator::new(validate(next_config).checked()?);
        contextual.set_scenario(Scenario::Warnings).checked()?;
        check!(matches!(contextual.warning_fixture(0), WarningFixture::Unavailable(_)));
        for delta in [0, 250, 500, 750] {
            contextual.scenario_step(start + delta).checked()?;
        }
        check_eq!(
            contextual
                .snapshot()
                .rule_status_at(RuleIndex::new(0).checked()?, contextual.now_ms()),
            Status::Unavailable
        );

        Ok(())
    }

    #[test]
    /// Missing/stale/fault scenarios preserve factual gaps; rejected payloads retain previous extrema while recording
    /// invalid quality.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn missing_stale_fault_and_rejected_samples_keep_factual_gaps_and_raw_extrema() -> Result<(), String> {
        use dashboard_configurator::simulator::{InputOutcome, Scenario, SimulationInput};
        use dashboard_core::samples::{Quality, SampleError, SensorId};
        let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
        sim.set_scenario(Scenario::Missing).checked()?;
        let start = sim.now_ms();
        sim.scenario_step(start + 10000).checked()?;
        check_eq!(sim.snapshot().sensor(SensorId::Water).history().count(), 0);
        sim.set_scenario(Scenario::Stale).checked()?;
        sim.scenario_step(start + 1).checked()?;
        let good = sim.snapshot().sensor(SensorId::Water).value();
        sim.scenario_step(start + 10000).checked()?;
        check_eq!(sim.snapshot().value_at(SensorId::Water, sim.now_ms()), None);
        check_eq!(sim.snapshot().sensor(SensorId::Water).value(), good);
        check!(sim.snapshot().sensor(SensorId::Water).history().count() < 60);
        sim.set_scenario(Scenario::SourceFault).checked()?;
        sim.scenario_step(start + 1).checked()?;
        sim.scenario_step(start + 51).checked()?;
        check_eq!(
            sim.snapshot().quality(SensorId::Water, sim.now_ms()),
            Quality::TransportError
        );
        for (offset, value) in [(52, f32::NEG_INFINITY), (53, 1_000_001.)] {
            let before = sim.snapshot().sensor(SensorId::Water).maximum();
            check_eq!(
                sim.inject(SimulationInput::Channel {
                    channel: Channel::Water,
                    value,
                    at_ms: start + offset
                }),
                InputOutcome::Rejected(SampleError::InvalidValue)
            );
            check_eq!(sim.snapshot().sensor(SensorId::Water).maximum(), before);
            check_eq!(
                sim.snapshot().quality(SensorId::Water, sim.now_ms()),
                Quality::InvalidPayload
            );
        }

        Ok(())
    }

    #[test]
    /// Sampled physical inputs honor the exact two-second Y recovery boundary and cancellation prevents simultaneous
    /// held inputs from firing later.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn physical_simultaneous_cancel_and_y_recovery_use_actual_elapsed_boundary() -> Result<(), String> {
        use dashboard_core::input_model::EncoderBatch;
        let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
        sim.tap(ButtonId::YGp15);
        let start = sim.now_ms();
        let y = [false, false, false, true];
        sim.physical_at(y, EncoderBatch::default(), start + 1);
        sim.physical_at(y, EncoderBatch::default(), start + 51);
        sim.physical_at(y, EncoderBatch::default(), start + 2000);
        check_eq!(sim.session().page(), ControlPage::Debug);
        sim.physical_at(y, EncoderBatch::default(), start + 2001);
        check_eq!(sim.session().page(), ControlPage::Dashboard);
        sim.cancel_inputs();
        let simultaneous_start = sim.now_ms();
        let simultaneous = [true, true, false, false];
        sim.physical_at(simultaneous, EncoderBatch::default(), simultaneous_start + 1);
        sim.physical_at(simultaneous, EncoderBatch::default(), simultaneous_start + 51);
        sim.cancel_inputs();
        sim.physical_at([false; 4], EncoderBatch::default(), simultaneous_start + 5000);
        check!(!sim.reset_pending());
        check!(!sim.session().boost_psi());

        Ok(())
    }

    #[test]
    /// Inspection navigation leaves accepted page, acquisition snapshot and reset ownership unchanged when bindings
    /// resume.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn candidate_navigation_does_not_mutate_accepted_session_or_statistics() -> Result<(), String> {
        let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
        let start = sim.now_ms();
        sim.advance_to(start, Some([1., 90., 95., 80., 30., 700., 13.8, 1.]));
        let before = sim.snapshot();
        let mut map = ControlMap::default();
        map.screens[0].buttons[0].tap = ControlAction::Logs;
        sim.inspect_invalid(map);
        sim.tap(ButtonId::AGp12);
        check_eq!(sim.session().page(), ControlPage::Dashboard);
        check_eq!(sim.snapshot(), before);
        check!(!sim.reset_pending());
        sim.resume_accepted_bindings();
        check_eq!(sim.session().page(), ControlPage::Dashboard);
        check_eq!(sim.snapshot(), before);

        Ok(())
    }

    #[test]
    /// Debug and Logs submit distinct shared rasters, accept completion once and do not publish Dashboard warning
    /// rules.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn diagnostic_pages_submit_their_shared_pixels_and_complete_once() -> Result<(), String> {
        use dashboard_configurator::preview::Preview;
        use dashboard_core::display::pipeline::{BufferId, FrameToken};
        let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
        let mut preview = Preview::new();
        sim.tap(ButtonId::YGp15);
        check_eq!(sim.session().page(), ControlPage::Debug);
        let debug = FrameToken {
            buffer: BufferId::First,
            sequence: 1,
        };
        check_eq!(
            preview.render_simulation_submitted(&mut sim, debug).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        let debug_pixels = preview.rgb565().to_vec();
        check!(sim.complete_frame(debug));
        check!(!sim.complete_frame(debug));
        sim.tap(ButtonId::YGp15);
        check_eq!(sim.session().page(), ControlPage::Logs);
        let logs = FrameToken {
            buffer: BufferId::First,
            sequence: 2,
        };
        check_eq!(
            preview.render_simulation_submitted(&mut sim, logs).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check!(preview.rgb565() != debug_pixels);
        check!(sim.complete_frame(logs));
        check_eq!(sim.completed_warning().rules, 0);

        Ok(())
    }

    #[test]
    /// Gesture navigation retains unit choice, protected recovery restores Full, reset feedback waits for
    /// acknowledgment and restart clears session choices.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn gestures_navigate_preserve_choices_and_recover_from_off() -> Result<(), String> {
        let config = validate(default_config()).checked()?;
        let mut sim = ControlSimulator::new(config.clone());
        sim.tap(ButtonId::AGp12);
        check!(sim.session().boost_psi());
        sim.tap(ButtonId::YGp15);
        check_eq!(sim.session().page(), ControlPage::Debug);
        sim.hold(ButtonId::XGp14);
        sim.advance(2500);
        check_eq!(sim.session().backlight().compare(), 0);
        sim.recover();
        check_eq!(sim.session().page(), ControlPage::Dashboard);
        check!(sim.session().boost_psi());
        check_eq!(sim.session().backlight().brightness(), Brightness::Full);
        check!(sim.session().backlight().compare() > 0);
        sim.tap(ButtonId::BGp13);
        check!(sim.reset_pending());
        check!(!matches!(sim.session().popup(), Some(Popup::Reset(_))));
        sim.acknowledge_reset();
        check!(matches!(sim.session().popup(), Some(Popup::Reset(_))));
        sim.restart(config);
        check!(!sim.session().boost_psi());

        Ok(())
    }

    #[test]
    /// Invalid-map inspection uses accepted layout for navigation and log scrolling while preserving protected
    /// recovery.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn invalid_maps_use_accepted_layout_and_cannot_disable_recovery() -> Result<(), String> {
        let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
        let mut map = ControlMap::default();
        map.screens[0].buttons[0].tap = ControlAction::Logs;
        map.screens[2].buttons[3].hold = ControlAction::ToggleBoostUnits;
        sim.inspect_invalid(map);
        check!(sim.invalid());
        sim.tap(ButtonId::AGp12);
        check_eq!(sim.display_session().page(), ControlPage::Logs);
        sim.rotate(-1);
        check!(sim.display_session().log_anchor().is_some());
        sim.recover();
        check_eq!(sim.session().page(), ControlPage::Dashboard);

        Ok(())
    }

    #[test]
    /// Incompatible inspection actions increment the ignored count without replacing accepted layout or disabling
    /// recovery.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn incompatible_candidate_actions_are_counted_and_layout_is_accepted() -> Result<(), String> {
        let accepted = validate(default_config()).checked()?;
        let mut sim = ControlSimulator::new(accepted.clone());
        let mut map = accepted.config().controls;
        map.screens[0].buttons[0].tap = ControlAction::ScrollOlder;
        sim.inspect_invalid(map);
        sim.tap(ButtonId::AGp12);
        check_eq!(sim.ignored(), 1);
        check_eq!(sim.session().page(), ControlPage::Dashboard);
        check_eq!(sim.config(), &accepted);
        sim.recover();
        check_eq!(sim.session().backlight().brightness(), Brightness::Full);

        Ok(())
    }

    #[test]
    /// Every control action is exercised through a permitted page gesture, including unavailable unseen-warning
    /// acknowledgment and reset acknowledgment.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn every_catalogue_action_runs_through_gestures_and_shared_session() -> Result<(), String> {
        use dashboard_configurator::editor::{Edit, Editor};
        use dashboard_core::backlight::Brightness;
        use dashboard_core::render::FpsMode;
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.apply(Edit::AddView { name: "Second".into() }),
            Ok(editor.revision())
        );
        for action in ControlAction::ALL {
            let page = if action.allowed_on(ControlPage::Dashboard) {
                ControlPage::Dashboard
            } else if action.allowed_on(ControlPage::Debug) {
                ControlPage::Debug
            } else {
                ControlPage::Logs
            };
            let mut raw = editor.preview().config().clone();
            raw.controls.screens.get_mut(page.index()).checked()?.buttons[0].tap = action;
            let mut sim = ControlSimulator::new(validate(raw).checked()?);
            if page != ControlPage::Dashboard {
                sim.tap(ButtonId::YGp15);
            }
            if page == ControlPage::Logs {
                sim.tap(ButtonId::YGp15);
            }
            if action == ControlAction::BrightnessUp {
                sim.rotate(-2);
            }
            if matches!(action, ControlAction::ScrollNewer | ControlAction::LogsLive) {
                sim.rotate(-2);
            }
            let brightness = sim.session().backlight().compare();
            let old_anchor = sim.session().log_anchor();
            let old_view = sim.session().view_id();
            sim.tap(ButtonId::AGp12);
            if let Some(destination) = action.destination(page) {
                check_eq!(sim.session().page(), destination, "{action:?}");
            } else {
                match action {
                    ControlAction::None => check_eq!(sim.session().page(), page),
                    // Summary mode cannot acknowledge an unseen warning.
                    ControlAction::AcknowledgeWarnings => {
                        check!(!sim.reset_pending());
                        check!(matches!(
                            sim.session().popup(),
                            Some(Popup::Warnings(_, WarningFeedback::Unavailable))
                        ));
                        check_eq!(sim.session().page(), page);
                    }
                    ControlAction::NextView | ControlAction::PreviousView => {
                        check!(sim.session().view_id() != old_view);
                    }
                    ControlAction::ToggleBoostUnits => {
                        check!(sim.session().boost_psi());
                    }
                    ControlAction::CycleFps => check_eq!(sim.session().fps(), FpsMode::Instant),
                    ControlAction::ResetStatistics => {
                        check!(sim.reset_pending());
                        sim.acknowledge_reset();
                        check!(matches!(sim.session().popup(), Some(Popup::Reset(_))));
                    }
                    ControlAction::CycleBrightness => {
                        check_eq!(sim.session().backlight().brightness(), Brightness::Dim);
                    }
                    ControlAction::ToggleBacklight => {
                        sim.advance(2500);
                        check_eq!(sim.session().backlight().compare(), 0);
                    }
                    ControlAction::BrightnessUp => {
                        check!(sim.session().backlight().compare() > brightness);
                    }
                    ControlAction::BrightnessDown => {
                        check!(sim.session().backlight().compare() < brightness);
                    }
                    ControlAction::ScrollOlder | ControlAction::ScrollNewer => {
                        check!(sim.session().log_anchor() != old_anchor);
                    }
                    ControlAction::LogsLive => check_eq!(sim.session().log_anchor(), None),
                    ControlAction::NextScreen
                    | ControlAction::PreviousScreen
                    | ControlAction::Dashboard
                    | ControlAction::Debug
                    | ControlAction::Logs => return Err("navigation handled above".to_owned()),
                }
            }
        }
        Ok(())
    }

    #[test]
    /// Summary-mode Off waits for its feedback interval before clearing, and protected recovery restores visible output
    /// without a stale popup.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn off_feedback_clear_and_recovery_follow_presentation_rules() -> Result<(), String> {
        let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
        sim.hold(ButtonId::XGp14); // Full -> Dim
        sim.hold(ButtonId::XGp14); // Dim -> Off, still presenting feedback
        check_eq!(sim.session().backlight().brightness(), Brightness::Off);
        check!(sim.session().backlight().compare() > 0);
        sim.advance(1700);
        check!(sim.session().backlight().compare() > 0);
        sim.advance(400);
        check_eq!(sim.session().backlight().compare(), 0);
        sim.recover();
        check!(sim.session().backlight().compare() > 0);
        check_eq!(sim.session().popup(), None);

        Ok(())
    }

    #[test]
    /// Persistent samples retain extrema/history, long no-sample advancement expires data, and restart allocates a
    /// fresh empty acquisition origin.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn persistent_samples_keep_history_and_restart_resets_origin() -> Result<(), String> {
        use dashboard_core::samples::SensorId;
        let cfg = validate(default_config()).checked()?;
        let mut sim = ControlSimulator::new(cfg.clone());
        let start = sim.now_ms();
        for (offset, water) in [(0, 95.0), (2000, 110.0), (4000, 90.0)] {
            sim.advance_to(start + offset, Some([1., 95., water, 80., 30., 700., 13.8, 1.]));
        }
        let snap = sim.snapshot();
        check_eq!(snap.sequence(), 6);
        check_eq!(snap.sensor(SensorId::Water).minimum(), Some(90.));
        check_eq!(snap.sensor(SensorId::Water).maximum(), Some(110.));
        check_eq!(snap.sensor(SensorId::Water).history().count(), 3);
        let identity = snap.sensor(SensorId::Water).graph_cache_identity();
        sim.advance_to(start + 1_000_000_000, None);
        check_eq!(sim.snapshot().sequence(), 6);
        check!(sim.snapshot().sensor(SensorId::Water).graph_cache_identity() != identity);
        check_eq!(sim.snapshot().sensor(SensorId::Water).history().bounds(), None);
        check_eq!(sim.snapshot().value_at(SensorId::Water, sim.now_ms()), None);
        let mut second = ControlSimulator::new(cfg.clone());
        for (offset, water) in [(0, 95.0), (2000, 110.0), (4000, 90.0)] {
            second.advance_to(start + offset, Some([1., 95., water, 80., 30., 700., 13.8, 1.]));
        }
        check!(second.snapshot().sensor(SensorId::Water).graph_cache_identity() != identity);
        sim.restart(cfg);
        check_eq!(sim.snapshot().sequence(), 0);
        check_eq!(sim.snapshot().sensor(SensorId::Water).maximum(), None);
        check!(sim.snapshot().sensor(SensorId::Water).graph_cache_identity() != identity);

        Ok(())
    }

    #[test]
    /// Simulator-owned acquisition matches borrowed shared acquisition across valid, nonfinite and out-of-order
    /// observations.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn owned_and_borrowed_ingestion_match_including_rejected_values() -> Result<(), String> {
        use dashboard_core::acquisition::AcquisitionModel;
        let cfg = validate(default_config()).checked()?;
        let mut borrowed = AcquisitionModel::demo_configured(&cfg);
        let mut sim = ControlSimulator::new(cfg.clone());
        let start = sim.now_ms();
        for (offset, water) in [(0, 95.0), (250, f32::NAN), (200, 99.0), (500, 110.0)] {
            let values = [1., 95., water, 80., 30., 700., 13.8, 1.];
            // The rejected NaN at 250 ms leaves the coolant channel at time zero,
            // so only that channel can still accept the backdated 200 ms batch.
            check!(borrowed.ingest_batch(values, start + offset));
            if offset == 200 {
                let snapshot = borrowed.snapshot();
                for (index, metadata) in snapshot.metadata().iter().enumerate() {
                    let latest = if index == Channel::Water.index() { 200 } else { 250 };
                    check_eq!(metadata.received_at_ms, Some(start + latest));
                }
            }
            check_eq!(
                borrowed.ingest_ignition_demo(ignition_values(start + offset), start + offset),
                offset != 200
            );
            borrowed.tick(start + offset);
            sim.advance_to(start + offset, Some(values));
            check_eq!(sim.snapshot(), borrowed.snapshot());
        }

        Ok(())
    }

    #[test]
    /// Owned acquisition retains its immutable threshold/dwell contract; a separately configured replacement starts
    /// fresh and evaluates independently.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn boxed_owner_binds_threshold_and_dwell_to_its_immutable_config() -> Result<(), String> {
        use dashboard_core::acquisition::{AcquisitionModel, AcquisitionOwner};
        use dashboard_core::alarms::{RuleIndex, Status};
        let mut raw = default_config();
        raw.widgets.first_mut().checked()?.warning.enabled = true;
        raw.widgets.first_mut().checked()?.warning.trigger = 1.5;
        raw.widgets.first_mut().checked()?.warning.clear = 1.;
        raw.widgets.first_mut().checked()?.warning.on_ms = 500;
        let original = validate(raw.clone()).checked()?;
        let mut borrowed = AcquisitionModel::demo_configured(&original);
        let mut owned = AcquisitionOwner::demo_configured(Box::new(original.clone()));
        let rule = RuleIndex::new(0).checked()?;
        let high = [2., 90., 95., 80., 30., 700., 13.8, 1.];
        for at in [0, 250] {
            check!(borrowed.ingest_batch(high, at));
            check!(owned.ingest_batch(high, at));
            check_eq!(owned.snapshot(), borrowed.snapshot());
        }
        raw.widgets.first_mut().checked()?.warning.trigger = 3.;
        raw.widgets.first_mut().checked()?.warning.clear = 2.5;
        let mut replacement = AcquisitionOwner::demo_configured(Box::new(validate(raw).checked()?));
        check_eq!(replacement.snapshot().sequence(), 0);
        check_eq!(owned.snapshot().rule_status_at(rule, 250), Status::Pending);
        for at in [500, 750, 1000] {
            check!(borrowed.ingest_batch(high, at));
            check!(owned.ingest_batch(high, at));
            check!(replacement.ingest_batch(high, at));
            check_eq!(owned.snapshot(), borrowed.snapshot());
            check_eq!(owned.snapshot().rule_status_at(rule, at), Status::Active);
            check_eq!(replacement.snapshot().rule_status_at(rule, at), Status::Normal);
        }

        Ok(())
    }

    #[test]
    /// Reset request preserves statistics until owner acknowledgment, duplicate acknowledgment is inert and elapsed
    /// time expires feedback.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn reset_acknowledgment_resets_owned_statistics_once_and_time_expires_feedback() -> Result<(), String> {
        use dashboard_core::samples::SensorId;
        let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
        let start = sim.now_ms();
        sim.advance_to(start, Some([3., 90., 95., 80., 30., 700., 13.8, 1.]));
        sim.advance_to(start + 250, Some([1., 90., 95., 80., 30., 700., 13.8, 1.]));
        sim.tap(ButtonId::BGp13);
        check!(sim.reset_pending());
        check_eq!(sim.snapshot().sensor(SensorId::Boost).maximum(), Some(3.));
        sim.acknowledge_reset();
        check_eq!(sim.snapshot().reset_generation(), 1);
        check_eq!(sim.snapshot().sensor(SensorId::Boost).maximum(), Some(1.));
        sim.acknowledge_reset();
        check_eq!(sim.snapshot().reset_generation(), 1);
        sim.advance_to(sim.now_ms() + 10, None);
        sim.advance_to(sim.now_ms() + 3000, None);
        check_eq!(sim.session().popup(), None);

        Ok(())
    }

    #[test]
    /// Warning acknowledgment requires a matching completed presentation and then producer processing before accepted
    /// feedback.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn warnings_require_render_acceptance_and_matching_completion_before_ack() -> Result<(), String> {
        use dashboard_configurator::preview::Preview;
        use dashboard_core::display::pipeline::{BufferId, FrameToken};
        use dashboard_core::warning_state::WarningFeedback;
        let mut raw = default_config();
        raw.widgets.truncate(1);
        raw.widgets.first_mut().checked()?.warning.enabled = true;
        raw.widgets.first_mut().checked()?.warning.trigger = 2.;
        raw.widgets.first_mut().checked()?.warning.clear = 1.;
        raw.widgets.first_mut().checked()?.warning.on_ms = 1;
        raw.widgets.first_mut().checked()?.warning.advanced.latch = true;
        raw.controls.screens[0].buttons[0].tap = ControlAction::AcknowledgeWarnings;
        let mut sim = ControlSimulator::new(validate(raw).checked()?);
        let now = sim.now_ms();
        let values = [3., 90., 95., 80., 30., 700., 13.8, 1.];
        sim.advance_to(now, Some(values));
        sim.advance_to(now + 1, Some(values));
        sim.tap(ButtonId::AGp12);
        check!(
            sim.pending_warning_command().is_none(),
            "summary cannot acknowledge unseen warning"
        );
        sim.advance(3001);
        sim.advance_to(sim.now_ms(), Some(values));
        sim.advance_to(sim.now_ms() + 1, Some(values));
        let mut preview = Preview::new();
        let token = FrameToken {
            buffer: BufferId::First,
            sequence: 1,
        };
        let wrong = FrameToken {
            buffer: BufferId::Second,
            sequence: 1,
        };
        check_eq!(
            preview.render_simulation_submitted(&mut sim, token).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check_eq!(sim.completed_warning().rules, 0);
        check!(!sim.complete_frame(wrong));
        check!(sim.complete_frame(token));
        check_eq!(sim.completed_warning().rules, 1);
        sim.tap(ButtonId::AGp12);
        check!(sim.pending_warning_command().is_some());
        check!(matches!(
            sim.session().popup(),
            Some(Popup::Warnings(_, WarningFeedback::Pending))
        ));
        sim.producer_step(None);
        check!(sim.pending_warning_command().is_none());
        check!(matches!(
            sim.session().popup(),
            Some(Popup::Warnings(_, WarningFeedback::Accepted))
        ));

        Ok(())
    }

    #[test]
    /// Rendered transport cannot shut off from elapsed time alone: exact feedback completion and a subsequent clear
    /// completion are required.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn rendered_transport_off_waits_for_feedback_and_clear_completions() -> Result<(), String> {
        use dashboard_configurator::preview::Preview;
        use dashboard_core::display::pipeline::{BufferId, FrameToken};
        let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
        let mut preview = Preview::new();
        let token = |sequence| {
            FrameToken {
                buffer: BufferId::First,
                sequence,
            }
        };
        check_eq!(
            preview.render_simulation_submitted(&mut sim, token(1)).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check!(sim.complete_frame(token(1)));
        sim.click();
        sim.click();
        sim.advance(5000);
        check!(sim.session().backlight().compare() > 0);
        check_eq!(
            preview.render_simulation_submitted(&mut sim, token(2)).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        sim.advance(5000);
        check!(sim.session().backlight().compare() > 0);
        check!(!sim.complete_frame(token(1)));
        check!(sim.complete_frame(token(2)));
        sim.advance(2000);
        check!(sim.session().backlight().compare() > 0);
        check_eq!(
            preview.render_simulation_submitted(&mut sim, token(3)).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check!(sim.session().backlight().compare() > 0);
        check!(sim.complete_frame(token(3)));
        check_eq!(sim.session().backlight().compare(), 0);

        Ok(())
    }

    #[test]
    /// Dashboard, Debug and Logs submit distinct rasters and reject completion for the wrong buffer identity.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn diagnostic_pages_submit_real_shared_rasters_instead_of_dashboard_pixels() -> Result<(), String> {
        use dashboard_configurator::preview::Preview;
        use dashboard_core::display::pipeline::{BufferId, FrameToken};
        let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
        let mut preview = Preview::new();
        let mut previous = Vec::new();
        for (sequence, page) in [
            (1, ControlPage::Dashboard),
            (2, ControlPage::Debug),
            (3, ControlPage::Logs),
        ] {
            check_eq!(sim.session().page(), page);
            let token = FrameToken {
                buffer: BufferId::First,
                sequence,
            };
            check_eq!(
                preview.render_simulation_submitted(&mut sim, token).map(<[u8]>::len),
                Ok(320 * 240 * 4)
            );
            check!(preview.rgb565() != previous);
            check!(!sim.complete_frame(FrameToken {
                buffer: BufferId::Second,
                sequence
            }));
            check!(sim.complete_frame(token));
            previous = preview.rgb565().to_vec();
            sim.tap(ButtonId::YGp15);
        }

        Ok(())
    }
    #[test]
    /// Pending frames prevent buffer overwrite; rejected/replayed preparations cannot advance completed warning
    /// identity or paging.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn deadline_interruption_and_dropped_preparation_never_change_completed_identity() -> Result<(), String> {
        use dashboard_configurator::preview::{Preview, PreviewError};
        use dashboard_core::display::pipeline::{BufferId, FrameToken};
        let mut sim = cycling_warning_simulator()?;
        let mut preview = Preview::new();
        let token = |sequence| {
            FrameToken {
                buffer: BufferId::First,
                sequence,
            }
        };
        let start = sim.now_ms();
        for offset in [0, 1] {
            sim.advance_to(start + offset, Some([1., 150., 95., 80., 30., 700., 13.8, 1.]));
        }
        check_eq!(
            preview.render_simulation_submitted(&mut sim, token(1)).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check!(sim.complete_frame(token(1)));
        let old = sim.completed_warning();
        for (offset, oil) in [(997, 135.), (998, 135.), (1000, 150.), (1001, 150.)] {
            sim.advance_to(start + offset, Some([1., oil, 95., 80., 30., 700., 13.8, 1.]));
        }
        check_eq!(
            preview.render_simulation_submitted(&mut sim, token(2)).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check_eq!(preview.warning_page().checked()?.rules(), 1);
        let submitted_rgb = preview.rgb565().to_vec();
        let submitted_rgba = preview.rgba().to_vec();
        check_eq!(sim.completed_warning(), old);
        // A pending transfer cannot overwrite either browser buffer.
        sim.advance_to(start + 1002, None);
        check_eq!(
            preview
                .render_simulation_submitted(&mut sim, token(3))
                .err()
                .checked()?,
            PreviewError::PendingFrame
        );
        check_eq!(preview.warning_page().checked()?.rules(), 1);
        check_eq!(preview.rgb565(), submitted_rgb);
        check_eq!(preview.rgba(), submitted_rgba);
        check_eq!(sim.completed_warning(), old);
        check!(!sim.complete_frame(token(3)));
        check!(sim.complete_frame(token(2)));
        check_eq!(sim.completed_warning().rules, 1);
        check!(sim.completed_warning().event_serial > old.event_serial);
        let completed = sim.completed_warning();
        check_eq!(
            preview
                .render_simulation_submitted(&mut sim, token(2))
                .err()
                .checked()?,
            PreviewError::PendingFrame
        );
        check_eq!(preview.rgb565(), submitted_rgb);
        check_eq!(preview.rgba(), submitted_rgba);
        check_eq!(preview.warning_page().checked()?.rules(), 1);
        check_eq!(sim.completed_warning(), completed);
        check_eq!(
            preview.render_simulation_submitted(&mut sim, token(3)).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check!(sim.complete_frame(token(3)));
        check_eq!(sim.completed_warning().rules, 2);
        for (offset, sequence, rules) in [(2001, 4, 4), (3001, 5, 8)] {
            sim.advance_to(start + offset, Some([1., 150., 95., 80., 30., 700., 13.8, 1.]));
            check_eq!(
                preview
                    .render_simulation_submitted(&mut sim, token(sequence))
                    .map(<[u8]>::len),
                Ok(320 * 240 * 4)
            );
            check!(sim.complete_frame(token(sequence)));
            check_eq!(sim.completed_warning().rules, rules);
        }

        Ok(())
    }

    #[test]
    /// Transport faults and stale ticks preserve an established warning latch while completed presentation remains
    /// absent.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn injected_fault_and_stale_tick_use_owner_qualification_and_preserve_latch() -> Result<(), String> {
        use dashboard_core::alarms::RuleIndex;
        use dashboard_core::samples::{Quality, SensorId};
        let mut raw = default_config();
        raw.widgets.truncate(1);
        raw.widgets.first_mut().checked()?.warning.enabled = true;
        raw.widgets.first_mut().checked()?.warning.on_ms = 1;
        raw.widgets.first_mut().checked()?.warning.advanced.latch = true;
        raw.controls.screens[0].buttons[0].tap = ControlAction::AcknowledgeWarnings;
        let mut sim = ControlSimulator::new(validate(raw).checked()?);
        let start = sim.now_ms();
        for at in [start, start + 1] {
            sim.advance_to(at, Some([3., 90., 95., 80., 30., 700., 13.8, 1.]));
        }
        sim.inject_fault(SensorId::Boost, Quality::TransportError, start + 2);
        let eligibility = sim
            .snapshot()
            .warning_eligibility(RuleIndex::new(0).checked()?, start + 2);
        check!(eligibility.latched);
        check_eq!(eligibility.label(), "LATCHED / DATA STALE");
        sim.advance_to(start + 10000, None);
        check!(
            sim.snapshot()
                .warning_eligibility(RuleIndex::new(0).checked()?, sim.now_ms())
                .latched
        );
        check_eq!(sim.completed_warning().rules, 0);

        Ok(())
    }

    #[test]
    /// LED warning state follows exact completed frames and returns to configured normal only after completed backlight
    /// shutdown.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn led_follows_completed_warning_and_actual_backlight_shutdown() -> Result<(), String> {
        use dashboard_configurator::preview::Preview;
        use dashboard_core::display::pipeline::{BufferId, FrameToken};
        use dashboard_core::status_led::LedDuty;
        let mut raw = default_config();
        raw.widgets.truncate(1);
        raw.widgets.first_mut().checked()?.warning.enabled = true;
        raw.widgets.first_mut().checked()?.warning.on_ms = 1;
        raw.widgets.first_mut().checked()?.warning.trigger = 2.;
        raw.widgets.first_mut().checked()?.warning.clear = 1.;
        raw.widgets.first_mut().checked()?.warning.advanced.latch = true;
        raw.controls.screens[0].buttons[0].tap = ControlAction::AcknowledgeWarnings;
        raw.led.warning.kind = LedPatternKind::Solid;
        raw.led.during_feedback = true;
        let mut sim = ControlSimulator::new(validate(raw).checked()?);
        let green = LedDuty {
            red: 0,
            green: 10000,
            blue: 0,
        };
        let red = LedDuty {
            red: 10000,
            green: 0,
            blue: 0,
        };
        check_eq!(sim.led_duty(), green);
        let now = sim.now_ms();
        let values = [3., 90., 95., 80., 30., 700., 13.8, 1.];
        sim.advance_to(now, Some(values));
        sim.advance_to(now + 1, Some(values));
        let mut preview = Preview::new();
        let token = |sequence| {
            FrameToken {
                buffer: BufferId::First,
                sequence,
            }
        };
        check_eq!(
            preview.render_simulation_submitted(&mut sim, token(1)).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check_eq!(sim.led_duty(), green);
        check!(!sim.complete_frame(token(2)));
        check!(sim.complete_frame(token(1)));
        check_eq!(sim.led_duty(), red);
        sim.click();
        sim.click();
        check_eq!(
            preview.render_simulation_submitted(&mut sim, token(2)).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check!(sim.complete_frame(token(2)));
        check_eq!(sim.led_duty(), red);
        sim.advance(2000);
        check_eq!(
            preview.render_simulation_submitted(&mut sim, token(3)).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check_eq!(sim.led_duty(), red);
        check!(sim.complete_frame(token(3)));
        check_eq!(sim.session().backlight().compare(), 0);
        check_eq!(sim.led_duty(), green);
        check!(!sim.complete_frame(token(3)));

        Ok(())
    }

    #[test]
    /// Summary navigation and elapsed time do not fabricate warning completion; reduced motion preserves the configured
    /// steady normal colour.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn summary_navigation_does_not_fabricate_completed_led_warnings() -> Result<(), String> {
        use dashboard_config::{Color, LedPatternKind};
        let mut raw = default_config();
        raw.led.normal.color = Color(0x001F);
        raw.led.normal.kind = LedPatternKind::Breathe;
        raw.reduced_motion = true;
        let mut sim = ControlSimulator::new(validate(raw).checked()?);
        check_eq!(sim.led_duty().blue, 10000);
        sim.tap(ButtonId::YGp15);
        sim.advance(5000);
        check_eq!(sim.led_duty().blue, 10000);
        check_eq!(sim.completed_warning().rules, 0);

        Ok(())
    }
    #[test]
    /// Resuming accepted bindings preserves acquisition time/history and selected view while restoring accepted control
    /// behavior.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn unchanged_config_invalid_resume_restores_bindings_without_restarting_state() -> Result<(), String> {
        use dashboard_configurator::config::*;
        use dashboard_configurator::simulator::ControlSimulator;
        let accepted = validate(default_config()).checked()?;
        let mut sim = ControlSimulator::new(accepted.clone());
        sim.advance_to(sim.now_ms() + 250, Some([1., 90., 95., 80., 30., 700., 13.8, 1.]));
        let now = sim.now_ms();
        let view = sim.session().view_id();
        let snapshot = sim.snapshot();
        let mut map = accepted.config().controls;
        map.screens[0].buttons[0].tap = ControlAction::None;
        sim.inspect_invalid(map);
        sim.resume_accepted_bindings();
        check!(!sim.invalid());
        check_eq!(sim.now_ms(), now);
        check_eq!(sim.session().view_id(), view);
        check_eq!(
            sim.snapshot().sensor(SensorId::Boost).history().count(),
            snapshot.sensor(SensorId::Boost).history().count()
        );
        sim.tap(ButtonId::AGp12);
        check!(sim.session().boost_psi());

        Ok(())
    }

    #[test]
    /// Separate diagnostic scratch rendering cannot overwrite an unconsumed timing frame, which remains completable
    /// only under its original token.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn appearance_inspection_scratch_never_overwrites_retained_timing_candidate() -> Result<(), String> {
        use dashboard_configurator::config::*;
        use dashboard_configurator::editor::*;
        use dashboard_configurator::preview::*;
        use dashboard_core::display::pipeline::{BufferId, FrameToken};
        let mut editor = Editor::new(default_config()).checked()?;
        let mut sim = ControlSimulator::new(editor.preview().clone());
        let mut timing = Preview::new();
        let token = FrameToken {
            buffer: BufferId::First,
            sequence: 19,
        };
        let bytes = timing.render_simulation_submitted(&mut sim, token).checked()?.to_vec();
        let completed = sim.completed_warning();
        // Model an unavailable canvas: no complete_frame is issued yet.
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::ControlHoldMilliseconds, "bad".into()),
            Ok(editor.revision())
        );
        let draft = editor.diagnostic().checked()?;
        let mut inspection = Preview::new();
        check_eq!(
            inspection
                .render_diagnostic(
                    editor.preview(),
                    &draft,
                    editor.selection().view,
                    PreviewOptions {
                        sample_ms: 120_000,
                        warnings: true,
                        ..PreviewOptions::default()
                    },
                )
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check_eq!(timing.rgba(), bytes);
        check_eq!(sim.completed_warning(), completed);
        check!(!sim.complete_frame(FrameToken { sequence: 20, ..token }));
        check_eq!(editor.discard_raw(), Ok(editor.revision()));
        // The consumer retries the exact retained slice under its original token.
        let consumed = timing.rgba().to_vec();
        check_eq!(consumed, bytes);
        check!(sim.complete_frame(token));
        check!(!sim.complete_frame(token));

        Ok(())
    }

    /// Create a cycling simulator with four oil warnings and one critical priority.
    ///
    /// # Errors
    /// Returns a rejected widget, column or warning configuration.
    fn cycling_warning_simulator() -> Result<ControlSimulator, String> {
        let mut raw = default_config();
        raw.widgets.clear();
        raw.warnings.page_ms = 1000;
        raw.warnings.mode = WarningMode::CycleOne;
        for i in 0_u16..4 {
            let mut w = default_widget(
                Channel::Oil,
                i.checked_add(1).checked()?,
                1,
                Placement {
                    column: u8::try_from(i).checked()?,
                    row: 0,
                    span: Span::OneByOne,
                },
            );
            w.warning.on_ms = 1;
            w.warning.off_ms = 1;
            if i == 0 {
                w.warning.trigger = 140.;
                w.warning.clear = 138.;
                w.warning.advanced.priority = Priority::Critical;
            }
            raw.widgets.push(w).checked()?;
        }
        Ok(ControlSimulator::new(validate(raw).checked()?))
    }
}
