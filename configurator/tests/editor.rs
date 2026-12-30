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
//! Editor transaction, repair, identity, migration and serialization regressions.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Editor transaction, repair, identity, migration and serialization regressions.
    use core::cmp::Ordering;

    use dashboard_configurator::config::*;
    use dashboard_configurator::diagnostic::collect_candidate;
    use dashboard_configurator::editor::*;

    use super::fixture_checks::{Checked as _, check, check_eq};

    #[test]
    /// Accepted configuration identity advances on canonical transitions, including undo/redo back to old bytes, and is
    /// unique to its editor owner.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn accepted_configuration_key_tracks_canonical_transitions_instead_of_current_content() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let first = editor.accepted_config_key();
        let bytes = editor.export_binary().checked()?;
        check_eq!(editor.apply(Edit::SetReducedMotion(true)), Ok(editor.revision()));
        let second = editor.accepted_config_key();
        check!(first != second);
        check_eq!(editor.apply(Edit::SetReducedMotion(false)), Ok(editor.revision()));
        check_eq!(editor.export_binary().checked()?, bytes);
        check!(editor.accepted_config_key() != first);
        let third = editor.accepted_config_key();
        check_eq!(editor.undo(), Ok(editor.revision()));
        check!(editor.accepted_config_key() != second);
        check!(editor.accepted_config_key() != third);
        let undone = editor.accepted_config_key();
        check_eq!(editor.redo(), Ok(editor.revision()));
        check!(editor.accepted_config_key() != undone);
        check!(editor.accepted_config_key() != first);
        check!(Editor::try_default().checked()?.accepted_config_key() != first);
        Ok(())
    }

    #[test]
    /// Selection, rejected/discarded drafts and equal-content imports can advance editor revisions without changing
    /// accepted configuration identity.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn accepted_configuration_key_ignores_selection_noop_import_and_repaired_draft_activity() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let first = editor.accepted_config_key();
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(1),
            }),
            Ok(editor.revision())
        );
        check_eq!(editor.accepted_config_key(), first);
        let accepted = editor.accepted_revision();
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::ViewName(1), String::new()),
            Ok(editor.revision())
        );
        check!(editor.revision() != accepted);
        check_eq!(editor.accepted_revision(), accepted);
        check_eq!(editor.accepted_config_key(), first);
        check_eq!(editor.discard_raw(), Ok(editor.revision()));
        check_eq!(editor.accepted_revision(), editor.revision());
        check_eq!(editor.accepted_config_key(), first);
        let json = editor.export_json().checked()?;
        let old = editor.accepted_revision();
        let import = editor.begin_import().checked()?;
        check_eq!(
            editor.complete_import(import, ImportFormat::Json, json.as_bytes()),
            Ok(editor.revision())
        );
        check!(editor.accepted_revision() != old);
        check_eq!(editor.accepted_config_key(), first);
        // Import changes persisted selection alone and adds a history entry.
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.selection().widget, Some(1));
        check_eq!(editor.accepted_config_key(), first);
        check_eq!(editor.redo(), Ok(editor.revision()));
        check_eq!(editor.accepted_config_key(), first);
        Ok(())
    }

    #[test]
    /// JSON import preserves negative zero and changes canonical configuration identity despite floating-point numeric
    /// equality.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn signed_zero_import_changes_configuration_key_and_keeps_canonical_bytes() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let before = editor.accepted_config_key();
        let mut config = editor.preview().config().clone();
        config.widgets.first_mut().checked()?.advanced.reference = -0.0;
        let text = serde_json::to_string(&config).checked()?;
        let import = editor.begin_import().checked()?;
        check_eq!(
            editor.complete_import(import, ImportFormat::Json, text.as_bytes()),
            Ok(editor.revision())
        );
        check!(
            editor
                .preview()
                .config()
                .widgets
                .first()
                .checked()?
                .advanced
                .reference
                .is_sign_negative()
        );
        check!(editor.accepted_config_key() != before);
        Ok(())
    }

    #[test]
    /// Read-only inspection leaves active pointer/import ownership intact and snapshot admission reports that actual
    /// blocker.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn snapshot_admission_reports_actual_pointer_and_import_blockers() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let mut invalid = default_config();
        invalid.widgets.first_mut().checked()?.label.clear();
        let location = collect_candidate(&invalid).issues.first().checked()?.location;
        let pointer = editor.begin_pointer(1, PointerTarget::Widget(1)).checked()?;
        let target = editor.inspection_target(location).checked()?;
        check_eq!(editor.inspect(target).checked()?.widget_index, Some(0));
        check_eq!(editor.active_pointer(), Some(pointer));
        check_eq!(editor.action_readiness().block, Some(ActionBlock::PointerActive));
        check_eq!(editor.export_json(), Err(EditorError::PointerActive));
        check!(matches!(editor.begin_save(), Err(EditorError::PointerActive)));
        editor.cancel_pointer(pointer).checked()?;
        let import = editor.begin_import().checked()?;
        let inspected = editor.inspection_target(location).checked()?;
        check_eq!(editor.inspect(inspected).checked()?.widget_index, Some(0));
        check!(editor.import_is_current(import));
        check_eq!(editor.action_readiness().block, Some(ActionBlock::ImportPending));
        check_eq!(editor.export_binary(), Err(EditorError::ImportPending));
        check!(matches!(editor.begin_save(), Err(EditorError::ImportPending)));
        editor.cancel_import(import).checked()?;
        check_eq!(editor.action_readiness().block, None);
        check!(editor.export_binary().is_ok());
        Ok(())
    }

    #[test]
    /// Graph repair controls remain available through style changes or graph disabling; full repair commits the
    /// accumulated draft once.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn review_widget_repair_visibility_keeps_graph_fields_across_style_and_graph_disable() -> Result<(), String> {
        let fields = [WidgetField::GraphMinimum, WidgetField::GraphMaximum];
        let mut config = default_config();
        config.widgets.truncate(1);
        config.widgets.first_mut().checked()?.display.graph = true;
        let (min, max) = Channel::Boost.domain();
        config.widgets.first_mut().checked()?.display.graph_range = GraphRange::Fixed { min, max };
        let mut editor = Editor::new(config).checked()?;
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(1),
            }),
            Ok(editor.revision())
        );
        let original = editor.preview().clone();
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(1, WidgetField::GraphMinimum),
                "bad".into(),
            ),
            Ok(editor.revision())
        );
        check!(editor.widget_fields_need_repair(1, &fields, Field::GraphRange));
        let mut w = editor.editing_config().widgets.first().checked()?.clone();
        w.gauge.kind = GaugeKind::Horizontal;
        w.display.graph = false;
        check!(editor.apply(Edit::UpdateWidget(w)).is_err());
        check_eq!(
            editor.editing_config().widgets.first().checked()?.gauge.kind,
            GaugeKind::Horizontal
        );
        check!(!editor.editing_config().widgets.first().checked()?.display.graph);
        check!(editor.widget_fields_need_repair(1, &fields, Field::GraphRange));
        check!(!editor.widget_fields_need_repair(2, &fields, Field::GraphRange));
        check_eq!(editor.preview(), &original);
        check_eq!(editor.history_len(), (0, 0));
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(1, WidgetField::GraphMinimum),
                "-0.4".into(),
            ),
            Ok(editor.revision())
        );
        check!(!editor.has_invalid_draft());
        check!(!editor.widget_fields_need_repair(1, &fields, Field::GraphRange));
        check_eq!(editor.history_len(), (1, 0));
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.preview(), &original);

        Ok(())
    }

    #[test]
    /// Typed invalid gauge, graph and warning values expose the correct repair controls even without retained raw text.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn review_widget_repair_visibility_reveals_inactive_typed_errors_without_raw_text() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(1),
            }),
            Ok(editor.revision())
        );
        let mut w = editor.editing_config().widgets.first().checked()?.clone();
        w.gauge.min = f32::NAN;
        check!(editor.apply(Edit::UpdateWidget(w)).is_err());
        check!(editor.raw_fields().is_empty());
        check!(editor.widget_fields_need_repair(
            1,
            &[WidgetField::GaugeMinimum, WidgetField::GaugeMaximum],
            Field::GaugeRange
        ));
        check!(!editor.widget_fields_need_repair(
            1,
            &[WidgetField::GraphMinimum, WidgetField::GraphMaximum],
            Field::GraphRange
        ));
        check_eq!(editor.discard_raw(), Ok(editor.revision()));
        let mut gauge_widget = editor.editing_config().widgets.first().checked()?.clone();
        gauge_widget.gauge.kind = GaugeKind::Horizontal;
        gauge_widget.display.graph_range = GraphRange::Fixed { min: 2., max: 1. };
        check!(editor.apply(Edit::UpdateWidget(gauge_widget)).is_err());
        check!(editor.raw_fields().is_empty());
        check!(editor.widget_fields_need_repair(
            1,
            &[WidgetField::GraphMinimum, WidgetField::GraphMaximum],
            Field::GraphRange
        ));
        check!(!editor.widget_fields_need_repair(
            2,
            &[WidgetField::GraphMinimum, WidgetField::GraphMaximum],
            Field::GraphRange
        ));
        check_eq!(editor.discard_raw(), Ok(editor.revision()));
        let mut load_widget = editor.editing_config().widgets.first().checked()?.clone();
        load_widget.warning.min_load_percent = 101.;
        check!(editor.apply(Edit::UpdateWidget(load_widget)).is_err());
        check!(editor.raw_fields().is_empty());
        check!(editor.widget_fields_need_repair(1, &[WidgetField::WarningLoad], Field::WarningLoad));
        Ok(())
    }

    #[test]
    /// Disabling a warning cannot hide its invalid raw timing; repairing the value admits the combined edit once.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn review_disabling_warning_keeps_its_retained_raw_fields_repairable() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(1),
            }),
            Ok(editor.revision())
        );
        let mut w = editor.editing_config().widgets.first().checked()?.clone();
        w.warning.enabled = true;
        check_eq!(editor.apply(Edit::UpdateWidget(w)), Ok(editor.revision()));
        let original = editor.preview().clone();
        let history = editor.history_len();
        let field = RawField::Widget(1, WidgetField::WarningOn);
        check_eq!(
            editor.set_raw(editor.field_token(), field, "bad".into()),
            Ok(editor.revision())
        );
        let mut disabled_warning = editor.editing_config().widgets.first().checked()?.clone();
        disabled_warning.warning.enabled = false;
        check!(editor.apply(Edit::UpdateWidget(disabled_warning)).is_err());
        check!(!editor.editing_config().widgets.first().checked()?.warning.enabled);
        check_eq!(editor.raw_fields().first().checked()?.text, "bad");
        check!(editor.widget_fields_need_repair(1, &[WidgetField::WarningOn], Field::WarningOn));
        check_eq!(editor.preview(), &original);
        check_eq!(editor.history_len(), history);
        check_eq!(
            editor.set_raw(editor.field_token(), field, "1000".into()),
            Ok(editor.revision())
        );
        check!(!editor.has_invalid_draft());
        check!(!editor.preview().config().widgets.first().checked()?.warning.enabled);
        check_eq!(editor.history_len().0, history.0 + 1);
        Ok(())
    }

    #[test]
    /// Battery window-to-direct warning transitions restore correct hysteresis polarity, clear unused high bounds and
    /// remain individually undoable.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn review_battery_window_restores_both_direct_polarities_atomically() -> Result<(), String> {
        for window in [LimitMode::OutsideWindow, LimitMode::InsideWindow] {
            for direct in [LimitMode::High, LimitMode::Low] {
                let mut config = default_config();
                config.widgets.clear();
                config
                    .widgets
                    .push(default_widget(
                        Channel::Battery,
                        1,
                        1,
                        Placement {
                            column: 0,
                            row: 0,
                            span: Span::OneByOne,
                        },
                    ))
                    .checked()?;
                let mut editor = Editor::new(config).checked()?;
                let original = editor.preview().clone();
                check_eq!(
                    editor.apply(Edit::SetWarningMode { id: 1, mode: window }),
                    Ok(editor.revision())
                );
                let windowed = editor.preview().clone();
                let stale = editor.field_token();
                check_eq!(
                    editor.apply_if_current(stale, Edit::SetWarningMode { id: 1, mode: direct }),
                    Ok(editor.revision())
                );
                let w = &editor.preview().config().widgets.first().checked()?.warning;
                check_eq!(
                    (w.trigger, w.clear),
                    if direct == LimitMode::Low {
                        (11.5, 12.)
                    } else {
                        (12., 11.5)
                    }
                );
                check_eq!(w.mode, direct);
                check_eq!(w.advanced.trigger_high.to_bits(), 0);
                check_eq!(w.advanced.clear_high.to_bits(), 0);
                check_eq!(editor.history_len(), (2, 0));
                check_eq!(
                    editor.apply_if_current(stale, Edit::SetWarningMode { id: 1, mode: window }),
                    Err(EditorError::StaleToken)
                );
                check_eq!(editor.undo(), Ok(editor.revision()));
                check_eq!(editor.preview(), &windowed);
                check_eq!(editor.undo(), Ok(editor.revision()));
                check_eq!(editor.preview(), &original);
                check_eq!(editor.redo(), Ok(editor.revision()));
                check_eq!(editor.redo(), Ok(editor.revision()));
                check_eq!(
                    editor.preview().config().widgets.first().checked()?.warning.mode,
                    direct
                );
            }
        }

        Ok(())
    }

    #[test]
    /// Fixed-range raw errors prevent switching their parent to Auto until repaired, without advancing revision on
    /// rejected parent changes.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn review_fixed_graph_raw_fields_keep_their_parent_and_repair_path() -> Result<(), String> {
        for (field, text) in [(WidgetField::GraphMinimum, "-0.4"), (WidgetField::GraphMaximum, "4.4")] {
            let mut config = default_config();
            config.widgets.truncate(1);
            let (min, max) = Channel::Boost.domain();
            config.widgets.first_mut().checked()?.display.graph_range = GraphRange::Fixed { min, max };
            let mut editor = Editor::new(config).checked()?;
            check_eq!(
                editor.select(Selection {
                    view: 1,
                    widget: Some(1),
                }),
                Ok(editor.revision())
            );
            let original = editor.preview().clone();
            let old = editor.field_token();
            let raw = RawField::Widget(1, field);
            check_eq!(editor.set_raw(old, raw, "bad".into()), Ok(editor.revision()));
            let invalid = editor.field_token();
            let rev = editor.revision();
            let history = editor.history_len();
            let mut attempted = editor.editing_config().widgets.first().checked()?.clone();
            attempted.display.graph_range = GraphRange::Auto;
            check_eq!(
                editor.apply_if_current(invalid, Edit::UpdateWidget(attempted.clone())),
                Err(EditorError::RepairFieldFirst(raw))
            );
            check_eq!(
                editor.editing_config().widgets.first().checked()?.display.graph_range,
                GraphRange::Fixed { min, max },
                "transition must not hide the retained field"
            );
            check_eq!(editor.raw_fields().first().checked()?.field, raw);
            check_eq!(editor.raw_fields().first().checked()?.text, "bad");
            check_eq!(editor.revision(), rev);
            check_eq!(editor.history_len(), history);
            check_eq!(editor.preview(), &original);
            check_eq!(
                editor.apply_if_current(old, Edit::UpdateWidget(attempted.clone())),
                Err(EditorError::StaleToken)
            );
            check_eq!(
                editor.set_raw(editor.field_token(), raw, text.into()),
                Ok(editor.revision())
            );
            check_eq!(editor.history_len().0, history.0 + 1);
            check!(!editor.has_invalid_draft());
            let repaired = editor.preview().clone();
            check_eq!(
                editor.apply_if_current(invalid, Edit::UpdateWidget(attempted)),
                Err(EditorError::StaleToken)
            );
            let mut w = editor.editing_config().widgets.first().checked()?.clone();
            w.display.graph_range = GraphRange::Auto;
            check_eq!(editor.apply(Edit::UpdateWidget(w)), Ok(editor.revision()));
            check_eq!(editor.undo(), Ok(editor.revision()));
            check_eq!(editor.preview(), &repaired);
            check_eq!(editor.undo(), Ok(editor.revision()));
            check_eq!(editor.preview(), &original);
        }

        Ok(())
    }

    #[test]
    /// Fuel variant changes cannot remove retained invalid fields; all pending repairs commit together and retire old
    /// callbacks.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn review_fuel_raw_fields_keep_their_variant_and_commit_complete_repairs_once() -> Result<(), String> {
        let mut common = Blend::illustrative();
        common.density_reference = DensityReference::CommonCelsius(20.);
        let mut unknown = common;
        unknown.density_reference = DensityReference::UnknownAssumed;
        for (fuel, field, replacement, text) in [
            (
                Fuel::Stoichiometric { ratio: 14.7 },
                FuelField::Ratio,
                Fuel::EquivalentGasoline,
                "14.5",
            ),
            (
                Fuel::ethanol_blend(Blend::illustrative()),
                FuelField::Percent,
                Fuel::Stoichiometric { ratio: 14.7 },
                "10",
            ),
            (
                Fuel::ethanol_blend(common),
                FuelField::ReferenceCelsius,
                Fuel::ethanol_blend(unknown),
                "21",
            ),
        ] {
            let mut config = default_config();
            config.fuel = fuel;
            let mut editor = Editor::new(config).checked()?;
            let original = editor.preview().clone();
            let old = editor.field_token();
            let raw = RawField::Fuel(field);
            check_eq!(editor.set_raw(old, raw, "bad".into()), Ok(editor.revision()));
            check_eq!(
                editor.set_raw(editor.field_token(), RawField::WarningPageMilliseconds, "bad".into()),
                Ok(editor.revision())
            );
            let invalid = editor.field_token();
            let rev = editor.revision();
            check_eq!(
                editor.apply_if_current(invalid, Edit::SetFuel(replacement)),
                Err(EditorError::RepairFieldFirst(raw))
            );
            check_eq!(
                editor.editing_config().fuel,
                fuel,
                "transition must not hide the retained fuel field"
            );
            check_eq!(editor.revision(), rev);
            check_eq!(editor.history_len(), (0, 0));
            check_eq!(editor.preview(), &original);
            check_eq!(editor.raw_fields().len(), 2);
            check_eq!(editor.raw_fields().first().checked()?.text, "bad");
            check_eq!(
                editor.apply_if_current(old, Edit::SetFuel(replacement)),
                Err(EditorError::StaleToken)
            );
            check_eq!(
                editor.set_raw(editor.field_token(), raw, text.into()),
                Ok(editor.revision())
            );
            check_eq!(editor.raw_fields().get(1).checked()?.text, "bad");
            check!(editor.has_invalid_draft());
            check_eq!(editor.history_len(), (0, 0));
            check_eq!(
                editor.set_raw(editor.field_token(), RawField::WarningPageMilliseconds, "2500".into()),
                Ok(editor.revision())
            );
            check!(!editor.has_invalid_draft());
            check_eq!(editor.history_len(), (1, 0));
            let repaired = editor.preview().clone();
            check_eq!(
                editor.apply_if_current(invalid, Edit::SetFuel(replacement)),
                Err(EditorError::StaleToken)
            );
            check_eq!(editor.apply(Edit::SetFuel(replacement)), Ok(editor.revision()));
            check_eq!(editor.undo(), Ok(editor.revision()));
            check_eq!(editor.preview(), &repaired);
            check_eq!(editor.undo(), Ok(editor.revision()));
            check_eq!(editor.preview(), &original);
        }

        Ok(())
    }

    #[test]
    /// Typing into a nonexistent band field fails before creating raw state or advancing revision.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn raw_band_targets_must_exist_before_accepting_the_keystroke() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(1),
            }),
            Ok(editor.revision())
        );
        let rev = editor.revision();
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(1, WidgetField::BandMinimum(3)),
                "1".into()
            ),
            Err(EditorError::FieldUnavailable)
        );
        check_eq!(editor.revision(), rev);
        check!(editor.raw_fields().is_empty());
        Ok(())
    }

    #[test]
    /// Band deletion remaps remaining raw fields, timing repairs preserve combined edits, and accepted global changes
    /// retire async work.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn advanced_raw_fields_globals_and_band_removal_preserve_atomic_history() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(1),
            }),
            Ok(editor.revision())
        );
        let mut w = editor.preview().config().widgets.first().checked()?.clone();
        w.advanced
            .set_bands(&[
                Band::new(0., 1., w.colors.gauge, "ONE").checked()?,
                Band::new(1., 2., w.colors.gauge, "TWO").checked()?,
            ])
            .checked()?;
        check_eq!(editor.apply(Edit::UpdateWidget(w)), Ok(editor.revision()));
        let before = editor.preview().clone();
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(1, WidgetField::BandMinimum(0)),
                "bad".into(),
            ),
            Ok(editor.revision())
        );
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(1, WidgetField::BandLabel(1)),
                "EDIT".into(),
            ),
            Ok(editor.revision())
        );
        check_eq!(
            editor.apply(Edit::RemoveBand { id: 1, index: 0 }),
            Ok(editor.revision())
        );
        check_eq!(
            editor
                .preview()
                .config()
                .widgets
                .first()
                .checked()?
                .advanced
                .bands()
                .first()
                .checked()?
                .label(),
            "EDIT"
        );
        check!(!editor.has_invalid_draft());
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.preview(), &before);
        check_eq!(editor.redo(), Ok(editor.revision()));
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(1, WidgetField::SmoothingMilliseconds),
                "1".into(),
            ),
            Ok(editor.revision())
        );
        check!(editor.has_invalid_draft());
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(1, WidgetField::SmoothingMilliseconds),
                "750".into(),
            ),
            Ok(editor.revision())
        );
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(1, WidgetField::PeakHoldMilliseconds),
                "1000".into(),
            ),
            Ok(editor.revision())
        );
        let trigger = editor.preview().config().widgets.first().checked()?.warning.trigger;
        let mut psi_widget = editor.preview().config().widgets.first().checked()?.clone();
        psi_widget.advanced.readout = Readout::Psi;
        check_eq!(editor.apply(Edit::UpdateWidget(psi_widget)), Ok(editor.revision()));
        check_eq!(
            (editor.preview().config().widgets.first().checked()?.warning.trigger).partial_cmp(&(trigger)),
            Some(Ordering::Equal)
        );
        check_eq!(
            editor.apply(Edit::SetHistory {
                channel: Channel::Boost,
                seconds: 30,
            }),
            Ok(editor.revision())
        );
        check_eq!(editor.apply(Edit::SetReducedMotion(true)), Ok(editor.revision()));
        check_led_history(&mut editor)?;
        Ok(())
    }

    #[test]
    /// A fourth band is rejected atomically; view duplication copies accepted advanced settings under fresh widget IDs.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn fourth_band_rejection_does_not_mutate_widget_or_editor_and_duplicates_copy_settings() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let mut w = editor.preview().config().widgets.first().checked()?.clone();
        w.advanced.smoothing_ms = 250;
        let bands = [
            Band::new(0., 1., w.colors.gauge, "ONE").checked()?,
            Band::new(1., 2., w.colors.gauge, "TWO").checked()?,
            Band::new(2., 3., w.colors.gauge, "THREE").checked()?,
        ];
        w.advanced.set_bands(&bands).checked()?;
        let unchanged = w.advanced;
        let four = [bands[0], bands[1], bands[2], bands[2]];
        check_eq!(w.advanced.set_bands(&four).err().checked()?.field, Field::BandCount);
        check_eq!(w.advanced, unchanged);
        check_eq!(editor.apply(Edit::UpdateWidget(w)), Ok(editor.revision()));
        check_eq!(
            editor.apply(Edit::DuplicateView {
                id: 1,
                name: "COPY".into(),
            }),
            Ok(editor.revision())
        );
        let config = editor.preview().config();
        let copy = config
            .widgets
            .iter()
            .find(|candidate| candidate.view == editor.selection().view && candidate.channel == WidgetChannel::Boost)
            .checked()?;
        check!(copy.id != 1);
        check_eq!(copy.advanced, unchanged);
        Ok(())
    }

    #[test]
    /// Window mode presets and return to direct thresholds each form one reversible transaction with unused bounds
    /// cleared.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn advanced_window_mode_presets_switch_and_undo_as_one_operation() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let original = editor.preview().clone();
        check_eq!(
            editor.apply(Edit::SetWarningMode {
                id: 1,
                mode: LimitMode::OutsideWindow,
            }),
            Ok(editor.revision())
        );
        check_eq!(
            editor.preview().config().widgets.first().checked()?.warning.mode,
            LimitMode::OutsideWindow
        );
        check_eq!(
            editor.apply(Edit::SetWarningMode {
                id: 1,
                mode: LimitMode::InsideWindow,
            }),
            Ok(editor.revision())
        );
        check_eq!(
            editor.apply(Edit::SetWarningMode {
                id: 1,
                mode: LimitMode::High,
            }),
            Ok(editor.revision())
        );
        check_eq!(
            editor
                .preview()
                .config()
                .widgets
                .first()
                .checked()?
                .warning
                .advanced
                .trigger_high
                .to_bits(),
            0
        );
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.preview(), &original);
        Ok(())
    }

    #[test]
    /// Typed repairs can resolve retained advanced errors while unrelated raw text remains intact until repaired.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn advanced_rejected_widget_repairs_atomically_without_losing_raw_text() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(1),
            }),
            Ok(editor.revision())
        );
        let before = editor.preview().clone();
        let history = editor.history_len();
        let mut w = before.config().widgets.first().checked()?.clone();
        w.advanced.reference_mode = ReferenceMode::Manual;
        w.advanced.reference = 999.;
        check!(editor.apply(Edit::UpdateWidget(w)).is_err());
        check_eq!(editor.preview(), &before);
        let mut manual_widget = editor.editing_config().widgets.first().checked()?.clone();
        manual_widget.advanced.reference_mode = ReferenceMode::Off;
        check_eq!(editor.apply(Edit::UpdateWidget(manual_widget)), Ok(editor.revision()));
        check!(!editor.has_invalid_draft());
        check_eq!(editor.history_len().0, history.0 + 1);
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.preview(), &before);
        check_eq!(editor.redo(), Ok(editor.revision()));
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(1, WidgetField::GaugeMinimum),
                "oops".into(),
            ),
            Ok(editor.revision())
        );
        let mut kpa_widget = editor.editing_config().widgets.first().checked()?.clone();
        kpa_widget.advanced.readout = Readout::Kpa;
        check!(editor.apply(Edit::UpdateWidget(kpa_widget)).is_err());
        check_eq!(editor.raw_fields().first().checked()?.text, "oops");
        check_eq!(
            editor.editing_config().widgets.first().checked()?.advanced.readout,
            Readout::Kpa
        );
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(1, WidgetField::GaugeMinimum),
                "-0.5".into(),
            ),
            Ok(editor.revision())
        );
        check_eq!(
            editor.preview().config().widgets.first().checked()?.advanced.readout,
            Readout::Kpa
        );
        Ok(())
    }

    #[test]
    /// A retained latch error accepts numeric repair and commits once controls provide a reachable acknowledgment
    /// route.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn typed_warning_failure_can_be_repaired_with_a_new_numeric_field() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(1),
            }),
            Ok(editor.revision())
        );
        let mut w = editor.preview().config().widgets.first().checked()?.clone();
        w.warning.enabled = true;
        w.warning.advanced.latch = true;
        check!(editor.apply(Edit::UpdateWidget(w)).is_err());
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(1, WidgetField::WarningOn),
                "100".into(),
            ),
            Ok(editor.revision())
        );
        let mut controls = editor.editing_config().controls;
        controls.screens[0].buttons[0].tap = ControlAction::AcknowledgeWarnings;
        check_eq!(editor.apply(Edit::SetControls(controls)), Ok(editor.revision()));
        check!(
            editor
                .preview()
                .config()
                .widgets
                .first()
                .checked()?
                .warning
                .advanced
                .latch
        );
        check_eq!(editor.preview().config().widgets.first().checked()?.warning.on_ms, 100);
        Ok(())
    }

    #[test]
    /// The frozen v1 saved envelope migrates its schema while retaining custom label and widget selection.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn saved_v1_migrates_layout_labels_and_selection_without_changing_boot_view() -> Result<(), String> {
        let mut config: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../crates/dashboard-config/tests/fixtures/v1-default.json"
        ))
        .checked()?;
        *config
            .get_mut("widgets")
            .checked()?
            .get_mut(0)
            .checked()?
            .get_mut("label")
            .checked()? = "MY BOOST".into();
        let saved =
            serde_json::json!({"editor_version":1_i32,"selected_view":1_i32,"selected_widget":1_i32,"config":config});
        let editor = Editor::from_saved_state(&serde_json::to_vec(&saved).checked()?).checked()?;
        check_eq!(editor.preview().config().version, VERSION);
        check_eq!(editor.selection().widget, Some(1));
        check_eq!(editor.preview().config().widgets.first().checked()?.label, "MY BOOST");
        check_eq!(
            editor.preview().config().widgets.first().checked()?.gauge,
            Gauge::for_channel(Channel::Boost)
        );

        Ok(())
    }

    #[test]
    /// Nonfinite gauge limits remain diagnostic-only until a valid raw repair restores export.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn invalid_gauge_limits_are_visible_repairable_and_never_exported() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(1),
            }),
            Ok(editor.revision())
        );
        let mut widget = editor.preview().config().widgets.first().checked()?.clone();
        widget.gauge.kind = GaugeKind::Circular;
        check_eq!(editor.apply(Edit::UpdateWidget(widget)), Ok(editor.revision()));
        let token = editor.field_token();
        check_eq!(
            editor.set_raw(token, RawField::Widget(1, WidgetField::GaugeMinimum), "NaN".into()),
            Ok(editor.revision())
        );
        check!(editor.export_binary().is_err());
        check!(editor.diagnostic().is_some());
        let updated_token = editor.field_token();
        check_eq!(
            editor.set_raw(
                updated_token,
                RawField::Widget(1, WidgetField::GaugeMinimum),
                "-0.5".into()
            ),
            Ok(editor.revision())
        );
        check!(!editor.has_invalid_draft());
        check_eq!(
            (editor.preview().config().widgets.first().checked()?.gauge.min).partial_cmp(&(-0.5)),
            Some(Ordering::Equal)
        );
        Ok(())
    }

    #[test]
    /// High/Low transitions swap trigger and clear thresholds reversibly; an unsupported lambda mode preserves accepted
    /// state.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn warning_direction_changes_preserve_hysteresis_and_undo_atomically() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        for id in [1, 3, 5, 8] {
            let original = editor
                .preview()
                .config()
                .widgets
                .iter()
                .find(|w| w.id == id)
                .checked()?
                .warning
                .clone();
            let mode = match original.mode {
                LimitMode::High => LimitMode::Low,
                LimitMode::Low => LimitMode::High,
                LimitMode::LambdaDeviation | LimitMode::OutsideWindow | LimitMode::InsideWindow => continue,
            };
            check_eq!(editor.apply(Edit::SetWarningMode { id, mode }), Ok(editor.revision()));
            let changed = editor
                .preview()
                .config()
                .widgets
                .iter()
                .find(|w| w.id == id)
                .checked()?
                .warning
                .clone();
            check_eq!(changed.mode, mode);
            check_eq!((changed.trigger, changed.clear), (original.clear, original.trigger));
            check_eq!(editor.undo(), Ok(editor.revision()));
            check_eq!(
                editor
                    .preview()
                    .config()
                    .widgets
                    .iter()
                    .find(|w| w.id == id)
                    .checked()?
                    .warning,
                original
            );
        }
        let before = editor.preview().clone();
        check!(
            editor
                .apply(Edit::SetWarningMode {
                    id: 1,
                    mode: LimitMode::LambdaDeviation
                })
                .is_err()
        );
        check_eq!(editor.preview(), &before);
        Ok(())
    }

    /// Returns a validated default editor with no widgets; returns an error if the fixture configuration is rejected.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn empty() -> Result<Editor, String> {
        let mut config = default_config();
        config.widgets.clear();
        Editor::new(config).checked()
    }

    /// Returns a placement with zero-based cell `column` and `row` and requested `span`, without validating bounds.
    fn placement(
        column: u8,
        row: u8,
        span: Span,
    ) -> Placement {
        Placement { column, row, span }
    }

    /// Adds an Oil widget to the selected view in `editor` at cell `column`/`row` with `span`; returns its selected ID
    /// and returns an error on failed admission.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn add(
        editor: &mut Editor,
        column: u8,
        row: u8,
        span: Span,
    ) -> Result<u16, String> {
        check_eq!(
            editor.apply(Edit::AddWidget {
                view: editor.selection().view,
                channel: Channel::Oil.into(),
                placement: placement(column, row, span),
            }),
            Ok(editor.revision())
        );
        editor.selection().widget.checked()
    }

    #[test]
    /// Invalid placement retains a repairable draft and retires callbacks while preserving accepted bytes/history;
    /// discard restores accepted selection.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn rejected_move_and_resize_preserve_document_but_retire_callbacks_and_block_export() -> Result<(), String> {
        let mut editor = empty()?;
        let first = add(&mut editor, 0, 0, Span::OneByOne)?;
        check_eq!(Some(add(&mut editor, 1, 0, Span::OneByOne)?), editor.selection().widget);
        let before = editor.preview().clone();
        let selection = editor.selection();
        let history = editor.history_len();
        for edit in [
            Edit::MoveWidget {
                id: first,
                view: 1,
                column: 1,
                row: 0,
            },
            Edit::ResizeWidget {
                id: first,
                span: Span::TwoByOne,
            },
            Edit::MoveWidget {
                id: first,
                view: 1,
                column: u8::MAX,
                row: 0,
            },
        ] {
            let revision = editor.revision();
            let token = editor.field_token();
            check!(matches!(editor.apply(edit), Err(EditorError::Validation(_))));
            check_eq!(editor.preview(), &before);
            check!(
                editor
                    .editing_config()
                    .widgets
                    .iter()
                    .any(|w| Some(w.id) == editor.selection().widget)
            );
            check!(editor.revision() != revision);
            check_eq!(editor.history_len(), history);
            check!(editor.has_invalid_draft());
            check_eq!(editor.export_json(), Err(EditorError::InvalidDraft));
            check_eq!(editor.export_binary(), Err(EditorError::InvalidDraft));
            check!(matches!(editor.begin_save(), Err(EditorError::InvalidDraft)));
            check_eq!(
                editor.apply_if_current(token, Edit::DeleteWidget(first)),
                Err(EditorError::StaleToken)
            );
            check_eq!(editor.discard_raw(), Ok(editor.revision()));
            check_eq!(editor.selection(), selection, "discard restores the accepted selection");
        }
        check_eq!(
            editor.apply(Edit::MoveWidget {
                id: first,
                view: 1,
                column: 2,
                row: 0,
            }),
            Ok(editor.revision())
        );
        check_eq!(
            editor.apply(Edit::ResizeWidget {
                id: first,
                span: Span::TwoByTwo,
            }),
            Ok(editor.revision())
        );
        check_eq!(
            editor.preview().config().widgets.first().checked()?.placement,
            placement(2, 0, Span::TwoByTwo)
        );

        Ok(())
    }

    #[test]
    /// Duplication preserves content under fresh IDs, and deletion repairs boot/selection references without allowing
    /// the last view to disappear.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn duplicate_and_delete_preserve_fields_assign_new_ids_and_repair_boot_and_selection() -> Result<(), String> {
        let mut editor = empty()?;
        let widget = add(&mut editor, 0, 0, Span::TwoByOne)?;
        let mut changed = editor.preview().config().widgets.first().checked()?.clone();
        changed.label = "long preserved label".try_into().checked()?;
        changed.display.decimals = 2;
        changed.warning.message = "Custom warning".try_into().checked()?;
        check_eq!(editor.apply(Edit::UpdateWidget(changed.clone())), Ok(editor.revision()));
        check_eq!(
            editor.apply(Edit::DuplicateWidget {
                id: widget,
                view: 1,
                placement: placement(2, 0, Span::TwoByOne),
            }),
            Ok(editor.revision())
        );
        let duplicate = editor.selection().widget.checked()?;
        check!(duplicate != widget);
        check_eq!(
            editor.preview().config().widgets.get(1).checked()?.warning,
            changed.warning
        );
        check!(
            editor
                .apply(Edit::ResizeWidget {
                    id: duplicate,
                    span: Span::OneByOne
                })
                .is_err()
        );
        check_eq!(editor.preview().config().widgets.get(1).checked()?.label, changed.label);
        check_eq!(editor.discard_raw(), Ok(editor.revision()));
        check_eq!(
            editor.apply(Edit::DuplicateView {
                id: 1,
                name: "Track".into(),
            }),
            Ok(editor.revision())
        );
        let copied_view = editor.selection().view;
        check!(copied_view != 1);
        let copied: Vec<_> = editor
            .preview()
            .config()
            .widgets
            .iter()
            .filter(|w| w.view == copied_view)
            .collect();
        check_eq!(copied.len(), 2);
        check!(copied.iter().all(|w| w.id != widget && w.id != duplicate));
        check!(copied.first().checked()?.id != copied.get(1).checked()?.id);
        check_eq!(copied.first().checked()?.label, changed.label);
        check_eq!(editor.apply(Edit::SetBootView(copied_view)), Ok(editor.revision()));
        check_eq!(editor.apply(Edit::DeleteView(copied_view)), Ok(editor.revision()));
        check_eq!(editor.selection(), Selection { view: 1, widget: None });
        check_eq!(editor.preview().config().boot_view, 1);
        check_eq!(editor.preview().config().widgets.len(), 2);
        check_eq!(editor.apply(Edit::DeleteView(1)), Err(EditorError::LastView));
        check_eq!(editor.apply(Edit::DeleteWidget(widget)), Ok(editor.revision()));
        check_eq!(editor.preview().config().widgets.len(), 1);

        Ok(())
    }

    #[test]
    /// Maximum view/widget capacity round-trips; further duplication fails without revision or identity changes.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn capacity_failure_is_atomic_and_ids_do_not_renumber_existing_objects() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        for n in 2_i32..=8_i32 {
            check_eq!(
                editor.apply(Edit::DuplicateView {
                    id: 1,
                    name: format!("View {n}"),
                }),
                Ok(editor.revision())
            );
        }
        check_eq!(editor.preview().config().widgets.len(), 64);
        round_trip(&mut editor)?;
        let before = editor.preview().clone();
        let revision = editor.revision();
        check_eq!(
            editor.apply(Edit::DuplicateView {
                id: 1,
                name: "Overflow".into()
            }),
            Err(EditorError::ViewCapacity)
        );
        check_eq!(
            editor.apply(Edit::DuplicateWidget {
                id: 1,
                view: 1,
                placement: placement(0, 0, Span::OneByOne)
            }),
            Err(EditorError::WidgetCapacity)
        );
        check_eq!(editor.preview(), &before);
        check_eq!(editor.revision(), revision);
        check_eq!(editor.preview().config().widgets.first().checked()?.id, 1);
        Ok(())
    }

    #[test]
    /// View ordering determines wrapped selection after deletion and is restored through history.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn ordered_views_wrap_selection_on_delete_and_reordering_is_undoable() -> Result<(), String> {
        let mut editor = empty()?;
        check_eq!(
            editor.apply(Edit::AddView { name: "Second".into() }),
            Ok(editor.revision())
        );
        let second = editor.selection().view;
        check_eq!(
            editor.apply(Edit::AddView { name: "Third".into() }),
            Ok(editor.revision())
        );
        let third = editor.selection().view;
        check_eq!(
            editor.apply(Edit::ReorderView { id: third, index: 0 }),
            Ok(editor.revision())
        );
        check_eq!(
            editor
                .preview()
                .config()
                .views
                .iter()
                .map(|view| view.id)
                .collect::<Vec<_>>(),
            vec![third, 1, second]
        );
        check_eq!(editor.apply(Edit::DeleteView(second)), Ok(editor.revision()));
        check_eq!(editor.selection().view, third);
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.preview().config().views.len(), 3);
        check_eq!(editor.redo(), Ok(editor.revision()));
        check_eq!(editor.preview().config().views.len(), 2);

        Ok(())
    }

    #[test]
    /// History retains the latest 32 edits, and a new accepted branch clears redo availability.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn undo_is_bounded_and_a_new_accepted_edit_discards_redo() -> Result<(), String> {
        let mut editor = empty()?;
        for n in 1_i32..=40_i32 {
            check_eq!(
                editor.apply(Edit::RenameView {
                    id: 1,
                    name: format!("Name {n}"),
                }),
                Ok(editor.revision())
            );
        }
        for _ in 0_i32..32_i32 {
            check_eq!(editor.undo(), Ok(editor.revision()));
        }
        check_eq!(
            editor.preview().config().views.first().checked()?.name.as_str(),
            "Name 8"
        );
        check_eq!(editor.undo(), Err(EditorError::NoUndo));
        check_eq!(editor.redo(), Ok(editor.revision()));
        check_eq!(
            editor.preview().config().views.first().checked()?.name.as_str(),
            "Name 9"
        );
        check_eq!(
            editor.apply(Edit::RenameView {
                id: 1,
                name: "New branch".into(),
            }),
            Ok(editor.revision())
        );
        check_eq!(editor.redo(), Err(EditorError::NoRedo));

        Ok(())
    }

    #[test]
    /// Missing IDs and invalid typed values cannot replace accepted configuration; valid fuel input updates the
    /// canonical ratio.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn selection_and_typed_edits_reject_dangling_ids_and_invalid_values() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.select(Selection {
                view: 200,
                widget: None
            }),
            Err(EditorError::MissingView(200))
        );
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(200)
            }),
            Err(EditorError::MissingWidget(200))
        );
        let before = editor.preview().clone();
        check!(
            editor
                .apply(Edit::SetFuel(Fuel::Stoichiometric { ratio: f32::NAN }))
                .is_err()
        );
        check!(editor.apply(Edit::SetBootView(200)).is_err());
        check_eq!(editor.discard_raw(), Ok(editor.revision()));
        check!(editor.apply(Edit::SetBootView(200)).is_err());
        check_eq!(editor.discard_raw(), Ok(editor.revision()));
        check!(
            editor
                .apply(Edit::RenameView {
                    id: 1,
                    name: "bad\nname".into()
                })
                .is_err()
        );
        check_eq!(editor.preview(), &before);
        check_eq!(editor.discard_raw(), Ok(editor.revision()));
        check_eq!(
            editor.apply(Edit::SetFuel(Fuel::Stoichiometric { ratio: 14.0 })),
            Ok(editor.revision())
        );
        check_eq!((editor.preview().stoich()).partial_cmp(&(14.0)), Some(Ordering::Equal));
        Ok(())
    }

    #[test]
    /// An incomplete numeric field blocks conflicting actions and export while preserving accepted state; valid
    /// completion creates one undo entry.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn partial_numeric_text_is_retained_without_replacing_preview_or_allowing_export() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(5),
            }),
            Ok(editor.revision())
        );
        let preview = editor.preview().clone();
        let history = editor.history_len();
        let old_revision = editor.revision();
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(5, WidgetField::WarningTrigger),
                "-".into(),
            ),
            Ok(editor.revision())
        );
        check_eq!(editor.raw_fields().first().checked()?.text, "-");
        check!(editor.has_invalid_draft());
        check!(editor.draft_error().is_some());
        check_eq!(editor.preview(), &preview);
        check_eq!(editor.history_len(), history);
        check!(editor.revision() != old_revision);
        check_eq!(
            editor.select(Selection { view: 1, widget: None }),
            Err(EditorError::InvalidDraft)
        );
        check_eq!(editor.apply(Edit::DeleteWidget(5)), Err(EditorError::InvalidDraft));
        check_eq!(editor.undo(), Err(EditorError::InvalidDraft));
        check_eq!(editor.export_json(), Err(EditorError::InvalidDraft));
        check_eq!(editor.export_binary(), Err(EditorError::InvalidDraft));
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(5, WidgetField::WarningTrigger),
                "140".into(),
            ),
            Ok(editor.revision())
        );
        check!(!editor.has_invalid_draft());
        check_eq!(
            (editor.preview().config().widgets.get(4).checked()?.warning.trigger).partial_cmp(&(140.0)),
            Some(Ordering::Equal)
        );
        check_eq!(editor.history_len().0, history.0 + 1);
        check!(editor.export_json().is_ok());
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.preview(), &preview);
        Ok(())
    }

    #[test]
    /// Hysteresis fields admit together once consistent, and explicit raw discard retires delayed field events.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn interdependent_invalid_fields_commit_together_and_explicit_discard_cancels_old_events() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(5),
            }),
            Ok(editor.revision())
        );
        let original = editor.preview().clone();
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(5, WidgetField::WarningTrigger),
                "100".into(),
            ),
            Ok(editor.revision())
        );
        check!(editor.has_invalid_draft()); // Existing clear 125 is above the proposed trigger.
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(5, WidgetField::WarningClear),
                "90".into(),
            ),
            Ok(editor.revision())
        );
        check!(!editor.has_invalid_draft());
        let warning = &editor.preview().config().widgets.get(4).checked()?.warning;
        check_eq!((warning.trigger, warning.clear), (100.0, 90.0));
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.preview(), &original);
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(5, WidgetField::Label),
                "Far too long for this narrow widget".into(),
            ),
            Ok(editor.revision())
        );
        check_eq!(
            editor.raw_fields().first().checked()?.text,
            "Far too long for this narrow widget"
        );
        let old_field = editor.field_token();
        check_eq!(editor.discard_raw(), Ok(editor.revision()));
        check!(!editor.has_invalid_draft());
        check_eq!(
            editor.set_raw(old_field, RawField::Widget(5, WidgetField::Label), "Late".into()),
            Err(EditorError::StaleToken)
        );
        check_eq!(editor.preview(), &original);
        Ok(())
    }

    #[test]
    /// Nonfinite fuel text stays invalid; stale selection authority, mismatched widget targets and oversize raw text
    /// are rejected.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn raw_nonfinite_values_and_fields_from_old_selections_cannot_enter_exports() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.apply(Edit::SetFuel(Fuel::Stoichiometric { ratio: 14.7 })),
            Ok(editor.revision())
        );
        for raw in ["NaN", "inf", "-inf", "", "1e999"] {
            check_eq!(
                editor.set_raw(editor.field_token(), RawField::Fuel(FuelField::Ratio), raw.into()),
                Ok(editor.revision())
            );
            check_eq!(editor.raw_fields().first().checked()?.text, raw);
            check!(editor.export_json().is_err());
            check_eq!((editor.preview().stoich()).partial_cmp(&(14.7)), Some(Ordering::Equal));
        }
        check_eq!(editor.discard_raw(), Ok(editor.revision()));
        let old_field = editor.field_token();
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(2),
            }),
            Ok(editor.revision())
        );
        check_eq!(
            editor.set_raw(old_field, RawField::ViewName(1), "Old field".into()),
            Err(EditorError::StaleToken)
        );
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(5, WidgetField::Label),
                "Wrong".into()
            ),
            Err(EditorError::SelectionMismatch)
        );
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Fuel(FuelField::Ratio),
                "x".repeat(MAX_RAW_TEXT_BYTES + 1)
            ),
            Err(EditorError::RawTooLong)
        );
        Ok(())
    }

    #[test]
    /// Pointer completion requires the current session and original pointer ID, consumes successful ownership once and
    /// rejects replay.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn pointer_commit_requires_current_request_original_pointer_and_revision() -> Result<(), String> {
        let mut editor = empty()?;
        let widget = add(&mut editor, 0, 0, Span::OneByOne)?;
        let old = editor.begin_pointer(7, PointerTarget::Widget(widget)).checked()?;
        let current = editor.begin_pointer(7, PointerTarget::Widget(widget)).checked()?;
        check_eq!(
            editor.commit_pointer(old, 7, placement(1, 0, Span::OneByOne)),
            Err(EditorError::StaleToken)
        );
        check_eq!(
            editor.commit_pointer(current, 8, placement(1, 0, Span::OneByOne)),
            Err(EditorError::StaleToken)
        );
        check_eq!(editor.active_pointer(), Some(current));
        check_eq!(
            editor.commit_pointer(current, 7, placement(2, 0, Span::TwoByTwo)),
            Ok(editor.revision())
        );
        check_eq!(
            editor.preview().config().widgets.first().checked()?.placement,
            placement(2, 0, Span::TwoByTwo)
        );
        check_eq!(editor.active_pointer(), None);
        check_eq!(
            editor.commit_pointer(current, 7, placement(0, 0, Span::OneByOne)),
            Err(EditorError::StaleToken)
        );

        Ok(())
    }

    #[test]
    /// Rejected drops retain diagnostic candidates; cancellation retires pointer authority and successful library drops
    /// add the requested channel.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn pointer_cancel_and_rejected_drop_do_not_modify_the_document() -> Result<(), String> {
        let mut editor = empty()?;
        let widget = add(&mut editor, 0, 0, Span::OneByOne)?;
        check_eq!(Some(add(&mut editor, 1, 0, Span::OneByOne)?), editor.selection().widget);
        let before = editor.preview().clone();
        let pointer = editor.begin_pointer(1, PointerTarget::Widget(widget)).checked()?;
        check!(
            editor
                .commit_pointer(pointer, 1, placement(1, 0, Span::OneByOne))
                .is_err()
        );
        check_eq!(editor.active_pointer(), None);
        check_eq!(editor.preview(), &before);
        check!(editor.has_invalid_draft());
        check_eq!(editor.discard_raw(), Ok(editor.revision()));
        let cancelled_pointer = editor
            .begin_pointer(2, PointerTarget::Library(Channel::Lambda.into()))
            .checked()?;
        editor.cancel_pointer(cancelled_pointer).checked()?;
        check_eq!(
            editor.commit_pointer(cancelled_pointer, 2, placement(2, 0, Span::OneByOne)),
            Err(EditorError::StaleToken)
        );
        check_eq!(editor.preview(), &before);
        let next_pointer = editor
            .begin_pointer(2, PointerTarget::Library(Channel::Lambda.into()))
            .checked()?;
        check_eq!(
            editor.commit_pointer(next_pointer, 2, placement(2, 0, Span::OneByOne)),
            Ok(editor.revision())
        );
        check_eq!(
            editor.preview().config().widgets.get(2).checked()?.channel,
            WidgetChannel::Lambda
        );

        Ok(())
    }

    #[test]
    /// Accepted edits, history changes and invalid raw input retire pointer sessions and prevent delayed drops.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn edits_view_changes_undo_and_raw_input_retire_existing_pointer_transactions() -> Result<(), String> {
        let mut editor = empty()?;
        let widget = add(&mut editor, 0, 0, Span::OneByOne)?;
        let token = editor.begin_pointer(1, PointerTarget::Widget(widget)).checked()?;
        check_eq!(
            editor.apply(Edit::AddView { name: "Other".into() }),
            Ok(editor.revision())
        );
        check_eq!(
            editor.commit_pointer(token, 1, placement(1, 0, Span::OneByOne)),
            Err(EditorError::StaleToken)
        );
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(widget),
            }),
            Ok(editor.revision())
        );
        let undo_token = editor.begin_pointer(1, PointerTarget::Widget(widget)).checked()?;
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(
            editor.commit_pointer(undo_token, 1, placement(1, 0, Span::OneByOne)),
            Err(EditorError::StaleToken)
        );
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(widget),
            }),
            Ok(editor.revision())
        );
        let next_token = editor.begin_pointer(1, PointerTarget::Widget(widget)).checked()?;
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(widget, WidgetField::Decimals),
                "-".into(),
            ),
            Ok(editor.revision())
        );
        check_eq!(editor.active_pointer(), None);
        check_eq!(
            editor.commit_pointer(next_token, 1, placement(1, 0, Span::OneByOne)),
            Err(EditorError::StaleToken)
        );
        check_eq!(
            editor.begin_pointer(1, PointerTarget::Widget(widget)),
            Err(EditorError::InvalidDraft)
        );

        Ok(())
    }

    #[test]
    /// Import replacement is one undoable edit; importing equal content still retires previously captured field
    /// callbacks.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn imported_replacement_is_one_undoable_transaction_and_cancels_same_document_field_events() -> Result<(), String> {
        let mut editor = empty()?;
        let before = editor.preview().clone();
        let json = Editor::try_default().checked()?.export_json().checked()?;
        let token = editor.begin_import().checked()?;
        check_eq!(
            editor.complete_import(token, ImportFormat::Json, json.as_bytes()),
            Ok(editor.revision())
        );
        check_eq!(editor.preview().config().widgets.len(), 8);
        check_eq!(editor.selection(), Selection { view: 1, widget: None });
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.preview(), &before);
        check_eq!(editor.redo(), Ok(editor.revision()));
        let field = editor.field_token();
        let import_token = editor.begin_import().checked()?;
        check_eq!(
            editor.complete_import(import_token, ImportFormat::Json, json.as_bytes()),
            Ok(editor.revision())
        );
        check_eq!(
            editor.set_raw(field, RawField::ViewName(1), "Late".into()),
            Err(EditorError::StaleToken)
        );
        Ok(())
    }

    #[test]
    /// Supersession, accepted/raw edits and cancellation retire import handles before their completion can replace
    /// state.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn older_or_edited_import_requests_cannot_replace_current_state() -> Result<(), String> {
        let mut editor = empty()?;
        let bytes = Editor::try_default().checked()?.export_binary().checked()?;
        let old = editor.begin_import().checked()?;
        let current = editor.begin_import().checked()?;
        check_eq!(
            editor.complete_import(old, ImportFormat::Binary, &bytes),
            Err(EditorError::StaleToken)
        );
        check_eq!(
            editor.complete_import(current, ImportFormat::Binary, &bytes),
            Ok(editor.revision())
        );
        let superseded = editor.begin_import().checked()?;
        check_eq!(
            editor.apply(Edit::RenameView {
                id: 1,
                name: "New edit".into(),
            }),
            Ok(editor.revision())
        );
        check_eq!(
            editor.complete_import(superseded, ImportFormat::Binary, &bytes),
            Err(EditorError::StaleToken)
        );
        check_eq!(
            editor.preview().config().views.first().checked()?.name.as_str(),
            "New edit"
        );
        let previous_import = editor.begin_import().checked()?;
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::ViewName(1), String::new()),
            Ok(editor.revision())
        );
        check_eq!(
            editor.complete_import(previous_import, ImportFormat::Binary, &bytes),
            Err(EditorError::StaleToken)
        );
        check_eq!(editor.begin_import(), Err(EditorError::InvalidDraft));
        check_eq!(editor.discard_raw(), Ok(editor.revision()));
        let token = editor.begin_import().checked()?;
        editor.cancel_import(token).checked()?;
        check_eq!(
            editor.complete_import(token, ImportFormat::Binary, &bytes),
            Err(EditorError::StaleToken)
        );
        Ok(())
    }

    #[test]
    /// Malformed JSON and corrupt/oversized binary imports preserve accepted configuration, revision and history.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn malformed_oversize_duplicate_unknown_and_trailing_imports_are_atomic() -> Result<(), String> {
        let mut editor = empty()?;
        let good = Editor::try_default().checked()?.export_json().checked()?;
        let version_field = format!("\"version\":{VERSION}");
        let bad_inputs = [
            good.replacen(&version_field, &format!("{version_field}, {version_field}"), 1),
            good.replacen(&version_field, &format!("{version_field}, \"unknown\":1"), 1),
            format!("{good} null"),
            good.replacen("14.7", "null", 1)
                .replacen("\"trigger\":2.5", "\"trigger\":null", 1),
            " ".repeat(MAX_JSON_BYTES + 1),
        ];
        let before = editor.preview().clone();
        let revision = editor.revision();
        for bytes in bad_inputs {
            let token = editor.begin_import().checked()?;
            check!(
                editor
                    .complete_import(token, ImportFormat::Json, bytes.as_bytes())
                    .is_err()
            );
            check_eq!(editor.preview(), &before);
            check_eq!(editor.revision(), revision);
            check_eq!(editor.history_len(), (0, 0));
        }
        let mut corrupt = Editor::try_default().checked()?.export_binary().checked()?;
        *corrupt.get_mut(12).checked()? ^= 1;
        let token = editor.begin_import().checked()?;
        check_eq!(
            editor.complete_import(token, ImportFormat::Binary, &corrupt),
            Err(EditorError::Codec(ConfigError::Checksum))
        );
        let next_import = editor.begin_import().checked()?;
        check_eq!(
            editor.complete_import(next_import, ImportFormat::Binary, &vec![0; MAX_FILE_BYTES + 1]),
            Err(EditorError::Codec(ConfigError::Length))
        );
        check_eq!(editor.preview(), &before);
        Ok(())
    }

    #[test]
    /// Save success requires acknowledgment; storage failures retain the last saved revision while valid exports remain
    /// usable.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn persistence_requires_success_acknowledgment_and_failed_storage_keeps_exports_usable() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(editor.save_status(), SaveStatus::Dirty);
        let request = editor.begin_save().checked()?;
        check_eq!(editor.save_status(), SaveStatus::Saving);
        check_eq!(editor.last_saved_revision(), None);
        let revision = editor.revision();
        editor.acknowledge_save(request.token(), Ok(())).checked()?;
        check_eq!(editor.save_status(), SaveStatus::Saved);
        check_eq!(editor.last_saved_revision(), Some(revision));
        for failure in [
            StorageFailure::Denied,
            StorageFailure::Quota,
            StorageFailure::Unavailable,
        ] {
            check_eq!(
                editor.apply(Edit::RenameView {
                    id: 1,
                    name: format!("{failure:?}"),
                }),
                Ok(editor.revision())
            );
            let second_save = editor.begin_save().checked()?;
            check_eq!(
                editor.acknowledge_save(second_save.token(), Err(failure)),
                Err(EditorError::Storage(failure))
            );
            check_eq!(editor.save_status(), SaveStatus::Failed(failure));
            check_eq!(editor.last_saved_revision(), Some(revision));
            check!(editor.export_json().is_ok());
            check!(editor.export_binary().is_ok());
        }
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::ViewName(1), String::new()),
            Ok(editor.revision())
        );
        check_eq!(editor.save_status(), SaveStatus::InvalidDraft);
        check!(matches!(editor.begin_save(), Err(EditorError::InvalidDraft)));
        Ok(())
    }

    #[test]
    /// Stale successful writes cannot mark newer state saved; raw draft admission remains invalid after late
    /// completion.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn late_save_acknowledgments_never_mark_newer_edits_or_requests_saved() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let old_revision = editor.revision();
        let old = editor.begin_save().checked()?;
        let current = editor.begin_save().checked()?;
        check_eq!(
            editor.acknowledge_save(old.token(), Ok(())),
            Err(EditorError::StaleToken)
        );
        check_eq!(editor.save_status(), SaveStatus::Saving);
        check_eq!(
            editor.apply(Edit::RenameView {
                id: 1,
                name: "New edit".into(),
            }),
            Ok(editor.revision())
        );
        check_eq!(
            editor.acknowledge_save(current.token(), Ok(())),
            Err(EditorError::StaleToken)
        );
        check_eq!(editor.last_saved_revision(), Some(old_revision));
        check_eq!(editor.save_status(), SaveStatus::Dirty);
        let request = editor.begin_save().checked()?;
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::ViewName(1), String::new()),
            Ok(editor.revision())
        );
        check_eq!(
            editor.acknowledge_save(request.token(), Ok(())),
            Err(EditorError::StaleToken)
        );
        check_eq!(editor.save_status(), SaveStatus::InvalidDraft);
        Ok(())
    }

    #[test]
    /// Saving waits for pointer completion/cancel, then persists final selection; rejected placement additionally
    /// requires repair or discard.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn pointer_selection_save_waits_for_noop_cancel_rejection_or_successful_move() -> Result<(), String> {
        for outcome in 0_i32..4_i32 {
            let mut editor = empty()?;
            let first = add(&mut editor, 0, 0, Span::OneByOne)?;
            check_eq!(Some(add(&mut editor, 1, 0, Span::OneByOne)?), editor.selection().widget);
            check_eq!(
                editor.apply(Edit::RenameView {
                    id: 1,
                    name: "Pending edit".into(),
                }),
                Ok(editor.revision())
            );
            let previous = editor.begin_save().checked()?;
            let pointer = editor.begin_pointer(7, PointerTarget::Widget(first)).checked()?;
            check!(!editor.save_is_current(previous.token()));
            // Snapshot actions wait until the real pointer transaction ends.
            check!(matches!(editor.begin_save(), Err(EditorError::PointerActive)));
            check_eq!(editor.active_pointer(), Some(pointer));
            match outcome {
                0_i32 => {
                    check_eq!(
                        editor.commit_pointer(pointer, 7, placement(0, 0, Span::OneByOne)),
                        Ok(editor.revision())
                    );
                }
                1_i32 => editor.cancel_pointer(pointer).checked()?,
                2_i32 => {
                    check!(
                        editor
                            .commit_pointer(pointer, 7, placement(1, 0, Span::OneByOne))
                            .is_err()
                    );
                }
                _ => {
                    check_eq!(
                        editor.commit_pointer(pointer, 7, placement(2, 1, Span::OneByOne)),
                        Ok(editor.revision())
                    );
                }
            }
            check_eq!(editor.active_pointer(), None);
            check!(!editor.save_is_current(previous.token()));
            if outcome == 2_i32 {
                check_eq!(editor.save_status(), SaveStatus::InvalidDraft);
                check!(matches!(editor.begin_save(), Err(EditorError::InvalidDraft)));
                check_eq!(editor.discard_raw(), Ok(editor.revision()));
            }
            let final_save = editor.begin_save().checked()?;
            check!(editor.save_is_current(final_save.token()));
            editor.acknowledge_save(final_save.token(), Ok(())).checked()?;
            check_eq!(editor.save_status(), SaveStatus::Saved);
            let restored = Editor::from_saved_state(final_save.json().as_bytes()).checked()?;
            check_eq!(restored.preview(), editor.preview());
            check_eq!(
                restored.selection(),
                Selection {
                    view: 1,
                    widget: Some(first)
                }
            );
            check_eq!(
                restored.preview().config().views.first().checked()?.name,
                "Pending edit"
            );
        }

        Ok(())
    }

    #[test]
    /// Saved envelopes retain independent selection and boot view, reset history, and reject corrupt
    /// identity/schema/length/trailing data.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn saved_envelope_restores_selection_separately_from_boot_view_and_rejects_corruption() -> Result<(), String> {
        let mut editor = empty()?;
        check_eq!(
            editor.apply(Edit::AddView {
                name: "Selected".into(),
            }),
            Ok(editor.revision())
        );
        let selected_view = editor.selection().view;
        let widget = add(&mut editor, 0, 0, Span::OneByOne)?;
        let request = editor.begin_save().checked()?;
        let restored = Editor::from_saved_state(request.json().as_bytes()).checked()?;
        check_eq!(restored.preview(), editor.preview());
        check_eq!(restored.preview().config().boot_view, 1);
        check_eq!(
            restored.selection(),
            Selection {
                view: selected_view,
                widget: Some(widget)
            }
        );
        check_eq!(restored.save_status(), SaveStatus::Saved);
        check_eq!(restored.history_len(), (0, 0));
        let value: serde_json::Value = serde_json::from_str(request.json()).checked()?;
        for (field, bad) in [
            ("editor_version", 2_i32),
            ("selected_view", 200_i32),
            ("selected_widget", 60_000_i32),
        ] {
            let mut corrupt = value.clone();
            *corrupt.get_mut(field).checked()? = bad.into();
            check!(Editor::from_saved_state(serde_json::to_string(&corrupt).checked()?.as_bytes()).is_err());
        }
        for text in [
            request
                .json()
                .replacen("\"editor_version\":1", "\"editor_version\":1,\"editor_version\":1", 1),
            request
                .json()
                .replacen("\"editor_version\":1", "\"editor_version\":1,\"extra\":1", 1),
            format!("{} null", request.json()),
            " ".repeat(MAX_SAVED_BYTES + 1),
        ] {
            check!(Editor::from_saved_state(text.as_bytes()).is_err());
        }

        Ok(())
    }

    #[test]
    /// Field, pointer, import and save handles cannot cross editor instances even when local counters align.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn replacing_editor_instance_cannot_reuse_tokens_from_an_older_instance() -> Result<(), String> {
        let mut old = Editor::try_default().checked()?;
        let mut replacement = Editor::try_default().checked()?;
        check_eq!(
            replacement.set_raw(old.field_token(), RawField::ViewName(1), "Wrong owner".into()),
            Err(EditorError::StaleToken)
        );
        let old_pointer = old.begin_pointer(7, PointerTarget::Widget(1)).checked()?;
        let current_pointer = replacement.begin_pointer(7, PointerTarget::Widget(1)).checked()?;
        check_eq!(
            replacement.commit_pointer(old_pointer, 7, placement(0, 0, Span::OneByOne)),
            Err(EditorError::StaleToken)
        );
        check_eq!(replacement.active_pointer(), Some(current_pointer));
        old.cancel_pointer(old_pointer).checked()?;
        let bytes = old.export_binary().checked()?;
        let old_import = old.begin_import().checked()?;
        let current_import = replacement.begin_import().checked()?;
        check_eq!(
            replacement.complete_import(old_import, ImportFormat::Binary, &bytes),
            Err(EditorError::StaleToken)
        );
        check_eq!(
            replacement.complete_import(current_import, ImportFormat::Binary, &bytes),
            Ok(replacement.revision())
        );
        let mut previous_owner = Editor::try_default().checked()?;
        let mut replacement_owner = Editor::try_default().checked()?;
        let old_save = previous_owner.begin_save().checked()?;
        let current_save = replacement_owner.begin_save().checked()?;
        check_eq!(
            replacement_owner.acknowledge_save(old_save.token(), Ok(())),
            Err(EditorError::StaleToken)
        );
        check_eq!(replacement_owner.save_status(), SaveStatus::Saving);
        replacement_owner
            .acknowledge_save(current_save.token(), Ok(()))
            .checked()?;
        Ok(())
    }

    #[test]
    /// Typed inspector callbacks require current selection authority before mutating global settings.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn typed_inspector_callbacks_must_still_belong_to_the_current_selection() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let old = editor.field_token();
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(1),
            }),
            Ok(editor.revision())
        );
        check_eq!(
            editor.apply_if_current(old, Edit::SetFuel(Fuel::Stoichiometric { ratio: 14.0 })),
            Err(EditorError::StaleToken)
        );
        check_eq!(
            editor.apply_if_current(
                editor.field_token(),
                Edit::SetFuel(Fuel::Stoichiometric { ratio: 14.0 }),
            ),
            Ok(editor.revision())
        );
        check_eq!((editor.preview().stoich()).partial_cmp(&(14.0)), Some(Ordering::Equal));
        Ok(())
    }

    /// Checks JSON, binary, firmware decoder and saved-envelope round trips for `editor`; starts a save and returns an
    /// error on any mismatch or rejected fixture.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn round_trip(editor: &mut Editor) -> Result<(), String> {
        let json = editor.export_json().checked()?;
        let binary = editor.export_binary().checked()?;
        let mut imported = empty()?;
        let request = imported.begin_import().checked()?;
        check_eq!(
            imported.complete_import(request, ImportFormat::Json, json.as_bytes()),
            Ok(imported.revision())
        );
        check_eq!(imported.preview().config(), editor.preview().config());
        check_eq!(imported.export_binary().checked()?, binary);
        let binary_request = imported.begin_import().checked()?;
        check_eq!(
            imported.complete_import(binary_request, ImportFormat::Binary, &binary),
            Ok(imported.revision())
        );
        check_eq!(imported.preview(), editor.preview());
        // This is the same bounded decoder called by the firmware boot path.
        check_eq!(decode(&binary).checked()?, *editor.preview());
        let saved = editor.begin_save().checked()?;
        let restored = Editor::from_saved_state(saved.json().as_bytes()).checked()?;
        check_eq!(restored.preview(), editor.preview());
        check_eq!(restored.selection(), editor.selection());

        Ok(())
    }

    #[test]
    /// Display flag combinations, fuel assumptions, presentation modes and supported spans survive
    /// editor/decoder/persistence round trips.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn every_display_option_fuel_variant_warning_mode_and_span_round_trips() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.apply(Edit::AddView { name: "Wide".into() }),
            Ok(editor.revision())
        );
        check_eq!(Some(add(&mut editor, 0, 0, Span::TwoByTwo)?), editor.selection().widget);
        check_eq!(Some(add(&mut editor, 2, 0, Span::TwoByOne)?), editor.selection().widget);
        check_eq!(Some(add(&mut editor, 2, 1, Span::OneByOne)?), editor.selection().widget);
        for flags in 0_u8..32 {
            let mut widget = editor
                .preview()
                .config()
                .widgets
                .iter()
                .find(|w| w.id == 2)
                .checked()?
                .clone();
            widget.display = DisplayOptions {
                decimals: flags & 3,
                graph: flags & 1 != 0,
                average: flags & 2 != 0,
                extrema: flags & 4 != 0,
                trend: (flags & 8 != 0).into(),
                afr: (flags & 16 != 0).into(),
                graph_range: if flags.is_multiple_of(2) {
                    GraphRange::Auto
                } else {
                    GraphRange::Fixed { min: 0.7, max: 1.2 }
                },
            };
            widget.warning.enabled = flags.is_multiple_of(2);
            widget.warning.applicability = if flags.is_multiple_of(2) {
                Applicability::DemoOnly
            } else {
                Applicability::VehicleAndDemo
            };
            widget.warning.message = "Configured lambda".try_into().checked()?;
            widget.advanced.readout = if widget.display.afr.enabled() {
                Readout::LambdaAndAfr
            } else {
                Readout::Lambda
            };
            check_eq!(editor.apply(Edit::UpdateWidget(widget)), Ok(editor.revision()));
            check_eq!(
                editor.apply(Edit::SetWarningPresentation(WarningPresentation {
                    scope: if flags & 1 == 0 {
                        WarningScope::AllViews
                    } else {
                        WarningScope::CurrentView
                    },
                    mode: if flags & 2 == 0 {
                        WarningMode::CycleOne
                    } else {
                        WarningMode::ListThree
                    },
                    page_ms: 500 + u16::from(flags) * 250,
                })),
                Ok(editor.revision())
            );
            let mut blend = Blend::illustrative();
            blend.percent = 35.5;
            let fuel = match flags.checked_rem(5).checked()? {
                0 => Fuel::EquivalentGasoline,
                1 => Fuel::Stoichiometric { ratio: 14.0 },
                2 => {
                    blend.basis = BlendBasis::Mass;
                    Fuel::ethanol_blend(blend)
                }
                3 => Fuel::ethanol_blend(blend),
                _ => {
                    blend.composition_origin = CompositionOrigin::Measured;
                    blend.density_reference = DensityReference::CommonCelsius(20.0);
                    Fuel::ethanol_blend(blend)
                }
            };
            check_eq!(editor.apply(Edit::SetFuel(fuel)), Ok(editor.revision()));
            round_trip(&mut editor)?;
        }
        Ok(())
    }

    #[test]
    /// Every catalogue definition and supported route survives serialization with valid polling choices; this does not
    /// qualify ECU access.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn every_catalogue_source_and_route_survives_editor_and_firmware_round_trips() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        for id in DEFINITIONS {
            let entry = definition(id);
            let channel = entry.channel.unwrap_or(Channel::Oil);
            for route in [
                Route::Unknown,
                Route::DeploymentProfile,
                Route::Physical11 {
                    request: 0x7E0,
                    response: 0x7E8,
                },
            ] {
                let mut source = entry.source(channel);
                source.route = route;
                source.freshness_ms = 1;
                for poll in [Poll::Off, Poll::EveryMs(10000)] {
                    if id == DefinitionId::Disabled && poll != Poll::Off {
                        continue;
                    }
                    source.poll = poll;
                    check_eq!(editor.apply(Edit::SetSource { channel, source }), Ok(editor.revision()));
                    round_trip(&mut editor)?;
                }
            }
        }
        Ok(())
    }

    #[test]
    /// Representative widget, fuel, source and global raw fields update their exact canonical targets and units.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn all_raw_inspector_targets_apply_to_the_correct_field() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(5),
            }),
            Ok(editor.revision())
        );
        let mut widget = editor.preview().config().widgets.get(4).checked()?.clone();
        widget.display.graph_range = GraphRange::Fixed {
            min: -100.0,
            max: 2000.0,
        };
        check_eq!(editor.apply(Edit::UpdateWidget(widget)), Ok(editor.revision()));
        for (field, text) in [
            (WidgetField::Label, "Engine oil"),
            (WidgetField::Decimals, "2"),
            (WidgetField::GraphMinimum, "-50"),
            (WidgetField::GraphMaximum, "300"),
            (WidgetField::WarningMessage, "Oil warning"),
            (WidgetField::WarningTrigger, "140"),
            (WidgetField::WarningClear, "120"),
            (WidgetField::WarningLoad, "55.5"),
            (WidgetField::WarningOn, "1500"),
            (WidgetField::WarningOff, "900"),
        ] {
            check_eq!(
                editor.set_raw(editor.field_token(), RawField::Widget(5, field), text.into()),
                Ok(editor.revision())
            );
            check!(!editor.has_invalid_draft(), "{field:?}");
        }
        let oil_widget = editor.preview().config().widgets.get(4).checked()?;
        check_eq!(oil_widget.label.as_str(), "Engine oil");
        check_eq!(oil_widget.display.decimals, 2);
        check_eq!(
            oil_widget.display.graph_range,
            GraphRange::Fixed { min: -50.0, max: 300.0 }
        );
        check_eq!(oil_widget.warning.message.as_str(), "Oil warning");
        check_eq!(
            (
                oil_widget.warning.trigger,
                oil_widget.warning.clear,
                oil_widget.warning.min_load_percent
            ),
            (140.0, 120.0, 55.5)
        );
        check_eq!((oil_widget.warning.on_ms, oil_widget.warning.off_ms), (1500, 900));
        let mut blend = Blend::illustrative();
        blend.density_reference = DensityReference::CommonCelsius(20.0);
        check_eq!(
            editor.apply(Edit::SetFuel(Fuel::ethanol_blend(blend))),
            Ok(editor.revision())
        );
        for (field, text) in [
            (FuelField::Percent, "30"),
            (FuelField::GasolineRatio, "14.1"),
            (FuelField::EthanolRatio, "9.1"),
            (FuelField::GasolineDensity, "0.74"),
            (FuelField::EthanolDensity, "0.79"),
            (FuelField::ReferenceCelsius, "21"),
        ] {
            check_eq!(
                editor.set_raw(editor.field_token(), RawField::Fuel(field), text.into()),
                Ok(editor.revision())
            );
            check!(!editor.has_invalid_draft(), "{field:?}");
        }
        let Fuel::VolumeBlend {
            inputs: current_blend,
            origin: _,
        } = editor.preview().config().fuel
        else {
            return Err("blend lost".to_owned());
        };
        check_eq!(
            (
                current_blend.percent,
                current_blend.gasoline_stoich,
                current_blend.ethanol_stoich
            ),
            (30.0, 14.1, 9.1)
        );
        check_eq!(
            (current_blend.gasoline_density, current_blend.ethanol_density),
            (0.74, 0.79)
        );
        check_eq!(current_blend.density_reference, DensityReference::CommonCelsius(21.0));
        check_source_fields(&mut editor)?;
        Ok(())
    }

    #[test]
    /// Cross-view movement selects the moved widget, and ordering/movement undo restores prior placement and selection.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn widget_order_and_cross_view_moves_keep_selection_and_undo_coherent() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.apply(Edit::AddView { name: "Other".into() }),
            Ok(editor.revision())
        );
        let other = editor.selection().view;
        check_eq!(
            editor.apply(Edit::MoveWidget {
                id: 5,
                view: other,
                column: 0,
                row: 0,
            }),
            Ok(editor.revision())
        );
        check_eq!(
            editor.selection(),
            Selection {
                view: other,
                widget: Some(5)
            }
        );
        check_eq!(
            editor.apply(Edit::ReorderWidget { id: 5, index: 0 }),
            Ok(editor.revision())
        );
        check_eq!(editor.preview().config().widgets.first().checked()?.id, 5);
        check_eq!(editor.preview().config().widgets.get(1).checked()?.id, 1);
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.preview().config().widgets.get(4).checked()?.id, 5);
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.preview().config().widgets.get(4).checked()?.view, 1);
        check_eq!(
            editor.selection(),
            Selection {
                view: other,
                widget: None
            }
        );
        Ok(())
    }

    #[test]
    /// Deleting another view repairs a boot reference while retaining a surviving selected widget.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn deleting_an_unselected_view_preserves_a_surviving_widget_selection() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.apply(Edit::AddView {
                name: "Remove me".into(),
            }),
            Ok(editor.revision())
        );
        let removed = editor.selection().view;
        check_eq!(editor.apply(Edit::SetBootView(removed)), Ok(editor.revision()));
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(5),
            }),
            Ok(editor.revision())
        );
        check_eq!(editor.apply(Edit::DeleteView(removed)), Ok(editor.revision()));
        check_eq!(
            editor.selection(),
            Selection {
                view: 1,
                widget: Some(5)
            }
        );
        check_eq!(editor.preview().config().boot_view, 1);
        Ok(())
    }

    #[test]
    /// An acknowledged older write makes newer content visibly dirty; successful retry restores saved status and
    /// duplicate acknowledgment is harmless.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn an_actual_older_write_after_a_newer_success_cannot_leave_a_false_saved_indicator() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let old_revision = editor.revision();
        let old = editor.begin_save().checked()?;
        check_eq!(
            editor.apply(Edit::RenameView {
                id: 1,
                name: "Newest".into(),
            }),
            Ok(editor.revision())
        );
        let current = editor.begin_save().checked()?;
        editor.acknowledge_save(current.token(), Ok(())).checked()?;
        check_eq!(editor.save_status(), SaveStatus::Saved);
        // The acknowledgment means the old bytes were actually written, not just
        // that a stale timer woke up. Current content must stay visibly unsaved.
        check_eq!(
            editor.acknowledge_save(old.token(), Ok(())),
            Err(EditorError::StaleToken)
        );
        check_eq!(editor.save_status(), SaveStatus::Dirty);
        check_eq!(editor.last_saved_revision(), Some(old_revision));
        check_eq!(
            editor.preview().config().views.first().checked()?.name.as_str(),
            "Newest"
        );
        let retry = editor.begin_save().checked()?;
        editor.acknowledge_save(retry.token(), Ok(())).checked()?;
        check_eq!(editor.save_status(), SaveStatus::Saved);
        check_eq!(
            editor.acknowledge_save(retry.token(), Ok(())),
            Err(EditorError::StaleToken)
        );
        check_eq!(editor.save_status(), SaveStatus::Saved);
        Ok(())
    }

    #[test]
    /// Prepared-save authority expires on newer save requests or raw edits, allowing adapters to reject stale writes
    /// before storage access.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn storage_adapter_can_check_a_prepared_write_before_touching_storage() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let old = editor.begin_save().checked()?;
        check!(editor.save_is_current(old.token()));
        let new = editor.begin_save().checked()?;
        check!(!editor.save_is_current(old.token()));
        check!(editor.save_is_current(new.token()));
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::ViewName(1), String::new()),
            Ok(editor.revision())
        );
        check!(!editor.save_is_current(new.token()));
        Ok(())
    }

    #[test]
    /// Binary import retains the negative-zero fuel payload byte-for-byte instead of treating numeric equality as no
    /// change.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn importing_signed_zero_preserves_its_canonical_payload_instead_of_treating_it_as_a_noop() -> Result<(), String> {
        let mut config = default_config();
        config.fuel = Fuel::ethanol_blend(Blend::illustrative());
        let mut editor = Editor::new(config.clone()).checked()?;
        let Fuel::VolumeBlend {
            inputs: ref mut blend,
            origin: _,
        } = config.fuel
        else {
            return Err("unexpected fixture variant".to_owned());
        };
        blend.percent = -0.0;
        let mut buffer = vec![0; MAX_FILE_BYTES];
        let validated = validate(config).checked()?;
        let bytes = encode(&validated, &mut buffer).checked()?;
        let request = editor.begin_import().checked()?;
        check_eq!(
            editor.complete_import(request, ImportFormat::Binary, bytes),
            Ok(editor.revision())
        );
        let Fuel::VolumeBlend {
            inputs: updated_blend,
            origin: _,
        } = editor.preview().config().fuel
        else {
            return Err("unexpected fixture variant".to_owned());
        };
        check_eq!(updated_blend.percent.to_bits(), (-0.0_f32).to_bits());
        check_eq!(editor.export_binary().checked()?, bytes);

        Ok(())
    }

    #[test]
    /// Boundary decimal rounding and signed zero yield identical f32 bits and binary payloads through raw, JSON and
    /// saved-state paths.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn decimal_raw_json_and_saved_inputs_preserve_the_same_device_value() -> Result<(), String> {
        let mut config = default_config();
        config.fuel = Fuel::ethanol_blend(Blend {
            percent: 0.0,
            ..Blend::illustrative()
        });
        let mut initial = Editor::new(config.clone()).checked()?;
        let json_template = initial.export_json().checked()?;
        let saved_template = initial.begin_save().checked()?.json().to_owned();
        check!(json_template.contains("\"percent\":0.0"));
        check!(saved_template.contains("\"percent\":0.0"));
        for (text, expected_bits) in [
            ("1.0000000596046448", 0x3F80_0001),
            ("1.0000000596046447", 0x3F80_0000),
            ("1.000000059604644775390625", 0x3F80_0000),
            ("1.0000001788139343", 0x3F80_0001),
            ("0.0", 0x0000_0000),
            ("-0.0", 0x8000_0000),
            ("12.75", 0x414C_0000),
        ] {
            let mut typed = Editor::new(config.clone()).checked()?;
            check_eq!(
                typed.set_raw(typed.field_token(), RawField::Fuel(FuelField::Percent), text.into()),
                Ok(typed.revision())
            );
            check!(!typed.has_invalid_draft());
            let Fuel::VolumeBlend {
                inputs: blend,
                origin: _,
            } = typed.preview().config().fuel
            else {
                return Err("unexpected fixture variant".to_owned());
            };
            check_eq!(blend.percent.to_bits(), expected_bits, "raw decimal {text}");
            let binary = typed.export_binary().checked()?;

            let json = json_template.replacen("\"percent\":0.0", &format!("\"percent\":{text}"), 1);
            let mut imported = Editor::new(config.clone()).checked()?;
            let request = imported.begin_import().checked()?;
            check_eq!(
                imported.complete_import(request, ImportFormat::Json, json.as_bytes()),
                Ok(imported.revision())
            );
            check_eq!(imported.export_binary().checked()?, binary, "JSON decimal {text}");

            let saved = saved_template.replacen("\"percent\":0.0", &format!("\"percent\":{text}"), 1);
            let restored = Editor::from_saved_state(saved.as_bytes()).checked()?;
            check_eq!(restored.export_binary().checked()?, binary, "saved decimal {text}");
            round_trip(&mut typed)?;
        }

        Ok(())
    }

    #[test]
    /// Raw and JSON decimal parsing reject endpoints that round to the same f32, preserving accepted bytes and history.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn decimal_raw_and_json_graph_bounds_reject_the_same_equal_endpoints() -> Result<(), String> {
        let mut config = default_config();
        let id = config.widgets.first().checked()?.id;
        config.widgets.first_mut().checked()?.display.graph_range = GraphRange::Fixed {
            min: 0.0,
            max: f32::from_bits(0x3F80_0001),
        };
        let mut typed = Editor::new(config.clone()).checked()?;
        check_eq!(
            typed.select(Selection {
                view: config.widgets.first().checked()?.view,
                widget: Some(id),
            }),
            Ok(typed.revision())
        );
        check_eq!(
            typed.set_raw(
                typed.field_token(),
                RawField::Widget(id, WidgetField::GraphMinimum),
                "1.0000000596046448".into(),
            ),
            Ok(typed.revision())
        );
        let Some(EditorError::Validation(expected)) = typed.draft_error() else {
            return Err("equal graph endpoints must remain an invalid raw draft".to_owned());
        };
        check_eq!(expected.field, Field::GraphRange);
        check_eq!(expected.code, ErrorCode::Bounds);
        check_eq!(typed.preview().config(), &config);

        let mut imported = Editor::new(config).checked()?;
        let before = imported.export_binary().checked()?;
        let revision = imported.revision();
        let template = imported.export_json().checked()?;
        check!(template.contains("\"min\":0.0"));
        let json = template.replacen("\"min\":0.0", "\"min\":1.0000000596046448", 1);
        let request = imported.begin_import().checked()?;
        check_eq!(
            imported.complete_import(request, ImportFormat::Json, json.as_bytes()),
            Err(EditorError::Codec(ConfigError::Validation(expected)))
        );
        check_eq!(imported.export_binary().checked()?, before);
        check_eq!(imported.revision(), revision);
        check_eq!(imported.history_len(), (0, 0));

        Ok(())
    }

    #[test]
    /// Colour repair preserves rejected text, retires stale callbacks, quantizes to RGB565 and round-trips one
    /// reversible accepted change.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn colour_raw_edits_are_repairable_atomic_quantized_and_retire_callbacks() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(1),
            }),
            Ok(editor.revision())
        );
        let original = editor.export_binary().checked()?;
        let field = RawField::Widget(1, WidgetField::Color(ColorRole::Value));
        let old = editor.field_token();
        check_eq!(editor.set_raw(old, field, "#000000".into()), Ok(editor.revision()));
        check!(editor.has_invalid_draft());
        check!(editor.export_binary().is_err());
        check!(editor.begin_save().is_err());
        check_eq!(
            editor.preview().config().widgets.first().checked()?.colors.value,
            Color(u16::MAX)
        );
        check_eq!(
            editor
                .diagnostic()
                .checked()?
                .config
                .widgets
                .first()
                .checked()?
                .colors
                .value,
            Color(0)
        );
        check!(matches!(
            editor.set_raw(old, field, "#FFFFFF".into()),
            Err(EditorError::StaleToken)
        ));
        for bad in ["#FFF", "#GG0000", "#00000000", "#000000\n"] {
            check_eq!(
                editor.set_raw(editor.field_token(), field, bad.into()),
                Ok(editor.revision())
            );
            check!(editor.has_invalid_draft());
        }
        check_eq!(
            editor.set_raw(editor.field_token(), field, "#11FF99".into()),
            Ok(editor.revision())
        );
        check!(!editor.has_invalid_draft());
        check_eq!(
            editor
                .preview()
                .config()
                .widgets
                .first()
                .checked()?
                .colors
                .value
                .hex()
                .as_str(),
            "#10FF9C"
        );
        let exported = editor.export_binary().checked()?;
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.export_binary().checked()?, original);
        check_eq!(editor.redo(), Ok(editor.revision()));
        check_eq!(editor.export_binary().checked()?, exported);
        let saved = editor.begin_save().checked()?.json().to_owned();
        check_eq!(
            Editor::from_saved_state(saved.as_bytes())
                .checked()?
                .export_binary()
                .checked()?,
            exported
        );
        let global = RawField::WarningColor { foreground: true };
        check_eq!(
            editor.set_raw(editor.field_token(), global, "#FF0000".into()),
            Ok(editor.revision())
        );
        check!(editor.has_invalid_draft());
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::WarningColor { foreground: false },
                "#000000".into(),
            ),
            Ok(editor.revision())
        );
        check!(!editor.has_invalid_draft(), "repair pair atomically");
        Ok(())
    }

    #[test]
    /// A light palette can be repaired across all contrast-dependent roles without discarding the draft, then reused by
    /// every gauge kind.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn light_background_can_be_repaired_across_all_roles_without_discarding_edits() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(1),
            }),
            Ok(editor.revision())
        );
        let field = |role| RawField::Widget(1, WidgetField::Color(role));
        check_eq!(
            editor.set_raw(editor.field_token(), field(ColorRole::Background), "#FFFFFF".into()),
            Ok(editor.revision())
        );
        check!(editor.has_invalid_draft());
        for role in [
            ColorRole::Label,
            ColorRole::Value,
            ColorRole::Secondary,
            ColorRole::Graph,
            ColorRole::Gauge,
            ColorRole::Ticks,
            ColorRole::Average,
            ColorRole::Minimum,
            ColorRole::Maximum,
            ColorRole::Trend,
            ColorRole::Peak,
        ] {
            check_eq!(
                editor.set_raw(editor.field_token(), field(role), "#000000".into()),
                Ok(editor.revision())
            );
        }
        // Last remaining failure is black indicator against the stored dark track.
        check!(editor.has_invalid_draft());
        check_eq!(
            editor.set_raw(editor.field_token(), field(ColorRole::Track), "#FFFFFF".into()),
            Ok(editor.revision())
        );
        check!(!editor.has_invalid_draft());
        check_eq!(
            editor.preview().config().widgets.first().checked()?.colors.background,
            Color(u16::MAX)
        );
        for colour in ["#080808", "#101010", "#181818", "#202020"] {
            check_eq!(
                editor.set_raw(editor.field_token(), field(ColorRole::Value), colour.into()),
                Ok(editor.revision())
            );
            check!(
                !editor.has_invalid_draft(),
                "successive picker revisions must stay usable"
            );
        }
        for kind in GaugeKind::ALL {
            let mut widget = editor.preview().config().widgets.first().checked()?.clone();
            widget.gauge.kind = kind;
            check_eq!(editor.apply(Edit::UpdateWidget(widget)), Ok(editor.revision()));
        }
        Ok(())
    }

    #[test]
    /// Frozen v2 saved state supplies current control defaults while preserving gauge limits, palette and selection.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn saved_v2_migrates_controls_and_preserves_gauge_colours_and_selection() -> Result<(), String> {
        let mut config: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../crates/dashboard-config/tests/fixtures/v2-default.json"
        ))
        .checked()?;
        *config
            .get_mut("widgets")
            .checked()?
            .get_mut(0)
            .checked()?
            .get_mut("gauge")
            .checked()?
            .get_mut("max")
            .checked()? = 4.0_f64.into();
        let saved =
            serde_json::json!({"editor_version":1_i32,"selected_view":1_i32,"selected_widget":1_i32,"config":config});
        let editor = Editor::from_saved_state(&serde_json::to_vec(&saved).checked()?).checked()?;
        check_eq!(editor.preview().config().version, VERSION);
        check_eq!(editor.preview().config().controls, ControlMap::default());
        check_eq!(editor.selection().widget, Some(1));
        check_eq!(
            (editor.preview().config().widgets.first().checked()?.gauge.max).partial_cmp(&(4.0)),
            Some(Ordering::Equal)
        );
        check_eq!(
            editor.preview().config().widgets.first().checked()?.colors,
            WidgetColors::default()
        );
        let exported = editor.export_binary().checked()?;
        check_eq!(decode(&exported).checked()?.config(), editor.preview().config());

        Ok(())
    }

    #[test]
    /// Advanced appearance, warnings, controls and history use ordinary current-schema save/export paths; the frozen v3
    /// envelope still migrates.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn v4_full_schema_editor_save_export_and_restore_use_normal_apis() -> Result<(), String> {
        let mut config = default_config();
        config.history_seconds = [900; 8];
        config.reduced_motion = true;
        config.led.normal.kind = LedPatternKind::Off;
        config.led.on_debug = true.into();
        config.led.backlight_off = true;
        config.widgets.first_mut().checked()?.advanced.readout = Readout::Psi;
        config.widgets.first_mut().checked()?.advanced.secondary = Secondary::Kpa;
        config.widgets.first_mut().checked()?.advanced.smoothing_ms = 750;
        config.widgets.first_mut().checked()?.advanced.peak_mode = PeakSelection::Minimum;
        config.widgets.first_mut().checked()?.advanced.reference_mode = ReferenceMode::Manual;
        config.widgets.first_mut().checked()?.advanced.reference = 1.25;
        config
            .widgets
            .first_mut()
            .checked()?
            .advanced
            .set_bands(&[
                Band::new(-1.0, 0.0, Color(u16::MAX), "LOW").checked()?,
                Band::new(0.0, 2.0, Color(u16::MAX), "MID").checked()?,
                Band::new(2.0, 3.0, Color(u16::MAX), "HIGH").checked()?,
            ])
            .checked()?;
        config.widgets.first_mut().checked()?.warning.mode = LimitMode::OutsideWindow;
        config.widgets.first_mut().checked()?.warning.trigger = -1.0;
        config.widgets.first_mut().checked()?.warning.clear = 0.0;
        config.widgets.first_mut().checked()?.warning.advanced.trigger_high = 3.0;
        config.widgets.first_mut().checked()?.warning.advanced.clear_high = 2.0;
        config.widgets.get_mut(3).checked()?.warning.advanced.latch = true;
        config.widgets.get_mut(3).checked()?.warning.advanced.snooze_s = 900;
        config.widgets.get_mut(3).checked()?.warning.advanced.priority = Priority::Critical;
        config.controls.screens[0].buttons[0].tap = ControlAction::AcknowledgeWarnings;
        let mut editor = Editor::new(config.clone()).checked()?;
        let json = editor.export_json().checked()?;
        check!(!json.contains('\n'));
        check_eq!(from_json_bytes(json.as_bytes()).checked()?.config(), &config);
        let binary = editor.export_binary().checked()?;
        check_eq!(decode(&binary).checked()?.config(), &config);
        let request = editor.begin_save().checked()?;
        check!(request.json().len() <= MAX_SAVED_BYTES);
        let restored = Editor::from_saved_state(request.json().as_bytes()).checked()?;
        check_eq!(restored.preview().config(), &config);
        let legacy = serde_json::json!({"editor_version":1_i32,"selected_view":1_i32,"selected_widget":1_i32,"config":serde_json::from_slice::<serde_json::Value>(include_bytes!("../../crates/dashboard-config/tests/fixtures/v3-default.json")).checked()?});
        check_eq!(
            Editor::from_saved_state(&serde_json::to_vec(&legacy).checked()?)
                .checked()?
                .preview()
                .config(),
            &default_config()
        );

        Ok(())
    }

    /// Check that LED edits in `editor` invalidate saves and imports and retain invalid timing.
    ///
    /// # Errors
    /// Returns a rejected fixture operation or unexpected editor state.
    fn check_led_history(editor: &mut Editor) -> Result<(), String> {
        let stale = editor.begin_save().checked()?;
        let import = editor.begin_import().checked()?;
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Led {
                    warning: false,
                    field: LedField::Brightness,
                },
                "0".into(),
            ),
            Ok(editor.revision())
        );
        check!(!editor.save_is_current(stale.token()));
        check_eq!(
            editor.complete_import(import, ImportFormat::Json, b"{}"),
            Err(EditorError::StaleToken)
        );
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Led {
                    warning: true,
                    field: LedField::Period,
                },
                "199".into(),
            ),
            Ok(editor.revision())
        );
        check!(editor.has_invalid_draft());
        let mut led = editor.editing_config().led;
        led.warning.kind = LedPatternKind::Off;
        check!(
            editor.apply(Edit::SetLed(led)).is_err(),
            "Off cannot hide invalid timing"
        );
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Led {
                    warning: true,
                    field: LedField::Period,
                },
                "400".into(),
            ),
            Ok(editor.revision())
        );
        check_eq!(editor.preview().config().led.warning.kind, LedPatternKind::Off);
        Ok(())
    }

    /// Edit the oil source, warning interval and view name in `editor` and compare accepted fields.
    ///
    /// # Errors
    /// Returns a rejected fixture operation or unexpected editor state.
    fn check_source_fields(editor: &mut Editor) -> Result<(), String> {
        let mut source = *editor.preview().config().sources.get(Channel::Oil.index()).checked()?;
        source.route = Route::Physical11 {
            request: 0x7E0,
            response: 0x7E8,
        };
        check_eq!(
            editor.apply(Edit::SetSource {
                channel: Channel::Oil,
                source,
            }),
            Ok(editor.revision())
        );
        for (field, text) in [
            (SourceField::Request, "0x7e1"),
            (SourceField::Response, "0X7e9"),
            (SourceField::PollMilliseconds, "2500"),
            (SourceField::FreshnessMilliseconds, "1500"),
        ] {
            check_eq!(
                editor.set_raw(editor.field_token(), RawField::Source(Channel::Oil, field), text.into()),
                Ok(editor.revision())
            );
            check!(!editor.has_invalid_draft(), "{field:?}");
        }
        let oil_source = *editor.preview().config().sources.get(Channel::Oil.index()).checked()?;
        check_eq!(
            oil_source.route,
            Route::Physical11 {
                request: 0x7E1,
                response: 0x7E9
            }
        );
        check_eq!(oil_source.poll, Poll::EveryMs(2500));
        check_eq!(oil_source.freshness_ms, 1500);
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::WarningPageMilliseconds, "2500".into()),
            Ok(editor.revision())
        );
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::ViewName(1), "Edited".into()),
            Ok(editor.revision())
        );
        check_eq!(editor.preview().config().warnings.page_ms, 2500);
        check_eq!(
            editor.preview().config().views.first().checked()?.name.as_str(),
            "Edited"
        );
        Ok(())
    }
}
