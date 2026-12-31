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
//! Registry navigation, scope, identity and bounded-search regressions.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Registry navigation, scope, identity and bounded-search regressions.
    use dashboard_configurator::diagnostic::collect_candidate;
    use dashboard_configurator::widget_actions::WidgetMenu;
    use dashboard_configurator::workspace::Workspace;
    extern crate alloc;
    use alloc::collections::BTreeSet;

    use dashboard_configurator::config::*;
    use dashboard_configurator::editor::*;
    use dashboard_configurator::field_registry::*;

    use super::fixture_checks::{Checked as _, check, check_eq};

    /// Stored independent blink timing applies whenever there is no visible synchronized popup.
    ///
    /// # Errors
    /// Returns an error for a missing field or incorrect normal/warning pattern capability.
    #[test]
    fn indicator_timing_remains_editable_for_background_and_startup() -> Result<(), String> {
        for warning in [false, true] {
            for sync in [false, true] {
                for (kind, period, duty) in [
                    (LedPatternKind::Off, false, false),
                    (LedPatternKind::Solid, false, false),
                    (LedPatternKind::Blink, true, true),
                    (LedPatternKind::Breathe, true, false),
                ] {
                    let mut raw = default_config();
                    raw.led.sync_warning_blink = sync;
                    if warning {
                        raw.led.warning.kind = kind;
                    } else {
                        raw.led.normal.kind = kind;
                    }
                    let editor = Editor::new(raw).checked()?;
                    for (field, active) in [(FieldKey::LedPeriod, period), (FieldKey::LedOnPercent, duty)] {
                        let target = Registry::target(&editor, field, TargetOwner::Led(warning)).checked()?;
                        check_eq!(
                            Registry::resolve(&editor, target).checked()?.capability.is_active(),
                            active,
                            "warning={warning} sync={sync} {kind:?} {field:?}"
                        );
                    }
                }
            }
        }
        Ok(())
    }

    /// Checks normal/warning labels and exact zero-based widget JSON provenance without debug Option wrappers.
    #[test]
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn led_search_context_and_inspection_location_use_human_labels_and_real_indices() -> Result<(), String> {
        check_eq!(TargetOwner::Led(false).display_label(), "Normal operation");
        check_eq!(TargetOwner::Led(true).display_label(), "Warning");
        let editor = Editor::new(default_config()).checked()?;
        let target = Registry::target(&editor, FieldKey::LedPattern, TargetOwner::Led(true)).checked()?;
        check_eq!(Registry::search_context(&editor, target).checked()?, "Warning");
        let widget = Registry::target(&editor, FieldKey::WarningEnabled, TargetOwner::Widget(0)).checked()?;
        let resolved = Registry::resolve(&editor, widget).checked()?;
        let detail = resolved.inspection.display_location();
        check!(detail.contains("widget index 0"), "{detail}");
        check!(detail.contains("JSON path /widgets/0"), "{detail}");
        check!(!detail.contains("Some(") && !detail.contains("None"), "{detail}");

        Ok(())
    }

    /// Checks the 128-byte UTF-8 query boundary and invalidation by JSON edits even when the project stamp is
    /// unchanged.
    #[test]
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn query_overflow_preserves_previous_unicode_query_and_stale_result_rejects() -> Result<(), String> {
        let mut query = SearchQuery::default();
        query.set("lambda").checked()?;
        check!(query.set(&"\u{e9}".repeat(65)).is_err());
        check_eq!(query.text(), "lambda");
        query.set(&"\u{e9}".repeat(64)).checked()?;
        check_eq!(query.text().len(), 128);
        let mut editor = Editor::new(default_config()).checked()?;
        let target = *Registry::search(&editor, "smoothing")
            .checked()?
            .results
            .first()
            .checked()?;
        let stamp = editor.stamp();
        let handle = editor.open_json().checked()?;
        let text = editor.json_draft().checked()?.text().to_owned();
        let parse_token = editor.set_json_text(handle, text).checked()?;
        check!(
            editor
                .json_draft()
                .is_some_and(|current| current.is_current_parse(parse_token))
        );
        check_eq!(editor.stamp(), stamp);
        check!(Registry::resolve(&editor, target).is_err());

        Ok(())
    }

    /// Checks duplicate widget IDs retain their exact read-only JSON index without changing selection, history or
    /// stamp.
    #[test]
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn error_navigation_preserves_exact_duplicate_and_unknown_json_locations() -> Result<(), String> {
        let mut config = default_config();
        config.widgets.get_mut(1).checked()?.id = config.widgets.first().checked()?.id;
        let mut editor = Editor::new(default_config()).checked()?;
        let handle = editor.open_json().checked()?;
        let token = editor
            .set_json_text(handle, serde_json::to_string(&config).checked()?)
            .checked()?;
        editor.finish_json_parse(token).checked()?;
        let links = Registry::error_targets(&editor);
        let duplicate = links
            .iter()
            .find(|link| link.path.contains("/widgets/1/id"))
            .checked()?;
        check!(duplicate.field.is_none());
        let resolved = editor.inspect(duplicate.inspection.checked()?).checked()?;
        check_eq!(resolved.widget_index, Some(1));
        check!(!resolved.id_lookup_unambiguous);
        let before = (editor.stamp(), editor.selection(), editor.history_len());
        check_eq!(duplicate.path, resolved.json_path.checked()?);
        check_eq!((editor.stamp(), editor.selection(), editor.history_len()), before);

        Ok(())
    }

    /// Checks an independent raw/typed field inventory and unique ASCII DOM IDs for 64 widgets, bands and duplicate
    /// IDs.
    #[test]
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn registry_has_each_editable_descriptor_once_and_unique_numeric_dom_ids() -> Result<(), String> {
        let keys = Registry::descriptors()
            .iter()
            .map(|descriptor| descriptor.key)
            .collect::<BTreeSet<_>>();
        check_eq!(keys.len(), Registry::descriptors().len());
        let mut expected = expected_raw_keys()?;
        insert_typed_keys(&mut expected)?;
        check_eq!(keys, expected, "complete raw and typed binding inventory");
        // Independent families: typed settings, raw fields, D2-D7 and all palette roles.
        for key in [
            FieldKey::Label,
            FieldKey::Span,
            FieldKey::Column,
            FieldKey::Row,
            FieldKey::Readout,
            FieldKey::Secondary,
            FieldKey::Smoothing,
            FieldKey::Graph,
            FieldKey::Average,
            FieldKey::Extrema,
            FieldKey::Trend,
            FieldKey::GaugeStyle,
            FieldKey::GaugeExpand,
            FieldKey::PeakMode,
            FieldKey::ReferenceMode,
            FieldKey::WarningEnabled,
            FieldKey::WarningLatch,
            FieldKey::WarningPriority,
            FieldKey::LedPattern,
            FieldKey::ReducedMotion,
            FieldKey::HistorySeconds,
            FieldKey::SourceDefinition,
            FieldKey::FuelMode,
            FieldKey::ControlTap,
            FieldKey::ControlHold,
        ] {
            check!(keys.contains(&key), "missing {key:?}");
        }
        let mut config = default_config();
        let template = config.widgets.first().checked()?.clone();
        config.widgets.clear();
        for i in 0..64 {
            let mut w = template.clone();
            w.id = i + 1;
            w.advanced
                .set_bands(&[
                    Band::new(0., 0.5, w.colors.gauge, "Low").checked()?,
                    Band::new(0.5, 1., w.colors.gauge, "Mid").checked()?,
                    Band::new(1., 1.5, w.colors.gauge, "High").checked()?,
                ])
                .checked()?;
            config.widgets.push(w).checked()?;
        }
        config.widgets.get_mut(63).checked()?.id = config.widgets.first().checked()?.id;
        let mut editor = Editor::new(default_config()).checked()?;
        // A rejected import is not silently accepted; inspect a JSON candidate instead.
        let handle = editor.open_json().checked()?;
        let token = editor
            .set_json_text(handle, serde_json::to_string(&config).checked()?)
            .checked()?;
        editor.finish_json_parse(token).checked()?;
        let targets = Registry::targets(&editor).checked()?;
        let ids = targets.iter().map(FieldTarget::dom_id).collect::<BTreeSet<_>>();
        check_eq!(ids.len(), targets.len());
        check!(
            ids.iter()
                .all(|id| id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'))
        );

        Ok(())
    }

    /// Rejects forged scope, reserved Y holds and absent bands; retains exact raw-row provenance for repair.
    #[test]
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn forged_scope_and_absent_band_never_resolve_and_raw_target_stays_authentic() -> Result<(), String> {
        let mut editor = Editor::new(default_config()).checked()?;
        check!(
            Registry::target(
                &editor,
                FieldKey::LedSync,
                TargetOwner::Button(ControlPage::Dashboard, ButtonId::AGp12)
            )
            .is_err()
        );
        check!(
            Registry::target(
                &editor,
                FieldKey::ControlHold,
                TargetOwner::Button(ControlPage::Logs, ButtonId::YGp15)
            )
            .is_err()
        );
        check!(Registry::target(&editor, FieldKey::BandLabel, TargetOwner::Band(0, 0)).is_err());
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::ControlHoldMilliseconds, "bad".into()),
            Ok(editor.revision())
        );
        let target = Registry::retained_raw_target(&editor, 0, TargetOwner::Root).checked()?;
        let resolved = Registry::resolve(&editor, target).checked()?;
        check_eq!(resolved.inspection.raw_index, Some(0));
        check_eq!(resolved.inspection.field, None);
        check_eq!(resolved.inspection.json_path, None);
        check!(Registry::retained_raw_target(&editor, 0, TargetOwner::Widget(0)).is_err());

        Ok(())
    }

    /// Checks inactive fuel, route and graph variants still resolve with explanations for unavailable ordinary
    /// controls.
    #[test]
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn variant_inactive_fields_explain_actual_absent_input_controls() -> Result<(), String> {
        let editor = Editor::new(default_config()).checked()?;
        for (key, owner) in [
            (FieldKey::FuelRatio, TargetOwner::Root),
            (FieldKey::FuelPercent, TargetOwner::Root),
            (FieldKey::SourceRequest, TargetOwner::Channel(Channel::Oil)),
            (FieldKey::GraphMinimum, TargetOwner::Widget(0)),
        ] {
            let target = Registry::target(&editor, key, owner).checked()?;
            let field = Registry::resolve(&editor, target).checked()?;
            check!(!field.capability.is_active(), "{key:?} variant is absent");
            check!(field.capability.reason().is_some());
        }

        Ok(())
    }

    /// Rejects relabelling a label-validation location as gauge-style navigation.
    #[test]
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn semantic_locations_cannot_be_relabelled_as_an_unrelated_registry_field() -> Result<(), String> {
        let mut editor = Editor::new(default_config()).checked()?;
        let root = editor.object_inspection_target(InspectionOwner::Root).checked()?;
        check_eq!(
            editor.set_located_raw(root, RawField::ControlHoldMilliseconds, "bad".into()),
            Ok(editor.revision())
        );
        let mut malformed = default_config();
        malformed.widgets.first_mut().checked()?.label = "bad\n".try_into().checked()?;
        let issue = *collect_candidate(&malformed).issues.first().checked()?;
        check!(
            Registry::semantic_target(&editor, issue.location, FieldKey::GaugeStyle, TargetOwner::Widget(0)).is_err()
        );

        Ok(())
    }

    /// Checks warning-pattern validation cannot acquire normal-pattern navigation authority.
    #[test]
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn semantic_led_identity_cannot_focus_the_other_pattern() -> Result<(), String> {
        let editor = Editor::new(default_config()).checked()?;
        let mut malformed = default_config();
        malformed.led.warning.brightness_percent = 101;
        let issue = collect_candidate(&malformed)
            .issues
            .into_iter()
            .find(|issue| issue.error.field == Field::LedBrightness(true))
            .checked()?;
        check!(
            Registry::semantic_target(
                &editor,
                issue.location,
                FieldKey::LedBrightness,
                TargetOwner::Led(false)
            )
            .is_err()
        );
        check!(
            Registry::semantic_target(&editor, issue.location, FieldKey::LedBrightness, TargetOwner::Led(true)).is_ok()
        );

        Ok(())
    }

    /// Checks case-insensitive aliases, Unicode byte bounds, deterministic first-40 results and exact omitted counts
    /// with duplicate labels.
    #[test]
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn bounded_search_covers_aliases_unicode_duplicate_labels_and_exact_omission() -> Result<(), String> {
        let mut editor = Editor::new(default_config()).checked()?;
        for query in ["boost", "AFR", "lambda", "PSI", "smoothing", "stale", "warning"] {
            check!(
                !Registry::search(&editor, query).checked()?.results.is_empty(),
                "{query}"
            );
        }
        check!(Registry::search(&editor, &"\u{e9}".repeat(64)).is_ok());
        check_eq!(
            Registry::search(&editor, &"\u{e9}".repeat(65)).err().checked()?,
            RegistryError::QueryTooLong
        );
        let all = Registry::targets(&editor).checked()?;
        let result = Registry::search(&editor, "").checked()?;
        check_eq!(result.results.len(), 40);
        check_eq!(result.omitted, all.len() - 40);
        check_eq!(result, Registry::search(&editor, "").checked()?);
        let mut candidate = editor.preview().config().clone();
        candidate.widgets.get_mut(1).checked()?.id = candidate.widgets.first().checked()?.id;
        candidate.widgets.first_mut().checked()?.label = "\u{141}ambda".try_into().checked()?;
        candidate.widgets.get_mut(1).checked()?.label = "\u{141}ambda".try_into().checked()?;
        let handle = editor.open_json().checked()?;
        let token = editor
            .set_json_text(handle, serde_json::to_string(&candidate).checked()?)
            .checked()?;
        editor.finish_json_parse(token).checked()?;
        let found = Registry::search(&editor, "\u{142}ambda").checked()?;
        check!(
            found
                .results
                .iter()
                .any(|target| target.owner() == TargetOwner::Widget(0))
        );
        check!(
            found
                .results
                .iter()
                .any(|target| target.owner() == TargetOwner::Widget(1))
        );
        check_eq!(found, Registry::search(&editor, "\u{142}ambda").checked()?);

        Ok(())
    }

    /// Checks capability projection across all gauge styles/spans and rejects targets after an accepted configuration
    /// edit.
    #[test]
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn capabilities_and_resolution_follow_real_style_span_and_candidate_lineage() -> Result<(), String> {
        let mut editor = Editor::new(default_config()).checked()?;
        let target = Registry::targets(&editor)
            .checked()?
            .into_iter()
            .find(|target| target.key() == FieldKey::Readout && target.owner() == TargetOwner::Widget(0))
            .checked()?;
        check_eq!(
            Registry::resolve(&editor, target).checked()?.workspace,
            Workspace::Views
        );
        let mut w = editor.preview().config().widgets.first().checked()?.clone();
        for style in GaugeKind::ALL {
            for span in [Span::OneByOne, Span::TwoByOne, Span::TwoByTwo] {
                w.gauge.kind = style;
                w.placement.span = span;
                check_eq!(
                    Registry::widget_capability(FieldKey::Graph, &w).is_active(),
                    w.capabilities().history
                );
                check_eq!(
                    Registry::widget_capability(FieldKey::PeakMode, &w).is_active(),
                    w.capabilities().markers()
                );
                check_eq!(
                    Registry::widget_capability(FieldKey::Average, &w).is_active(),
                    w.capabilities().statistics
                );
            }
        }
        check_eq!(editor.apply(Edit::SetReducedMotion(true)), Ok(editor.revision()));
        check_eq!(
            Registry::resolve(&editor, target).err().checked()?,
            RegistryError::Editor(EditorError::StaleToken)
        );

        Ok(())
    }

    /// Checks display-only bindings follow stable object IDs through reorder/deletion while old inspection authority
    /// expires.
    #[test]
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn persistent_field_ids_follow_current_view_and_widget_positions_without_rebinding_objects() -> Result<(), String> {
        let mut editor = Editor::new(default_config()).checked()?;
        let original = editor.preview().config().views.first().checked()?.id;
        check_eq!(
            editor.apply(Edit::DuplicateView {
                id: original,
                name: "Copy".into(),
            }),
            Ok(editor.revision())
        );
        let copy = editor.selection().view;
        let view_binding = FieldId::Raw(RawField::ViewName(copy));
        check_eq!(
            view_binding.resolve(&editor).checked()?,
            Registry::dom_id(FieldKey::ViewName, TargetOwner::View(1))
        );
        let old_target = Registry::target(&editor, FieldKey::ViewName, TargetOwner::View(1)).checked()?;
        check_eq!(
            editor.apply(Edit::ReorderView { id: copy, index: 0 }),
            Ok(editor.revision())
        );
        check_eq!(editor.selection().view, copy);
        check_eq!(
            view_binding.resolve(&editor).checked()?,
            Registry::resolve(
                &editor,
                Registry::target(&editor, FieldKey::ViewName, TargetOwner::View(0)).checked()?
            )
            .checked()?
            .dom_id
        );
        check_eq!(
            Registry::resolve(&editor, old_target).err().checked()?,
            RegistryError::Editor(EditorError::StaleToken)
        );
        check_eq!(
            editor.apply(Edit::ReorderView { id: copy, index: 1 }),
            Ok(editor.revision())
        );
        check_eq!(editor.apply(Edit::DeleteView(original)), Ok(editor.revision()));
        check_eq!(
            view_binding.resolve(&editor).checked()?,
            Registry::dom_id(FieldKey::ViewName, TargetOwner::View(0))
        );

        check_widget_bindings()
    }

    /// Check the widget portion of the persistent field identity contract in a fresh editor.
    ///
    /// # Errors
    /// Returns an invalid fixture or a stale binding after reordering or deletion.
    fn check_widget_bindings() -> Result<(), String> {
        let mut reordered_editor = Editor::new(default_config()).checked()?;
        let id = reordered_editor.preview().config().widgets.get(1).checked()?.id;
        let preceding = reordered_editor.preview().config().widgets.first().checked()?.id;
        let channel = reordered_editor.preview().config().widgets.get(1).checked()?.channel;
        let view = reordered_editor.preview().config().widgets.get(1).checked()?.view;
        check_eq!(
            reordered_editor.select(Selection { view, widget: Some(id) }),
            Ok(reordered_editor.revision())
        );
        let bindings = [
            FieldId::Raw(RawField::Widget(id, WidgetField::Label)),
            FieldId::Widget {
                id,
                key: FieldKey::Readout,
            },
            FieldId::Widget {
                id,
                key: FieldKey::WarningEnabled,
            },
            FieldId::Raw(RawField::Widget(id, WidgetField::SmoothingMilliseconds)),
        ];
        let before = bindings
            .into_iter()
            .map(|binding| binding.resolve(&reordered_editor).checked())
            .collect::<Result<Vec<_>, _>>()?;
        let preset = bindings[3].preset(&reordered_editor).checked()?;
        check_eq!(
            reordered_editor.apply(Edit::ReorderWidget { id, index: 0 }),
            Ok(reordered_editor.revision())
        );
        for (binding, old) in bindings.into_iter().zip(before) {
            let current = binding.resolve(&reordered_editor).checked()?;
            check!(current != old);
            check!(current.starts_with("studio-field-w-0-"));
        }
        check!(bindings[3].preset(&reordered_editor).checked()? != preset);
        check_eq!(
            reordered_editor.apply(Edit::ReorderWidget { id, index: 1 }),
            Ok(reordered_editor.revision())
        );
        check_eq!(
            reordered_editor.apply(Edit::DeleteWidget(preceding)),
            Ok(reordered_editor.revision())
        );
        for binding in bindings {
            check!(
                binding
                    .resolve(&reordered_editor)
                    .checked()?
                    .starts_with("studio-field-w-0-")
            );
        }
        check_eq!(reordered_editor.selection(), Selection { view, widget: Some(id) });
        check_eq!(
            reordered_editor.preview().config().widgets.first().checked()?.channel,
            channel
        );

        Ok(())
    }

    /// Checks inspection leaves the editing layout and selection intact; rejected overlap edits remain visible while
    /// accepted geometry is preserved.
    #[test]
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn inspecting_current_and_other_view_rules_leaves_all_canvas_objects_available() -> Result<(), String> {
        let mut editor = Editor::new(default_config()).checked()?;
        let original = editor.selection().view;
        check_eq!(
            editor.apply(Edit::DuplicateView {
                id: original,
                name: "Other".into(),
            }),
            Ok(editor.revision())
        );
        check_eq!(
            editor.select(Selection {
                view: original,
                widget: None,
            }),
            Ok(editor.revision())
        );
        let current = editor
            .editing_config()
            .widgets
            .iter()
            .filter(|w| w.view == original)
            .cloned()
            .collect::<Vec<_>>();
        let other_index = editor
            .editing_config()
            .widgets
            .iter()
            .position(|w| w.view != original)
            .checked()?;
        for index in [1, other_index] {
            let target = Registry::target(&editor, FieldKey::WarningEnabled, TargetOwner::Widget(index)).checked()?;
            let stamp = editor.stamp();
            let selection = editor.selection();
            check!(Registry::resolve(&editor, target).is_ok());
            for widget in &current {
                check_eq!(Registry::layout_widget(&editor, widget.id), Some(widget.clone()));
            }
            check_eq!(editor.stamp(), stamp);
            check_eq!(editor.selection(), selection);
        }
        // Normal hit/context actions still use the real current layout and reducer.
        check_eq!(
            editor.select(Selection {
                view: original,
                widget: Some(current.first().checked()?.id),
            }),
            Ok(editor.revision())
        );
        let menu = WidgetMenu::open(&mut editor, current.get(1).checked()?.id, None).checked()?;
        check_eq!(menu.target(), current.get(1).checked()?.id);
        check_eq!(editor.selection().widget, Some(current.get(1).checked()?.id));
        check!(matches!(
            editor.apply(Edit::ResizeWidget {
                id: current.first().checked()?.id,
                span: Span::TwoByOne,
            }),
            Err(EditorError::Validation(ValidationError {
                code: ErrorCode::Overlap,
                field: _,
                view: _,
                widget: _,
                channel: _
            }))
        ));
        check!(
            Registry::layout_widget(&editor, current.first().checked()?.id)
                .checked()?
                .placement
                != current.first().checked()?.placement
        );
        check_eq!(
            editor.preview().config().widgets.first().checked()?.placement,
            current.first().checked()?.placement
        );
        let current_id = current.first().checked()?.id;
        check_eq!(
            Registry::layout_widget(&editor, current_id),
            editor
                .editing_config()
                .widgets
                .iter()
                .find(|widget| widget.id == current_id)
                .cloned()
        );

        Ok(())
    }

    /// Checks Numeric scale inactivity does not block retained raw repair and all nonnumeric styles expose scale
    /// controls.
    #[test]
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn numeric_gauge_scale_fields_explain_absent_controls_and_retained_repair_still_works() -> Result<(), String> {
        let mut editor = Editor::new(default_config()).checked()?;
        let id = editor.preview().config().widgets.first().checked()?.id;
        let view = editor.preview().config().widgets.first().checked()?.view;
        let minimum = editor
            .preview()
            .config()
            .widgets
            .first()
            .checked()?
            .gauge
            .min
            .to_string();
        check_eq!(
            editor.select(Selection { view, widget: Some(id) }),
            Ok(editor.revision())
        );
        for key in [FieldKey::GaugeMinimum, FieldKey::GaugeMaximum, FieldKey::GaugeExpand] {
            let capability = Registry::widget_capability(key, editor.preview().config().widgets.first().checked()?);
            check!(!capability.is_active(), "{key:?} has no normal Numeric control");
            check!(capability.reason().checked()?.contains("Numeric"));
        }
        let field = RawField::Widget(id, WidgetField::GaugeMinimum);
        check_eq!(
            editor.set_raw(editor.field_token(), field, "bad".into()),
            Ok(editor.revision())
        );
        check!(editor.widget_fields_need_repair(
            id,
            &[WidgetField::GaugeMinimum, WidgetField::GaugeMaximum],
            Field::GaugeRange
        ));
        let retained = editor.raw_inspection_target(0).checked()?;
        check_eq!(editor.set_inspected_raw(retained, minimum), Ok(editor.revision()));
        check!(!editor.has_invalid_draft());
        check_eq!(editor.selection(), Selection { view, widget: Some(id) });
        let mut widget = editor.preview().config().widgets.first().checked()?.clone();
        for kind in GaugeKind::ALL.into_iter().filter(|kind| !kind.is_numeric()) {
            widget.gauge.kind = kind;
            for key in [FieldKey::GaugeMinimum, FieldKey::GaugeMaximum, FieldKey::GaugeExpand] {
                check!(Registry::widget_capability(key, &widget).is_active());
            }
        }

        Ok(())
    }

    /// Build the independent inventory of raw fields, including every palette role.
    ///
    /// # Errors
    /// Returns an error if two raw bindings share a key.
    fn expected_raw_keys() -> Result<BTreeSet<FieldKey>, String> {
        let mut expected = BTreeSet::new();
        for field in [
            WidgetField::Label,
            WidgetField::Decimals,
            WidgetField::GraphMinimum,
            WidgetField::GraphMaximum,
            WidgetField::GaugeMinimum,
            WidgetField::GaugeMaximum,
            WidgetField::WarningMessage,
            WidgetField::WarningTrigger,
            WidgetField::WarningClear,
            WidgetField::WarningLoad,
            WidgetField::WarningOn,
            WidgetField::WarningOff,
            WidgetField::SmoothingMilliseconds,
            WidgetField::PeakHoldMilliseconds,
            WidgetField::Reference,
            WidgetField::BandMinimum(0),
            WidgetField::BandMaximum(0),
            WidgetField::BandLabel(0),
            WidgetField::BandColor(0),
            WidgetField::WarningTriggerHigh,
            WidgetField::WarningClearHigh,
            WidgetField::WarningSnoozeSeconds,
        ] {
            check!(expected.insert(Registry::raw_key(RawField::Widget(1, field))));
        }
        for role in ColorRole::ALL {
            check!(expected.insert(Registry::raw_key(RawField::Widget(1, WidgetField::Color(role)))));
        }
        for field in [
            FuelField::Ratio,
            FuelField::Percent,
            FuelField::GasolineRatio,
            FuelField::EthanolRatio,
            FuelField::GasolineDensity,
            FuelField::EthanolDensity,
            FuelField::ReferenceCelsius,
        ] {
            check!(expected.insert(Registry::raw_key(RawField::Fuel(field))));
        }
        for field in [
            SourceField::Request,
            SourceField::Response,
            SourceField::PollMilliseconds,
            SourceField::FreshnessMilliseconds,
        ] {
            check!(expected.insert(Registry::raw_key(RawField::Source(Channel::Boost, field))));
        }
        for field in [
            LedField::Color,
            LedField::Brightness,
            LedField::Period,
            LedField::OnPercent,
        ] {
            check!(expected.insert(Registry::raw_key(RawField::Led { warning: false, field })));
        }
        for field in [
            RawField::ViewName(0),
            RawField::ControlHoldMilliseconds,
            RawField::HistorySeconds(Channel::Oil),
            RawField::WarningPageMilliseconds,
            RawField::WarningColor { foreground: true },
            RawField::WarningColor { foreground: false },
        ] {
            check!(expected.insert(Registry::raw_key(field)));
        }
        for field in [
            BleField::Address,
            BleField::ConnectTimeout,
            BleField::ResponseTimeout,
            BleField::PollGap,
        ] {
            check!(expected.insert(Registry::raw_key(RawField::Ble(field))));
        }
        Ok(expected)
    }

    /// Extend the raw bindings in `expected` with independent typed keys.
    ///
    /// # Errors
    /// Returns a duplicate typed key or a collision with a raw field.
    fn insert_typed_keys(expected: &mut BTreeSet<FieldKey>) -> Result<(), String> {
        for key in [
            FieldKey::BleEnabled,
            FieldKey::BleProfile,
            FieldKey::BleAddressKind,
            FieldKey::BleReconnect,
            FieldKey::Orientation,
            FieldKey::StatusOrientation,
            FieldKey::SplashOrientation,
            FieldKey::ViewOrientation,
            FieldKey::BootView,
            FieldKey::Span,
            FieldKey::Column,
            FieldKey::Row,
            FieldKey::GaugeStyle,
            FieldKey::GaugeExpand,
            FieldKey::Readout,
            FieldKey::Secondary,
            FieldKey::Graph,
            FieldKey::Average,
            FieldKey::Extrema,
            FieldKey::Trend,
            FieldKey::GraphMode,
            FieldKey::PeakMode,
            FieldKey::ReferenceMode,
            FieldKey::WarningEnabled,
            FieldKey::IgnitionWarningPresentation,
            FieldKey::WarningApplicability,
            FieldKey::WarningMode,
            FieldKey::WarningPriority,
            FieldKey::WarningLatch,
            FieldKey::SourceDefinition,
            FieldKey::SourceRoute,
            FieldKey::SourcePoll,
            FieldKey::FuelMode,
            FieldKey::FuelBasis,
            FieldKey::FuelOrigin,
            FieldKey::FuelDensityMode,
            FieldKey::WarningScope,
            FieldKey::WarningPresentation,
            FieldKey::ControlTap,
            FieldKey::ControlHold,
            FieldKey::EncoderRotation,
            FieldKey::EncoderClick,
            FieldKey::LedPattern,
            FieldKey::ReducedMotion,
            FieldKey::LedSync,
            FieldKey::LedFeedback,
            FieldKey::LedDebug,
            FieldKey::LedLogs,
            FieldKey::LedBacklight,
        ] {
            check!(expected.insert(key));
        }
        Ok(())
    }
}
