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
//! Revision-bound context actions, overlap repair and menu positioning regressions.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Revision-bound context actions, overlap repair and menu positioning regressions.
    use dashboard_configurator::config::*;
    use dashboard_configurator::editor::*;
    use dashboard_configurator::geometry::{PanelPoint, validate_draft_drop};
    use dashboard_configurator::widget_actions::{Direction, WidgetMenu, menu_position};

    use super::fixture_checks::{Checked as _, check, check_eq};

    #[test]
    /// Duplicated widgets copy advanced settings but retain distinct IDs and independent warning rules after edits.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn duplicate_widget_copies_advanced_settings_with_independent_identity_and_warning_state() -> Result<(), String> {
        use dashboard_configurator::simulator::ControlSimulator;
        use dashboard_core::alarms::RuleIndex;
        let mut raw = default_config();
        raw.widgets.truncate(1);
        raw.widgets.first_mut().checked()?.advanced.smoothing_ms = 250;
        raw.widgets.first_mut().checked()?.advanced.peak_mode = PeakSelection::Maximum;
        raw.widgets.first_mut().checked()?.warning.enabled = true;
        raw.widgets.first_mut().checked()?.warning.trigger = 2.;
        raw.widgets.first_mut().checked()?.warning.clear = 1.;
        raw.widgets.first_mut().checked()?.warning.on_ms = 1;
        let mut editor = Editor::new(raw).checked()?;
        let original = editor.preview().config().widgets.first().checked()?.clone();
        check_eq!(
            editor.apply(Edit::DuplicateWidget {
                id: 1,
                view: 1,
                placement: Placement {
                    column: 1,
                    row: 0,
                    span: Span::OneByOne,
                },
            }),
            Ok(editor.revision())
        );
        let mut copy = editor.preview().config().widgets.get(1).checked()?.clone();
        check!(copy.id != original.id);
        check_eq!(copy.advanced, original.advanced);
        check_eq!(copy.warning, original.warning);
        copy.advanced.smoothing_ms = 750;
        copy.advanced.peak_mode = PeakSelection::Minimum;
        copy.warning.trigger = 3.;
        copy.warning.clear = 2.8;
        check_eq!(editor.apply(Edit::UpdateWidget(copy)), Ok(editor.revision()));
        check_eq!(*editor.preview().config().widgets.first().checked()?, original);
        let mut sim = ControlSimulator::new(editor.preview().clone());
        let start = sim.now_ms();
        let values = [2.5, 90., 95., 80., 30., 700., 13.8, 1.];
        sim.advance_to(start, Some(values));
        sim.advance_to(start + 1, Some(values));
        let snap = sim.snapshot();
        check!(
            snap.warning_eligibility(RuleIndex::new(0).checked()?, sim.now_ms())
                .visible()
        );
        check!(
            !snap
                .warning_eligibility(RuleIndex::new(1).checked()?, sim.now_ms())
                .visible()
        );

        Ok(())
    }

    /// Returns a validated two-widget landscape editor with adjacent compact cells; fixture admission failure returns
    /// an error.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn pair() -> Result<Editor, String> {
        let mut config = default_config();
        config.widgets.truncate(2);
        config.widgets.first_mut().checked()?.placement = Placement {
            column: 0,
            row: 0,
            span: Span::OneByOne,
        };
        config.widgets.get_mut(1).checked()?.placement = Placement {
            column: 1,
            row: 0,
            span: Span::OneByOne,
        };
        Editor::new(config).checked()
    }

    #[test]
    /// Each direction preserves span and requires the entire original/new footprint in bounds, including u8 extremes.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn nudge_respects_the_whole_widget_at_every_cell_and_size() -> Result<(), String> {
        for span in [Span::OneByOne, Span::TwoByOne, Span::TwoByTwo] {
            for column in 0..=u8::MAX {
                for row in [0, 1, 2, u8::MAX] {
                    let placement = Placement { column, row, span };
                    for (dir, dx, dy) in [
                        (Direction::Left, -1, 0),
                        (Direction::Right, 1, 0),
                        (Direction::Up, 0, -1),
                        (Direction::Down, 0, 1),
                    ] {
                        let next_column = i16::from(column) + dx;
                        let next_row = i16::from(row) + dy;
                        let fits = placement.rect().is_some()
                            && next_column >= 0
                            && next_row >= 0
                            && next_column + i16::from(span.columns()) <= 4
                            && next_row + i16::from(span.rows()) <= 2;
                        let next = dir.placement(placement);
                        check_eq!(next.is_some(), fits, "{placement:?} {dir:?}");
                        if let Some(moved) = next {
                            check_eq!(
                                (i16::from(moved.column), i16::from(moved.row), moved.span),
                                (next_column, next_row, span)
                            );
                        }
                    }
                }
            }
        }

        Ok(())
    }

    #[test]
    /// Overlap hit ordering exposes covered widgets; a menu nudge repairs the retained resize as one undoable edit.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn menu_can_pick_a_fully_covered_widget_then_repair_the_rejected_layout() -> Result<(), String> {
        let mut editor = pair()?;
        let before = editor.export_binary().checked()?;
        check!(matches!(
            editor.apply(Edit::ResizeWidget {
                id: 1,
                span: Span::TwoByTwo
            }),
            Err(EditorError::Validation(_))
        ));
        let mut menu = WidgetMenu::open(&mut editor, 1, Some(PanelPoint { x: 90.0, y: 40.0 })).checked()?;
        check_eq!(menu.widgets().iter().map(|w| w.0).collect::<Vec<_>>(), [2, 1]);
        check!(!menu.can_move(&editor, Direction::Left));
        check_eq!(menu.select(&mut editor, 2), Ok(editor.revision()));
        check_eq!(menu.target(), 2);
        check_eq!(editor.selection().widget, Some(2));
        check_eq!(editor.export_binary(), Err(EditorError::InvalidDraft));
        check!(
            validate_draft_drop(
                editor.editing_config(),
                1,
                PointerTarget::Widget(2),
                Placement {
                    column: 2,
                    row: 0,
                    span: Span::OneByOne
                }
            )
            .is_ok()
        );
        check_eq!(menu.move_widget(&mut editor, Direction::Right), Ok(editor.revision()));
        check!(!editor.has_invalid_draft());
        check_eq!(
            editor.preview().config().widgets.first().checked()?.placement.span,
            Span::TwoByTwo
        );
        check_eq!(editor.preview().config().widgets.get(1).checked()?.placement.column, 2);
        check_eq!(menu.delete(&mut editor), Err(EditorError::StaleToken));
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.export_binary().checked()?, before);

        Ok(())
    }

    #[test]
    /// Menus cannot acquire authority over another editor/revision or unlisted widget; boundary no-op preserves
    /// revision.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn menu_commands_reject_replaced_editors_old_revisions_and_unlisted_targets() -> Result<(), String> {
        let mut editor = pair()?;
        let mut menu = WidgetMenu::open(&mut editor, 1, None).checked()?;
        let revision = editor.revision();
        check_eq!(menu.select(&mut editor, 2), Err(EditorError::MissingWidget(2)));
        check_eq!(editor.revision(), revision);
        check_eq!(menu.move_widget(&mut editor, Direction::Left), Ok(revision));
        let mut replacement = pair()?;
        check_eq!(menu.delete(&mut replacement), Err(EditorError::StaleToken));
        let token = editor.field_token();
        check_eq!(
            editor.set_raw(token, RawField::ViewName(1), String::new()),
            Ok(editor.revision())
        );
        check!(editor.has_invalid_draft());
        check!(!menu.is_current(&editor));
        check_eq!(menu.delete(&mut editor), Err(EditorError::StaleToken));
        check!(matches!(
            WidgetMenu::open(&mut editor, 1, None),
            Err(EditorError::InvalidDraft)
        ));
        check_eq!(editor.discard_raw(), Ok(editor.revision()));
        check_eq!(
            menu.move_widget(&mut editor, Direction::Right),
            Err(EditorError::StaleToken)
        );

        Ok(())
    }

    #[test]
    /// Hit candidates follow half-open panel bounds and current view; nonfinite/header points retain only the explicit
    /// target.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn hit_list_is_half_open_view_scoped_and_ignores_nonfinite_points() -> Result<(), String> {
        let mut editor = pair()?;
        for point in [
            None,
            Some(PanelPoint { x: 80.0, y: 25.0 }),
            Some(PanelPoint { x: f64::NAN, y: 30.0 }),
            Some(PanelPoint {
                x: f64::INFINITY,
                y: 30.0,
            }),
        ] {
            let menu = WidgetMenu::open(&mut editor, 1, point).checked()?;
            check_eq!(menu.widgets().iter().map(|w| w.0).collect::<Vec<_>>(), [1]);
        }
        let menu = WidgetMenu::open(&mut editor, 1, Some(PanelPoint { x: 80.0, y: 26.0 })).checked()?;
        check_eq!(menu.widgets().iter().map(|w| w.0).collect::<Vec<_>>(), [2, 1]);
        check_eq!(
            editor.apply(Edit::AddView { name: "Second".into() }),
            Ok(editor.revision())
        );
        let view = editor.selection().view;
        check_eq!(
            editor.apply(Edit::AddWidget {
                view,
                channel: Channel::Egt.into(),
                placement: Placement {
                    column: 0,
                    row: 0,
                    span: Span::OneByOne,
                },
            }),
            Ok(editor.revision())
        );
        let id = editor.selection().widget.checked()?;
        let reopened_menu = WidgetMenu::open(&mut editor, id, Some(PanelPoint { x: 20.0, y: 30.0 })).checked()?;
        check_eq!(reopened_menu.widgets().iter().map(|w| w.0).collect::<Vec<_>>(), [id]);

        Ok(())
    }

    #[test]
    /// Deleting a newly rejected overlapping widget restores accepted bytes and retires the menu.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn menu_delete_repairs_overlap_and_can_delete_rejected_new_widgets() -> Result<(), String> {
        let mut editor = pair()?;
        let before = editor.export_binary().checked()?;
        check!(
            editor
                .apply(Edit::AddWidget {
                    view: 1,
                    channel: Channel::Egt.into(),
                    placement: Placement {
                        column: 0,
                        row: 0,
                        span: Span::OneByOne
                    }
                })
                .is_err()
        );
        let id = editor.selection().widget.checked()?;
        let menu = WidgetMenu::open(&mut editor, id, None).checked()?;
        check_eq!(menu.delete(&mut editor), Ok(editor.revision()));
        check_eq!(editor.export_binary().checked()?, before);
        check!(editor.selection().widget.is_none());
        check!(!menu.is_current(&editor));

        Ok(())
    }

    #[test]
    /// Menu placement clamps to viewport margins including oversize menus and rejects nonfinite/degenerate
    /// measurements.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn viewport_fit_handles_edges_oversized_menus_and_bad_measurements() -> Result<(), String> {
        check_eq!(
            menu_position((990.0_f64, 790.0_f64), (250.0_f64, 300.0_f64), (1_000.0_f64, 800.0_f64)),
            Some((742.0_f64, 492.0_f64))
        );
        check_eq!(
            menu_position((-20.0_f64, -20.0_f64), (250.0_f64, 300.0_f64), (1_000.0_f64, 800.0_f64)),
            Some((8.0_f64, 8.0_f64))
        );
        check_eq!(
            menu_position((10.0_f64, 10.0_f64), (250.0_f64, 300.0_f64), (100.0_f64, 80.0_f64)),
            Some((8.0_f64, 8.0_f64))
        );
        check_eq!(
            menu_position((0.0_f64, 0.0_f64), (1.0_f64, 1.0_f64), (1.0_f64, 1.0_f64)),
            Some((0.0_f64, 0.0_f64))
        );
        for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            check_eq!(
                menu_position((invalid, 0.0_f64), (10.0_f64, 10.0_f64), (100.0_f64, 100.0_f64)),
                None
            );
            check_eq!(
                menu_position((0.0_f64, 0.0_f64), (invalid, 10.0_f64), (100.0_f64, 100.0_f64)),
                None
            );
            check_eq!(
                menu_position((0.0_f64, 0.0_f64), (10.0_f64, 10.0_f64), (invalid, 100.0_f64)),
                None
            );
        }
        check_eq!(
            menu_position((0.0_f64, 0.0_f64), (0.0_f64, 10.0_f64), (100.0_f64, 100.0_f64)),
            None
        );
        check_eq!(
            menu_position((0.0_f64, 0.0_f64), (10.0_f64, 10.0_f64), (-1.0_f64, 100.0_f64)),
            None
        );

        Ok(())
    }
}
