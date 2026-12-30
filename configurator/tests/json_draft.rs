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
//! JSON draft authority, parser admission and read-only inspection regressions.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! JSON draft authority, parser admission and read-only inspection regressions.
    use dashboard_configurator::config::*;
    use dashboard_configurator::diagnostic::collect_candidate;
    use dashboard_configurator::editor::*;
    use dashboard_configurator::json_draft::JsonState;

    use super::fixture_checks::{Checked as _, check, check_eq};

    #[test]
    /// Equal-text input and parse completion advance draft projection without changing accepted identity or history.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn draft_projection_tracks_equal_text_and_parse_phase_without_accepted_mutation() -> Result<(), String> {
        use dashboard_configurator::json_draft::JsonPhase;
        let mut editor = Editor::try_default().checked()?;
        let stamp = editor.stamp();
        let key = editor.accepted_config_key();
        let handle = editor.open_json().checked()?;
        let clean = editor.json_draft().checked()?.projection();
        check_eq!(clean.phase(), JsonPhase::Clean);
        let text = editor.json_draft().checked()?.text().to_owned();
        let token = editor.set_json_text(handle, text.clone()).checked()?;
        let pending = editor.json_draft().checked()?.projection();
        check!(pending != clean);
        check_eq!(pending.phase(), JsonPhase::Pending);
        editor.finish_json_parse(token).checked()?;
        let parsed = editor.json_draft().checked()?.projection();
        check!(parsed != pending);
        check_eq!(parsed.phase(), JsonPhase::ValidUnapplied);
        let parse_token = editor.set_json_text(handle, text).checked()?;
        check!(
            editor
                .json_draft()
                .is_some_and(|current| current.is_current_parse(parse_token))
        );
        let second = editor.json_draft().checked()?.projection();
        check!(second != pending);
        check_eq!(
            (editor.stamp(), editor.accepted_config_key(), editor.history_len()),
            (stamp, key, (0, 0))
        );
        check_eq!(
            editor.set_json_text(handle, "\u{105}".repeat(MAX_JSON_BYTES)),
            Err(EditorError::JsonTooLong)
        );
        check_eq!(editor.json_draft().checked()?.projection(), second);
        let invalid_token = editor.set_json_text(handle, "{".into()).checked()?;
        editor.finish_json_parse(invalid_token).checked()?;
        check_eq!(
            editor.json_draft().checked()?.projection().phase(),
            JsonPhase::SyntaxError
        );
        Ok(())
    }

    #[test]
    /// Candidate preview falls back to the boot view only when that view is uniquely resolvable; accepted selection
    /// stays unchanged.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn json_view_fallback_is_guarded_and_does_not_select_another_firmware_view() -> Result<(), String> {
        use dashboard_configurator::json_draft::inspection_view;
        let mut candidate = default_config();
        check_eq!(inspection_view(&candidate, 255), Some(candidate.boot_view));
        candidate.views.clear();
        check_eq!(inspection_view(&candidate, 1), None);
        let mut empty_candidate = default_config();
        empty_candidate.views.clear();
        empty_candidate
            .views
            .push(View {
                orientation: None,
                id: 4,
                name: "ONE".try_into().checked()?,
            })
            .checked()?;
        empty_candidate
            .views
            .push(empty_candidate.views.first().checked()?.clone())
            .checked()?;
        check_eq!(inspection_view(&empty_candidate, 4), None);

        Ok(())
    }

    /// Replaces the open draft in `editor` with `text` and synchronously completes its current parse; returns an error
    /// on fixture setup failure.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn parse_text(
        editor: &mut Editor,
        text: String,
    ) -> Result<(), String> {
        let handle = editor.open_json().checked()?;
        let token = editor.set_json_text(handle, text).checked()?;
        editor.finish_json_parse(token).checked()?;

        Ok(())
    }

    #[test]
    /// Opening JSON preserves export authority; even identical typed text requires apply or discard before export.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn opening_is_clean_but_the_first_identical_keystroke_blocks_export_until_discard() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let before = editor.stamp();
        let bytes = editor.export_binary().checked()?;
        let draft = editor.open_json().checked()?;
        check!(!editor.has_pending_json());
        check_eq!(editor.action_readiness().block, None);
        check_eq!(editor.stamp(), before);
        let text = editor.json_draft().checked()?.text().to_owned();
        let token = editor.set_json_text(draft, text).checked()?;
        check_eq!(editor.action_readiness().block, Some(ActionBlock::JsonPending));
        check_eq!(editor.export_binary(), Err(EditorError::JsonPending));
        check_eq!(editor.history_len(), (0, 0));
        editor.finish_json_parse(token).checked()?;
        check_eq!(editor.json_preview_label(), Some("UNAPPLIED JSON PREVIEW"));
        check_eq!(editor.preview().config(), &default_config());
        editor.discard_json().checked()?;
        check_eq!(editor.stamp(), before);
        check_eq!(editor.export_binary().checked()?, bytes);
        Ok(())
    }

    #[test]
    /// Semantic and syntax errors retain inspectable draft diagnostics while preserving accepted configuration and
    /// history.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn semantic_invalid_and_syntax_invalid_candidates_do_not_replace_accepted_state() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let bytes = editor.export_binary().checked()?;
        let json = editor.export_json().checked()?;
        parse_text(&mut editor, json.replacen("\"decimals\":2", "\"decimals\":255", 1))?;
        check_eq!(editor.json_preview_label(), Some("INVALID PREVIEW"));
        check!(
            matches!(editor.json_draft().checked()?.state(), JsonState::Candidate { report, config: _ } if !report.issues.is_empty())
        );
        check!(matches!(editor.apply_json(), Err(EditorError::Validation(_))));
        check_eq!(editor.history_len(), (0, 0));
        let handle = editor.json_draft().checked()?.handle();
        let token = editor.set_json_text(handle, "{\n  bad".into()).checked()?;
        check!(matches!(editor.json_draft().checked()?.state(), JsonState::Unparsed));
        editor.finish_json_parse(token).checked()?;
        check!(
            matches!(editor.json_draft().checked()?.state(), JsonState::SyntaxError { line: 2, column: 3, message } if !message.is_empty())
        );
        check_eq!(editor.json_preview_label(), Some("INVALID JSON"));
        check!(editor.apply_json().is_err());
        editor.discard_json().checked()?;
        check_eq!(editor.export_binary().checked()?, bytes);
        Ok(())
    }

    #[test]
    /// Parse completion rejects handles from earlier text, discarded transactions, and another editor owner.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn parse_tokens_track_each_keystroke_transaction_and_editor_owner() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let text = editor.export_json().checked()?;
        let draft = editor.open_json().checked()?;
        let old = editor.set_json_text(draft, text.clone()).checked()?;
        let current = editor.set_json_text(draft, text.clone()).checked()?;
        check_eq!(editor.finish_json_parse(old), Err(EditorError::StaleToken));
        editor.finish_json_parse(current).checked()?;
        editor.discard_json().checked()?;
        let reopened = editor.open_json().checked()?;
        let newer = editor.set_json_text(reopened, text.clone()).checked()?;
        check_eq!(editor.finish_json_parse(current), Err(EditorError::StaleToken));
        let mut replacement = Editor::try_default().checked()?;
        parse_text(&mut replacement, text)?;
        check_eq!(replacement.finish_json_parse(newer), Err(EditorError::StaleToken));
        Ok(())
    }

    #[test]
    /// Discarding typed JSON does not revive import or prepared-save authority captured before typing.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn typing_retires_existing_import_and_prepared_save_even_after_discard() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let bytes = editor.export_binary().checked()?;
        let text = editor.export_json().checked()?;
        let import = editor.begin_import().checked()?;
        let draft = editor.open_json().checked()?;
        let parse_token = editor.set_json_text(draft, text.clone()).checked()?;
        check!(
            editor
                .json_draft()
                .is_some_and(|current| current.is_current_parse(parse_token))
        );
        editor.discard_json().checked()?;
        check_eq!(
            editor.complete_import(import, ImportFormat::Binary, &bytes),
            Err(EditorError::StaleToken)
        );
        let save = editor.begin_save().checked()?;
        let next_draft = editor.open_json().checked()?;
        let next_parse = editor.set_json_text(next_draft, text).checked()?;
        check!(
            editor
                .json_draft()
                .is_some_and(|current| current.is_current_parse(next_parse))
        );
        check!(!editor.save_is_current(save.token()));
        editor.discard_json().checked()?;
        check_eq!(
            editor.acknowledge_save(save.token(), Ok(())),
            Err(EditorError::StaleToken)
        );
        Ok(())
    }

    #[test]
    /// An accepted import invalidates the old clean JSON handle and its delayed parser completion.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn accepted_import_retires_clean_json_handles_and_parse_callbacks() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let text = editor.export_json().checked()?;
        let handle = editor.open_json().checked()?;
        let token = editor.begin_import().checked()?;
        check_eq!(
            editor.complete_import(token, ImportFormat::Json, text.as_bytes()),
            Ok(editor.revision())
        );
        check_eq!(editor.set_json_text(handle, text), Err(EditorError::StaleToken));
        Ok(())
    }

    #[test]
    /// The exact byte limit is accepted; multibyte overflow preserves current text and parser authority.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn utf8_limit_rejects_overflow_without_accepting_text_or_retiring_the_current_parse() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let text = editor.export_json().checked()?;
        let mut exact = text;
        exact.push_str(&" ".repeat(MAX_JSON_BYTES - exact.len()));
        let draft = editor.open_json().checked()?;
        let token = editor.set_json_text(draft, exact.clone()).checked()?;
        check_eq!(
            editor.set_json_text(draft, format!("{exact}\u{105}")),
            Err(EditorError::JsonTooLong)
        );
        check_eq!(editor.json_draft().checked()?.text(), exact);
        editor.finish_json_parse(token).checked()?;
        check_eq!(editor.apply_json(), Ok(editor.revision()));
        check_eq!(editor.preview().config(), &default_config());
        check_eq!(editor.history_len(), (1, 0));
        Ok(())
    }

    #[test]
    /// Apply creates one undo entry, distinguishes accepted revision from content identity, and reparses current text
    /// before admission.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn apply_is_one_atomic_undo_entry_and_reparses_the_current_text() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let before = editor.export_binary().checked()?;
        let json = editor.export_json().checked()?;
        parse_text(
            &mut editor,
            json.replacen("\"reduced_motion\":false", "\"reduced_motion\":true", 1),
        )?;
        let key = editor.accepted_config_key();
        check_eq!(editor.apply_json(), Ok(editor.revision()));
        check!(!editor.has_pending_json());
        check!(editor.preview().config().reduced_motion);
        check!(editor.accepted_config_key() != key);
        check_eq!(editor.history_len(), (1, 0));
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.export_binary().checked()?, before);
        let same_key = editor.accepted_config_key();
        let rev = editor.accepted_revision();
        parse_text(&mut editor, json)?;
        check_eq!(editor.apply_json(), Ok(editor.revision()));
        check_eq!(editor.history_len(), (1, 0));
        check!(editor.accepted_revision() != rev);
        check_eq!(editor.accepted_config_key(), same_key);
        let text = editor.export_json().checked()?;
        parse_text(&mut editor, text)?;
        let handle = editor.json_draft().checked()?.handle();
        let parse_token = editor.set_json_text(handle, "{".into()).checked()?;
        check!(
            editor
                .json_draft()
                .is_some_and(|current| current.is_current_parse(parse_token))
        );
        check!(editor.apply_json().is_err());
        check!(editor.has_pending_json());
        check_eq!(editor.history_len(), (1, 0));
        Ok(())
    }

    #[test]
    /// Pending JSON blocks visual edits, selection, history, imports, pointer sessions, save and export without
    /// advancing accepted state.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn all_public_visual_and_persistence_actions_recheck_pending_json() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let text = editor.export_json().checked()?;
        let field = editor.field_token();
        parse_text(&mut editor, text)?;
        let stamp = editor.stamp();
        check_eq!(
            editor.apply(Edit::SetReducedMotion(true)),
            Err(EditorError::JsonPending)
        );
        check_eq!(
            editor.set_raw(field, RawField::ViewName(1), "New".into()),
            Err(EditorError::JsonPending)
        );
        check_eq!(editor.undo(), Err(EditorError::JsonPending));
        check_eq!(editor.redo(), Err(EditorError::JsonPending));
        check_eq!(editor.begin_import(), Err(EditorError::JsonPending));
        check_eq!(
            editor.begin_pointer(1, PointerTarget::Widget(1)),
            Err(EditorError::JsonPending)
        );
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(1)
            }),
            Err(EditorError::JsonPending)
        );
        check_eq!(editor.discard_raw(), Err(EditorError::JsonPending));
        check!(matches!(editor.begin_save(), Err(EditorError::JsonPending)));
        check_eq!(editor.export_json(), Err(EditorError::JsonPending));
        check_eq!(editor.export_binary(), Err(EditorError::JsonPending));
        check_eq!(editor.stamp(), stamp);
        check_eq!(editor.history_len(), (0, 0));
        Ok(())
    }

    #[test]
    /// Inspection checks candidate indices, reports duplicate parent identity, and expires when the draft is discarded.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn semantic_inspection_checks_exact_candidate_indices_and_duplicate_parent_view_ids() -> Result<(), String> {
        let mut large = default_config();
        large.widgets.get_mut(7).checked()?.display.decimals = 255;
        let report = collect_candidate(&large);
        let old_location = report.issues.first().checked()?.location;
        let mut editor = Editor::try_default().checked()?;
        let mut small = default_config();
        small.widgets.truncate(1);
        small.views.push(small.views.first().checked()?.clone()).checked()?;
        small.widgets.first_mut().checked()?.display.decimals = 255;
        parse_text(&mut editor, serde_json::to_string(&small).checked()?)?;
        check_eq!(editor.inspection_target(old_location), Err(EditorError::InvalidIndex));
        let JsonState::Candidate {
            report: smaller_report,
            config: _,
        } = editor.json_draft().checked()?.state()
        else {
            return Err("expected JSON candidate".to_owned());
        };
        let location = smaller_report
            .issues
            .iter()
            .find(|issue| issue.location.field() == Field::Decimals)
            .checked()?
            .location;
        let target = editor.inspection_target(location).checked()?;
        check_eq!(editor.inspect(target).checked()?.widget_index, Some(0));
        check!(!editor.inspect(target).checked()?.id_lookup_unambiguous);
        editor.discard_json().checked()?;
        check_eq!(editor.inspect(target), Err(EditorError::StaleToken));
        Ok(())
    }

    #[test]
    /// JSON inspection of an invalid raw draft cannot edit text and its handle stays stale after raw repair.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn visual_raw_inspection_is_read_only_and_needs_a_fresh_transaction_after_repair() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::ViewName(1), String::new()),
            Ok(editor.revision())
        );
        let revision = editor.revision();
        let raw = editor.raw_fields().to_vec();
        let handle = editor.open_json().checked()?;
        check!(editor.json_draft().checked()?.is_read_only());
        check_eq!(
            editor.set_json_text(handle, "{}".into()),
            Err(EditorError::InvalidDraft)
        );
        check_eq!(editor.raw_fields(), raw);
        check_eq!(editor.revision(), revision);
        editor.discard_json().checked()?;
        check_eq!(editor.raw_fields(), raw);
        check_eq!(editor.discard_raw(), Ok(editor.revision()));
        check_eq!(editor.set_json_text(handle, "{}".into()), Err(EditorError::StaleToken));
        let fresh = editor.open_json().checked()?;
        check!(!editor.json_draft().checked()?.is_read_only());
        check!(editor.set_json_text(fresh, "{}".into()).is_ok());
        Ok(())
    }

    #[test]
    /// Duplicate widget IDs remain inspectable by candidate position without selection changes; new text retires the
    /// target.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn indexed_inspection_of_duplicate_ids_is_read_only_and_stales_on_new_text() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let mut config = default_config();
        config.widgets.get_mut(1).checked()?.id = config.widgets.first().checked()?.id;
        let text = serde_json::to_string(&config).checked()?;
        parse_text(&mut editor, text.clone())?;
        let JsonState::Candidate { report, config: _ } = editor.json_draft().checked()?.state() else {
            return Err("expected JSON candidate".to_owned());
        };
        let issue = report
            .issues
            .iter()
            .find(|issue| issue.location.field() == Field::WidgetId)
            .checked()?;
        let target = editor.inspection_target(issue.location).checked()?;
        let before = (editor.stamp(), editor.selection(), editor.history_len());
        let resolved = editor.inspect(target).checked()?;
        check_eq!(resolved.widget_index, Some(1));
        check_eq!(resolved.json_path.as_deref(), Some("/widgets/1/id"));
        check!(!resolved.id_lookup_unambiguous);
        check_eq!((editor.stamp(), editor.selection(), editor.history_len()), before);
        check_eq!(editor.json_draft().checked()?.text(), text);
        let handle = editor.json_draft().checked()?.handle();
        let parse_token = editor.set_json_text(handle, "{}".into()).checked()?;
        check!(
            editor
                .json_draft()
                .is_some_and(|current| current.is_current_parse(parse_token))
        );
        check_eq!(editor.inspect(target), Err(EditorError::StaleToken));
        Ok(())
    }

    #[test]
    /// Raw-field inspection preserves invalid text, accepted revision, selection and history, then expires on discard.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn raw_inspection_resolves_another_invalid_field_without_selecting_or_accepting_it() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(1),
            }),
            Ok(editor.revision())
        );
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(1, WidgetField::Decimals),
                "bad".into(),
            ),
            Ok(editor.revision())
        );
        let target = editor.raw_inspection_target(0).checked()?;
        let before = (editor.stamp(), editor.selection(), editor.history_len());
        let resolved = editor.inspect(target).checked()?;
        check_eq!(resolved.raw_field, Some(RawField::Widget(1, WidgetField::Decimals)));
        check!(resolved.id_lookup_unambiguous);
        check_eq!((editor.stamp(), editor.selection(), editor.history_len()), before);
        check_eq!(editor.raw_fields().first().checked()?.text, "bad");
        check_eq!(editor.discard_raw(), Ok(editor.revision()));
        check_eq!(editor.inspect(target), Err(EditorError::StaleToken));
        Ok(())
    }

    #[test]
    /// Current-schema parsing rejects duplicate or unknown fields, wrong versions, trailing values, oversize bytes and
    /// nested invalid documents.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn strict_current_parser_preserves_duplicate_unknown_version_and_size_checks() -> Result<(), String> {
        let text = Editor::try_default().checked()?.export_json().checked()?;
        check_eq!(
            parse_current_json_candidate(text.as_bytes()).checked()?,
            default_config()
        );
        let version_field = format!("\"version\":{VERSION}");
        for bad in [
            text.replacen(&version_field, &format!("{version_field},{version_field}"), 1),
            text.replacen(&version_field, &format!("{version_field},\"unknown\":0"), 1),
            text.replacen(
                &version_field,
                &format!("{version_field},\"unknown\":0,\"unknown\":1"),
                1,
            ),
            text.replacen("\"reference\":0.0", "\"reference\":0.0,\"reference\":0.0", 1),
            text.replacen("\"trigger_high\":0.0", "\"trigger_high\":0.0,\"trigger_high\":0.0", 1),
            text.replacen("\"trigger_high\":0.0", "\"trigger_high\":0.0,\"unknown\":0", 1),
            format!("{text} null"),
        ] {
            check!(bad != text, "fixture must contain the intended mutation");
            check!(matches!(
                parse_current_json_candidate(bad.as_bytes()),
                Err(ConfigError::Json { line: _, column: _ })
            ));
        }
        for version in (0..VERSION).chain([VERSION + 1]) {
            let bad = text.replacen(&version_field, &format!("\"version\":{version}"), 1);
            check_eq!(parse_current_json_candidate(bad.as_bytes()), Err(ConfigError::Version));
        }
        let mut bands = default_config();
        bands
            .widgets
            .first_mut()
            .checked()?
            .advanced
            .set_bands(&[Band::new(0.0, 1.0, Color(0xFFFF), "ONE").checked()?])
            .checked()?;
        let band_text = serde_json::to_string(&bands).checked()?;
        for bad in [
            band_text.replacen("\"min\":0.0", "\"min\":0.0,\"min\":0.0", 1),
            band_text.replacen("\"min\":0.0", "\"min\":0.0,\"unknown\":0", 1),
        ] {
            check!(bad != band_text);
            check!(matches!(
                parse_current_json_candidate(bad.as_bytes()),
                Err(ConfigError::Json { line: _, column: _ })
            ));
        }
        check_eq!(
            parse_current_json_candidate(&vec![b' '; MAX_JSON_BYTES + 1]),
            Err(ConfigError::Length)
        );
        for depth in [127, 128, 129] {
            let bad = format!("{}0{}", "[".repeat(depth), "]".repeat(depth));
            check!(matches!(
                parse_current_json_candidate(bad.as_bytes()),
                Err(ConfigError::Json { line: _, column: _ })
            ));
        }
        Ok(())
    }
}
