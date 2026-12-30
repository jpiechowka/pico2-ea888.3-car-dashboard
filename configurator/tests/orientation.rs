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
//! Orientation repacking, canvas geometry and retained-frame regression contracts.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Orientation repacking, canvas geometry and retained-frame regression contracts.
    use core::iter::repeat_n;

    use dashboard_config_tools::project::ExportMode;
    use dashboard_configurator::config::*;
    use dashboard_configurator::editor::*;
    use dashboard_configurator::orientation::repack_changed_views;

    use super::fixture_checks::{Checked as _, check, check_eq};

    #[test]
    /// Default shape change repacks positions while preserving widget order/settings and exact complete-project undo.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn default_repack_preserves_order_settings_and_exact_history() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let original = editor.export_project(ExportMode::Complete).checked()?;
        let before = editor.preview().config().clone();
        check_eq!(
            editor.apply(Edit::SetOrientation(Orientation::Portrait)),
            Ok(editor.revision())
        );
        let after = editor.preview().config();
        check_eq!(after.orientation, Orientation::Portrait);
        for (old, new) in before.widgets.iter().zip(after.widgets.iter()) {
            let mut expected = old.clone();
            expected.placement.column = new.placement.column;
            expected.placement.row = new.placement.row;
            check_eq!(&expected, new);
            check!(new.placement.rect_in(Geometry::Portrait).is_some());
        }
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.export_project(ExportMode::Complete).checked()?, original);
        check_eq!(editor.redo(), Ok(editor.revision()));
        check_eq!(editor.preview().config().orientation, Orientation::Portrait);
        Ok(())
    }

    #[test]
    /// Explicit landscape views ignore default portrait changes, and mounting inversion keeps placement unchanged.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn explicit_override_is_unchanged_and_flip_does_not_repack() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.apply(Edit::SetViewOrientation {
                id: 1,
                orientation: Some(Orientation::Landscape),
            }),
            Ok(editor.revision())
        );
        let before = editor.preview().config().widgets.clone();
        check_eq!(
            editor.apply(Edit::SetOrientation(Orientation::Portrait)),
            Ok(editor.revision())
        );
        check_eq!(editor.preview().config().widgets, before);
        check_eq!(
            editor.apply(Edit::SetViewOrientation {
                id: 1,
                orientation: Some(Orientation::LandscapeInverted),
            }),
            Ok(editor.revision())
        );
        check_eq!(editor.preview().config().widgets, before);
        Ok(())
    }

    #[test]
    /// Portrait hit testing respects unequal integer row heights and excludes the bottom canvas edge.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn portrait_hit_testing_uses_exact_integer_row_edges() -> Result<(), String> {
        use dashboard_configurator::geometry::*;
        let rect = ContentRect {
            left: 0.,
            top: 0.,
            width: 240.,
            height: 320.,
        };
        for (y, row) in [
            (26.0_f64, 0),
            (98.999_f64, 0),
            (99.0_f64, 1),
            (172.999_f64, 1),
            (173.0_f64, 2),
            (245.999_f64, 2),
            (246.0_f64, 3),
            (319.999_f64, 3),
        ] {
            check_eq!(
                cell_at_in(Geometry::Portrait, rect, 239., y),
                Ok(Cell { column: 1, row })
            );
        }
        check_eq!(
            cell_at_in(Geometry::Portrait, rect, 0., 320.),
            Err(GeometryError::OutsideCanvas)
        );

        Ok(())
    }

    #[test]
    /// Mixed spans repack into all eight portrait cells while explicit views stay fixed and old pointer/field tokens
    /// expire.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn mixed_layout_repacking_is_complete_and_retains_overridden_views() -> Result<(), String> {
        let mut raw = default_config();
        raw.widgets.clear();
        let placements = [
            Placement {
                column: 0,
                row: 0,
                span: Span::TwoByTwo,
            },
            Placement {
                column: 2,
                row: 0,
                span: Span::TwoByOne,
            },
            Placement {
                column: 2,
                row: 1,
                span: Span::OneByOne,
            },
            Placement {
                column: 3,
                row: 1,
                span: Span::OneByOne,
            },
        ];
        for (i, placement) in placements.into_iter().enumerate() {
            raw.widgets
                .push(default_widget(
                    Channel::Oil,
                    u16::try_from(i).checked()?.checked_add(1).checked()?,
                    1,
                    placement,
                ))
                .checked()?;
        }
        raw.views
            .push(View {
                id: 2,
                name: "Explicit".try_into().checked()?,
                orientation: Some(Orientation::Landscape),
            })
            .checked()?;
        raw.widgets
            .push(default_widget(
                Channel::Boost,
                9,
                2,
                Placement {
                    column: 3,
                    row: 1,
                    span: Span::OneByOne,
                },
            ))
            .checked()?;
        let mut editor = Editor::new(raw).checked()?;
        let baseline = editor.export_binary().checked()?;
        let pointer = editor.begin_pointer(7, PointerTarget::Widget(1)).checked()?;
        let field = editor.field_token();
        check_eq!(
            editor.apply(Edit::SetOrientation(Orientation::Portrait)),
            Ok(editor.revision())
        );
        check_eq!(editor.active_pointer(), None);
        check_eq!(
            editor.commit_pointer(pointer, 7, placements[0]),
            Err(EditorError::StaleToken)
        );
        check_eq!(
            editor.apply_if_current(field, Edit::SetReducedMotion(true)),
            Err(EditorError::StaleToken)
        );
        check_eq!(editor.preview().config().widgets.get(4).checked()?.placement.column, 3);
        let mask = editor
            .preview()
            .config()
            .widgets
            .iter()
            .filter(|w| w.view == 1)
            .try_fold(0, |mask, widget| {
                widget.placement.occupied_in(Geometry::Portrait).map(|bits| mask | bits)
            })
            .checked()?;
        check_eq!(mask, 255);
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.export_binary().checked()?, baseline);

        Ok(())
    }

    #[test]
    /// Every supported span multiset occupying at most eight cells can be repacked and validated in both shapes.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn every_admissible_span_multiset_fits_both_shapes() -> Result<(), String> {
        for square in 0..=2 {
            for wide in 0..=4 {
                for single in 0..=8 {
                    if square * 4 + wide * 2 + single > 8 {
                        continue;
                    }
                    for geometry in Geometry::ALL {
                        let mut before = default_config();
                        before.widgets.clear();
                        let mut next = before.clone();
                        next.orientation = if geometry == Geometry::Portrait {
                            Orientation::Portrait
                        } else {
                            Orientation::Landscape
                        };
                        before.orientation = if geometry == Geometry::Portrait {
                            Orientation::Landscape
                        } else {
                            Orientation::Portrait
                        };
                        for span in repeat_n(Span::TwoByTwo, square)
                            .chain(repeat_n(Span::TwoByOne, wide))
                            .chain(repeat_n(Span::OneByOne, single))
                        {
                            let id = u16::try_from(next.widgets.len()).checked()?.checked_add(1).checked()?;
                            next.widgets
                                .push(default_widget(
                                    Channel::Oil,
                                    id,
                                    1,
                                    Placement {
                                        column: 0,
                                        row: 0,
                                        span,
                                    },
                                ))
                                .checked()?;
                        }
                        check_eq!(
                            repack_changed_views(&before, &mut next),
                            Ok(next
                                .widgets
                                .iter()
                                .filter(|widget| widget.placement.column != 0 || widget.placement.row != 0)
                                .count())
                        );
                        check!(validate(next).is_ok());
                    }
                }
            }
        }

        Ok(())
    }

    #[test]
    /// Rejected rendering preserves prior pixels/geometry until a successful portrait render publishes both.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn published_pixels_and_rejected_render_keep_their_own_geometry() -> Result<(), String> {
        use dashboard_configurator::preview::{Preview, PreviewOptions};
        let mut editor = Editor::try_default().checked()?;
        let mut preview = Preview::new();
        check_eq!(
            preview
                .render(editor.preview(), 1, PreviewOptions::default())
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check_eq!(preview.geometry(), Geometry::Landscape);
        check_eq!(
            editor.apply(Edit::SetOrientation(Orientation::Portrait)),
            Ok(editor.revision())
        );
        let old = preview.rgba().to_vec();
        check!(
            preview
                .render(editor.preview(), 255, PreviewOptions::default())
                .is_err()
        );
        check_eq!(preview.geometry(), Geometry::Landscape);
        check_eq!(preview.rgba(), old);
        check_eq!(
            preview
                .render(editor.preview(), 1, PreviewOptions::default())
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check_eq!(preview.geometry(), Geometry::Portrait);
        check_eq!(preview.rgba().len(), 320 * 240 * 4);
        Ok(())
    }

    #[test]
    /// Diagnostic rendering uses the rejected portrait candidate geometry so last-row widgets remain inspectable.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn invalid_portrait_draft_projects_candidate_geometry() -> Result<(), String> {
        use dashboard_configurator::diagnostic::Draft;
        use dashboard_configurator::preview::{Preview, PreviewOptions};
        let editor = Editor::try_default().checked()?;
        let mut preview = Preview::new();
        let mut raw = editor.preview().config().clone();
        raw.orientation = Orientation::Portrait;
        raw.widgets.first_mut().checked()?.placement.row = 3;
        let draft = Draft {
            config: raw,
            raw: vec![],
            error: EditorError::InvalidDraft,
        };
        check_eq!(
            preview
                .render_diagnostic(editor.preview(), &draft, 1, PreviewOptions::default())
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check_eq!(preview.geometry(), Geometry::Portrait);
        check!(
            preview
                .rgb565()
                .get(246 * 240 * 2..)
                .checked()?
                .iter()
                .any(|&byte| byte != 0)
        );
        Ok(())
    }

    #[test]
    /// A submitted portrait startup frame retains its bytes/shape across elapsed transition until exact completion.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn pending_pixels_keep_shape_through_startup_transition() -> Result<(), String> {
        use dashboard_config_tools::project::Project;
        use dashboard_configurator::preview::Preview;
        use dashboard_configurator::simulator::ControlSimulator;
        use dashboard_core::display::pipeline::{BufferId, FrameToken};
        let config = validate(default_config()).checked()?;
        let profile = startup::StartupProfile {
            status_ms: 100,
            duration_ms: 100,
            status_orientation: Some(Orientation::Portrait),
            ..Default::default()
        };
        let project = Project::new(&config, profile, None).checked()?;
        let mut sim = ControlSimulator::new(config);
        sim.restart_project(&project).checked()?;
        let mut preview = Preview::new();
        let token = FrameToken {
            buffer: BufferId::First,
            sequence: 1,
        };
        check_eq!(
            preview.render_simulation_submitted(&mut sim, token).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        let pixels = preview.rgba().to_vec();
        check_eq!(preview.geometry(), Geometry::Portrait);
        sim.advance_to(sim.now_ms() + 1000, None);
        check_eq!(preview.pending_pixels(&sim, token), Some(pixels.as_slice()));
        check_eq!(preview.geometry(), Geometry::Portrait);
        check!(sim.complete_frame(token));
        check!(preview.finish_pending(token));
        sim.advance_to(sim.now_ms() + 100, None);
        check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        check_eq!(preview.geometry(), Geometry::Landscape);

        Ok(())
    }

    #[test]
    /// Dashboard uses its view override while Debug/Logs inherit the device default during real synthetic navigation.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn debug_and_logs_inherit_default_while_dashboard_override_keeps_its_shape() -> Result<(), String> {
        use dashboard_configurator::preview::Preview;
        use dashboard_configurator::simulator::ControlSimulator;
        let mut raw = default_config();
        raw.orientation = Orientation::Portrait;
        raw.views.first_mut().checked()?.orientation = Some(Orientation::Landscape);
        let mut sim = ControlSimulator::new(validate(raw).checked()?);
        let mut preview = Preview::new();
        check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        check_eq!(preview.geometry(), Geometry::Landscape);
        sim.tap(ButtonId::YGp15);
        check_eq!(sim.session().page(), ControlPage::Debug);
        check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        check_eq!(preview.geometry(), Geometry::Portrait);
        sim.tap(ButtonId::YGp15);
        check_eq!(sim.session().page(), ControlPage::Logs);
        check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        check_eq!(preview.geometry(), Geometry::Portrait);
        sim.tap(ButtonId::YGp15);
        check_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
        check_eq!(preview.geometry(), Geometry::Landscape);

        Ok(())
    }

    #[test]
    /// Portrait grab offsets survive CSS scaling and directional moves stop at the actual two-column/four-row edges.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn portrait_drag_anchor_survives_css_resize_and_uses_last_row() -> Result<(), String> {
        use dashboard_configurator::geometry::*;
        use dashboard_configurator::widget_actions::Direction;
        let geometry = Geometry::Portrait;
        let rect = ContentRect {
            left: 17.,
            top: 35.,
            width: 240.,
            height: 320.,
        };
        let placement = Placement {
            column: 1,
            row: 3,
            span: Span::OneByOne,
        };
        let offset = grab_offset_in(geometry, rect, 17. + 150., 35. + 319., placement).checked()?;
        let scaled = ContentRect {
            width: 480.,
            height: 640.,
            ..rect
        };
        check_eq!(
            drop_placement_in(geometry, scaled, 17. + 300., 35. + 638., placement.span, offset),
            Ok(placement)
        );
        check_eq!(Direction::Down.placement_in(geometry, placement), None);
        check_eq!(Direction::Right.placement_in(geometry, placement), None);
        check_eq!(Direction::Up.placement_in(geometry, placement).checked()?.row, 2);
        check_eq!(Direction::Left.placement_in(geometry, placement).checked()?.column, 0);

        Ok(())
    }

    #[test]
    /// Duplicate widget identities deny repacking before any candidate placement changes.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn ambiguous_repack_inputs_are_rejected_without_mutation() -> Result<(), String> {
        let before = default_config();
        let mut next = before.clone();
        next.orientation = Orientation::Portrait;
        next.widgets.get_mut(1).checked()?.id = next.widgets.first().checked()?.id;
        let retained = next.clone();
        check_eq!(
            repack_changed_views(&before, &mut next),
            Err(EditorError::AmbiguousTarget)
        );
        check_eq!(next, retained);

        Ok(())
    }

    #[test]
    /// Renamed invalid JSON candidate views remain visible in portrait inspection without changing accepted boot view
    /// or text.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn renamed_invalid_candidate_keeps_its_portrait_view_and_widgets() -> Result<(), String> {
        use dashboard_configurator::diagnostic::Draft;
        use dashboard_configurator::preview::{Preview, PreviewOptions};
        use dashboard_configurator::simulator::ControlSimulator;
        let mut accepted = Editor::try_default().checked()?;
        let mut config = accepted.preview().config().clone();
        config.views.first_mut().checked()?.id = 99;
        config.views.first_mut().checked()?.orientation = Some(Orientation::Portrait);
        config.boot_view = 99;
        config.widgets.truncate(1);
        config.widgets.first_mut().checked()?.view = 99;
        config.widgets.first_mut().checked()?.placement.row = 3;
        config.widgets.first_mut().checked()?.gauge.min = config.widgets.first().checked()?.gauge.max;
        let text = serde_json::to_string(&config).checked()?;
        let transaction = accepted.open_json().checked()?;
        let parse = accepted.set_json_text(transaction, text.clone()).checked()?;
        accepted.finish_json_parse(parse).checked()?;
        check!(accepted.export_binary().is_err());
        let draft = Draft {
            config,
            raw: vec![],
            error: EditorError::InvalidDraft,
        };
        let mut preview = Preview::new();
        // The preferred accepted selection has been renamed in the candidate.
        check_eq!(
            preview
                .render_diagnostic(accepted.preview(), &draft, 1, PreviewOptions::default())
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check_eq!(preview.geometry(), Geometry::Portrait);
        check!(
            preview
                .rgb565()
                .get(246 * 240 * 2..)
                .checked()?
                .iter()
                .any(|&byte| byte != 0),
            "candidate widget must remain inspectable"
        );
        check_eq!(
            preview
                .render_diagnostic(accepted.preview(), &draft, 99, PreviewOptions::default())
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check_eq!(preview.geometry(), Geometry::Portrait);
        let sim = ControlSimulator::new(accepted.preview().clone());
        check_eq!(
            preview.render_inspection(&sim, Some(&draft)).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check_eq!(preview.geometry(), Geometry::Portrait);
        check!(
            preview
                .rgb565()
                .get(246 * 240 * 2..)
                .checked()?
                .iter()
                .any(|&byte| byte != 0)
        );
        check!(validate(draft.config).is_err());
        check!(accepted.export_binary().is_err());
        check_eq!(accepted.json_draft().checked()?.text(), text);
        check_eq!(accepted.preview().config().boot_view, 1);
        Ok(())
    }
}
