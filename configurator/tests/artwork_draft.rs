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
//! Importer raw-text rejection and accepted-project feedback identity regressions.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Importer raw-text rejection and accepted-project feedback identity regressions.
    use dashboard_configurator::artwork_draft::{Number, Numbers};
    use dashboard_startup_tools::{Options, Sheet, SourceKind};

    use super::fixture_checks::{Checked as _, check, check_eq};
    #[test]
    /// Assert malformed/out-of-range text stays inspectable and cannot reuse old options.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn invalid_text_is_retained_and_never_falls_back_to_old_recipe() -> Result<(), String> {
        let base = Options::default();
        let mut draft = Numbers::new(&base);
        for text in ["", "-1", "1e2", "NaN", "99999999999999999999999999999999", "0", "21"] {
            draft.set(Number::Fps, text);
            check_eq!(draft.text(Number::Fps), text);
            check!(draft.options(&base).is_err());
            check_eq!(base.sample_fps, 20);
        }
        draft.set(Number::Fps, "10");
        check_eq!(draft.options(&base).checked()?.sample_fps, 10);
        draft.set(Number::End, "0");
        check!(draft.options(&base).is_err());
        draft.set(Number::End, "5000");
        draft.set(Number::Start, "5000");
        check!(draft.options(&base).is_err());
        draft.set(Number::Start, "1000");
        check_eq!(draft.options(&base).checked()?.trim_start_ms, 1000);

        Ok(())
    }
    #[test]
    /// Assert hidden sheet fields survive switching kinds and are validated when active.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn hidden_grid_drafts_are_preserved_but_only_admitted_for_sheet_conversion() -> Result<(), String> {
        let base = Options::default();
        let mut draft = Numbers::new(&base);
        draft.set(Number::Columns, "bad");
        check!(draft.options(&base).is_ok());
        let sheet = Options {
            kind: SourceKind::SpriteSheet,
            sheet: Some(Sheet {
                columns: 1,
                rows: 1,
                frame_ms: 100,
            }),
            ..base
        };
        check!(draft.options(&sheet).is_err());
        draft.set(Number::Columns, "0");
        check!(draft.options(&sheet).is_err());
        draft.set(Number::Columns, "2");
        check_eq!(draft.options(&sheet).checked()?.sheet.checked()?.columns, 2);
        draft.set(Number::Frame, &"9".repeat(1000));
        check!(draft.text(Number::Frame).len() <= 32);
        check!(draft.options(&sheet).is_err());
        let restored = Numbers::new(&sheet);
        check_eq!(restored.options(&sheet).checked()?.sheet.checked()?.frame_ms, 100);

        Ok(())
    }

    #[test]
    /// Assert feedback survives draft activity but expires on accepted revision/owner changes.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn feedback_tracks_accepted_project_and_own_publication_not_draft_activity() -> Result<(), String> {
        use dashboard_configurator::artwork_draft::ProjectFeedback;
        use dashboard_configurator::config::startup::{StartupProfile, StartupTheme};
        use dashboard_configurator::editor::Editor;
        let mut editor = Editor::try_default().checked()?;
        let previous = ProjectFeedback::new(&editor, "Conversion accepted".into());
        let token = editor.begin_import().checked()?;
        check_eq!(previous.text(&editor), "Conversion accepted");
        editor.cancel_import(token).checked()?;
        check_eq!(
            editor.set_startup_profile(StartupProfile {
                theme: StartupTheme::Turbo,
                ..Default::default()
            }),
            Ok(editor.revision())
        );
        check_eq!(previous.text(&editor), "");
        let completed = ProjectFeedback::new(&editor, "Own operation accepted".into());
        check_eq!(completed.text(&editor), "Own operation accepted");
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(completed.text(&editor), "");
        check_eq!(previous.text(&editor), "");
        check_eq!(editor.redo(), Ok(editor.revision()));
        check_eq!(completed.text(&editor), "");
        let current = ProjectFeedback::new(&editor, "Current project".into());
        let replacement = Editor::try_default().checked()?.accepted_project().checked()?;
        let import_token = editor.begin_import().checked()?;
        check_eq!(
            editor.complete_prepared_project_import(import_token, replacement),
            Ok(editor.revision())
        );
        check_eq!(current.text(&editor), "");
        let default_feedback = ProjectFeedback::new(&Editor::try_default().checked()?, "Other owner".into());
        check_eq!(default_feedback.text(&Editor::try_default().checked()?), "");
        Ok(())
    }
}
