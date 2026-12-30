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
//! Appearance allowlist, revision-bound preview and bounded preset persistence regressions.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Appearance allowlist, revision-bound preview and bounded preset persistence regressions.
    use dashboard_configurator::appearance_presets::*;
    use dashboard_configurator::config::*;
    use dashboard_configurator::editor::*;
    use dashboard_configurator::workspace::{Command, CommandEffect, WorkspaceState, dispatch_with_appearance};

    use super::fixture_checks::{Checked as _, check, check_eq};

    #[test]
    /// Late lock rejection cannot overwrite a completed quota failure; a still-pending lock failure settles once.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn lock_promise_reports_failure_only_if_write_callback_has_not_completed() -> Result<(), String> {
        let mut store = PresetStore::restore(Ok(None));
        let request = store.begin_save().checked()?;
        check!(store.finish_save(&request, Err(StorageFailure::Quota)).is_ok());
        check!(!store.reject_lock(&request));
        check_eq!(store.status(), PresetStatus::Failed(StorageFailure::Quota));

        let rejected_save = store.begin_save().checked()?;
        check!(store.reject_lock(&rejected_save));
        check_eq!(store.status(), PresetStatus::Failed(StorageFailure::Unavailable));
        check!(!store.reject_lock(&rejected_save));

        Ok(())
    }

    /// Returns the default editor with widget1 selected; fixture selection failures return errors.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn selected() -> Result<Editor, String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(1),
            }),
            Ok(editor.revision())
        );
        Ok(editor)
    }
    /// Returns `editor`'s selected appearance with monochrome colors and three decimals;
    /// requires a clean selected widget and returns an error on failed fixture admission.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn changed(editor: &Editor) -> Result<AppearanceSnapshot, String> {
        let mut snapshot = editor.selected_appearance(editor.stamp()).checked()?;
        snapshot.colors = ColorPalette::Monochrome.colors();
        snapshot.decimals = 3;
        Ok(snapshot)
    }
    /// Editor observations that must survive a rejected or superseded appearance command.
    #[derive(Debug, PartialEq, Eq)]
    struct EditorState {
        /// Current project and draft revision.
        stamp: EditorStamp,
        /// Identity of the accepted acquisition configuration.
        key: AcceptedConfigKey,
        /// Last accepted edit.
        revision: Revision,
        /// Selected widget and view.
        selection: Selection,
        /// Undo and redo lengths.
        history: (usize, usize),
        /// Canonical serialized configuration.
        json: String,
    }

    /// Capture the identities, selection, history and JSON of `editor`.
    ///
    /// # Errors
    /// Returns the editor export failure when the configuration cannot be serialized.
    fn state(editor: &Editor) -> Result<EditorState, String> {
        Ok(EditorState {
            stamp: editor.stamp(),
            key: editor.accepted_config_key(),
            revision: editor.accepted_revision(),
            selection: editor.selection(),
            history: editor.history_len(),
            json: editor.export_json().checked()?,
        })
    }

    #[test]
    /// Each appearance scope changes only the independently enumerated visual allowlist, preserving
    /// hidden preferences and signed zero, and restores exact bytes in one undo/redo step.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn selected_view_all_change_only_the_explicit_allowlist_and_one_undo() -> Result<(), String> {
        for scope in AppearanceScope::ALL {
            let mut editor = selected()?;
            let mut config = editor.preview().config().clone();
            for w in &mut config.widgets {
                w.gauge.expand = true;
                w.display.graph_range = GraphRange::Fixed {
                    min: w.channel.domain().0,
                    max: w.channel.domain().1,
                };
                w.advanced.smoothing_ms = 250;
                w.advanced.peak_hold_ms = 1234;
                w.advanced.reference = -0.0;
                w.advanced.peak_mode = PeakSelection::Maximum;
                let (low, high) = w.channel.domain();
                w.advanced
                    .set_bands(&[Band::new(low, high, Color(0xFFFF), "band").checked()?])
                    .checked()?;
            }
            editor = Editor::new(config.clone()).checked()?;
            check_eq!(
                editor.select(Selection {
                    view: 1,
                    widget: Some(1),
                }),
                Ok(editor.revision())
            );
            let before = editor.export_binary().checked()?;
            let history = editor.history_len();
            let snapshot = changed(&editor)?;
            let request = editor.appearance_request(scope, snapshot, editor.stamp()).checked()?;
            let preview = editor.appearance_preview(request).checked()?;
            check!(preview.changed);
            check_eq!(preview.error, None);
            check_eq!(editor.apply(Edit::ApplyAppearance(request)), Ok(editor.revision()));
            check_eq!(editor.history_len().0, history.0 + 1);
            let after = editor.export_binary().checked()?;
            // Restore only the independently enumerated allowed fields. Every
            // remaining serialized value, including signed zero, must be identical.
            let mut normalized = editor.preview().config().clone();
            for (old, new) in config.widgets.iter().zip(&mut normalized.widgets) {
                new.colors = old.colors;
                new.gauge.kind = old.gauge.kind;
                new.display.decimals = old.display.decimals;
                new.display.graph = old.display.graph;
                new.display.average = old.display.average;
                new.display.extrema = old.display.extrema;
                new.display.trend = old.display.trend;
                check_eq!(new.advanced.reference.to_bits(), old.advanced.reference.to_bits());
            }
            check_eq!(
                serde_json::to_string(&normalized).checked()?,
                serde_json::to_string(&config).checked()?
            );
            for (old, new) in config.widgets.iter().zip(&editor.preview().config().widgets) {
                let targeted = match scope {
                    AppearanceScope::Selected => old.id == 1,
                    AppearanceScope::ThisView => old.view == 1,
                    AppearanceScope::AllWidgets => true,
                };
                if targeted {
                    check_eq!(new.colors, snapshot.colors);
                } else {
                    check_eq!(old, new);
                }
            }
            check_eq!(editor.undo(), Ok(editor.revision()));
            check_eq!(editor.export_binary().checked()?, before);
            check_eq!(editor.redo(), Ok(editor.revision()));
            check_eq!(editor.export_binary().checked()?, after);
        }
        Ok(())
    }

    #[test]
    /// Resulting gauge style/span controls omissions; unsupported visibility preferences stay stored rather than
    /// overwritten.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn capabilities_use_the_resulting_style_and_preserve_unsupported_preferences() -> Result<(), String> {
        for span in [Span::OneByOne, Span::TwoByOne, Span::TwoByTwo] {
            for kind in GaugeKind::ALL {
                let mut config = default_config();
                config.widgets.truncate(1);
                config.widgets.first_mut().checked()?.placement = Placement {
                    column: 0,
                    row: 0,
                    span,
                };
                config.widgets.first_mut().checked()?.display.graph = true;
                config.widgets.first_mut().checked()?.display.average = true;
                config.widgets.first_mut().checked()?.display.extrema = true;
                config.widgets.first_mut().checked()?.display.trend = true.into();
                let mut editor = Editor::new(config).checked()?;
                check_eq!(
                    editor.select(Selection {
                        view: 1,
                        widget: Some(1),
                    }),
                    Ok(editor.revision())
                );
                let mut snapshot = changed(&editor)?;
                snapshot.gauge_style = kind;
                snapshot.graph = false;
                snapshot.average = false;
                snapshot.extrema = false;
                snapshot.trend = false.into();
                let request = editor
                    .appearance_request(AppearanceScope::Selected, snapshot, editor.stamp())
                    .checked()?;
                let preview = editor.appearance_preview(request).checked()?;
                let omissions = if kind.is_numeric() {
                    0
                } else if span == Span::TwoByTwo {
                    2
                } else {
                    4
                };
                check_eq!(preview.omitted_fields, omissions);
                check_eq!(preview.target_count, 1);
                check_eq!(editor.apply(Edit::ApplyAppearance(request)), Ok(editor.revision()));
                let w = editor.preview().config().widgets.first().checked()?;
                check_eq!(w.gauge.kind, kind);
                check_eq!(w.display.graph, !kind.is_numeric());
                check_eq!(w.display.trend.enabled(), !kind.is_numeric());
                check_eq!(w.display.average, !kind.is_numeric() && span != Span::TwoByTwo);
                check_eq!(w.display.extrema, !kind.is_numeric() && span != Span::TwoByTwo);
            }
        }

        Ok(())
    }

    #[test]
    /// All-widget appearance changes cover64 widgets in one transaction; identical reapplication changes no
    /// identity/history.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn all_64_widgets_are_one_transaction_and_noop_is_explicit() -> Result<(), String> {
        let mut config = default_config();
        config.views.clear();
        config.widgets.clear();
        for view in 1..=8 {
            config
                .views
                .push(View {
                    orientation: None,
                    id: view,
                    name: "View".try_into().checked()?,
                })
                .checked()?;
            for cell in 0_u8..8 {
                let mut w = default_config().widgets.first().checked()?.clone();
                w.id = u16::from(view) * 8 + u16::from(cell);
                w.view = view;
                w.placement = Placement {
                    column: cell & 3,
                    row: cell >> 2_u32,
                    span: Span::OneByOne,
                };
                config.widgets.push(w).checked()?;
            }
        }
        let mut editor = Editor::new(config).checked()?;
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(8),
            }),
            Ok(editor.revision())
        );
        let before = editor.export_binary().checked()?;
        let request = editor
            .appearance_request(AppearanceScope::AllWidgets, changed(&editor)?, editor.stamp())
            .checked()?;
        check_eq!(editor.appearance_preview(request).checked()?.target_count, 64);
        check_eq!(editor.apply(Edit::ApplyAppearance(request)), Ok(editor.revision()));
        let after = state(&editor)?;
        let all_widgets = editor
            .appearance_request(AppearanceScope::AllWidgets, changed(&editor)?, editor.stamp())
            .checked()?;
        check!(!editor.appearance_preview(all_widgets).checked()?.changed);
        check_eq!(editor.apply(Edit::ApplyAppearance(all_widgets)), Ok(editor.revision()));
        check_eq!(state(&editor)?, after);
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.export_binary().checked()?, before);

        Ok(())
    }

    #[test]
    /// A valid palette conflicting with a retained band fails atomically without creating a draft or invalidating the
    /// save token.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn color_band_conflict_rejects_without_publishing_a_draft_or_retiring_save() -> Result<(), String> {
        let mut editor = selected()?;
        let mut config = editor.preview().config().clone();
        config.widgets.first_mut().checked()?.colors = WidgetColors::default();
        config
            .widgets
            .first_mut()
            .checked()?
            .advanced
            .set_bands(&[Band::new(-1., 2., Color(0xFFFF), "band").checked()?])
            .checked()?;
        editor = Editor::new(config).checked()?;
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(1),
            }),
            Ok(editor.revision())
        );
        let before = state(&editor)?;
        let save = editor.begin_save().checked()?;
        let mut snapshot = changed(&editor)?;
        // Valid black readable/gauge foregrounds over white, but white excluded band
        // cannot contrast with a white track.
        snapshot.colors.background = Color(0xFFFF);
        for role in ColorRole::ALL {
            if !matches!(
                role,
                ColorRole::Background
                    | ColorRole::Track
                    | ColorRole::Border
                    | ColorRole::WarningBackground
                    | ColorRole::WarningForeground
            ) {
                role.set(&mut snapshot.colors, Color(0));
            }
        }
        snapshot.colors.track = Color(0xFFFF);
        check_eq!(snapshot.colors.invalid_role(), None);
        let request = editor
            .appearance_request(AppearanceScope::AllWidgets, snapshot, editor.stamp())
            .checked()?;
        check!(editor.appearance_preview(request).checked()?.error.is_some());
        check!(editor.apply(Edit::ApplyAppearance(request)).is_err());
        check_eq!(state(&editor)?, before);
        check!(!editor.has_invalid_draft());
        check!(editor.save_is_current(save.token()));
        Ok(())
    }

    #[test]
    /// Appearance operations respect editor owner, pending JSON/raw state and pointer/import leases without clearing
    /// blockers.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn stale_owner_pending_json_raw_pointer_and_import_cannot_apply_or_copy() -> Result<(), String> {
        let mut editor = selected()?;
        let request = editor
            .appearance_request(AppearanceScope::Selected, changed(&editor)?, editor.stamp())
            .checked()?;
        let mut replacement = selected()?;
        let before = state(&replacement)?;
        check!(replacement.apply(Edit::ApplyAppearance(request)).is_err());
        check_eq!(state(&replacement)?, before);
        let json = editor.open_json().checked()?;
        let text = editor.export_json().checked()?;
        let parse_token = editor.set_json_text(json, text.clone()).checked()?;
        check!(
            editor
                .json_draft()
                .is_some_and(|current| current.is_current_parse(parse_token))
        );
        let stamp = editor.stamp();
        check_eq!(
            editor.apply(Edit::ApplyAppearance(request)),
            Err(EditorError::JsonPending)
        );
        check_eq!(editor.selected_appearance(stamp), Err(EditorError::JsonPending));
        check_eq!(editor.json_draft().checked()?.text(), text);
        editor.discard_json().checked()?;
        let selected_request = editor
            .appearance_request(AppearanceScope::Selected, changed(&editor)?, editor.stamp())
            .checked()?;
        let import = editor.begin_import().checked()?;
        check_eq!(
            editor.apply(Edit::ApplyAppearance(selected_request)),
            Err(EditorError::ImportPending)
        );
        check!(editor.import_is_current(import));
        editor.cancel_import(import).checked()?;
        let pointer = editor.begin_pointer(12, PointerTarget::Widget(1)).checked()?;
        check_eq!(
            editor.apply(Edit::ApplyAppearance(selected_request)),
            Err(EditorError::PointerActive)
        );
        check_eq!(editor.active_pointer(), Some(pointer));
        editor.cancel_pointer(pointer).checked()?;
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(1, WidgetField::Decimals),
                "-".into()
            ),
            Ok(editor.revision())
        );
        let draft_stamp = editor.stamp();
        check_eq!(editor.selected_appearance(draft_stamp), Err(EditorError::InvalidDraft));
        check!(editor.apply(Edit::ApplyAppearance(selected_request)).is_err());
        check_eq!(editor.raw_fields().first().checked()?.text, "-");
        Ok(())
    }

    #[test]
    /// Palette snapshots round-trip RGB565 colors and deny unsupported fields/styles/malformed colors.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn palettes_and_snapshot_wire_are_quantized_strict_and_have_no_excluded_fields() -> Result<(), String> {
        check_eq!(ColorPalette::Default.colors(), WidgetColors::default());
        let editor = selected()?;
        for palette in ColorPalette::ALL {
            let mut snapshot = changed(&editor)?;
            snapshot.colors = palette.colors();
            check!(snapshot.validate().is_ok());
            let text = serde_json::to_string(&snapshot).checked()?;
            let decoded: AppearanceSnapshot = serde_json::from_str(&text).checked()?;
            check_eq!(decoded, snapshot);
            for extra in ["id", "placement", "warning", "advanced", "sources", "display"] {
                check!(
                    serde_json::from_str::<AppearanceSnapshot>(&text.replacen('{', &format!("{{\"{extra}\":0,"), 1))
                        .is_err()
                );
            }
            check!(serde_json::from_str::<AppearanceSnapshot>(&text.replace("Numeric", "Exploit")).is_err());
            check!(serde_json::from_str::<AppearanceSnapshot>(&text.replace("#FFFFFF", "bad-color")).is_err());
        }
        Ok(())
    }

    #[test]
    /// Preset names obey printable-ASCII/32-byte rules;16-record capacity, duplicates and invalid imports preserve
    /// prior memory.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn bounded_preset_import_names_capacity_duplicate_and_invalid_restore() -> Result<(), String> {
        let editor = selected()?;
        let snapshot = changed(&editor)?;
        let mut store = PresetStore::restore(Ok(None));
        for name in ["", " ", "\u{e9}", "bad\nname", &"x".repeat(33)] {
            check!(store.add(name, snapshot).is_err());
        }
        for n in 0_i32..16_i32 {
            store.add(&format!("Preset {n}"), snapshot).checked()?;
        }
        check_eq!(store.records().len(), 16);
        check_eq!(store.add("Preset 0", snapshot), Err(PresetError::DuplicateName));
        check_eq!(store.add("Seventeenth", snapshot), Err(PresetError::Capacity));
        let text = store.export().checked()?;
        check!(text.len() <= MAX_PRESET_BYTES);
        let mut restored = PresetStore::restore(Ok(Some(text.clone())));
        check_eq!(restored.records(), store.records());
        let before = restored.export().checked()?;
        for invalid in [
            "{}".into(),
            "x".repeat(MAX_PRESET_BYTES + 1),
            text.replace("\"version\":1", "\"version\":99"),
        ] {
            check!(restored.import(&invalid).is_err());
            check_eq!(restored.export().checked()?, before);
            check!(matches!(
                PresetStore::restore(Ok(Some(invalid))).status(),
                PresetStatus::Unavailable(_)
            ));
        }
        let long_name = "<script data='x'>0123456789abc";
        let mut fresh = PresetStore::restore(Ok(None));
        fresh.add(long_name, snapshot).checked()?;
        fresh.import(&fresh.export().checked()?).checked()?;
        Ok(())
    }

    /// Return success when local edits keep blocked storage blocked until the replacement commits.
    ///
    /// # Errors
    /// Return setup or assertion failures for denied and malformed storage observations.
    #[test]
    fn preset_controls_follow_observation_after_memory_edits() -> Result<(), String> {
        let snapshot = changed(&selected().checked()?).checked()?;
        for original in [Err(StorageFailure::Denied), Ok(Some("broken".into()))] {
            let mut store = PresetStore::restore(original);
            check!(store.requires_replacement());
            store.add("Local", snapshot).checked()?;
            check!(store.requires_replacement());
            check!(matches!(store.begin_save(), Err(PresetError::Conflict)));
            let explicit = store.begin_replace(Some("observed")).checked()?;
            check!(store.requires_replacement());
            store.finish_save(&explicit, Ok(())).checked()?;
            check!(!store.requires_replacement());
            check!(store.begin_save().is_ok());
        }
        Ok(())
    }

    #[test]
    /// Conflict observations, write failures, memory edits and cancellation retire stale writes while retaining usable
    /// preset records.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn storage_conflict_failed_save_and_stale_completion_preserve_memory() -> Result<(), String> {
        let editor = selected()?;
        let snapshot = changed(&editor)?;
        let mut store = PresetStore::restore(Ok(None));
        store.add("Mine", snapshot).checked()?;
        let request = store.begin_save().checked()?;
        check_eq!(store.check_write(&request, Some("other")), Err(PresetError::Conflict));
        store.observe(Ok(Some("other".into())));
        check_eq!(store.status(), PresetStatus::Conflict);
        check!(store.requires_replacement());
        check_eq!(store.records().len(), 1);
        check!(!store.save_is_current(&request));
        let matched_write = store.begin_replace(Some("other")).checked()?;
        check_eq!(store.check_write(&matched_write, Some("other")), Ok(()));
        check_eq!(
            store.check_write(&matched_write, Some("newer")),
            Err(PresetError::Conflict)
        );
        for failure in [
            StorageFailure::Quota,
            StorageFailure::Denied,
            StorageFailure::Unavailable,
        ] {
            let failed_write = store.begin_replace(Some("other")).checked()?;
            store.finish_save(&failed_write, Err(failure)).checked()?;
            check_eq!(store.status(), PresetStatus::Failed(failure));
            check_eq!(store.records().len(), 1);
            check!(store.export().is_ok());
        }
        let superseded_write = store.begin_replace(Some("other")).checked()?;
        store.add("New", snapshot).checked()?;
        check!(!store.save_is_current(&superseded_write));
        check!(store.finish_save(&superseded_write, Ok(())).is_err());
        check_eq!(store.status(), PresetStatus::Conflict);
        let completed_write = store.begin_replace(Some("other")).checked()?;
        store.finish_save(&completed_write, Ok(())).checked()?;
        check_eq!(store.status(), PresetStatus::Saved);
        store.observe(Ok(None));
        check_eq!(store.status(), PresetStatus::Conflict);
        let replacement = PresetStore::restore(Ok(None));
        check!(!replacement.save_is_current(&completed_write));
        let cancelled_write = store.begin_replace(None).checked()?;
        store.cancel();
        check!(!store.save_is_current(&cancelled_write));
        check_eq!(store.check_write(&cancelled_write, None), Err(PresetError::Stale));
        check_eq!(store.finish_save(&cancelled_write, Ok(())), Err(PresetError::Stale));
        Ok(())
    }

    #[test]
    /// Copy/preview commands return typed frozen effects without editing; explicit Apply changes state and retires old
    /// offers.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn palette_copy_and_preview_produce_actual_typed_authority_without_editing() -> Result<(), String> {
        let mut editor = selected()?;
        let before = state(&editor)?;
        let mut workspace = WorkspaceState::default();
        let stamp = editor.stamp();
        let mut session = AppearanceSession::default();
        let copy_offer = session.offer(&editor, stamp);
        let CommandEffect::CopiedAppearance(snapshot) = dispatch_with_appearance(
            &mut editor,
            &mut workspace,
            Command::CopyAppearance,
            stamp,
            Some(copy_offer),
        )
        .checked()?
        else {
            return Err("copy effect".to_owned());
        };
        check_eq!(snapshot, editor.selected_appearance(stamp).checked()?);
        check_eq!(state(&editor)?, before);
        let preset_snapshot = changed(&editor)?;
        session
            .choose(AppearanceSource::Preset(preset_snapshot), None)
            .checked()?;
        let offer = session.offer(&editor, stamp);
        let CommandEffect::PreviewAppearance(request) = dispatch_with_appearance(
            &mut editor,
            &mut workspace,
            Command::ApplyAppearance(AppearanceScope::AllWidgets),
            stamp,
            Some(offer),
        )
        .checked()?
        else {
            return Err("preview effect".to_owned());
        };
        check_eq!(state(&editor)?, before);
        check!(editor.appearance_preview(request).checked()?.changed);
        check_eq!(editor.apply(Edit::ApplyAppearance(request)), Ok(editor.revision()));
        check!(
            dispatch_with_appearance(
                &mut editor,
                &mut workspace,
                Command::CopyAppearance,
                stamp,
                Some(copy_offer)
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    /// Copy does not silently select clipboard; explicit source/palette changes invalidate prior staged confirmations.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn explicit_source_choices_retire_old_offers_and_confirmations() -> Result<(), String> {
        let editor = selected()?;
        let mut session = AppearanceSession::default();
        let original = session.offer(&editor, editor.stamp());
        check_eq!(original.snapshot(), editor.selected_appearance(editor.stamp()).ok());
        session.copy(changed(&editor)?).checked()?;
        // Copy must not silently choose the clipboard as the active source.
        check_eq!(
            session.offer(&editor, editor.stamp()).snapshot(),
            editor.selected_appearance(editor.stamp()).ok()
        );
        session
            .choose(AppearanceSource::Copied, Some(ColorPalette::RedAccent))
            .checked()?;
        check!(!session.is_current(original));
        let offer = session.offer(&editor, editor.stamp());
        let snapshot = offer.snapshot().checked()?;
        check_eq!(snapshot.decimals, 3);
        check_eq!(snapshot.colors, ColorPalette::RedAccent.colors());
        let request = editor
            .appearance_request(AppearanceScope::Selected, snapshot, editor.stamp())
            .checked()?;
        session.stage(request, offer).checked()?;
        check_eq!(session.request(), Some(request));
        session.choose(AppearanceSource::Selected, None).checked()?;
        check_eq!(session.request(), None);
        check!(!session.is_current(offer));
        let mut no_selection = Editor::try_default().checked()?;
        check_eq!(session.offer(&no_selection, no_selection.stamp()).snapshot(), None);
        check_eq!(
            no_selection.select(Selection {
                view: 1,
                widget: Some(1),
            }),
            Ok(no_selection.revision())
        );
        check!(session.offer(&no_selection, no_selection.stamp()).snapshot().is_some());
        Ok(())
    }

    #[test]
    /// `Exact32KiB` preset input is accepted; excess bytes, duplicate/unknown fields, invalid snapshots and record
    /// overflow reject atomically.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn exact_wire_limit_duplicate_fields_and_full_record_capacity_are_atomic() -> Result<(), String> {
        let editor = selected()?;
        let snapshot = changed(&editor)?;
        let mut store = PresetStore::restore(Ok(None));
        store.add(&"x".repeat(32), snapshot).checked()?;
        store.add(" A ", snapshot).checked()?;
        check_eq!(store.records().get(1).checked()?.name(), " A ");
        let text = store.export().checked()?;
        let before = store.version();
        let padded = format!("{text}{}", " ".repeat(MAX_PRESET_BYTES - text.len()));
        check_eq!(padded.len(), MAX_PRESET_BYTES);
        store.import(&padded).checked()?;
        check!(store.version() != before);
        let exported = store.export().checked()?;
        let invalids = [
            format!("{padded} "),
            text.replacen("\"version\":1", "\"version\":1,\"version\":1", 1),
            text.replacen("\"records\":", "\"extra\":0,\"records\":", 1),
            text.replacen("\"name\":", "\"id\":1,\"name\":", 1),
            text.replacen("\"decimals\":3", "\"decimals\":3,\"decimals\":2", 1),
            text.replace("Numeric", "UnknownStyle"),
            text.replace("\"decimals\":3", "\"decimals\":4"),
            text.replace("#FFFFFF", "#000000"),
        ];
        for invalid in invalids {
            check!(store.import(&invalid).is_err());
            check_eq!(store.export().checked()?, exported);
        }
        let record = serde_json::to_value(store.records().first().checked()?).checked()?;
        let records = (0_i32..17_i32)
            .map(|i| {
                let mut duplicate_record = record.clone();
                *duplicate_record.get_mut("name").checked()? = format!("Name{i}").into();
                Ok(duplicate_record)
            })
            .collect::<Result<Vec<_>, String>>()?;
        let oversized_text = serde_json::json!({"version":1_i32,"records":records}).to_string();
        check!(store.import(&oversized_text).is_err());
        check_eq!(store.export().checked()?, exported);
        let duplicate = serde_json::json!({"version":1_i32,"records":[record.clone(),record]}).to_string();
        check_eq!(store.import(&duplicate), Err(PresetError::DuplicateName));
        check_eq!(store.export().checked()?, exported);
        Ok(())
    }

    #[test]
    /// Parsed valid/invalid pending JSON blocks appearance; discarded inspection epochs and changed selection cannot
    /// reuse requests.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn parsed_valid_and_invalid_json_and_retired_inspection_epochs_reject_appearance() -> Result<(), String> {
        let mut editor = selected()?;
        let snapshot = changed(&editor)?;
        let request = editor
            .appearance_request(AppearanceScope::AllWidgets, snapshot, editor.stamp())
            .checked()?;
        let handle = editor.open_json().checked()?;
        let json_request = editor
            .appearance_request(AppearanceScope::AllWidgets, snapshot, editor.stamp())
            .checked()?;
        let token = editor
            .set_json_text(handle, editor.export_json().checked()?)
            .checked()?;
        editor.finish_json_parse(token).checked()?;
        let stamp = editor.stamp();
        let history = editor.history_len();
        let key = editor.accepted_config_key();
        check_eq!(
            editor.apply(Edit::ApplyAppearance(request)),
            Err(EditorError::JsonPending)
        );
        check_eq!(
            editor.appearance_request(AppearanceScope::Selected, snapshot, stamp),
            Err(EditorError::JsonPending)
        );
        let invalid_token = editor.set_json_text(handle, "{ bad JSON".into()).checked()?;
        editor.finish_json_parse(invalid_token).checked()?;
        check_eq!(
            editor.apply(Edit::ApplyAppearance(request)),
            Err(EditorError::JsonPending)
        );
        check_eq!(editor.json_draft().checked()?.text(), "{ bad JSON");
        check_eq!(
            (editor.stamp(), editor.history_len(), editor.accepted_config_key()),
            (stamp, history, key)
        );
        editor.discard_json().checked()?;
        // A target minted in this JSON inspection lifetime stays retired after Discard.
        check_eq!(
            editor.apply(Edit::ApplyAppearance(json_request)),
            Err(EditorError::StaleToken)
        );
        let renewed_request = editor
            .appearance_request(AppearanceScope::Selected, snapshot, editor.stamp())
            .checked()?;
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(2),
            }),
            Ok(editor.revision())
        );
        let before = state(&editor)?;
        check!(editor.apply(Edit::ApplyAppearance(renewed_request)).is_err());
        check_eq!(state(&editor)?, before);
        Ok(())
    }

    #[test]
    /// Invalid decimal/contrast snapshots reject before mutation, and applying to an empty view is an explicit no-op.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn invalid_typed_snapshot_and_empty_view_have_no_editor_effects() -> Result<(), String> {
        let mut editor = selected()?;
        let before = state(&editor)?;
        let mut snapshot = changed(&editor)?;
        snapshot.decimals = 4;
        check!(
            editor
                .appearance_request(AppearanceScope::AllWidgets, snapshot, editor.stamp())
                .is_err()
        );
        check_eq!(state(&editor)?, before);
        snapshot = changed(&editor)?;
        snapshot.colors.label = snapshot.colors.background;
        check!(
            editor
                .appearance_request(AppearanceScope::Selected, snapshot, editor.stamp())
                .is_err()
        );
        check_eq!(state(&editor)?, before);
        check_eq!(
            editor.apply(Edit::AddView { name: "Empty".into() }),
            Ok(editor.revision())
        );
        let request = editor
            .appearance_request(AppearanceScope::ThisView, changed(&selected()?)?, editor.stamp())
            .checked()?;
        let preview = editor.appearance_preview(request).checked()?;
        check_eq!(preview.target_count, 0);
        check!(!preview.changed);
        let empty_state = state(&editor)?;
        check_eq!(editor.apply(Edit::ApplyAppearance(request)), Ok(editor.revision()));
        check_eq!(state(&editor)?, empty_state);
        Ok(())
    }

    #[test]
    /// Denied reload clears the saved-status claim while preserving in-memory preset export.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn failed_explicit_reload_marks_storage_failed_without_losing_memory_records() -> Result<(), String> {
        let editor = selected()?;
        let mut store = PresetStore::restore(Ok(None));
        store.add("Mine", changed(&editor)?).checked()?;
        let request = store.begin_save().checked()?;
        store.finish_save(&request, Ok(())).checked()?;
        let before = store.export().checked()?;
        check!(store.reload(Err(StorageFailure::Denied)).is_err());
        check_eq!(store.status(), PresetStatus::Failed(StorageFailure::Denied));
        check_eq!(store.export().checked()?, before);
        Ok(())
    }

    #[test]
    /// Old command offers cannot mint fresh targets after JSON Discard even when editor stamp/session remain equal.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn captured_appearance_commands_cannot_acquire_post_discard_candidate_authority() -> Result<(), String> {
        for command in [
            Command::CopyAppearance,
            Command::ApplyAppearance(AppearanceScope::Selected),
            Command::ApplyAppearance(AppearanceScope::ThisView),
            Command::ApplyAppearance(AppearanceScope::AllWidgets),
        ] {
            let mut editor = selected()?;
            let handle = editor.open_json().checked()?;
            let stamp = editor.stamp();
            let session = AppearanceSession::default();
            let offer = session.offer(&editor, stamp);
            check!(offer.snapshot().is_some());
            let text = editor.export_json().checked()?;
            let token = editor.set_json_text(handle, text).checked()?;
            editor.finish_json_parse(token).checked()?;
            editor.discard_json().checked()?;
            check_eq!(editor.stamp(), stamp);
            check!(session.is_current(offer));
            let before = state(&editor)?;
            let mut workspace = WorkspaceState::default();
            check!(
                dispatch_with_appearance(&mut editor, &mut workspace, command, stamp, Some(offer)).is_err(),
                "old {command:?} acquired a new target"
            );
            check_eq!(state(&editor)?, before);
            let fresh = session.offer(&editor, stamp);
            check!(
                dispatch_with_appearance(&mut editor, &mut workspace, command, stamp, Some(fresh)).is_ok(),
                "fresh {command:?} did not recover"
            );
            check_eq!(state(&editor)?, before);
        }
        Ok(())
    }

    #[test]
    /// Malformed/oversized reloads preserve records but mark storage unavailable and retire prior pending writes.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn failed_reload_observations_retire_saved_status_and_old_write_authority() -> Result<(), String> {
        let editor = selected()?;
        let mut original = PresetStore::restore(Ok(None));
        original.add("Mine", changed(&editor)?).checked()?;
        let valid = original.export().checked()?;
        for invalid in [
            "{}".into(),
            valid.replace("\"version\":1", "\"version\":99"),
            " ".repeat(MAX_PRESET_BYTES + 1),
        ] {
            for pending in [false, true] {
                let mut store = PresetStore::restore(Ok(Some(valid.clone())));
                let request = if pending {
                    Some(store.begin_save().checked()?)
                } else {
                    None
                };
                let before = store.export().checked()?;
                check!(store.reload(Ok(Some(invalid.clone()))).is_err());
                check!(
                    matches!(store.status(), PresetStatus::Unavailable(_)),
                    "failed observation retained {:?}",
                    store.status()
                );
                check_eq!(store.export().checked()?, before);
                check!(store.begin_save().is_err());
                if let Some(retired_write) = request {
                    check!(!store.save_is_current(&retired_write));
                    check_eq!(store.finish_save(&retired_write, Ok(())), Err(PresetError::Stale));
                }
            }
        }
        Ok(())
    }

    #[test]
    /// Denied explicit replacement observation uses the actual producer, preserves presets and rejects outstanding
    /// write authority.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn denied_replace_observation_uses_the_real_producer_and_preserves_presets() -> Result<(), String> {
        let editor = selected()?;
        let mut original = PresetStore::restore(Ok(None));
        original.add("Mine", changed(&editor)?).checked()?;
        let valid = original.export().checked()?;
        for pending in [false, true] {
            let mut store = PresetStore::restore(Ok(Some(valid.clone())));
            let request = if pending {
                Some(store.begin_save().checked()?)
            } else {
                None
            };
            check!(matches!(
                store.begin_replace_observation(Err(StorageFailure::Denied)),
                Err(PresetError::Storage(StorageFailure::Denied))
            ));
            check_eq!(store.status(), PresetStatus::Failed(StorageFailure::Denied));
            check_eq!(store.export().checked()?, valid);
            check!(store.begin_save().is_err());
            if let Some(pending_write) = request {
                check!(!store.save_is_current(&pending_write));
                check_eq!(store.check_write(&pending_write, Some(&valid)), Err(PresetError::Stale));
            }
        }
        Ok(())
    }

    #[test]
    /// Closing current preview returns its original scope; stale close/focus return cannot affect a changed source or
    /// newer preview.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn closing_preview_returns_original_scope_and_retires_stale_focus_returns() -> Result<(), String> {
        for applied in [false, true] {
            for scope in AppearanceScope::ALL {
                let mut editor = selected()?;
                let mut session = AppearanceSession::default();
                session
                    .choose(AppearanceSource::Preset(changed(&editor)?), None)
                    .checked()?;
                let offer = session.offer(&editor, editor.stamp());
                let request = offer.request(scope).checked()?;
                session.stage(request, offer).checked()?;
                if applied {
                    check_eq!(editor.apply(Edit::ApplyAppearance(request)), Ok(editor.revision()));
                }
                check_eq!(session.close_preview(request, offer), Ok(scope));
                check_eq!(session.request(), None);
                check!(!session.is_current(offer));
                let returned = session.offer(&editor, editor.stamp());
                check!(session.can_return_focus(returned));
                check_eq!(session.close_preview(request, offer), Err(PresetError::Stale));
                session.choose(AppearanceSource::Selected, None).checked()?;
                check!(!session.can_return_focus(returned));
                let fresh = session.offer(&editor, editor.stamp());
                let newer = fresh.request(scope).checked()?;
                session.stage(newer, fresh).checked()?;
                check!(!session.can_return_focus(fresh));
                check_eq!(session.close_preview(request, offer), Err(PresetError::Stale));
                check_eq!(session.request(), Some(newer));
            }
        }
        let editor = selected()?;
        let mut session = AppearanceSession::default();
        let offer = session.offer(&editor, editor.stamp());
        let old = offer.request(AppearanceScope::Selected).checked()?;
        let newer = offer.request(AppearanceScope::AllWidgets).checked()?;
        session.stage(old, offer).checked()?;
        session.stage(newer, offer).checked()?;
        check!(session.is_current(offer));
        check_eq!(session.close_preview(old, offer), Err(PresetError::Stale));
        check_eq!(session.request(), Some(newer));
        check!(!session.can_return_focus(offer));
        Ok(())
    }
}
