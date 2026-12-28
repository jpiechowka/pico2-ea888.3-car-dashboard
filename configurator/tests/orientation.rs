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

use dashboard_configurator::config::*;
use dashboard_configurator::editor::*;

#[test]
/// Default shape change repacks positions while preserving widget order/settings and exact complete-project undo.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn default_repack_preserves_order_settings_and_exact_history() -> Result<(), EditorError> {
    let mut editor = Editor::try_default()?;
    let original = editor
        .export_project(dashboard_config_tools::project::ExportMode::Complete)
        .unwrap();
    let before = editor.preview().config().clone();
    assert_eq!(
        editor.apply(Edit::SetOrientation(Orientation::Portrait)),
        Ok(editor.revision())
    );
    let after = editor.preview().config();
    assert_eq!(after.orientation, Orientation::Portrait);
    for (old, new) in before.widgets.iter().zip(after.widgets.iter()) {
        let mut expected = old.clone();
        expected.placement.column = new.placement.column;
        expected.placement.row = new.placement.row;
        assert_eq!(&expected, new);
        assert!(new.placement.rect_in(Geometry::Portrait).is_some());
    }
    assert_eq!(editor.undo(), Ok(editor.revision()));
    assert_eq!(
        editor
            .export_project(dashboard_config_tools::project::ExportMode::Complete)
            .unwrap(),
        original
    );
    assert_eq!(editor.redo(), Ok(editor.revision()));
    assert_eq!(editor.preview().config().orientation, Orientation::Portrait);
    Ok(())
}

#[test]
/// Explicit landscape views ignore default portrait changes, and mounting inversion keeps placement unchanged.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn explicit_override_is_unchanged_and_flip_does_not_repack() -> Result<(), EditorError> {
    let mut editor = Editor::try_default()?;
    assert_eq!(
        editor.apply(Edit::SetViewOrientation {
            id: 1,
            orientation: Some(Orientation::Landscape),
        }),
        Ok(editor.revision())
    );
    let before = editor.preview().config().widgets.clone();
    assert_eq!(
        editor.apply(Edit::SetOrientation(Orientation::Portrait)),
        Ok(editor.revision())
    );
    assert_eq!(editor.preview().config().widgets, before);
    assert_eq!(
        editor.apply(Edit::SetViewOrientation {
            id: 1,
            orientation: Some(Orientation::LandscapeInverted),
        }),
        Ok(editor.revision())
    );
    assert_eq!(editor.preview().config().widgets, before);
    Ok(())
}

#[test]
/// Portrait hit testing respects unequal integer row heights and excludes the bottom canvas edge.
fn portrait_hit_testing_uses_exact_integer_row_edges() {
    use dashboard_configurator::geometry::*;
    let rect = ContentRect {
        left: 0.,
        top: 0.,
        width: 240.,
        height: 320.,
    };
    for (y, row) in [
        (26., 0),
        (98.999, 0),
        (99., 1),
        (172.999, 1),
        (173., 2),
        (245.999, 2),
        (246., 3),
        (319.999, 3),
    ] {
        assert_eq!(
            cell_at_in(Geometry::Portrait, rect, 239., y),
            Ok(Cell { column: 1, row })
        );
    }
    assert_eq!(
        cell_at_in(Geometry::Portrait, rect, 0., 320.),
        Err(GeometryError::OutsideCanvas)
    );
}

#[test]
/// Mixed spans repack into all eight portrait cells while explicit views stay fixed and old pointer/field tokens
/// expire.
fn mixed_layout_repacking_is_complete_and_retains_overridden_views() {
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
    for (i, p) in placements.into_iter().enumerate() {
        raw.widgets
            .push(default_widget(Channel::Oil, i as u16 + 1, 1, p))
            .unwrap();
    }
    raw.views
        .push(View {
            id: 2,
            name: "Explicit".try_into().unwrap(),
            orientation: Some(Orientation::Landscape),
        })
        .unwrap();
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
        .unwrap();
    let mut e = Editor::new(raw).unwrap();
    let baseline = e.export_binary().unwrap();
    let pointer = e.begin_pointer(7, PointerTarget::Widget(1)).unwrap();
    let field = e.field_token();
    assert_eq!(e.apply(Edit::SetOrientation(Orientation::Portrait)), Ok(e.revision()));
    assert_eq!(e.active_pointer(), None);
    assert_eq!(
        e.commit_pointer(pointer, 7, placements[0]),
        Err(EditorError::StaleToken)
    );
    assert_eq!(
        e.apply_if_current(field, Edit::SetReducedMotion(true)),
        Err(EditorError::StaleToken)
    );
    assert_eq!(e.preview().config().widgets[4].placement.column, 3);
    let mask = e
        .preview()
        .config()
        .widgets
        .iter()
        .filter(|w| w.view == 1)
        .fold(0, |mask, w| mask | w.placement.occupied_in(Geometry::Portrait).unwrap());
    assert_eq!(mask, 255);
    assert_eq!(e.undo(), Ok(e.revision()));
    assert_eq!(e.export_binary().unwrap(), baseline);
}

#[test]
/// Every supported span multiset occupying at most eight cells can be repacked and validated in both shapes.
fn every_admissible_span_multiset_fits_both_shapes() {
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
                    for span in std::iter::repeat_n(Span::TwoByTwo, square)
                        .chain(std::iter::repeat_n(Span::TwoByOne, wide))
                        .chain(std::iter::repeat_n(Span::OneByOne, single))
                    {
                        let id = next.widgets.len() as u16 + 1;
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
                            .unwrap();
                    }
                    assert_eq!(
                        dashboard_configurator::orientation::repack_changed_views(&before, &mut next),
                        Ok(next
                            .widgets
                            .iter()
                            .filter(|widget| widget.placement.column != 0 || widget.placement.row != 0)
                            .count())
                    );
                    assert!(validate(next).is_ok());
                }
            }
        }
    }
}

#[test]
/// Rejected rendering preserves prior pixels/geometry until a successful portrait render publishes both.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn published_pixels_and_rejected_render_keep_their_own_geometry() -> Result<(), EditorError> {
    use dashboard_configurator::preview::{Preview, PreviewOptions};
    let mut e = Editor::try_default()?;
    let mut p = Preview::new();
    assert_eq!(
        p.render(e.preview(), 1, PreviewOptions::default()).map(<[u8]>::len),
        Ok(320 * 240 * 4)
    );
    assert_eq!(p.geometry(), Geometry::Landscape);
    assert_eq!(e.apply(Edit::SetOrientation(Orientation::Portrait)), Ok(e.revision()));
    let old = p.rgba().to_vec();
    assert!(p.render(e.preview(), 255, PreviewOptions::default()).is_err());
    assert_eq!(p.geometry(), Geometry::Landscape);
    assert_eq!(p.rgba(), old);
    assert_eq!(
        p.render(e.preview(), 1, PreviewOptions::default()).map(<[u8]>::len),
        Ok(320 * 240 * 4)
    );
    assert_eq!(p.geometry(), Geometry::Portrait);
    assert_eq!(p.rgba().len(), 320 * 240 * 4);
    Ok(())
}

#[test]
/// Diagnostic rendering uses the rejected portrait candidate geometry so last-row widgets remain inspectable.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn invalid_portrait_draft_projects_candidate_geometry() -> Result<(), EditorError> {
    use dashboard_configurator::diagnostic::Draft;
    use dashboard_configurator::preview::{Preview, PreviewOptions};
    let e = Editor::try_default()?;
    let mut p = Preview::new();
    let mut raw = e.preview().config().clone();
    raw.orientation = Orientation::Portrait;
    raw.widgets[0].placement.row = 3;
    let draft = Draft {
        config: raw,
        raw: vec![],
        error: EditorError::InvalidDraft,
    };
    assert_eq!(
        p.render_diagnostic(e.preview(), &draft, 1, PreviewOptions::default())
            .map(<[u8]>::len),
        Ok(320 * 240 * 4)
    );
    assert_eq!(p.geometry(), Geometry::Portrait);
    assert!(p.rgb565()[246 * 240 * 2..].iter().any(|&b| b != 0));
    Ok(())
}

#[test]
/// A submitted portrait startup frame retains its bytes/shape across elapsed transition until exact completion.
fn pending_pixels_keep_shape_through_startup_transition() {
    use dashboard_config_tools::project::Project;
    use dashboard_configurator::preview::Preview;
    use dashboard_configurator::simulator::ControlSimulator;
    use dashboard_core::display::pipeline::{BufferId, FrameToken};
    let config = validate(default_config()).unwrap();
    let profile = startup::StartupProfile {
        status_ms: 100,
        duration_ms: 100,
        status_orientation: Some(Orientation::Portrait),
        ..Default::default()
    };
    let project = Project::new(&config, profile, None).unwrap();
    let mut sim = ControlSimulator::new(config);
    sim.restart_project(&project).unwrap();
    let mut preview = Preview::new();
    let token = FrameToken {
        buffer: BufferId::First,
        sequence: 1,
    };
    assert_eq!(
        preview.render_simulation_submitted(&mut sim, token).map(<[u8]>::len),
        Ok(320 * 240 * 4)
    );
    let pixels = preview.rgba().to_vec();
    assert_eq!(preview.geometry(), Geometry::Portrait);
    sim.advance_to(sim.now_ms() + 1000, None);
    assert_eq!(preview.pending_pixels(&sim, token), Some(pixels.as_slice()));
    assert_eq!(preview.geometry(), Geometry::Portrait);
    assert!(sim.complete_frame(token));
    assert!(preview.finish_pending(token));
    sim.advance_to(sim.now_ms() + 100, None);
    assert_eq!(preview.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
    assert_eq!(preview.geometry(), Geometry::Landscape);
}

#[test]
/// Dashboard uses its view override while Debug/Logs inherit the device default during real synthetic navigation.
fn debug_and_logs_inherit_default_while_dashboard_override_keeps_its_shape() {
    use dashboard_configurator::preview::Preview;
    use dashboard_configurator::simulator::ControlSimulator;
    let mut raw = default_config();
    raw.orientation = Orientation::Portrait;
    raw.views[0].orientation = Some(Orientation::Landscape);
    let mut sim = ControlSimulator::new(validate(raw).unwrap());
    let mut p = Preview::new();
    assert_eq!(p.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
    assert_eq!(p.geometry(), Geometry::Landscape);
    sim.tap(ButtonId::YGp15);
    assert_eq!(sim.session().page(), ControlPage::Debug);
    assert_eq!(p.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
    assert_eq!(p.geometry(), Geometry::Portrait);
    sim.tap(ButtonId::YGp15);
    assert_eq!(sim.session().page(), ControlPage::Logs);
    assert_eq!(p.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
    assert_eq!(p.geometry(), Geometry::Portrait);
    sim.tap(ButtonId::YGp15);
    assert_eq!(p.render_simulation(&sim).map(<[u8]>::len), Ok(320 * 240 * 4));
    assert_eq!(p.geometry(), Geometry::Landscape);
}

#[test]
/// Portrait grab offsets survive CSS scaling and directional moves stop at the actual two-column/four-row edges.
fn portrait_drag_anchor_survives_css_resize_and_uses_last_row() {
    use dashboard_configurator::geometry::*;
    use dashboard_configurator::widget_actions::Direction;
    let g = Geometry::Portrait;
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
    let offset = grab_offset_in(g, rect, 17. + 150., 35. + 319., placement).unwrap();
    let scaled = ContentRect {
        width: 480.,
        height: 640.,
        ..rect
    };
    assert_eq!(
        drop_placement_in(g, scaled, 17. + 300., 35. + 638., placement.span, offset),
        Ok(placement)
    );
    assert_eq!(Direction::Down.placement_in(g, placement), None);
    assert_eq!(Direction::Right.placement_in(g, placement), None);
    assert_eq!(Direction::Up.placement_in(g, placement).unwrap().row, 2);
    assert_eq!(Direction::Left.placement_in(g, placement).unwrap().column, 0);
}

#[test]
/// Duplicate widget identities deny repacking before any candidate placement changes.
fn ambiguous_repack_inputs_are_rejected_without_mutation() {
    let before = default_config();
    let mut next = before.clone();
    next.orientation = Orientation::Portrait;
    next.widgets[1].id = next.widgets[0].id;
    let retained = next.clone();
    assert_eq!(
        dashboard_configurator::orientation::repack_changed_views(&before, &mut next),
        Err(EditorError::AmbiguousTarget)
    );
    assert_eq!(next, retained);
}

#[test]
/// Renamed invalid JSON candidate views remain visible in portrait inspection without changing accepted boot view or
/// text.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn renamed_invalid_candidate_keeps_its_portrait_view_and_widgets() -> Result<(), EditorError> {
    use dashboard_configurator::diagnostic::Draft;
    use dashboard_configurator::preview::{Preview, PreviewOptions};
    use dashboard_configurator::simulator::ControlSimulator;
    let mut accepted = Editor::try_default()?;
    let mut config = accepted.preview().config().clone();
    config.views[0].id = 99;
    config.views[0].orientation = Some(Orientation::Portrait);
    config.boot_view = 99;
    config.widgets.truncate(1);
    config.widgets[0].view = 99;
    config.widgets[0].placement.row = 3;
    config.widgets[0].gauge.min = config.widgets[0].gauge.max;
    let text = serde_json::to_string(&config).unwrap();
    let transaction = accepted.open_json().unwrap();
    let parse = accepted.set_json_text(transaction, text.clone()).unwrap();
    accepted.finish_json_parse(parse).unwrap();
    assert!(accepted.export_binary().is_err());
    let draft = Draft {
        config,
        raw: vec![],
        error: EditorError::InvalidDraft,
    };
    let mut p = Preview::new();
    // The preferred accepted selection has been renamed in the candidate.
    assert_eq!(
        p.render_diagnostic(accepted.preview(), &draft, 1, PreviewOptions::default())
            .map(<[u8]>::len),
        Ok(320 * 240 * 4)
    );
    assert_eq!(p.geometry(), Geometry::Portrait);
    assert!(
        p.rgb565()[246 * 240 * 2..].iter().any(|&byte| byte != 0),
        "candidate widget must remain inspectable"
    );
    assert_eq!(
        p.render_diagnostic(accepted.preview(), &draft, 99, PreviewOptions::default())
            .map(<[u8]>::len),
        Ok(320 * 240 * 4)
    );
    assert_eq!(p.geometry(), Geometry::Portrait);
    let sim = ControlSimulator::new(accepted.preview().clone());
    assert_eq!(
        p.render_inspection(&sim, Some(&draft)).map(<[u8]>::len),
        Ok(320 * 240 * 4)
    );
    assert_eq!(p.geometry(), Geometry::Portrait);
    assert!(p.rgb565()[246 * 240 * 2..].iter().any(|&byte| byte != 0));
    assert!(validate(draft.config).is_err());
    assert!(accepted.export_binary().is_err());
    assert_eq!(accepted.json_draft().unwrap().text(), text);
    assert_eq!(accepted.preview().config().boot_view, 1);
    Ok(())
}
