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

#[path = "../../test-support/generated.rs"]
/// Shared deterministic case reporter; includes seed/step in assertion failure context.
mod generated;
use dashboard_configurator::config::*;
use dashboard_configurator::editor::*;

#[test]
/// 256 seeded orientation/raw/JSON/import/reduced-motion transactions preserve accepted
/// codec bytes, exact undo/redo, bounded history and rejection of retired async tokens.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn seeded_editor_transactions_preserve_snapshots_and_retire_async_callbacks() -> Result<(), EditorError> {
    /// Frozen xorshift seed reproducing this editor operation sequence.
    const SEED: u32 = 0x17ED_1702;
    let mut rng = SEED;
    let mut editor = Editor::try_default()?;
    for step in 0..256 {
        let _case = generated::Case::new("editor", u64::from(SEED), step);
        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        let before = editor.export_binary().unwrap();
        match rng % 5 {
            0 => {
                let orientation = Orientation::ALL[(rng as usize / 5) % 4];
                assert_eq!(editor.apply(Edit::SetOrientation(orientation)), Ok(editor.revision()));
                assert_eq!(editor.preview().config().orientation, orientation);
                let after = editor.export_binary().unwrap();
                if before != after {
                    assert_eq!(editor.undo(), Ok(editor.revision()));
                    assert_eq!(editor.export_binary().unwrap(), before);
                    assert_eq!(editor.redo(), Ok(editor.revision()));
                    assert_eq!(editor.export_binary().unwrap(), after);
                }
            }
            1 => {
                assert_eq!(
                    editor.set_raw(editor.field_token(), RawField::ViewName(1), "".into()),
                    Ok(editor.revision())
                );
                assert!(editor.has_invalid_draft());
                assert!(editor.export_binary().is_err());
                let mut bytes = [0; MAX_FILE_BYTES];
                assert_eq!(encode(editor.preview(), &mut bytes).unwrap(), before);
                assert_eq!(
                    editor.set_raw(editor.field_token(), RawField::ViewName(1), format!("View{step}")),
                    Ok(editor.revision())
                );
                let repaired = editor.export_binary().unwrap();
                assert_eq!(editor.undo(), Ok(editor.revision()));
                assert_eq!(editor.export_binary().unwrap(), before);
                assert_eq!(editor.redo(), Ok(editor.revision()));
                assert_eq!(editor.export_binary().unwrap(), repaired);
            }
            2 => {
                let save = editor.begin_save().unwrap();
                let import = editor.begin_import().unwrap();
                let handle = editor.open_json().unwrap();
                let old = editor.set_json_text(handle, "{".into()).unwrap();
                let current = editor.set_json_text(handle, "{}".into()).unwrap();
                assert_eq!(editor.finish_json_parse(old), Err(EditorError::StaleToken));
                editor.finish_json_parse(current).unwrap();
                assert!(editor.apply_json().is_err());
                editor.discard_json().unwrap();
                assert_eq!(
                    editor.complete_import(import, ImportFormat::Binary, &before),
                    Err(EditorError::StaleToken)
                );
                assert_eq!(
                    editor.acknowledge_save(save.token(), Ok(())),
                    Err(EditorError::StaleToken)
                );
                assert_eq!(editor.export_binary().unwrap(), before);
            }
            3 => {
                let import = editor.begin_import().unwrap();
                assert!(
                    editor
                        .complete_import(import, ImportFormat::Binary, &before[..before.len() - 1])
                        .is_err()
                );
                assert_eq!(editor.export_binary().unwrap(), before);
            }
            _ => {
                assert_eq!(
                    editor.apply(Edit::SetReducedMotion(!editor.preview().config().reduced_motion)),
                    Ok(editor.revision())
                );
                let after = editor.export_binary().unwrap();
                assert_ne!(before, after);
                assert_eq!(editor.undo(), Ok(editor.revision()));
                assert_eq!(editor.export_binary().unwrap(), before);
                assert_eq!(editor.redo(), Ok(editor.revision()));
                assert_eq!(editor.export_binary().unwrap(), after);
            }
        }
        assert_eq!(
            validate(editor.preview().config().clone()).as_ref(),
            Ok(editor.preview())
        );
        assert!(editor.history_len().0 <= 32, "seed={SEED:x} step={step}");
        let bytes = editor.export_binary().unwrap();
        assert_eq!(decode(&bytes).unwrap(), *editor.preview());
        assert_eq!(editor.action_readiness().block, None);
    }
    Ok(())
}
