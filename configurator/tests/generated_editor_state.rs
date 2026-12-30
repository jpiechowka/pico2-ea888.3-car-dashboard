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
//! Deterministic mixed editor state-transition corpus with seed/case failure context.
#[cfg(test)]
#[path = "../../test-support/generated.rs"]
/// Shared deterministic case reporter; includes seed/step in assertion failure context.
pub mod generated;

/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Deterministic mixed editor state-transition corpus with seed/case failure context.
    use dashboard_configurator::config::*;
    use dashboard_configurator::editor::*;

    use super::fixture_checks::{Checked as _, check, check_eq};
    use super::generated;

    #[test]
    /// 256 seeded orientation/raw/JSON/import/reduced-motion transactions preserve accepted
    /// codec bytes, exact undo/redo, bounded history and rejection of retired async tokens.
    ///
    /// # Errors
    /// Returns the first editor failure or state mismatch, with the seed and step for generated cases.
    fn seeded_editor_transactions_preserve_snapshots_and_retire_async_callbacks() -> Result<(), String> {
        /// Frozen xorshift seed reproducing this editor operation sequence.
        const SEED: u32 = 0x17ED_1702;
        let mut rng = SEED;
        let mut editor = Editor::try_default().checked()?;
        for step in 0..256 {
            generated::Case::run("editor", u64::from(SEED), step, || {
                rng ^= rng << 13_i32;
                rng ^= rng >> 17_i32;
                rng ^= rng << 5_i32;
                let before = editor.export_binary().checked()?;
                match rng.checked_rem(5).checked()? {
                    0 => {
                        let orientation = *Orientation::ALL
                            .get(usize::try_from(rng.checked_div(5).checked()? & 3).checked()?)
                            .checked()?;
                        check_eq!(editor.apply(Edit::SetOrientation(orientation)), Ok(editor.revision()));
                        check_eq!(editor.preview().config().orientation, orientation);
                        let after = editor.export_binary().checked()?;
                        if before != after {
                            check_eq!(editor.undo(), Ok(editor.revision()));
                            check_eq!(editor.export_binary().checked()?, before);
                            check_eq!(editor.redo(), Ok(editor.revision()));
                            check_eq!(editor.export_binary().checked()?, after);
                        }
                    }
                    1 => {
                        check_eq!(
                            editor.set_raw(editor.field_token(), RawField::ViewName(1), String::new()),
                            Ok(editor.revision())
                        );
                        check!(editor.has_invalid_draft());
                        check!(editor.export_binary().is_err());
                        let mut bytes = [0; MAX_FILE_BYTES];
                        check_eq!(encode(editor.preview(), &mut bytes).checked()?, before);
                        check_eq!(
                            editor.set_raw(editor.field_token(), RawField::ViewName(1), format!("View{step}")),
                            Ok(editor.revision())
                        );
                        let repaired = editor.export_binary().checked()?;
                        check_eq!(editor.undo(), Ok(editor.revision()));
                        check_eq!(editor.export_binary().checked()?, before);
                        check_eq!(editor.redo(), Ok(editor.revision()));
                        check_eq!(editor.export_binary().checked()?, repaired);
                    }
                    2 => check_retired_callbacks(&mut editor, &before)?,
                    3 => {
                        let import = editor.begin_import().checked()?;
                        check!(
                            editor
                                .complete_import(
                                    import,
                                    ImportFormat::Binary,
                                    before.get(..before.len() - 1).checked()?
                                )
                                .is_err()
                        );
                        check_eq!(editor.export_binary().checked()?, before);
                    }
                    _ => {
                        check_eq!(
                            editor.apply(Edit::SetReducedMotion(!editor.preview().config().reduced_motion)),
                            Ok(editor.revision())
                        );
                        let after = editor.export_binary().checked()?;
                        check!(before != after);
                        check_eq!(editor.undo(), Ok(editor.revision()));
                        check_eq!(editor.export_binary().checked()?, before);
                        check_eq!(editor.redo(), Ok(editor.revision()));
                        check_eq!(editor.export_binary().checked()?, after);
                    }
                }
                check_eq!(
                    validate(editor.preview().config().clone()).as_ref(),
                    Ok(editor.preview())
                );
                check!(editor.history_len().0 <= 32, "seed={SEED:x} step={step}");
                let bytes = editor.export_binary().checked()?;
                check_eq!(decode(&bytes).checked()?, *editor.preview());
                check_eq!(editor.action_readiness().block, None);
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Supersede parse, import and save tokens in `editor` and compare exported bytes to `before`.
    ///
    /// # Errors
    /// Returns an error on unexpected admission, state drift or setup failure.
    fn check_retired_callbacks(
        editor: &mut Editor,
        before: &[u8],
    ) -> Result<(), String> {
        let save = editor.begin_save().checked()?;
        let import = editor.begin_import().checked()?;
        let handle = editor.open_json().checked()?;
        let old = editor.set_json_text(handle, "{".into()).checked()?;
        let current = editor.set_json_text(handle, "{}".into()).checked()?;
        check_eq!(editor.finish_json_parse(old), Err(EditorError::StaleToken));
        editor.finish_json_parse(current).checked()?;
        check!(editor.apply_json().is_err());
        editor.discard_json().checked()?;
        check_eq!(
            editor.complete_import(import, ImportFormat::Binary, before),
            Err(EditorError::StaleToken)
        );
        check_eq!(
            editor.acknowledge_save(save.token(), Ok(())),
            Err(EditorError::StaleToken)
        );
        check_eq!(editor.export_binary().checked()?, before);
        Ok(())
    }
}
