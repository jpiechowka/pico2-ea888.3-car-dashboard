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
//! Control-map repair and synthetic callback/input authority regressions.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Control-map repair and synthetic callback/input authority regressions.
    use dashboard_configurator::config::*;
    use dashboard_configurator::editor::*;
    use dashboard_configurator::simulator::{ControlSimulator, InputOutcome};
    use dashboard_core::samples::SensorId;

    use super::fixture_checks::{Checked as _, check, check_eq};

    /// Asserts `editor` cannot export JSON/binary or begin persistence while its draft is inadmissible.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn assert_exports_blocked(editor: &mut Editor) -> Result<(), String> {
        check!(editor.export_json().is_err());
        check!(editor.export_binary().is_err());
        check!(editor.begin_save().is_err());

        Ok(())
    }

    #[test]
    /// Unreachable screen routes stay inspectable and block export until repaired back to accepted bytes.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn broken_routes_remain_editable_until_repaired() -> Result<(), String> {
        let mut editor = Editor::new(default_config()).checked()?;
        let accepted = editor.export_binary().checked()?;
        let mut map = editor.editing_config().controls;
        map.screens[0].buttons[3].tap = ControlAction::None;
        check!(editor.apply(Edit::SetControls(map)).is_err());
        check!(editor.has_invalid_draft());
        check!(editor.export_binary().is_err());
        check_eq!(editor.editing_config().controls, map);
        map.screens[0].buttons[3].tap = ControlAction::NextScreen;
        check_eq!(editor.apply(Edit::SetControls(map)), Ok(editor.revision()));
        check_eq!(editor.export_binary().checked()?, accepted);

        Ok(())
    }

    #[test]
    /// Hold-time repairs retain rejected bindings, retire old tokens and publish the repaired map as one undoable edit.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn hold_repairs_preserve_rejected_bindings_and_stale_tokens_are_blocked() -> Result<(), String> {
        let mut editor = Editor::new(default_config()).checked()?;
        let mut map = editor.editing_config().controls;
        map.screens[0].buttons[0].tap = ControlAction::ScrollOlder;
        check!(editor.apply(Edit::SetControls(map)).is_err());
        let stale = editor.field_token();
        check_eq!(
            editor.set_raw(stale, RawField::ControlHoldMilliseconds, "bad".into()),
            Ok(editor.revision())
        );
        check_eq!(
            editor.apply_if_current(stale, Edit::SetControls(map)),
            Err(EditorError::StaleToken)
        );
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::ControlHoldMilliseconds, "900".into()),
            Ok(editor.revision())
        );
        check_eq!(
            editor.editing_config().controls.screens[0].buttons[0].tap,
            ControlAction::ScrollOlder
        );
        map.hold_ms = 900;
        map.screens[0].buttons[0].tap = ControlAction::ToggleBoostUnits;
        check_eq!(editor.apply(Edit::SetControls(map)), Ok(editor.revision()));
        check_eq!(editor.preview().config().controls, map);
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.preview().config().controls, ControlMap::default());
        check_eq!(editor.redo(), Ok(editor.revision()));
        check_eq!(editor.preview().config().controls, map);

        Ok(())
    }

    #[test]
    /// Illegal dwell, reserved Y hold, screen actions and unreachable routes remain repairable but cannot serialize.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn every_rejected_control_kind_can_be_repaired_and_never_serialized() -> Result<(), String> {
        let mut maps = Vec::new();
        let mut map = ControlMap {
            hold_ms: 399,
            ..ControlMap::default()
        };
        maps.push(map);
        map = ControlMap::default();
        map.screens[1].buttons[3].hold = ControlAction::Dashboard;
        maps.push(map);
        map = ControlMap::default();
        map.screens[2].buttons[0].tap = ControlAction::CycleFps;
        maps.push(map);
        map = ControlMap::default();
        map.screens[1].encoder_click = ControlAction::ScrollOlder;
        maps.push(map);
        map = ControlMap::default();
        map.screens[1].encoder_rotation = RotationAction::Views;
        maps.push(map);
        map = ControlMap::default();
        map.screens[0].buttons[0].hold = ControlAction::None;
        map.screens[0].buttons[1].hold = ControlAction::None;
        maps.push(map);
        for broken_map in maps {
            let mut editor = Editor::try_default().checked()?;
            check!(editor.apply(Edit::SetControls(broken_map)).is_err());
            check_eq!(editor.editing_config().controls, broken_map);
            check!(editor.export_json().is_err());
            check!(editor.export_binary().is_err());
            check!(editor.begin_save().is_err());
            check_eq!(
                editor.apply(Edit::SetControls(ControlMap::default())),
                Ok(editor.revision())
            );
            check!(!editor.has_invalid_draft());
        }
        Ok(())
    }

    #[test]
    /// Map/hold repairs preserve unrelated raw warning failures; final repair admits all changes in one history step.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn mapping_repairs_preserve_unrelated_invalid_edits_and_explain_parse_blockers() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::WarningPageMilliseconds, "bad".into()),
            Ok(editor.revision())
        );
        assert_exports_blocked(&mut editor)?;
        let mut map = editor.editing_config().controls;
        map.screens[0].buttons[0].tap = ControlAction::CycleFps;
        check_eq!(
            editor.apply(Edit::SetControls(map)),
            Err(EditorError::Parse(RawField::WarningPageMilliseconds))
        );
        check_eq!(editor.raw_fields().first().checked()?.text, "bad");
        check_eq!(editor.editing_config().controls, map);
        assert_exports_blocked(&mut editor)?;
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::WarningPageMilliseconds, "0".into()),
            Ok(editor.revision())
        );
        assert_exports_blocked(&mut editor)?;
        check!(editor.apply(Edit::SetControls(map)).is_err());
        check_eq!(editor.editing_config().controls, map);
        check_eq!(editor.raw_fields().first().checked()?.text, "0");
        assert_exports_blocked(&mut editor)?;
        // Hold repairs preserve this parsed, rejected unrelated warning edit.
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::ControlHoldMilliseconds, "1000".into()),
            Ok(editor.revision())
        );
        check_eq!(editor.editing_config().warnings.page_ms, 0);
        check_eq!(
            editor.editing_config().controls.screens[0].buttons[0].tap,
            ControlAction::CycleFps
        );
        check!(editor.export_json().is_err());
        check!(editor.export_binary().is_err());
        check!(editor.begin_save().is_err());
        let stale = editor.field_token();
        check_eq!(
            editor.set_raw(stale, RawField::WarningPageMilliseconds, "2500".into()),
            Ok(editor.revision())
        );
        check!(!editor.has_invalid_draft());
        check_eq!(editor.preview().config().warnings.page_ms, 2500);
        check_eq!(
            editor.preview().config().controls.screens[0].buttons[0].tap,
            ControlAction::CycleFps
        );
        check_eq!(editor.preview().config().controls.hold_ms, 1000);
        check!(editor.export_json().is_ok());
        check!(editor.export_binary().is_ok());
        check!(editor.begin_save().is_ok());
        check_eq!(
            editor.set_raw(stale, RawField::WarningPageMilliseconds, "3000".into()),
            Err(EditorError::StaleToken)
        );
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.preview().config(), &default_config());
        check_eq!(editor.redo(), Ok(editor.revision()));
        check_eq!(editor.preview().config().warnings.page_ms, 2500);
        check_eq!(
            editor.preview().config().controls.screens[0].buttons[0].tap,
            ControlAction::CycleFps
        );
        Ok(())
    }

    #[test]
    /// Repair can add existing fields to a rejected map, while missing IDs leave its draft unchanged.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn rejected_map_allows_new_existing_fields_but_rejects_missing_targets() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::WarningPageMilliseconds, "0".into()),
            Ok(editor.revision())
        );
        let mut map = editor.editing_config().controls;
        map.screens[0].buttons[0].tap = ControlAction::CycleFps;
        check!(editor.apply(Edit::SetControls(map)).is_err());
        let before = editor.editing_config().clone();
        for field in [RawField::ViewName(255), RawField::Widget(u16::MAX, WidgetField::Label)] {
            check!(editor.set_raw(editor.field_token(), field, "2500".into()).is_err());
            check_eq!(editor.editing_config(), &before);
        }
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::WarningColor { foreground: true },
                "#FFFFFF".into(),
            ),
            Ok(editor.revision())
        );
        check_eq!(editor.editing_config().controls, before.controls);
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::WarningPageMilliseconds, "bad".into()),
            Ok(editor.revision())
        );
        check_eq!(editor.raw_fields().first().checked()?.text, "bad");
        check_eq!(editor.editing_config().controls, map);
        check!(editor.export_binary().is_err());
        check!(editor.begin_save().is_err());
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::WarningPageMilliseconds, "2500".into()),
            Ok(editor.revision())
        );
        check_eq!(editor.preview().config().controls, map);
        check!(editor.export_binary().is_ok());
        Ok(())
    }

    #[test]
    /// Repairing warning text or hold time preserves separate invalid map/fuel settings until those are repaired.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn retained_raw_repair_does_not_drop_another_rejected_setting() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::WarningPageMilliseconds, "0".into()),
            Ok(editor.revision())
        );
        let mut map = editor.editing_config().controls;
        map.screens[0].buttons[0].tap = ControlAction::ScrollOlder;
        check!(editor.apply(Edit::SetControls(map)).is_err());
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::WarningPageMilliseconds, "2500".into()),
            Ok(editor.revision())
        );
        check_eq!(editor.editing_config().controls, map);
        check_eq!(editor.editing_config().warnings.page_ms, 2500);
        check!(editor.export_json().is_err());
        check!(editor.export_binary().is_err());
        check!(editor.begin_save().is_err());
        map.screens[0].buttons[0].tap = ControlAction::CycleFps;
        check_eq!(editor.apply(Edit::SetControls(map)), Ok(editor.revision()));
        check_eq!(editor.preview().config().warnings.page_ms, 2500);
        check_eq!(editor.preview().config().controls, map);
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.preview().config(), &default_config());

        // A distinct typed rejection also survives control and hold-text repairs.
        let mut repair_editor = Editor::try_default().checked()?;
        check!(
            repair_editor
                .apply(Edit::SetFuel(Fuel::Stoichiometric { ratio: 0.0 }))
                .is_err()
        );
        check!(repair_editor.apply(Edit::SetControls(map)).is_err());
        check_eq!(
            repair_editor.set_raw(
                repair_editor.field_token(),
                RawField::ControlHoldMilliseconds,
                "bad".into()
            ),
            Ok(repair_editor.revision())
        );
        check_eq!(
            repair_editor.set_raw(
                repair_editor.field_token(),
                RawField::ControlHoldMilliseconds,
                "1000".into()
            ),
            Ok(repair_editor.revision())
        );
        check_eq!(repair_editor.editing_config().fuel, Fuel::Stoichiometric { ratio: 0.0 });
        check_eq!(
            repair_editor.editing_config().controls.screens[0].buttons[0].tap,
            ControlAction::CycleFps
        );
        check_eq!(
            repair_editor.set_raw(
                repair_editor.field_token(),
                RawField::Fuel(FuelField::Ratio),
                "14.7".into()
            ),
            Ok(repair_editor.revision())
        );
        check!(!repair_editor.has_invalid_draft());
        check_eq!(
            repair_editor.preview().config().fuel,
            Fuel::Stoichiometric { ratio: 14.7 }
        );
        Ok(())
    }

    #[test]
    /// Frozen v1/v2 imports acquire current default controls; undo restores the pre-import customized map.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn historical_imports_receive_default_controls_in_the_editor() -> Result<(), String> {
        for bytes in [
            include_bytes!("../../crates/dashboard-config/tests/fixtures/v1-default.json").as_slice(),
            include_bytes!("../../crates/dashboard-config/tests/fixtures/v2-default.json").as_slice(),
        ] {
            let mut editor = Editor::try_default().checked()?;
            let map = ControlMap {
                hold_ms: 1000,
                ..ControlMap::default()
            };
            check_eq!(editor.apply(Edit::SetControls(map)), Ok(editor.revision()));
            let token = editor.begin_import().checked()?;
            check_eq!(
                editor.complete_import(token, ImportFormat::Json, bytes),
                Ok(editor.revision())
            );
            check_eq!(editor.editing_config().controls, ControlMap::default());
            check_eq!(editor.undo(), Ok(editor.revision()));
            check_eq!(editor.editing_config().controls, map);
        }
        Ok(())
    }
    #[test]
    /// Callback ownership rejects another source, retired generations and absent source identity, while recapture
    /// works.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn callback_lifecycle_retires_hidden_cleanup_and_source_changed_work() -> Result<(), String> {
        use dashboard_configurator::simulator::CallbackGate;
        let mut gate = CallbackGate::new();
        let sim = ControlSimulator::new(validate(default_config()).checked()?);
        let other = ControlSimulator::new(validate(default_config()).checked()?);
        let token = gate.capture(sim.source_key()).checked()?;
        check!(gate.is_current(token, sim.source_key()));
        check!(!gate.is_current(token, other.source_key()));
        gate.retire();
        check!(!gate.is_current(token, sim.source_key()));
        let resumed = gate.capture(sim.source_key()).checked()?;
        check!(gate.is_current(resumed, sim.source_key()));
        check!(gate.capture(None).is_none());

        Ok(())
    }

    #[test]
    /// Actual accepted editor identity invalidates a callback even before its reactive simulator source updates.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn callback_admission_rejects_changed_editor_before_reactive_source_sync() -> Result<(), String> {
        use dashboard_configurator::editor::{Edit, Editor};
        use dashboard_configurator::simulator::{CallbackGate, ControlSimulator};
        let mut editor = Editor::try_default().checked()?;
        let sim = ControlSimulator::new(editor.preview().clone());
        let gate = CallbackGate::new();
        let token = gate
            .capture_for_editor(sim.source_key(), editor.accepted_config_key())
            .checked()?;
        check!(gate.is_current_for_editor(token, sim.source_key(), editor.accepted_config_key()));
        // The actual Editor changed; the reactive source observer has not run yet.
        check_eq!(editor.apply(Edit::SetReducedMotion(true)), Ok(editor.revision()));
        check!(!gate.is_current_for_editor(token, sim.source_key(), editor.accepted_config_key()));
        Ok(())
    }

    #[test]
    /// Over-byte-limit visible text blocks prior admitted channel/reset values until explicitly repaired.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn rejected_visible_utf8_text_cannot_dispatch_previous_channel_or_reset_value() -> Result<(), String> {
        use dashboard_configurator::config::*;
        use dashboard_configurator::simulator::{BoundedText, ControlSimulator};
        let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
        let mut channel = BoundedText::<64>::default();
        check!(channel.observe("2"));
        check_eq!(
            sim.custom_input(Channel::Boost, channel.admitted().checked()?),
            InputOutcome::Accepted
        );
        let before = sim.snapshot();
        check!(!channel.observe(&"\u{e9}".repeat(64)));
        check!(channel.is_blocked());
        check!(channel.admitted().is_none());
        if let Some(text) = channel.admitted() {
            check_eq!(sim.custom_input(Channel::Boost, text), InputOutcome::Accepted);
        }
        check_eq!(sim.snapshot(), before);
        check!(channel.text().len() <= 64);
        check!(channel.observe("3"));
        check_eq!(
            sim.custom_input(Channel::Boost, channel.admitted().checked()?),
            InputOutcome::Accepted
        );
        check_eq!(sim.snapshot().sensor(SensorId::Boost).value(), Some(3.));
        sim.tap(ButtonId::BGp13);
        let token = sim.pending_reset_token().checked()?;
        let mut ack = BoundedText::<20>::default();
        check!(ack.observe(&token.to_string()));
        check!(!ack.observe(&"\u{e9}".repeat(20)));
        if let Some(text) = ack.admitted() {
            check!(sim.acknowledge_reset_token(text.parse().checked()?));
        }
        check_eq!(sim.pending_reset_token(), Some(token));
        check_eq!(sim.snapshot().reset_generation(), 0);
        check!(ack.observe(&token.to_string()));
        check!(sim.acknowledge_reset_token(ack.admitted().checked()?.parse().checked()?));

        Ok(())
    }

    #[test]
    /// Scenario time follows active elapsed milliseconds across callback frequencies and excludes paused intervals.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn scenario_active_elapsed_clock_does_not_count_callbacks_or_hidden_interval() -> Result<(), String> {
        use dashboard_configurator::config::*;
        use dashboard_configurator::simulator::{ControlSimulator, Scenario};
        use dashboard_configurator::timing::Playback;
        for interval in [1, 14, 25, 50, 1000] {
            let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
            sim.set_scenario(Scenario::Normal).checked()?;
            let start = sim.now_ms();
            let mut clock = Playback::new(start);
            clock.start(10.);
            for at in (11_i32..3_010_i32).step_by(interval) {
                sim.scenario_step(clock.sample(f64::from(at))).checked()?;
            }
            sim.scenario_step(clock.pause(3010.)).checked()?;
            check_eq!(sim.now_ms(), start + 3000);
            check_eq!(clock.sample(999_999.), start + 3000);
            clock.start(1_000_000.);
            sim.scenario_step(clock.sample(1_000_050.)).checked()?;
            check_eq!(sim.now_ms(), start + 3050);
        }

        Ok(())
    }
}
