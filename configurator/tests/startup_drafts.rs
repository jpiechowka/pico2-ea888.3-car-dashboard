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
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Retained startup timing drafts and stale asynchronous authority regressions.
    use dashboard_config_tools::project::ExportMode;
    use dashboard_configurator::editor::*;

    use super::fixture_checks::{Checked as _, check, check_eq};

    /// Sets raw startup `field` to `text` in `editor` under its current stamp; fixture rejection returns an error.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn draft(
        editor: &mut Editor,
        field: StartupNumber,
        text: &str,
    ) -> Result<(), String> {
        check_eq!(
            editor.set_startup_number(editor.stamp(), field, text),
            Ok(editor.revision())
        );

        Ok(())
    }
    #[test]
    /// Malformed/overflow/out-of-range timing stays visible without altering accepted profile/config/history; snapshots
    /// remain blocked.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn invalid_text_is_retained_while_accepted_pixels_and_exports_stay_guarded() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let profile = editor.startup_profile();
        let config = editor.preview().clone();
        let key = editor.accepted_config_key();
        for text in ["", "-1", "oops", "2001", "65536"] {
            draft(&mut editor, StartupNumber::StatusMilliseconds, text)?;
            check_eq!(editor.startup_timing_text(StartupNumber::StatusMilliseconds), text);
            check!(!editor.startup_draft_valid());
            check!(editor.startup_draft_label().checked()?.starts_with("INVALID"));
            check!(editor.apply_startup_timing(editor.stamp()).is_err());
            check_eq!(editor.startup_profile(), profile);
            check_eq!(editor.preview(), &config);
            check_eq!(editor.accepted_config_key(), key);
            check_eq!(editor.history_len(), (0, 0));
            check_eq!(editor.export_binary(), Err(EditorError::StartupPending));
            check!(editor.export_project(ExportMode::Complete).is_err());
            check!(editor.begin_save().is_err());
            check_eq!(editor.save_status(), SaveStatus::InvalidDraft);
        }
        Ok(())
    }
    #[test]
    /// Multiple timing fields apply as one history entry; discard preserves accepted timing and prior history.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn correction_applies_one_history_entry_and_discard_keeps_history() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let old = editor.startup_profile();
        let key = editor.accepted_config_key();
        draft(&mut editor, StartupNumber::StatusMilliseconds, "2000")?;
        draft(&mut editor, StartupNumber::SplashMilliseconds, "10001")?;
        check!(!editor.startup_draft_valid());
        draft(&mut editor, StartupNumber::SplashMilliseconds, "10000")?;
        check!(editor.startup_draft_valid());
        check!(editor.accepted_project().is_err());
        check_eq!(editor.undo(), Err(EditorError::StartupPending));
        check_eq!(editor.select(editor.selection()), Err(EditorError::StartupPending));
        check_eq!(editor.apply_startup_timing(editor.stamp()), Ok(editor.revision()));
        check_eq!(editor.history_len(), (1, 0));
        check_eq!(editor.startup_profile().duration_ms, 10000);
        check_eq!(editor.accepted_config_key(), key);
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.startup_profile(), old);
        check_eq!(editor.redo(), Ok(editor.revision()));
        check_eq!(editor.startup_profile().status_ms, 2000);
        draft(&mut editor, StartupNumber::SplashMilliseconds, "bad")?;
        check_eq!(editor.discard_startup_timing(editor.stamp()), Ok(editor.revision()));
        check_eq!(editor.history_len(), (1, 0));
        check_eq!(editor.startup_profile().duration_ms, 10000);
        check!(editor.accepted_project().is_ok());
        Ok(())
    }
    #[test]
    /// Timing edits retire prior save/import/stamp authority, and pending JSON independently blocks timing changes.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn stale_import_save_and_draft_callbacks_cannot_join_after_edits_or_discard() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let project = editor.accepted_project().checked()?;
        let save = editor.begin_save().checked()?;
        let import = editor.begin_import().checked()?;
        let old = editor.stamp();
        draft(&mut editor, StartupNumber::StatusMilliseconds, "bad")?;
        let pending = editor.stamp();
        check!(!editor.save_is_current(save.token()));
        check!(!editor.import_is_current(import));
        check_eq!(editor.apply_startup_timing(old), Err(EditorError::StaleToken));
        check_eq!(editor.discard_startup_timing(old), Err(EditorError::StaleToken));
        check_eq!(
            editor.set_startup_number(old, StartupNumber::StatusMilliseconds, "0"),
            Err(EditorError::StaleToken)
        );
        check!(editor.begin_import().is_err());
        check!(editor.open_json().is_err());
        check_eq!(editor.discard_startup_timing(pending), Ok(editor.revision()));
        check_eq!(
            editor.complete_prepared_project_import(import, project),
            Err(EditorError::StaleToken)
        );
        check_eq!(editor.apply_startup_timing(pending), Err(EditorError::StaleToken));
        let json = editor.open_json().checked()?;
        let parse_token = editor.set_json_text(json, "{".into()).checked()?;
        check!(
            editor
                .json_draft()
                .is_some_and(|current| current.is_current_parse(parse_token))
        );
        check_eq!(
            editor.set_startup_number(editor.stamp(), StartupNumber::StatusMilliseconds, "0"),
            Err(EditorError::JsonPending)
        );
        Ok(())
    }
    #[test]
    /// Overlong ASCII/Unicode input stays explicitly invalid despite display truncation; repaired zero durations admit.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn oversized_and_unicode_drafts_are_bounded_and_cannot_accept_a_truncated_number() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        draft(&mut editor, StartupNumber::StatusMilliseconds, &"0".repeat(33))?;
        check_eq!(editor.startup_timing_text(StartupNumber::StatusMilliseconds).len(), 32);
        check!(!editor.startup_draft_valid());
        check!(editor.apply_startup_timing(editor.stamp()).is_err());
        draft(&mut editor, StartupNumber::StatusMilliseconds, &"\u{1f994}".repeat(40))?;
        check_eq!(
            editor
                .startup_timing_text(StartupNumber::StatusMilliseconds)
                .chars()
                .count(),
            32
        );
        check!(!editor.startup_draft_valid());
        draft(&mut editor, StartupNumber::StatusMilliseconds, "0")?;
        draft(&mut editor, StartupNumber::SplashMilliseconds, "0")?;
        check!(editor.startup_draft_valid());
        check_eq!(editor.apply_startup_timing(editor.stamp()), Ok(editor.revision()));
        check_eq!(editor.startup_profile().total_duration(), 0);
        Ok(())
    }

    #[test]
    /// Timing entry cancels an active pointer, while identical Apply retires draft identity without an undo entry.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn timing_edit_cancels_placement_and_same_value_apply_retires_the_draft() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let widget = editor.preview().config().widgets.first().checked()?.clone();
        let token = editor.begin_pointer(7, PointerTarget::Widget(widget.id)).checked()?;
        let value = editor.startup_profile().status_ms.to_string();
        draft(&mut editor, StartupNumber::StatusMilliseconds, &value)?;
        check!(editor.active_pointer().is_none());
        check_eq!(
            editor.commit_pointer(token, 7, widget.placement),
            Err(EditorError::StaleToken)
        );
        let pending = editor.stamp();
        check_eq!(editor.apply_startup_timing(pending), Ok(editor.revision()));
        check!(editor.stamp() != pending);
        check!(!editor.has_startup_draft());
        check_eq!(editor.history_len(), (0, 0));
        check!(editor.accepted_project().is_ok());
        Ok(())
    }
}
