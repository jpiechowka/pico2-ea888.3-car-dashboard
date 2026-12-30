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
//! Pointer coordinate, grid footprint and reducer authority regressions.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Pointer coordinate, grid footprint and reducer authority regressions.
    use dashboard_configurator::config::*;
    use dashboard_configurator::editor::{EditorError, PointerTarget};
    use dashboard_configurator::geometry::*;

    use super::fixture_checks::{Checked as _, check, check_eq};

    /// Fractionally offset CSS rectangle representing a landscape canvas at 2× scale.
    const RECT: ContentRect = ContentRect {
        left: 37.5,
        top: 91.25,
        width: 640.0,
        height: 480.0,
    };

    /// Returns placement at zero-based `column`/`row` with `span`, without validating bounds.
    fn place(
        column: u8,
        row: u8,
        span: Span,
    ) -> Placement {
        Placement { column, row, span }
    }

    /// Returns CSS viewport coordinates mapping landscape panel pixels `x`/`y` into `rect`.
    fn client(
        rect: ContentRect,
        x: f64,
        y: f64,
    ) -> (f64, f64) {
        (
            (x / 320.0).mul_add(rect.width, rect.left),
            (y / 240.0).mul_add(rect.height, rect.top),
        )
    }

    #[test]
    /// Fractional offsets and nonuniform CSS scaling map back to exact panel coordinates.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn content_rect_scales_fractional_and_nonuniform_canvas_coordinates() -> Result<(), String> {
        for rect in [
            RECT,
            ContentRect {
                left: -40.25,
                top: 9.5,
                width: 333.25,
                height: 197.5,
            },
        ] {
            for (x, y) in [(0.0_f64, 0.0_f64), (160.0_f64, 120.0_f64), (319.0_f64, 239.0_f64)] {
                let (cx, cy) = client(rect, x, y);
                let point = panel_point(rect, cx, cy).checked()?;
                check!((point.x - x).abs() < 1e-10_f64);
                check!((point.y - y).abs() < 1e-10_f64);
            }
        }

        Ok(())
    }

    #[test]
    /// Grid cells use half-open edges below the 26-pixel header; canvas and header exclusion remain distinct.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn every_cell_has_exact_half_open_boundaries_below_the_header() -> Result<(), String> {
        for row in 0..2 {
            for column in 0..4 {
                for (x, y) in [
                    (f64::from(column) * 80.0_f64, f64::from(row).mul_add(107.0, 26.0)),
                    (
                        f64::from(column).mul_add(80.0, 79.999),
                        f64::from(row).mul_add(107.0, 26.0) + 106.999_f64,
                    ),
                ] {
                    let (cx, cy) = client(RECT, x, y);
                    check_eq!(cell_at(RECT, cx, cy), Ok(Cell { column, row }));
                }
            }
        }
        let (cx, cy) = client(RECT, 80.0, 25.999);
        check_eq!(cell_at(RECT, cx, cy), Err(GeometryError::Header));
        check!(
            panel_point(RECT, cx, cy).is_ok(),
            "the header is still part of the canvas"
        );
        for (x, y) in [
            (-0.01_f64, 26.0_f64),
            (320.0_f64, 26.0_f64),
            (0.0_f64, -0.01_f64),
            (0.0_f64, 240.0_f64),
        ] {
            let (outside_x, outside_y) = client(RECT, x, y);
            check_eq!(
                panel_point(RECT, outside_x, outside_y),
                Err(GeometryError::OutsideCanvas)
            );
        }

        Ok(())
    }

    #[test]
    /// Zero/negative/nonfinite/overflowing rectangles and nonfinite pointers produce specific geometry errors.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn nonfinite_and_degenerate_rectangles_and_pointers_are_rejected() -> Result<(), String> {
        for rect in [
            ContentRect { width: 0.0, ..RECT },
            ContentRect { height: -1.0, ..RECT },
            ContentRect {
                width: f64::NAN,
                ..RECT
            },
            ContentRect {
                top: f64::INFINITY,
                ..RECT
            },
            ContentRect {
                left: f64::MAX,
                width: f64::MAX,
                ..RECT
            },
            ContentRect {
                left: f64::MAX,
                width: 1.0,
                ..RECT
            },
        ] {
            check_eq!(panel_point(rect, 50.0, 150.0), Err(GeometryError::InvalidRect));
        }
        for (x, y) in [
            (f64::NAN, 200.0_f64),
            (200.0_f64, f64::INFINITY),
            (f64::NEG_INFINITY, 0.0_f64),
        ] {
            check_eq!(panel_point(RECT, x, y), Err(GeometryError::NonFinitePointer));
        }

        Ok(())
    }

    #[test]
    /// Resized canvases retain panel-space grab offsets and snap only after crossing the nearest-origin midpoint.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn dragging_preserves_grab_offset_across_canvas_resize_and_snaps_nearest_origin() -> Result<(), String> {
        let start = place(1, 0, Span::TwoByOne);
        let (x, y) = client(RECT, 213.0, 98.0);
        let offset = grab_offset(RECT, x, y, start).checked()?;
        check_eq!(drop_placement(RECT, x, y, start.span, offset), Ok(start));
        let small = ContentRect {
            left: 8.0,
            top: 13.0,
            width: 160.0,
            height: 120.0,
        };
        let (resized_x, resized_y) = client(small, 293.0, 205.0);
        check_eq!(
            drop_placement(small, resized_x, resized_y, start.span, offset),
            Ok(place(2, 1, start.span))
        );
        let (near_x, near_y) = client(RECT, 245.0, 98.0);
        check_eq!(
            drop_placement(RECT, near_x, near_y, start.span, offset),
            Ok(start),
            "32 panel pixels do not cross the 40px snap threshold"
        );
        let (far_x, far_y) = client(RECT, 254.0, 98.0);
        check_eq!(
            drop_placement(RECT, far_x, far_y, start.span, offset),
            Ok(place(2, 0, start.span))
        );

        Ok(())
    }

    #[test]
    /// Out-of-widget grabs and reusing a large footprint offset on a smaller span are rejected.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn grab_must_be_within_the_original_widget_and_offsets_must_fit_the_drop_span() -> Result<(), String> {
        let placement = place(1, 0, Span::TwoByTwo);
        for (x, y) in [(79.0_f64, 30.0_f64), (240.0_f64, 30.0_f64), (80.0_f64, 25.0_f64)] {
            let (cx, cy) = client(RECT, x, y);
            check_eq!(grab_offset(RECT, cx, cy, placement), Err(GeometryError::OutsideWidget));
        }
        let (x, y) = client(RECT, 220.0, 200.0);
        let offset = grab_offset(RECT, x, y, placement).checked()?;
        check_eq!(
            drop_placement(RECT, x, y, Span::OneByOne, offset),
            Err(GeometryError::InvalidOffset)
        );

        Ok(())
    }

    #[test]
    /// Every supported footprint must fit wholly inside the grid; centered and header-edge cases retain bounds.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn every_span_requires_its_full_snapped_area_inside_the_grid() -> Result<(), String> {
        for span in [Span::OneByOne, Span::TwoByOne, Span::TwoByTwo] {
            for row in 0..2 {
                for column in 0..4 {
                    let (x, y) = client(RECT, f64::from(column) * 80.0, f64::from(row).mul_add(107.0, 26.0));
                    let result = drop_placement(RECT, x, y, span, GrabOffset::TOP_LEFT);
                    if column + span.columns() <= 4 && row + span.rows() <= 2 {
                        check_eq!(result, Ok(place(column, row, span)));
                    } else {
                        check_eq!(result, Err(GeometryError::OutsideGrid));
                    }
                }
            }
            let (x, y) = client(
                RECT,
                40.0 * f64::from(span.columns()),
                f64::from(span.rows()).mul_add(53.5, 26.0),
            );
            check_eq!(
                drop_placement(RECT, x, y, span, GrabOffset::center(span)),
                Ok(place(0, 0, span))
            );
        }
        let (x, y) = client(RECT, 10.0, 20.0);
        check_eq!(
            drop_placement(RECT, x, y, Span::OneByOne, GrabOffset::TOP_LEFT),
            Err(GeometryError::Header)
        );
        let (edge_x, edge_y) = client(RECT, 5.0, 50.0);
        check_eq!(
            drop_placement(RECT, edge_x, edge_y, Span::OneByOne, GrabOffset::center(Span::OneByOne)),
            Err(GeometryError::OutsideGrid)
        );

        Ok(())
    }

    #[test]
    /// Self-occupancy is legal, but another widget/library collision fails without mutating validated input.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn shared_validation_allows_self_occupancy_and_rejects_collisions_without_mutation() -> Result<(), String> {
        let config = validate(default_config()).checked()?;
        let before = config.clone();
        let first = config.config().widgets.first().checked()?;
        check_eq!(
            validate_drop(&config, 1, PointerTarget::Widget(first.id), first.placement),
            Ok(())
        );
        let occupied = config.config().widgets.get(1).checked()?.placement;
        check!(matches!(
            validate_drop(&config, 1, PointerTarget::Widget(first.id), occupied),
            Err(GeometryError::Validation(ValidationError {
                code: ErrorCode::Overlap,
                field: _,
                view: _,
                widget: _,
                channel: _
            }))
        ));
        check!(matches!(
            validate_drop(&config, 1, PointerTarget::Library(Channel::Oil.into()), occupied),
            Err(GeometryError::Validation(ValidationError {
                code: ErrorCode::Overlap,
                field: _,
                view: _,
                widget: _,
                channel: _
            }))
        ));
        check_eq!(config, before);

        Ok(())
    }

    #[test]
    /// Drop admission checks resized labels, sparse IDs, view/widget references and global 64-widget capacity.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn drop_validation_obeys_references_labels_capacity_and_sparse_widget_ids() -> Result<(), String> {
        let mut config = default_config();
        config.widgets.clear();
        let mut widget = default_widget(Channel::Oil, 64, 1, place(0, 0, Span::TwoByOne));
        widget.label = "WIDE OIL NAME".try_into().checked()?;
        config.widgets.push(widget).checked()?;
        let validated = validate(config).checked()?;
        check!(matches!(
            validate_drop(&validated, 1, PointerTarget::Widget(64), place(0, 0, Span::OneByOne)),
            Err(GeometryError::Validation(ValidationError {
                field: Field::Label,
                code: _,
                view: _,
                widget: _,
                channel: _
            }))
        ));
        check_eq!(
            validate_drop(
                &validated,
                1,
                PointerTarget::Library(Channel::Oil.into()),
                place(2, 1, Span::TwoByOne)
            ),
            Ok(())
        );
        check_eq!(
            validate_drop(
                &validated,
                200,
                PointerTarget::Library(Channel::Oil.into()),
                place(0, 0, Span::OneByOne)
            ),
            Err(GeometryError::MissingView)
        );
        check_eq!(
            validate_drop(&validated, 1, PointerTarget::Widget(404), place(0, 0, Span::OneByOne)),
            Err(GeometryError::MissingWidget)
        );
        let mut full = default_config();
        for view in 2..=8 {
            full.views
                .push(View {
                    orientation: None,
                    id: view,
                    name: format!("View {view}").as_str().try_into().checked()?,
                })
                .checked()?;
            for slot in 0..8 {
                full.widgets
                    .push(default_widget(
                        Channel::Oil,
                        (u16::from(view) - 1) * 8 + u16::from(slot) + 1,
                        view,
                        place(slot & 3, slot >> 2_u32, Span::OneByOne),
                    ))
                    .checked()?;
            }
        }
        let validated_full = validate(full).checked()?;
        check_eq!(
            validate_drop(
                &validated_full,
                1,
                PointerTarget::Library(Channel::Oil.into()),
                place(0, 0, Span::OneByOne)
            ),
            Err(GeometryError::Capacity)
        );

        Ok(())
    }

    #[test]
    /// Canvas reflow below the CSS drag threshold persists selection without layout mutation or undo entry.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn stationary_and_jittered_release_after_canvas_reflow_only_keeps_selection() -> Result<(), String> {
        use dashboard_configurator::editor::{Editor, PointerTarget, Selection};
        for span in [Span::OneByOne, Span::TwoByOne, Span::TwoByTwo] {
            let mut config = default_config();
            config.widgets.clear();
            config
                .widgets
                .push(default_widget(Channel::Oil, 1, 1, place(0, 0, span)))
                .checked()?;
            let mut editor = Editor::new(config).checked()?;
            let accepted = editor.preview().clone();
            let original = place(0, 0, span);
            let (x, y) = client(RECT, 20.0, 46.0);
            let offset = grab_offset(RECT, x, y, original).checked()?;
            let shifted = ContentRect {
                top: RECT.top - 150.0,
                ..RECT
            };
            // The old unconditional release mapping would move even this still pointer.
            check!(drop_placement(shifted, x, y, span, offset) != Ok(original));
            for jitter in [0.0_f64, 1.0_f64, DRAG_THRESHOLD_CSS_PX - 0.01_f64] {
                let history_before = editor.history_len();
                let token = editor.begin_pointer(7, PointerTarget::Widget(1)).checked()?;
                check!(matches!(editor.begin_save(), Err(EditorError::PointerActive)));
                let selected_revision = editor.revision();
                let selected_history = editor.history_len();
                check_eq!(selected_history, history_before);
                let mut gesture = DragGesture::new(x, y).checked()?;
                check_eq!(
                    gesture
                        .placement(shifted, x + jitter, y, token.target(), span, offset)
                        .checked()?,
                    None
                );
                check!(!gesture.is_dragging());
                editor.cancel_pointer(token).checked()?;
                check_eq!(
                    editor.selection(),
                    Selection {
                        view: 1,
                        widget: Some(1)
                    }
                );
                check_eq!(editor.revision(), selected_revision);
                check_eq!(editor.history_len(), selected_history);
                check_eq!(editor.preview(), &accepted);
                check!(!editor.has_invalid_draft());
                let request = editor.begin_save().checked()?;
                let restored = Editor::from_saved_state(request.json().as_bytes()).checked()?;
                check_eq!(restored.selection(), editor.selection());
                check_eq!(restored.preview(), &accepted);
                check_eq!(editor.history_len(), selected_history);
            }
        }

        Ok(())
    }

    #[test]
    /// A real widget drag preserves its grab anchor after resizing; library insertion uses the pointed cell.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn real_drag_uses_original_anchor_and_library_uses_pointed_cell() -> Result<(), String> {
        use dashboard_configurator::editor::Editor;
        for span in [Span::OneByOne, Span::TwoByOne, Span::TwoByTwo] {
            let mut config = default_config();
            config.widgets.clear();
            config
                .widgets
                .push(default_widget(Channel::Oil, 1, 1, place(0, 0, span)))
                .checked()?;
            let mut editor = Editor::new(config).checked()?;
            let (x, y) = client(RECT, 20.0, 46.0);
            let offset = grab_offset(RECT, x, y, place(0, 0, span)).checked()?;
            let resized = ContentRect {
                width: 320.0,
                height: 240.0,
                ..RECT
            };
            let (mx, my) = client(resized, 100.0, 46.0);
            let token = editor.begin_pointer(7, PointerTarget::Widget(1)).checked()?;
            let mut gesture = DragGesture::new(x, y).checked()?;
            let position = gesture
                .placement(resized, mx, my, token.target(), span, offset)
                .checked()?
                .checked()?;
            check_eq!(position, place(1, 0, span));
            check_eq!(editor.commit_pointer(token, 7, position), Ok(editor.revision()));
            check_eq!(editor.preview().config().widgets.first().checked()?.placement, position);
        }
        let (x, y) = client(RECT, 0.0, 26.0);
        let mut library = DragGesture::new(0.0, 0.0).checked()?;
        check_eq!(
            library
                .placement(
                    RECT,
                    x,
                    y,
                    PointerTarget::Library(Channel::Oil.into()),
                    Span::OneByOne,
                    GrabOffset::center(Span::OneByOne)
                )
                .checked()?,
            Some(place(0, 0, Span::OneByOne))
        );

        Ok(())
    }

    #[test]
    /// Four CSS pixels activate a latched gesture independent of panel scaling; nonfinite samples cannot activate it.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn drag_threshold_is_css_distance_latches_and_rejects_nonfinite_samples() -> Result<(), String> {
        for (dx, dy, active) in [
            (3.99_f64, 0.0_f64, false),
            (4.0_f64, 0.0_f64, true),
            (0.0_f64, -4.0_f64, true),
            (2.9_f64, 2.9_f64, true),
        ] {
            let mut gesture = DragGesture::new(100.0, 200.0).checked()?;
            check_eq!(
                gesture
                    .placement(
                        RECT,
                        100.0 + dx,
                        200.0 + dy,
                        PointerTarget::Library(Channel::Oil.into()),
                        Span::OneByOne,
                        GrabOffset::TOP_LEFT,
                    )
                    .map(|placement| placement.is_some()),
                Ok(active)
            );
            check_eq!(gesture.is_dragging(), active);
            if active {
                check_eq!(
                    gesture
                        .placement(
                            RECT,
                            100.0,
                            200.0,
                            PointerTarget::Library(Channel::Oil.into()),
                            Span::OneByOne,
                            GrabOffset::TOP_LEFT,
                        )
                        .map(|placement| placement.is_some()),
                    Ok(true)
                );
                check!(gesture.is_dragging());
            }
        }
        check_eq!(DragGesture::new(f64::NAN, 0.0), Err(GeometryError::NonFinitePointer));
        let mut gesture = DragGesture::new(100.0, 200.0).checked()?;
        for (x, y) in [(f64::NAN, 200.0_f64), (100.0_f64, f64::INFINITY)] {
            check_eq!(
                gesture.placement(
                    RECT,
                    x,
                    y,
                    PointerTarget::Library(Channel::Oil.into()),
                    Span::OneByOne,
                    GrabOffset::TOP_LEFT
                ),
                Err(GeometryError::NonFinitePointer)
            );
            check!(!gesture.is_dragging());
        }

        Ok(())
    }

    #[test]
    /// Mapped placement still requires the original live pointer/token after cancellation or another editor edit.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn moved_gesture_does_not_bypass_wrong_pointer_cancel_or_stale_token() -> Result<(), String> {
        use dashboard_configurator::editor::{Edit, Editor, EditorError};
        let mut editor = Editor::new(default_config()).checked()?;
        let token = editor.begin_pointer(7, PointerTarget::Widget(1)).checked()?;
        let mut gesture = DragGesture::new(0.0, 0.0).checked()?;
        let (x, y) = client(RECT, 40.0, 80.0);
        let position = gesture
            .placement(
                RECT,
                x,
                y,
                token.target(),
                Span::OneByOne,
                GrabOffset::center(Span::OneByOne),
            )
            .checked()?
            .checked()?;
        let selected = editor.revision();
        check_eq!(editor.commit_pointer(token, 8, position), Err(EditorError::StaleToken));
        check_eq!(editor.active_pointer(), Some(token));
        editor.cancel_pointer(token).checked()?;
        check_eq!(editor.commit_pointer(token, 7, position), Err(EditorError::StaleToken));
        check_eq!(editor.revision(), selected);
        let next_token = editor.begin_pointer(7, PointerTarget::Widget(1)).checked()?;
        check_eq!(editor.apply(Edit::SetReducedMotion(true)), Ok(editor.revision()));
        let revision = editor.revision();
        check_eq!(
            editor.commit_pointer(next_token, 7, position),
            Err(EditorError::StaleToken)
        );
        check_eq!(editor.revision(), revision);

        Ok(())
    }
}
