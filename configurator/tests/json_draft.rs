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

use dashboard_configurator::config::*;
use dashboard_configurator::editor::*;
use dashboard_configurator::json_draft::JsonState;

#[test]
/// Equal-text input and parse completion advance draft projection without changing accepted identity or history.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn draft_projection_tracks_equal_text_and_parse_phase_without_accepted_mutation() -> Result<(), EditorError> {
    use dashboard_configurator::json_draft::JsonPhase;
    let mut editor = Editor::try_default()?;
    let stamp = editor.stamp();
    let key = editor.accepted_config_key();
    let handle = editor.open_json().unwrap();
    let clean = editor.json_draft().unwrap().projection();
    assert_eq!(clean.phase(), JsonPhase::Clean);
    let text = editor.json_draft().unwrap().text().to_owned();
    let token = editor.set_json_text(handle, text.clone()).unwrap();
    let pending = editor.json_draft().unwrap().projection();
    assert_ne!(pending, clean);
    assert_eq!(pending.phase(), JsonPhase::Pending);
    editor.finish_json_parse(token).unwrap();
    let parsed = editor.json_draft().unwrap().projection();
    assert_ne!(parsed, pending);
    assert_eq!(parsed.phase(), JsonPhase::ValidUnapplied);
    let parse_token = editor.set_json_text(handle, text).unwrap();
    assert!(
        editor
            .json_draft()
            .is_some_and(|draft| draft.is_current_parse(parse_token))
    );
    let second = editor.json_draft().unwrap().projection();
    assert_ne!(second, pending);
    assert_eq!(
        (editor.stamp(), editor.accepted_config_key(), editor.history_len()),
        (stamp, key, (0, 0))
    );
    assert_eq!(
        editor.set_json_text(handle, "ą".repeat(MAX_JSON_BYTES)),
        Err(EditorError::JsonTooLong)
    );
    assert_eq!(editor.json_draft().unwrap().projection(), second);
    let token = editor.set_json_text(handle, "{".into()).unwrap();
    editor.finish_json_parse(token).unwrap();
    assert_eq!(
        editor.json_draft().unwrap().projection().phase(),
        JsonPhase::SyntaxError
    );
    Ok(())
}

#[test]
/// Candidate preview falls back to the boot view only when that view is uniquely resolvable; accepted selection stays
/// unchanged.
fn json_view_fallback_is_guarded_and_does_not_select_another_firmware_view() {
    use dashboard_configurator::json_draft::inspection_view;
    let mut candidate = default_config();
    assert_eq!(inspection_view(&candidate, 255), Some(candidate.boot_view));
    candidate.views.clear();
    assert_eq!(inspection_view(&candidate, 1), None);
    let mut candidate = default_config();
    candidate.views.clear();
    candidate
        .views
        .push(View {
            orientation: None,
            id: 4,
            name: "ONE".try_into().unwrap(),
        })
        .unwrap();
    candidate.views.push(candidate.views[0].clone()).unwrap();
    assert_eq!(inspection_view(&candidate, 4), None);
}

/// Replaces the open draft in `editor` with `text` and synchronously completes its current parse; panics on fixture
/// setup failure.
fn parse_text(
    editor: &mut Editor,
    text: String,
) {
    let handle = editor.open_json().unwrap();
    let token = editor.set_json_text(handle, text).unwrap();
    editor.finish_json_parse(token).unwrap();
}

#[test]
/// Opening JSON preserves export authority; even identical typed text requires apply or discard before export.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn opening_is_clean_but_the_first_identical_keystroke_blocks_export_until_discard() -> Result<(), EditorError> {
    let mut editor = Editor::try_default()?;
    let before = editor.stamp();
    let bytes = editor.export_binary().unwrap();
    let draft = editor.open_json().unwrap();
    assert!(!editor.has_pending_json());
    assert_eq!(editor.action_readiness().block, None);
    assert_eq!(editor.stamp(), before);
    let text = editor.json_draft().unwrap().text().to_owned();
    let token = editor.set_json_text(draft, text).unwrap();
    assert_eq!(editor.action_readiness().block, Some(ActionBlock::JsonPending));
    assert_eq!(editor.export_binary(), Err(EditorError::JsonPending));
    assert_eq!(editor.history_len(), (0, 0));
    editor.finish_json_parse(token).unwrap();
    assert_eq!(editor.json_preview_label(), Some("UNAPPLIED JSON PREVIEW"));
    assert_eq!(editor.preview().config(), &default_config());
    editor.discard_json().unwrap();
    assert_eq!(editor.stamp(), before);
    assert_eq!(editor.export_binary().unwrap(), bytes);
    Ok(())
}

#[test]
/// Semantic and syntax errors retain inspectable draft diagnostics while preserving accepted configuration and history.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn semantic_invalid_and_syntax_invalid_candidates_do_not_replace_accepted_state() -> Result<(), EditorError> {
    let mut editor = Editor::try_default()?;
    let bytes = editor.export_binary().unwrap();
    let json = editor.export_json().unwrap();
    parse_text(&mut editor, json.replacen("\"decimals\":2", "\"decimals\":255", 1));
    assert_eq!(editor.json_preview_label(), Some("INVALID PREVIEW"));
    assert!(
        matches!(editor.json_draft().unwrap().state(), JsonState::Candidate { report, .. } if !report.issues.is_empty())
    );
    assert!(matches!(editor.apply_json(), Err(EditorError::Validation(_))));
    assert_eq!(editor.history_len(), (0, 0));
    let handle = editor.json_draft().unwrap().handle();
    let token = editor.set_json_text(handle, "{\n  bad".into()).unwrap();
    assert!(matches!(editor.json_draft().unwrap().state(), JsonState::Unparsed));
    editor.finish_json_parse(token).unwrap();
    assert!(
        matches!(editor.json_draft().unwrap().state(), JsonState::SyntaxError { line: 2, column: 3, message } if !message.is_empty())
    );
    assert_eq!(editor.json_preview_label(), Some("INVALID JSON"));
    assert!(editor.apply_json().is_err());
    editor.discard_json().unwrap();
    assert_eq!(editor.export_binary().unwrap(), bytes);
    Ok(())
}

#[test]
/// Parse completion rejects handles from earlier text, discarded transactions, and another editor owner.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn parse_tokens_track_each_keystroke_transaction_and_editor_owner() -> Result<(), EditorError> {
    let mut editor = Editor::try_default()?;
    let text = editor.export_json().unwrap();
    let draft = editor.open_json().unwrap();
    let old = editor.set_json_text(draft, text.clone()).unwrap();
    let current = editor.set_json_text(draft, text.clone()).unwrap();
    assert_eq!(editor.finish_json_parse(old), Err(EditorError::StaleToken));
    editor.finish_json_parse(current).unwrap();
    editor.discard_json().unwrap();
    let draft = editor.open_json().unwrap();
    let newer = editor.set_json_text(draft, text.clone()).unwrap();
    assert_eq!(editor.finish_json_parse(current), Err(EditorError::StaleToken));
    let mut replacement = Editor::try_default()?;
    parse_text(&mut replacement, text);
    assert_eq!(replacement.finish_json_parse(newer), Err(EditorError::StaleToken));
    Ok(())
}

#[test]
/// Discarding typed JSON does not revive import or prepared-save authority captured before typing.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn typing_retires_existing_import_and_prepared_save_even_after_discard() -> Result<(), EditorError> {
    let mut editor = Editor::try_default()?;
    let bytes = editor.export_binary().unwrap();
    let text = editor.export_json().unwrap();
    let import = editor.begin_import().unwrap();
    let draft = editor.open_json().unwrap();
    let parse_token = editor.set_json_text(draft, text.clone()).unwrap();
    assert!(
        editor
            .json_draft()
            .is_some_and(|draft| draft.is_current_parse(parse_token))
    );
    editor.discard_json().unwrap();
    assert_eq!(
        editor.complete_import(import, ImportFormat::Binary, &bytes),
        Err(EditorError::StaleToken)
    );
    let save = editor.begin_save().unwrap();
    let draft = editor.open_json().unwrap();
    let parse_token = editor.set_json_text(draft, text).unwrap();
    assert!(
        editor
            .json_draft()
            .is_some_and(|draft| draft.is_current_parse(parse_token))
    );
    assert!(!editor.save_is_current(save.token()));
    editor.discard_json().unwrap();
    assert_eq!(
        editor.acknowledge_save(save.token(), Ok(())),
        Err(EditorError::StaleToken)
    );
    Ok(())
}

#[test]
/// An accepted import invalidates the old clean JSON handle and its delayed parser completion.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn accepted_import_retires_clean_json_handles_and_parse_callbacks() -> Result<(), EditorError> {
    let mut editor = Editor::try_default()?;
    let text = editor.export_json().unwrap();
    let handle = editor.open_json().unwrap();
    let token = editor.begin_import().unwrap();
    assert_eq!(
        editor.complete_import(token, ImportFormat::Json, text.as_bytes()),
        Ok(editor.revision())
    );
    assert_eq!(editor.set_json_text(handle, text), Err(EditorError::StaleToken));
    Ok(())
}

#[test]
/// The exact byte limit is accepted; multibyte overflow preserves current text and parser authority.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn utf8_limit_rejects_overflow_without_accepting_text_or_retiring_the_current_parse() -> Result<(), EditorError> {
    let mut editor = Editor::try_default()?;
    let text = editor.export_json().unwrap();
    let mut exact = text.clone();
    exact.push_str(&" ".repeat(MAX_JSON_BYTES - exact.len()));
    let draft = editor.open_json().unwrap();
    let token = editor.set_json_text(draft, exact.clone()).unwrap();
    assert_eq!(
        editor.set_json_text(draft, format!("{exact}ą")),
        Err(EditorError::JsonTooLong)
    );
    assert_eq!(editor.json_draft().unwrap().text(), exact);
    editor.finish_json_parse(token).unwrap();
    assert_eq!(editor.apply_json(), Ok(editor.revision()));
    assert_eq!(editor.preview().config(), &default_config());
    assert_eq!(editor.history_len(), (1, 0));
    Ok(())
}

#[test]
/// Apply creates one undo entry, distinguishes accepted revision from content identity, and reparses current text
/// before admission.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn apply_is_one_atomic_undo_entry_and_reparses_the_current_text() -> Result<(), EditorError> {
    let mut editor = Editor::try_default()?;
    let before = editor.export_binary().unwrap();
    let json = editor.export_json().unwrap();
    parse_text(
        &mut editor,
        json.replacen("\"reduced_motion\":false", "\"reduced_motion\":true", 1),
    );
    let key = editor.accepted_config_key();
    assert_eq!(editor.apply_json(), Ok(editor.revision()));
    assert!(!editor.has_pending_json());
    assert!(editor.preview().config().reduced_motion);
    assert_ne!(editor.accepted_config_key(), key);
    assert_eq!(editor.history_len(), (1, 0));
    assert_eq!(editor.undo(), Ok(editor.revision()));
    assert_eq!(editor.export_binary().unwrap(), before);
    let same_key = editor.accepted_config_key();
    let rev = editor.accepted_revision();
    parse_text(&mut editor, json);
    assert_eq!(editor.apply_json(), Ok(editor.revision()));
    assert_eq!(editor.history_len(), (1, 0));
    assert_ne!(editor.accepted_revision(), rev);
    assert_eq!(editor.accepted_config_key(), same_key);
    let text = editor.export_json().unwrap();
    parse_text(&mut editor, text);
    let handle = editor.json_draft().unwrap().handle();
    let parse_token = editor.set_json_text(handle, "{".into()).unwrap();
    assert!(
        editor
            .json_draft()
            .is_some_and(|draft| draft.is_current_parse(parse_token))
    );
    assert!(editor.apply_json().is_err());
    assert!(editor.has_pending_json());
    assert_eq!(editor.history_len(), (1, 0));
    Ok(())
}

#[test]
/// Pending JSON blocks visual edits, selection, history, imports, pointer sessions, save and export without advancing
/// accepted state.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn all_public_visual_and_persistence_actions_recheck_pending_json() -> Result<(), EditorError> {
    let mut editor = Editor::try_default()?;
    let text = editor.export_json().unwrap();
    let field = editor.field_token();
    parse_text(&mut editor, text);
    let stamp = editor.stamp();
    assert_eq!(
        editor.apply(Edit::SetReducedMotion(true)),
        Err(EditorError::JsonPending)
    );
    assert_eq!(
        editor.set_raw(field, RawField::ViewName(1), "New".into()),
        Err(EditorError::JsonPending)
    );
    assert_eq!(editor.undo(), Err(EditorError::JsonPending));
    assert_eq!(editor.redo(), Err(EditorError::JsonPending));
    assert_eq!(editor.begin_import(), Err(EditorError::JsonPending));
    assert_eq!(
        editor.begin_pointer(1, PointerTarget::Widget(1)),
        Err(EditorError::JsonPending)
    );
    assert_eq!(
        editor.select(Selection {
            view: 1,
            widget: Some(1)
        }),
        Err(EditorError::JsonPending)
    );
    assert_eq!(editor.discard_raw(), Err(EditorError::JsonPending));
    assert!(matches!(editor.begin_save(), Err(EditorError::JsonPending)));
    assert_eq!(editor.export_json(), Err(EditorError::JsonPending));
    assert_eq!(editor.export_binary(), Err(EditorError::JsonPending));
    assert_eq!(editor.stamp(), stamp);
    assert_eq!(editor.history_len(), (0, 0));
    Ok(())
}

#[test]
/// Inspection checks candidate indices, reports duplicate parent identity, and expires when the draft is discarded.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn semantic_inspection_checks_exact_candidate_indices_and_duplicate_parent_view_ids() -> Result<(), EditorError> {
    let mut large = default_config();
    large.widgets[7].display.decimals = 255;
    let report = dashboard_configurator::diagnostic::collect_candidate(&large);
    let old_location = report.issues[0].location;
    let mut editor = Editor::try_default()?;
    let mut small = default_config();
    small.widgets.truncate(1);
    small.views.push(small.views[0].clone()).unwrap();
    small.widgets[0].display.decimals = 255;
    parse_text(&mut editor, serde_json::to_string(&small).unwrap());
    assert_eq!(editor.inspection_target(old_location), Err(EditorError::InvalidIndex));
    let JsonState::Candidate { report, .. } = editor.json_draft().unwrap().state() else {
        panic!()
    };
    let location = report
        .issues
        .iter()
        .find(|issue| issue.location.field() == Field::Decimals)
        .unwrap()
        .location;
    let target = editor.inspection_target(location).unwrap();
    assert_eq!(editor.inspect(target).unwrap().widget_index, Some(0));
    assert!(!editor.inspect(target).unwrap().id_lookup_unambiguous);
    editor.discard_json().unwrap();
    assert_eq!(editor.inspect(target), Err(EditorError::StaleToken));
    Ok(())
}

#[test]
/// JSON inspection of an invalid raw draft cannot edit text and its handle stays stale after raw repair.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn visual_raw_inspection_is_read_only_and_needs_a_fresh_transaction_after_repair() -> Result<(), EditorError> {
    let mut editor = Editor::try_default()?;
    assert_eq!(
        editor.set_raw(editor.field_token(), RawField::ViewName(1), "".into()),
        Ok(editor.revision())
    );
    let revision = editor.revision();
    let raw = editor.raw_fields().to_vec();
    let handle = editor.open_json().unwrap();
    assert!(editor.json_draft().unwrap().is_read_only());
    assert_eq!(
        editor.set_json_text(handle, "{}".into()),
        Err(EditorError::InvalidDraft)
    );
    assert_eq!(editor.raw_fields(), raw);
    assert_eq!(editor.revision(), revision);
    editor.discard_json().unwrap();
    assert_eq!(editor.raw_fields(), raw);
    assert_eq!(editor.discard_raw(), Ok(editor.revision()));
    assert_eq!(editor.set_json_text(handle, "{}".into()), Err(EditorError::StaleToken));
    let fresh = editor.open_json().unwrap();
    assert!(!editor.json_draft().unwrap().is_read_only());
    assert!(editor.set_json_text(fresh, "{}".into()).is_ok());
    Ok(())
}

#[test]
/// Duplicate widget IDs remain inspectable by candidate position without selection changes; new text retires the
/// target.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn indexed_inspection_of_duplicate_ids_is_read_only_and_stales_on_new_text() -> Result<(), EditorError> {
    let mut editor = Editor::try_default()?;
    let mut config = default_config();
    config.widgets[1].id = config.widgets[0].id;
    let text = serde_json::to_string(&config).unwrap();
    parse_text(&mut editor, text.clone());
    let JsonState::Candidate { report, .. } = editor.json_draft().unwrap().state() else {
        panic!()
    };
    let issue = report
        .issues
        .iter()
        .find(|issue| issue.location.field() == Field::WidgetId)
        .unwrap();
    let target = editor.inspection_target(issue.location).unwrap();
    let before = (editor.stamp(), editor.selection(), editor.history_len());
    let resolved = editor.inspect(target).unwrap();
    assert_eq!(resolved.widget_index, Some(1));
    assert_eq!(resolved.json_path.as_deref(), Some("/widgets/1/id"));
    assert!(!resolved.id_lookup_unambiguous);
    assert_eq!((editor.stamp(), editor.selection(), editor.history_len()), before);
    assert_eq!(editor.json_draft().unwrap().text(), text);
    let handle = editor.json_draft().unwrap().handle();
    let parse_token = editor.set_json_text(handle, "{}".into()).unwrap();
    assert!(
        editor
            .json_draft()
            .is_some_and(|draft| draft.is_current_parse(parse_token))
    );
    assert_eq!(editor.inspect(target), Err(EditorError::StaleToken));
    Ok(())
}

#[test]
/// Raw-field inspection preserves invalid text, accepted revision, selection and history, then expires on discard.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn raw_inspection_resolves_another_invalid_field_without_selecting_or_accepting_it() -> Result<(), EditorError> {
    let mut editor = Editor::try_default()?;
    assert_eq!(
        editor.select(Selection {
            view: 1,
            widget: Some(1),
        }),
        Ok(editor.revision())
    );
    assert_eq!(
        editor.set_raw(
            editor.field_token(),
            RawField::Widget(1, WidgetField::Decimals),
            "bad".into(),
        ),
        Ok(editor.revision())
    );
    let target = editor.raw_inspection_target(0).unwrap();
    let before = (editor.stamp(), editor.selection(), editor.history_len());
    let resolved = editor.inspect(target).unwrap();
    assert_eq!(resolved.raw_field, Some(RawField::Widget(1, WidgetField::Decimals)));
    assert!(resolved.id_lookup_unambiguous);
    assert_eq!((editor.stamp(), editor.selection(), editor.history_len()), before);
    assert_eq!(editor.raw_fields()[0].text, "bad");
    assert_eq!(editor.discard_raw(), Ok(editor.revision()));
    assert_eq!(editor.inspect(target), Err(EditorError::StaleToken));
    Ok(())
}

#[test]
/// Current-schema parsing rejects duplicate or unknown fields, wrong versions, trailing values, oversize bytes and
/// nested invalid documents.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn strict_current_parser_preserves_duplicate_unknown_version_and_size_checks() -> Result<(), EditorError> {
    let text = Editor::try_default()?.export_json().unwrap();
    assert_eq!(parse_current_json_candidate(text.as_bytes()).unwrap(), default_config());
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
        assert_ne!(bad, text, "fixture must contain the intended mutation");
        assert!(matches!(
            parse_current_json_candidate(bad.as_bytes()),
            Err(ConfigError::Json { .. })
        ));
    }
    for version in (0..VERSION).chain([VERSION + 1]) {
        let bad = text.replacen(&version_field, &format!("\"version\":{version}"), 1);
        assert_eq!(parse_current_json_candidate(bad.as_bytes()), Err(ConfigError::Version));
    }
    let mut bands = default_config();
    bands.widgets[0]
        .advanced
        .set_bands(&[Band::new(0.0, 1.0, Color(0xFFFF), "ONE").unwrap()])
        .unwrap();
    let text = serde_json::to_string(&bands).unwrap();
    for bad in [
        text.replacen("\"min\":0.0", "\"min\":0.0,\"min\":0.0", 1),
        text.replacen("\"min\":0.0", "\"min\":0.0,\"unknown\":0", 1),
    ] {
        assert_ne!(bad, text);
        assert!(matches!(
            parse_current_json_candidate(bad.as_bytes()),
            Err(ConfigError::Json { .. })
        ));
    }
    assert_eq!(
        parse_current_json_candidate(&vec![b' '; MAX_JSON_BYTES + 1]),
        Err(ConfigError::Length)
    );
    for depth in [127, 128, 129] {
        let bad = format!("{}0{}", "[".repeat(depth), "]".repeat(depth));
        assert!(matches!(
            parse_current_json_candidate(bad.as_bytes()),
            Err(ConfigError::Json { .. })
        ));
    }
    Ok(())
}
