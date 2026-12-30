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
//! Editor export/migration through boot codec and shared synthetic runtime integration.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Editor export/migration through boot codec and shared synthetic runtime integration.
    use core::ptr::eq as ptr_eq;

    use dashboard_configurator::config::*;
    use dashboard_configurator::editor::*;
    use dashboard_core::acquisition::AcquisitionModel;
    use dashboard_core::alarms::{RuleIndex, Status};
    use dashboard_core::presentation::{PresentationState, Unit};
    use dashboard_core::samples::SensorId;
    use dashboard_core::warning_state::{Attention, WarningCommand};

    use super::fixture_checks::{Checked as _, check, check_eq};

    /// Asserts fixture `config` drives canonical/raw warnings, requested PSI presentation,
    /// elapsed smoothing, history, latch/snooze acknowledgment and reduced-motion LED behavior.
    ///
    /// The test requires the specially configured boost rule and returns an error on runtime divergence.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn exercise_runtime(config: &ValidatedConfig) -> Result<(), String> {
        use dashboard_core::status_led::{LedController, PresentedScene};
        let duty = LedController::new().update(
            &config.config().led,
            PresentedScene::EMPTY,
            true,
            1000,
            config.config().reduced_motion,
        );
        check_eq!(duty.green, if config.config().reduced_motion { 10000 } else { 0 });
        check_eq!((duty.red, duty.blue), (0, 0));
        let mut owner = AcquisitionModel::demo_configured(config);
        let mut display = PresentationState::new();
        let samples = |boost| [boost, 90., 95., 80., 30., 700., 13.8, 1.];
        check!(owner.ingest_batch(samples(0.), 1000));
        check!(
            display
                .prepare(config, &owner.snapshot(), config.config().boot_view, 1000, false)
                .widget(0)
                .is_some()
        );
        check!(owner.ingest_batch(samples(3.), 1100));
        let snapshot = owner.snapshot();
        let readings = display.prepare(config, &snapshot, config.config().boot_view, 1100, false);
        let value = readings.widget(0).checked()?;
        check_eq!(value.unit, Unit::Psi);
        if config.config().reduced_motion {
            check_eq!(value.value, Some(3.));
        } else {
            check!(value.value.checked()? > 0. && value.value.checked()? < 3.);
        }
        check_eq!(snapshot.peak_at(RuleIndex::new(0).checked()?, 1100), Some(3.));
        check_eq!(snapshot.sensor(SensorId::Boost).history().duration_seconds(), 30);
        check!(owner.ingest_batch(samples(3.), 1200));
        let active = owner.snapshot();
        let rule = RuleIndex::new(0).checked()?;
        check_eq!(active.rule_status_at(rule, 1200), Status::Active);
        check!(active.warning_eligibility(rule, 1200).latched);
        check_eq!(
            owner
                .apply_warning_command(
                    WarningCommand {
                        request_id: 1,
                        run_id: active.warning_run_id().checked()?,
                        observed_event_serial: active.warning_event_serial(),
                        rules: 1,
                    },
                    1200
                )
                .accepted,
            1
        );
        let acknowledged = owner.snapshot().warning_eligibility(rule, 1200);
        check!(
            acknowledged.acknowledged && acknowledged.attention_gate == Attention::Snoozed && acknowledged.visible()
        );

        Ok(())
    }

    #[test]
    /// Accepted settings survive persistence, JSON and boot binary into shared runtime; corrupt boot bytes atomically
    /// fall back to defaults.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn ordinary_exports_and_persisted_envelope_reach_current_boot_and_advanced_runtime() -> Result<(), String> {
        let mut config = default_config();
        config.history_seconds[0] = 30;
        config.reduced_motion = true;
        config.led.normal.kind = LedPatternKind::Breathe;
        let w = config.widgets.first_mut().checked()?;
        w.advanced.readout = Readout::Psi;
        w.advanced.smoothing_ms = 5000;
        w.advanced.peak_mode = PeakSelection::Maximum;
        w.advanced.peak_hold_ms = 60000;
        w.warning.enabled = true;
        w.warning.mode = LimitMode::OutsideWindow;
        w.warning.trigger = -0.5;
        w.warning.clear = 0.;
        w.warning.advanced.clear_high = 1.;
        w.warning.advanced.trigger_high = 2.;
        w.warning.advanced.latch = true;
        w.warning.advanced.snooze_s = 5;
        w.warning.on_ms = 100;
        config.controls.screens[0].buttons[0].tap = ControlAction::AcknowledgeWarnings;
        let mut editor = Editor::new(config).checked()?;
        let saved = editor.begin_save().checked()?;
        let restored = Editor::from_saved_state(saved.json().as_bytes()).checked()?;
        check_eq!(restored.preview(), editor.preview());
        check!(!restored.export_json().checked()?.contains('\n'));
        exercise_runtime(restored.preview())?;
        exercise_runtime(&from_json_bytes(restored.export_json().checked()?.as_bytes()).checked()?)?;
        let binary = restored.export_binary().checked()?;
        let mut slot = ConfigSlot::new();
        let boot = slot.load_at_boot(&binary);
        check_eq!(boot.fault, None);
        exercise_runtime(&boot.config)?;
        let mut animated = boot.config.config().clone();
        animated.reduced_motion = false;
        exercise_runtime(&validate(animated).checked()?)?;
        // A corrupt new image atomically replaces every advanced option with defaults.
        let fallback = slot.load_at_boot(b"invalid image");
        check!(fallback.fault.is_some());
        check_eq!(fallback.config.config(), &default_config());
        let owner = AcquisitionModel::demo_configured(&fallback.config);
        check!(ptr_eq(owner.configuration().checked()?, &raw const fallback.config));

        Ok(())
    }

    #[test]
    /// Frozen v1-v3 JSON/EAV imports migrate through saved envelopes to current default bytes and admitted boot
    /// acquisition.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn all_supported_legacy_json_and_binary_inputs_reach_current_boot_with_defaults() -> Result<(), String> {
        for (format, bytes) in [
            (
                ImportFormat::Json,
                include_bytes!("../../crates/dashboard-config/tests/fixtures/v1-default.json").as_slice(),
            ),
            (
                ImportFormat::Json,
                include_bytes!("../../crates/dashboard-config/tests/fixtures/v2-default.json").as_slice(),
            ),
            (
                ImportFormat::Json,
                include_bytes!("../../crates/dashboard-config/tests/fixtures/v3-default.json").as_slice(),
            ),
            (
                ImportFormat::Binary,
                include_bytes!("../../crates/dashboard-config/tests/fixtures/v1-default.eav").as_slice(),
            ),
            (
                ImportFormat::Binary,
                include_bytes!("../../crates/dashboard-config/tests/fixtures/v2-default.eav").as_slice(),
            ),
            (
                ImportFormat::Binary,
                include_bytes!("../../crates/dashboard-config/tests/fixtures/v3-default.eav").as_slice(),
            ),
        ] {
            let mut editor = Editor::try_default().checked()?;
            let import = editor.begin_import().checked()?;
            check_eq!(editor.complete_import(import, format, bytes), Ok(editor.revision()));
            let save = editor.begin_save().checked()?;
            let restored = Editor::from_saved_state(save.json().as_bytes()).checked()?;
            let binary = restored.export_binary().checked()?;
            check_eq!(&binary, include_bytes!("../../configs/default.eav"));
            let mut slot = ConfigSlot::new();
            let boot = slot.load_at_boot(&binary);
            check_eq!(boot.fault, None);
            check_eq!(boot.config.config(), &default_config());
            let mut owner = AcquisitionModel::demo_configured(&boot.config);
            check!(owner.ingest_batch([1., 90., 95., 80., 30., 700., 13.8, 1.], 1000));
            check_eq!(owner.snapshot().value_at(SensorId::Boost, 1000), Some(1.));
        }
        Ok(())
    }
}
