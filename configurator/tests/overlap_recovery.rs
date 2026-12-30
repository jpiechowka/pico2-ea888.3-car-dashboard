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
//! Retained layout repair, candidate targeting and undo/persistence authority regressions.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Retained layout repair, candidate targeting and undo/persistence authority regressions.
    use dashboard_configurator::config::*;
    use dashboard_configurator::editor::*;

    use super::fixture_checks::{Checked as _, check, check_eq};

    /// Returns a placement at zero-based `column`/`row` with `span`; does not validate the footprint.
    fn placement(
        column: u8,
        row: u8,
        span: Span,
    ) -> Placement {
        Placement { column, row, span }
    }

    /// Returns adjacent Boost/IAT widgets with deterministic IDs and free cells for repair; invalid fixture returns an
    /// error.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn pair() -> Result<Editor, String> {
        let mut config = default_config();
        config.widgets.clear();
        config
            .widgets
            .push(default_widget(Channel::Boost, 1, 1, placement(0, 0, Span::OneByOne)))
            .checked()?;
        config
            .widgets
            .push(default_widget(Channel::Iat, 2, 1, placement(1, 0, Span::OneByOne)))
            .checked()?;
        Editor::new(config).checked()
    }

    /// Creates a rejected 2×2 resize in `editor` and asserts its specific overlap failure.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn overlap(editor: &mut Editor) -> Result<(), String> {
        check!(matches!(
            editor.apply(Edit::ResizeWidget {
                id: 1,
                span: Span::TwoByTwo
            }),
            Err(EditorError::Validation(ValidationError {
                code: ErrorCode::Overlap,
                field: _,
                view: _,
                widget: _,
                channel: _
            }))
        ));

        Ok(())
    }

    #[test]
    /// Indexed raw repair changes its exact retained owner without changing selection; oversize/stale/semantic-only
    /// targets fail.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn guarded_raw_repair_of_another_retained_owner_preserves_inspection_selection() -> Result<(), String> {
        let mut editor = pair()?;
        overlap(&mut editor)?;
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
                RawField::Widget(1, WidgetField::Label),
                "ONE".into(),
            ),
            Ok(editor.revision())
        );
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(2),
            }),
            Ok(editor.revision())
        );
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(2, WidgetField::Label),
                "TWO".into(),
            ),
            Ok(editor.revision())
        );
        let target = editor.raw_inspection_target(0).checked()?;
        let selection = editor.selection();
        let revision = editor.revision();
        let accepted = editor.preview().clone();
        check_eq!(
            editor.set_inspected_raw(target, "x".repeat(MAX_RAW_TEXT_BYTES + 1)),
            Err(EditorError::RawTooLong)
        );
        check_eq!(editor.revision(), revision);
        check_eq!(editor.raw_fields().first().checked()?.text, "ONE");
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(1, WidgetField::Label),
                "FIX".into()
            ),
            Err(EditorError::SelectionMismatch)
        );
        check_eq!(editor.set_inspected_raw(target, "FIX".into()), Ok(editor.revision()));
        check_eq!(editor.selection(), selection);
        check!(editor.revision() != revision);
        check_eq!(editor.preview(), &accepted);
        check_eq!(editor.raw_fields().first().checked()?.text, "FIX");
        check_eq!(editor.raw_fields().get(1).checked()?.text, "TWO");
        check_eq!(
            editor.set_inspected_raw(target, "LATE".into()),
            Err(EditorError::StaleToken)
        );
        let report = editor.diagnostic().checked()?.validation_report();
        let semantic = editor
            .inspection_target(report.issues.first().checked()?.location)
            .checked()?;
        check_eq!(
            editor.set_inspected_raw(semantic, "ARBITRARY".into()),
            Err(EditorError::FieldUnavailable)
        );
        check_eq!(
            editor.apply(Edit::MoveWidget {
                id: 1,
                view: 1,
                column: 2,
                row: 0,
            }),
            Ok(editor.revision())
        );
        check_eq!(editor.preview().config().widgets.first().checked()?.label, "FIX");
        check_eq!(editor.preview().config().widgets.get(1).checked()?.label, "TWO");
        check!(editor.raw_fields().is_empty());

        Ok(())
    }

    #[test]
    /// Placement selects the moved widget even on retained overlap; undo/discard restore the previous selection.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn placing_a_focused_widget_selects_it_and_undo_restores_previous_selection() -> Result<(), String> {
        let mut editor = pair()?;
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(1),
            }),
            Ok(editor.revision())
        );
        check_eq!(
            editor.apply(Edit::PlaceWidget {
                id: 2,
                placement: placement(2, 0, Span::OneByOne),
            }),
            Ok(editor.revision())
        );
        check_eq!(
            editor.selection(),
            Selection {
                view: 1,
                widget: Some(2)
            }
        );
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(
            editor.selection(),
            Selection {
                view: 1,
                widget: Some(1)
            }
        );
        check!(
            editor
                .apply(Edit::PlaceWidget {
                    id: 2,
                    placement: placement(0, 0, Span::OneByOne)
                })
                .is_err()
        );
        check_eq!(
            editor.selection().widget,
            Some(2),
            "the moved overlapping widget must be selectable above its peers"
        );
        check_eq!(editor.discard_raw(), Ok(editor.revision()));
        check_eq!(editor.selection().widget, Some(1));

        Ok(())
    }

    #[test]
    /// Dragging the covered widget admits the original rejected resize in one history step and retires old
    /// field/save/pointer tokens.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn drag_repairs_visible_overlap_without_losing_rejected_resize() -> Result<(), String> {
        let mut editor = pair()?;
        let before = editor.export_binary().checked()?;
        let stale_save = editor.begin_save().checked()?;
        overlap(&mut editor)?;
        let stale_field = editor.field_token();
        check_eq!(editor.export_binary(), Err(EditorError::InvalidDraft));
        let drag = editor
            .begin_pointer(7, PointerTarget::Widget(2))
            .checked()
            .map_err(|error| format!("overlap must remain draggable: {error}"))?;
        check_eq!(
            editor.commit_pointer(drag, 7, placement(3, 0, Span::OneByOne)),
            Ok(editor.revision())
        );
        check!(!editor.has_invalid_draft());
        check_eq!(
            editor.preview().config().widgets.first().checked()?.placement.span,
            Span::TwoByTwo
        );
        check_eq!(editor.preview().config().widgets.get(1).checked()?.placement.column, 3);
        check_eq!(editor.selection().widget, Some(2));
        check_eq!(editor.history_len(), (1, 0));
        check!(!editor.save_is_current(stale_save.token()));
        check_eq!(
            editor.apply_if_current(stale_field, Edit::DeleteWidget(1)),
            Err(EditorError::StaleToken)
        );
        check_eq!(
            editor.commit_pointer(drag, 7, placement(2, 0, Span::OneByOne)),
            Err(EditorError::StaleToken)
        );
        let recovered = editor.export_binary().checked()?;
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.export_binary().checked()?, before);
        check_eq!(editor.redo(), Ok(editor.revision()));
        check_eq!(editor.export_binary().checked()?, recovered);

        Ok(())
    }

    #[test]
    /// Partial repairs retain candidate movement without accepted publication; final deletion admits one combined
    /// history entry.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn multiple_collisions_can_be_repaired_in_steps_with_export_blocked_between_them() -> Result<(), String> {
        let mut editor = pair()?;
        check_eq!(
            editor.apply(Edit::AddWidget {
                view: 1,
                channel: Channel::Oil.into(),
                placement: placement(0, 1, Span::OneByOne),
            }),
            Ok(editor.revision())
        );
        let accepted = editor.preview().clone();
        let history = editor.history_len();
        overlap(&mut editor)?;
        check!(matches!(
            editor.apply(Edit::MoveWidget {
                id: 2,
                view: 1,
                column: 3,
                row: 0
            }),
            Err(EditorError::Validation(_))
        ));
        check_eq!(editor.preview(), &accepted);
        check_eq!(editor.history_len(), history);
        check_eq!(
            editor
                .diagnostic()
                .checked()?
                .config
                .widgets
                .get(1)
                .checked()?
                .placement
                .column,
            3
        );
        check_eq!(editor.begin_save().err(), Some(EditorError::InvalidDraft));
        check_eq!(editor.apply(Edit::DeleteWidget(3)), Ok(editor.revision()));
        check!(editor.diagnostic().is_none());
        check_eq!(editor.preview().config().widgets.len(), 2);
        check_eq!(
            editor.preview().config().widgets.first().checked()?.placement.span,
            Span::TwoByTwo
        );
        check_eq!(editor.history_len().0, history.0 + 1);

        Ok(())
    }

    #[test]
    /// New overlapping candidate widgets remain selectable and cancellable while library additions/export stay blocked;
    /// discard retires pointers.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn rejected_new_widget_is_selectable_movable_and_cancellable() -> Result<(), String> {
        let mut editor = pair()?;
        let before = editor.export_binary().checked()?;
        check!(
            editor
                .apply(Edit::AddWidget {
                    view: 1,
                    channel: Channel::Oil.into(),
                    placement: placement(0, 0, Span::OneByOne)
                })
                .is_err()
        );
        check_eq!(
            editor
                .select(Selection {
                    view: 1,
                    widget: Some(3),
                })
                .checked()
                .map_err(|error| format!("new candidate widget is a real draft target: {error}"))?,
            editor.revision()
        );
        let drag = editor.begin_pointer(2, PointerTarget::Widget(3)).checked()?;
        editor.cancel_pointer(drag).checked()?;
        check_eq!(editor.diagnostic().checked()?.config.widgets.len(), 3);
        check_eq!(editor.preview().config().widgets.len(), 2);
        check_eq!(
            editor.begin_pointer(3, PointerTarget::Library(Channel::Egt.into())),
            Err(EditorError::InvalidDraft)
        );
        check_eq!(editor.discard_raw(), Ok(editor.revision()));
        check_eq!(editor.selection().widget, None);
        check_eq!(editor.export_binary().checked()?, before);
        check_eq!(
            editor.commit_pointer(drag, 2, placement(3, 0, Span::OneByOne)),
            Err(EditorError::StaleToken)
        );

        Ok(())
    }

    #[test]
    /// Raw view-name changes survive multiple rejected resize repairs and enter accepted history only with valid
    /// layout.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn invalid_resize_preserves_new_field_edits_until_atomic_layout_repair() -> Result<(), String> {
        let mut editor = pair()?;
        overlap(&mut editor)?;
        let token = editor.field_token();
        check_eq!(
            editor.set_raw(token, RawField::ViewName(1), "Other".into()),
            Ok(editor.revision())
        );
        check!(matches!(
            editor.apply(Edit::SetFuel(Fuel::EquivalentGasoline)),
            Err(EditorError::Validation(_))
        ));
        // A complete raw value may still await the layout repair; do not drop it.
        check!(matches!(
            editor
                .apply(Edit::ResizeWidget {
                    id: 1,
                    span: Span::TwoByOne,
                })
                .err()
                .checked()?,
            EditorError::Validation(_)
        ));
        check_eq!(
            editor.apply(Edit::ResizeWidget {
                id: 1,
                span: Span::OneByOne,
            }),
            Ok(editor.revision())
        );
        check!(!editor.has_invalid_draft());
        check!(editor.field_token() != token);
        check_eq!(editor.history_len(), (1, 0));
        check_eq!(editor.preview().config().views.first().checked()?.name, "Other");

        Ok(())
    }
}
