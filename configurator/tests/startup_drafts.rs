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
//! Retained startup timing drafts and stale asynchronous authority regressions.

use dashboard_config_tools::project::ExportMode;
use dashboard_configurator::editor::*;

/// Sets raw startup `field` to `text` in `e` under its current stamp; fixture rejection panics.
fn draft(
    e: &mut Editor,
    field: StartupNumber,
    text: &str,
) {
    assert_eq!(e.set_startup_number(e.stamp(), field, text), Ok(e.revision()));
}
#[test]
/// Malformed/overflow/out-of-range timing stays visible without altering accepted profile/config/history; snapshots
/// remain blocked.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn invalid_text_is_retained_while_accepted_pixels_and_exports_stay_guarded() -> Result<(), EditorError> {
    let mut e = Editor::try_default()?;
    let profile = e.startup_profile();
    let config = e.preview().clone();
    let key = e.accepted_config_key();
    for text in ["", "-1", "oops", "2001", "65536"] {
        draft(&mut e, StartupNumber::StatusMilliseconds, text);
        assert_eq!(e.startup_timing_text(StartupNumber::StatusMilliseconds), text);
        assert!(!e.startup_draft_valid());
        assert!(e.startup_draft_label().unwrap().starts_with("INVALID"));
        assert!(e.apply_startup_timing(e.stamp()).is_err());
        assert_eq!(e.startup_profile(), profile);
        assert_eq!(e.preview(), &config);
        assert_eq!(e.accepted_config_key(), key);
        assert_eq!(e.history_len(), (0, 0));
        assert_eq!(e.export_binary(), Err(EditorError::StartupPending));
        assert!(e.export_project(ExportMode::Complete).is_err());
        assert!(e.begin_save().is_err());
        assert_eq!(e.save_status(), SaveStatus::InvalidDraft);
    }
    Ok(())
}
#[test]
/// Multiple timing fields apply as one history entry; discard preserves accepted timing and prior history.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn correction_applies_one_history_entry_and_discard_keeps_history() -> Result<(), EditorError> {
    let mut e = Editor::try_default()?;
    let old = e.startup_profile();
    let key = e.accepted_config_key();
    draft(&mut e, StartupNumber::StatusMilliseconds, "2000");
    draft(&mut e, StartupNumber::SplashMilliseconds, "10001");
    assert!(!e.startup_draft_valid());
    draft(&mut e, StartupNumber::SplashMilliseconds, "10000");
    assert!(e.startup_draft_valid());
    assert!(e.accepted_project().is_err());
    assert_eq!(e.undo(), Err(EditorError::StartupPending));
    assert_eq!(e.select(e.selection()), Err(EditorError::StartupPending));
    assert_eq!(e.apply_startup_timing(e.stamp()), Ok(e.revision()));
    assert_eq!(e.history_len(), (1, 0));
    assert_eq!(e.startup_profile().duration_ms, 10000);
    assert_eq!(e.accepted_config_key(), key);
    assert_eq!(e.undo(), Ok(e.revision()));
    assert_eq!(e.startup_profile(), old);
    assert_eq!(e.redo(), Ok(e.revision()));
    assert_eq!(e.startup_profile().status_ms, 2000);
    draft(&mut e, StartupNumber::SplashMilliseconds, "bad");
    assert_eq!(e.discard_startup_timing(e.stamp()), Ok(e.revision()));
    assert_eq!(e.history_len(), (1, 0));
    assert_eq!(e.startup_profile().duration_ms, 10000);
    assert!(e.accepted_project().is_ok());
    Ok(())
}
#[test]
/// Timing edits retire prior save/import/stamp authority, and pending JSON independently blocks timing changes.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn stale_import_save_and_draft_callbacks_cannot_join_after_edits_or_discard() -> Result<(), EditorError> {
    let mut e = Editor::try_default()?;
    let project = e.accepted_project().unwrap();
    let save = e.begin_save().unwrap();
    let import = e.begin_import().unwrap();
    let old = e.stamp();
    draft(&mut e, StartupNumber::StatusMilliseconds, "bad");
    let pending = e.stamp();
    assert!(!e.save_is_current(save.token()));
    assert!(!e.import_is_current(import));
    assert_eq!(e.apply_startup_timing(old), Err(EditorError::StaleToken));
    assert_eq!(e.discard_startup_timing(old), Err(EditorError::StaleToken));
    assert_eq!(
        e.set_startup_number(old, StartupNumber::StatusMilliseconds, "0"),
        Err(EditorError::StaleToken)
    );
    assert!(e.begin_import().is_err());
    assert!(e.open_json().is_err());
    assert_eq!(e.discard_startup_timing(pending), Ok(e.revision()));
    assert_eq!(
        e.complete_prepared_project_import(import, project),
        Err(EditorError::StaleToken)
    );
    assert_eq!(e.apply_startup_timing(pending), Err(EditorError::StaleToken));
    let json = e.open_json().unwrap();
    let parse_token = e.set_json_text(json, "{".into()).unwrap();
    assert!(e.json_draft().is_some_and(|draft| draft.is_current_parse(parse_token)));
    assert_eq!(
        e.set_startup_number(e.stamp(), StartupNumber::StatusMilliseconds, "0"),
        Err(EditorError::JsonPending)
    );
    Ok(())
}
#[test]
/// Overlong ASCII/Unicode input stays explicitly invalid despite display truncation; repaired zero durations admit.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn oversized_and_unicode_drafts_are_bounded_and_cannot_accept_a_truncated_number() -> Result<(), EditorError> {
    let mut e = Editor::try_default()?;
    draft(&mut e, StartupNumber::StatusMilliseconds, &"0".repeat(33));
    assert_eq!(e.startup_timing_text(StartupNumber::StatusMilliseconds).len(), 32);
    assert!(!e.startup_draft_valid());
    assert!(e.apply_startup_timing(e.stamp()).is_err());
    draft(&mut e, StartupNumber::StatusMilliseconds, &"🦔".repeat(40));
    assert_eq!(
        e.startup_timing_text(StartupNumber::StatusMilliseconds).chars().count(),
        32
    );
    assert!(!e.startup_draft_valid());
    draft(&mut e, StartupNumber::StatusMilliseconds, "0");
    draft(&mut e, StartupNumber::SplashMilliseconds, "0");
    assert!(e.startup_draft_valid());
    assert_eq!(e.apply_startup_timing(e.stamp()), Ok(e.revision()));
    assert_eq!(e.startup_profile().total_duration(), 0);
    Ok(())
}

#[test]
/// Timing entry cancels an active pointer, while identical Apply retires draft identity without an undo entry.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn timing_edit_cancels_placement_and_same_value_apply_retires_the_draft() -> Result<(), EditorError> {
    let mut e = Editor::try_default()?;
    let widget = e.preview().config().widgets[0].clone();
    let token = e.begin_pointer(7, PointerTarget::Widget(widget.id)).unwrap();
    let value = e.startup_profile().status_ms.to_string();
    draft(&mut e, StartupNumber::StatusMilliseconds, &value);
    assert!(e.active_pointer().is_none());
    assert_eq!(
        e.commit_pointer(token, 7, widget.placement),
        Err(EditorError::StaleToken)
    );
    let pending = e.stamp();
    assert_eq!(e.apply_startup_timing(pending), Ok(e.revision()));
    assert_ne!(e.stamp(), pending);
    assert!(!e.has_startup_draft());
    assert_eq!(e.history_len(), (0, 0));
    assert!(e.accepted_project().is_ok());
    Ok(())
}
