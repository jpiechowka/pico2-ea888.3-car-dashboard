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
//! Candidate diagnostics and shared-renderer pixel regressions; no physical display qualification.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Candidate diagnostics and shared-renderer pixel regressions; no physical display qualification.
    use core::cmp::Ordering;
    use core::iter::repeat_with;

    use dashboard_configurator::config::*;
    use dashboard_configurator::diagnostic::{Draft, collect_candidate};
    use dashboard_configurator::editor::*;
    use dashboard_configurator::preview::{Preview, PreviewOptions};
    use dashboard_core::ui::CENTERED;

    use super::fixture_checks::{Checked as _, check, check_eq};

    #[test]
    /// Ambiguous widget IDs reject raw repair ownership and preserve each widget label instead of borrowing the first
    /// match.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn raw_labels_and_repairs_never_choose_the_first_duplicate_id_owner() -> Result<(), String> {
        use dashboard_configurator::diagnostic::Draft;
        let mut config = default_config();
        config.widgets.get_mut(1).checked()?.id = config.widgets.first().checked()?.id;
        let label = RawField::Widget(1, WidgetField::Label);
        let draft = Draft {
            config,
            raw: vec![RawInput {
                field: label,
                text: "Raw label".into(),
            }],
            error: EditorError::Parse(label),
        };
        let report = draft.validation_report();
        check_eq!(report.raw_errors.len(), 1, "ambiguous raw owner must be rejected");
        check_eq!(report.raw_errors.first().checked()?.error, EditorError::AmbiguousTarget);
        check_eq!(
            draft.label(draft.config.widgets.first().checked()?),
            draft.config.widgets.first().checked()?.label.as_str()
        );
        check_eq!(
            draft.label(draft.config.widgets.get(1).checked()?),
            draft.config.widgets.get(1).checked()?.label.as_str()
        );

        Ok(())
    }

    #[test]
    /// Duplicate view IDs report ambiguity and cannot borrow a raw name from an arbitrary owner.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn ambiguous_view_name_inspection_never_claims_the_first_owner_or_its_raw_name() -> Result<(), String> {
        use dashboard_configurator::diagnostic::Draft;
        let mut config = default_config();
        config.views.push(config.views.first().checked()?.clone()).checked()?;
        let draft = Draft {
            config,
            raw: vec![RawInput {
                field: RawField::ViewName(1),
                text: "Wrong owner".into(),
            }],
            error: EditorError::Parse(RawField::ViewName(1)),
        };
        let report = draft.validation_report();
        check_eq!(report.raw_errors.first().checked()?.error, EditorError::AmbiguousTarget);
        check_eq!(draft.name(1), "AMBIGUOUS VIEW");

        Ok(())
    }

    #[test]
    /// Collecting validation retains 128 issues in validator order and counts the omitted remainder exactly.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn collecting_report_is_bounded_with_an_exact_omitted_count() -> Result<(), String> {
        let mut config = default_config();
        config.views.clear();
        config.widgets.clear();
        for view in 1..=8 {
            config
                .views
                .push(View {
                    orientation: None,
                    id: view,
                    name: "MAX".try_into().checked()?,
                })
                .checked()?;
            for cell in 0..8 {
                let mut w = default_widget(
                    Channel::Oil,
                    u16::try_from(config.widgets.len())
                        .checked()?
                        .checked_add(1)
                        .checked()?,
                    view,
                    Placement {
                        column: cell & 3,
                        row: cell >> 2_u32,
                        span: Span::OneByOne,
                    },
                );
                w.label.clear();
                w.display.decimals = 255;
                config.widgets.push(w).checked()?;
            }
        }
        config.history_seconds[0] = 0;
        let first = validate(config.clone()).err().checked()?;
        let report = collect_candidate(&config);
        check_eq!(report.issues.len(), 128);
        check_eq!(report.omitted, 1);
        check_eq!(report.issues.first().checked()?.error, first);
        check_eq!(report.first_config_error(), Some(ConfigError::Validation(first)));
        check_eq!(
            report.describe(&config, report.issues.get(1).checked()?),
            "/widgets/0/label (view 1, widget 1: \"\"): Text"
        );

        Ok(())
    }

    #[test]
    /// Raw parse, text-capacity and unavailable-field failures retain their own indices alongside semantic issues.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn raw_parse_capacity_and_unavailable_errors_are_separate_from_semantic_errors() -> Result<(), String> {
        use dashboard_configurator::diagnostic::{Draft, RawDiagnosticCategory};
        let mut config = default_config();
        config.widgets.get_mut(1).checked()?.display.decimals = 255;
        let field = RawField::Widget(1, WidgetField::Decimals);
        let draft = Draft {
            config,
            raw: vec![
                RawInput {
                    field,
                    text: "oops".into(),
                },
                RawInput {
                    field: RawField::ViewName(1),
                    text: "x".repeat(15),
                },
                RawInput {
                    field: RawField::Widget(1, WidgetField::BandMinimum(0)),
                    text: "oops".into(),
                },
            ],
            error: EditorError::Parse(field),
        };
        let report = draft.validation_report();
        check_eq!(report.raw_errors.len(), 3);
        check_eq!(
            report.raw_errors.first().checked()?.category,
            RawDiagnosticCategory::Parse
        );
        check_eq!(report.raw_errors.first().checked()?.raw_index, 0);
        check_eq!(
            report.raw_errors.get(1).checked()?.category,
            RawDiagnosticCategory::Capacity
        );
        check_eq!(
            report.raw_errors.get(2).checked()?.category,
            RawDiagnosticCategory::Unavailable
        );
        check_eq!(report.issues.len(), 1, "{:?}", report.issues);
        check_eq!(report.issues.first().checked()?.location.widget_index(), Some(1));
        check_eq!(report.omitted, 0);
        check_eq!(draft.raw.first().checked()?.text, "oops");
        check_eq!(draft.config.widgets.first().checked()?.display.decimals, 2);

        Ok(())
    }

    #[test]
    /// Raw failures consume the same 128-item report budget and contribute exact omitted counts.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn raw_errors_share_the_retained_issue_budget() -> Result<(), String> {
        use dashboard_configurator::diagnostic::Draft;
        let field = RawField::ControlHoldMilliseconds;
        let draft = Draft {
            config: default_config(),
            raw: repeat_with(|| {
                RawInput {
                    field,
                    text: "oops".into(),
                }
            })
            .take(130)
            .collect(),
            error: EditorError::Parse(field),
        };
        let report = draft.validation_report();
        check_eq!(report.raw_errors.len(), 128);
        check_eq!(report.issues.len(), 0);
        check_eq!(report.omitted, 2);

        Ok(())
    }

    #[test]
    /// Zero reference rendering ignores an unused retained manual value without rewriting the rejected candidate or
    /// accepted project.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn review_diagnostic_zero_ignores_a_finite_out_of_domain_manual_reference() -> Result<(), String> {
        let mut config = default_config();
        config.widgets.truncate(1);
        config.widgets.first_mut().checked()?.gauge.kind = GaugeKind::Horizontal;
        config.widgets.first_mut().checked()?.advanced.reference_mode = ReferenceMode::Zero;
        config.widgets.first_mut().checked()?.advanced.reference = 999.;
        let mut editor = Editor::new(config).checked()?;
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
                RawField::Widget(1, WidgetField::SmoothingMilliseconds),
                "49".into(),
            ),
            Ok(editor.revision())
        );
        let diagnostics = editor.diagnostic().checked()?;
        let accepted = editor.preview().clone();
        let mut oracle = Draft {
            config: diagnostics.config.clone(),
            raw: diagnostics.raw.clone(),
            error: diagnostics.error,
        };
        oracle.config.widgets.first_mut().checked()?.advanced.reference = 0.;
        let mut actual = Preview::new();
        let mut expected = Preview::new();
        check_eq!(
            actual
                .render_diagnostic(editor.preview(), &diagnostics, 1, PreviewOptions::default())
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check_eq!(
            expected
                .render_diagnostic(editor.preview(), &oracle, 1, PreviewOptions::default())
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check!(
            actual.rgb565() == expected.rgb565(),
            "Zero marker must ignore the retained finite manual value"
        );
        check_eq!(editor.preview(), &accepted);
        check_eq!(
            (diagnostics.config.widgets.first().checked()?.advanced.reference).partial_cmp(&(999.)),
            Some(Ordering::Equal)
        );

        Ok(())
    }

    #[test]
    /// A rejected shared history duration marks dependent widgets and preserves the attempted seconds in diagnostics.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn invalid_typed_shared_history_marks_associated_widgets_and_lists_the_attempt() -> Result<(), String> {
        let mut editor = selected()?;
        check!(
            editor
                .apply(Edit::SetHistory {
                    channel: Channel::Boost,
                    seconds: 999
                })
                .is_err()
        );
        let diagnostics = editor.diagnostic().checked()?;
        check!(diagnostics.affected(editor.preview(), 1).contains(&1));
        check!(
            diagnostics
                .descriptions(editor.preview())
                .iter()
                .any(|description| description.contains("999") && description.contains("history"))
        );
        Ok(())
    }

    #[test]
    /// Invalid reference, readout, timing and band settings retain visible tile content beneath the invalid banner.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn invalid_advanced_fields_keep_the_rejected_tile_inspectable() -> Result<(), String> {
        let mut editor = selected()?;
        let mut w = editor.preview().config().widgets.first().checked()?.clone();
        w.gauge.kind = GaugeKind::Horizontal;
        w.advanced.reference_mode = ReferenceMode::Manual;
        w.advanced.reference = f32::NAN;
        w.advanced.readout = Readout::Fahrenheit;
        w.advanced.smoothing_ms = 1;
        w.advanced.peak_hold_ms = 1;
        w.advanced
            .set_bands(&[Band::new(999., 1000., Color(0xF800), "RED").checked()?])
            .checked()?;
        check!(editor.apply(Edit::UpdateWidget(w)).is_err());
        let mut preview = Preview::new();
        check_eq!(
            preview
                .render_diagnostic(
                    editor.preview(),
                    &editor.diagnostic().checked()?,
                    1,
                    PreviewOptions::default(),
                )
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        // The red invalid header alone is insufficient: the rejected tile must remain.
        let nonblack = preview
            .rgb565()
            .get(26 * 640..133 * 640)
            .checked()?
            .as_chunks::<640>()
            .0
            .iter()
            .any(|line| line.iter().take(160).any(|byte| *byte != 0));
        check!(nonblack, "rejected advanced widget disappeared");
        Ok(())
    }

    /// Returns the default editor with widget 1 selected in view 1; returns an error if fixture selection fails.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn selected() -> Result<Editor, String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(1),
            }),
            Ok(editor.revision())
        );
        Ok(editor)
    }

    #[test]
    /// Rejected band colours remain visible, while nonfinite sample rendering preserves both previously published pixel
    /// buffers.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn invalid_band_contrast_bounds_and_overlap_keep_exact_raw_colour_and_failed_render_keeps_both_buffers()
    -> Result<(), String> {
        let mut config = default_config();
        config.widgets.truncate(1);
        config.widgets.first_mut().checked()?.gauge.kind = GaugeKind::Horizontal;
        let mut editor = Editor::new(config).checked()?;
        let before = editor.preview().clone();
        for bounds in [[(0., 1.), (1., 2.)], [(999., 1000.), (0., 1.)], [(0., 2.), (1., 3.)]] {
            let mut w = editor.preview().config().widgets.first().checked()?.clone();
            let [first, second] = bounds.map(|(low, high)| Band::new(low, high, Color(0x001F), "BLUE"));
            w.advanced.set_bands(&[first.checked()?, second.checked()?]).checked()?;
            check!(editor.apply(Edit::UpdateWidget(w)).is_err());
            let draft = editor.diagnostic().checked()?;
            let mut preview = Preview::new();
            check_eq!(
                preview
                    .render_diagnostic(editor.preview(), &draft, 1, PreviewOptions::default())
                    .map(<[u8]>::len),
                Ok(320 * 240 * 4)
            );
            check!(
                preview
                    .rgb565()
                    .get(320 * 26 * 2..)
                    .checked()?
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .any(|pixel| *pixel == 0x001F_u16.to_be_bytes()),
                "raw blue band vanished"
            );
            let rgb = preview.rgb565().to_vec();
            let rgba = preview.rgba().to_vec();
            let error = preview.render_diagnostic(
                editor.preview(),
                &draft,
                1,
                PreviewOptions {
                    values: Some([f32::NAN; 8]),
                    ..Default::default()
                },
            );
            check!(error.is_err());
            check_eq!(preview.rgb565(), rgb);
            check_eq!(preview.rgba(), rgba);
            check_eq!(editor.preview(), &before);
            check_eq!(editor.discard_raw(), Ok(editor.revision()));
        }

        Ok(())
    }

    #[test]
    /// An off-grid 2x1 candidate is projected within the screen for inspection without changing accepted geometry.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn rejected_out_of_grid_size_is_inspectable_at_a_bounded_projected_position() -> Result<(), String> {
        let mut config = default_config();
        config.widgets.truncate(1);
        let mut editor = Editor::new(config).checked()?;
        let before = editor.preview().clone();
        let mut w = editor.editing_config().widgets.first().checked()?.clone();
        w.placement.column = 3;
        w.placement.span = Span::TwoByOne;
        w.gauge.kind = GaugeKind::Dial;
        check!(editor.apply(Edit::UpdateWidget(w)).is_err());
        let mut preview = Preview::new();
        let draft = editor.diagnostic().checked()?;
        check_eq!(
            preview
                .render_diagnostic(editor.preview(), &draft, 1, PreviewOptions::default())
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        // Rejected 2x1 at column4 projects to columns3/4, retaining its chosen style.
        check!(
            preview
                .rgb565()
                .get(80 * 640 + 320..81 * 640)
                .checked()?
                .iter()
                .any(|byte| *byte != 0)
        );
        check_eq!(editor.preview(), &before);

        Ok(())
    }

    #[test]
    /// Oversized/control-character labels and invalid numbers stay inspectable, block export and cannot paint outside
    /// their tile.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn raw_overflow_and_unrenderable_numbers_remain_visible_and_never_serialize() -> Result<(), String> {
        let mut editor = selected()?;
        let accepted = editor.export_binary().checked()?;
        for label in [
            "THIS LABEL IS TOO LONG".to_owned(),
            "x".repeat(1024),
            "\u{3bb}\n\tX".into(),
            String::new(),
        ] {
            check_eq!(
                editor.set_raw(
                    editor.field_token(),
                    RawField::Widget(1, WidgetField::Label),
                    label.clone(),
                ),
                Ok(editor.revision())
            );
            check_eq!(
                editor.set_raw(
                    editor.field_token(),
                    RawField::Widget(1, WidgetField::Decimals),
                    "NaN".into(),
                ),
                Ok(editor.revision())
            );
            let draft = editor.diagnostic().checked()?;
            check_eq!(draft.label(draft.config.widgets.first().checked()?), label);
            check_eq!(draft.raw.len(), 2);
            check!(
                draft
                    .descriptions(editor.preview())
                    .iter()
                    .any(|description| description.contains("NaN"))
            );
            check_eq!(draft.affected(editor.preview(), 1), [1]);
            let mut preview = Preview::new();
            check_eq!(
                preview
                    .render_diagnostic(
                        editor.preview(),
                        &draft,
                        1,
                        PreviewOptions {
                            warnings: true,
                            ..Default::default()
                        },
                    )
                    .map(<[u8]>::len),
                Ok(320 * 240 * 4)
            );
            check_eq!(preview.warning_page(), None);
            let invalid_pixels = preview.rgb565().to_vec();
            check!(editor.export_binary().is_err());
            check!(editor.export_json().is_err());
            check_eq!(editor.discard_raw(), Ok(editor.revision()));
            check_eq!(editor.export_binary().checked()?, accepted);
            check_eq!(
                preview
                    .render(editor.preview(), 1, PreviewOptions::default())
                    .map(<[u8]>::len),
                Ok(320 * 240 * 4)
            );
            check!(
                invalid_pixels.get(..26 * 320 * 2).checked()? != preview.rgb565().get(..26 * 320 * 2).checked()?,
                "invalid watermark missing"
            );
            // Invalid labels cannot damage any other cell or the header lane.
            for y in 26..240 {
                for x in 0..320 {
                    if x < 80 && y < 133 {
                        continue;
                    }
                    let at = (y * 320 + x) * 2;
                    check_eq!(
                        invalid_pixels.get(at..at + 2).checked()?,
                        preview.rgb565().get(at..at + 2).checked()?
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    /// Rejected overlap retains attempted size, marks all affected tiles, retires pending saves and clears on discard.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn rejected_overlap_shows_attempt_and_marks_both_cells_then_discard_restores_pixels() -> Result<(), String> {
        let mut editor = selected()?;
        let saved = editor.begin_save().checked()?;
        let accepted = editor.preview().clone();
        check!(
            editor
                .apply(Edit::ResizeWidget {
                    id: 1,
                    span: Span::TwoByTwo
                })
                .is_err()
        );
        check!(!editor.save_is_current(saved.token()));
        let draft = editor.diagnostic().checked()?;
        check_eq!(draft.config.widgets.first().checked()?.placement.span, Span::TwoByTwo);
        let affected = draft.affected(editor.preview(), 1);
        for id in [1, 2, 5, 6] {
            check!(affected.contains(&id));
        }
        let mut preview = Preview::new();
        check_eq!(
            preview
                .render_diagnostic(editor.preview(), &draft, 1, PreviewOptions::default())
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        let attempted = preview.rgb565().to_vec();
        check_eq!(editor.preview(), &accepted);
        check_eq!(editor.discard_raw(), Ok(editor.revision()));
        check_eq!(
            preview
                .render(editor.preview(), 1, PreviewOptions::default())
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check!(attempted != preview.rgb565());
        check!(editor.diagnostic().is_none());
        check!(editor.export_binary().is_ok());
        Ok(())
    }

    #[test]
    /// Offscreen positions and invalid raw values remain diagnosable; out-of-range render time preserves prior pixels.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn offscreen_geometry_and_invalid_settings_are_bounded_and_explicit() -> Result<(), String> {
        let mut editor = selected()?;
        check!(
            editor
                .apply(Edit::MoveWidget {
                    id: 1,
                    view: 1,
                    column: 255,
                    row: 255
                })
                .is_err()
        );
        let draft = editor.diagnostic().checked()?;
        check!(
            draft
                .descriptions(editor.preview())
                .iter()
                .any(|description| description.contains("outside screen"))
        );
        let mut preview = Preview::new();
        check_eq!(
            preview
                .render_diagnostic(editor.preview(), &draft, 1, PreviewOptions::default())
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check_eq!(editor.discard_raw(), Ok(editor.revision()));
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(1, WidgetField::Decimals),
                "255".into(),
            ),
            Ok(editor.revision())
        );
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::ViewName(1),
                "LONG REJECTED VIEW NAME".into(),
            ),
            Ok(editor.revision())
        );
        let decimals_draft = editor.diagnostic().checked()?;
        check_eq!(decimals_draft.config.widgets.first().checked()?.display.decimals, 255);
        check_eq!(decimals_draft.name(1), "LONG REJECTED VIEW NAME");
        check_eq!(
            preview
                .render_diagnostic(editor.preview(), &decimals_draft, 1, PreviewOptions::default())
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        let pixels = preview.rgb565().to_vec();
        check!(
            preview
                .render_diagnostic(
                    editor.preview(),
                    &decimals_draft,
                    1,
                    PreviewOptions {
                        sample_ms: u64::MAX,
                        ..Default::default()
                    }
                )
                .is_err()
        );
        check_eq!(preview.rgb565(), pixels);
        Ok(())
    }

    #[test]
    /// Only complete raw-field repair clears diagnostics and restores export, retiring earlier field authority.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn correcting_all_raw_fields_atomically_removes_diagnostics_and_retires_old_tokens() -> Result<(), String> {
        let mut editor = selected()?;
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(1, WidgetField::Decimals),
                "NaN".into(),
            ),
            Ok(editor.revision())
        );
        let stale = editor.field_token();
        check_eq!(
            editor.set_raw(stale, RawField::Widget(1, WidgetField::Label), "OVERFLOW LABEL".into()),
            Ok(editor.revision())
        );
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(1, WidgetField::Decimals),
                "2".into(),
            ),
            Ok(editor.revision())
        );
        check!(editor.diagnostic().is_some());
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(1, WidgetField::Label),
                "BOOST".into(),
            ),
            Ok(editor.revision())
        );
        check!(editor.diagnostic().is_none());
        check_eq!(editor.preview().config().widgets.first().checked()?.display.decimals, 2);
        check_eq!(
            editor.set_raw(stale, RawField::Widget(1, WidgetField::Decimals), "NaN".into()),
            Err(EditorError::StaleToken)
        );
        check!(editor.export_binary().is_ok());
        Ok(())
    }

    #[test]
    /// Invalid polling and fuel assumptions identify their dependent widgets and retain the attempted values.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn rejected_global_choices_mark_dependent_widgets_and_list_attempted_values() -> Result<(), String> {
        let mut editor = selected()?;
        let mut source = definition(DefinitionId::Disabled).source(Channel::Oil);
        check_eq!(
            editor.apply(Edit::SetSource {
                channel: Channel::Oil,
                source,
            }),
            Ok(editor.revision())
        );
        source.poll = Poll::EveryMs(500);
        check!(
            editor
                .apply(Edit::SetSource {
                    channel: Channel::Oil,
                    source
                })
                .is_err()
        );
        let draft = editor.diagnostic().checked()?;
        check!(draft.affected(editor.preview(), 1).contains(&5));
        check!(
            draft
                .descriptions(editor.preview())
                .iter()
                .any(|description| description.contains("EveryMs(500)"))
        );
        check_eq!(editor.discard_raw(), Ok(editor.revision()));
        check!(
            editor
                .apply(Edit::SetFuel(Fuel::Stoichiometric { ratio: f32::NAN }))
                .is_err()
        );
        let affected_draft = editor.diagnostic().checked()?;
        check!(affected_draft.affected(editor.preview(), 1).contains(&2));
        check!(
            affected_draft
                .descriptions(editor.preview())
                .iter()
                .any(|description| description.contains("NaN"))
        );
        Ok(())
    }

    #[test]
    /// Rejected label clipping and oversized placement match independently constructed text and border pixel
    /// expectations.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn rejected_label_and_placement_pixels_match_independent_geometry() -> Result<(), String> {
        use dashboard_core::colors::{BLACK, GRAY, WHITE};
        use dashboard_core::display::{FrameBuffer, St7789Renderer};
        use embedded_graphics::mono_font::MonoTextStyle;
        use embedded_graphics::mono_font::ascii::FONT_6X10;
        use embedded_graphics::prelude::*;
        use embedded_graphics::primitives::Rectangle;
        use embedded_graphics::text::Text;

        let mut editor = selected()?;
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(1, WidgetField::Label),
                "TOO LONG LABEL ATTEMPT".into(),
            ),
            Ok(editor.revision())
        );
        let mut preview = Preview::new();
        check_eq!(
            preview
                .render_diagnostic(
                    editor.preview(),
                    &editor.diagnostic().checked()?,
                    1,
                    PreviewOptions::default(),
                )
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        let mut oracle = Box::new(FrameBuffer::new());
        let mut target = St7789Renderer::new(&mut oracle);
        let lane = Rectangle::new(Point::new(2, 28), Size::new(76, 12));
        let mut clipped = target.clipped(&lane);
        clipped.clear(BLACK).checked()?;
        check_eq!(
            Text::with_text_style(
                "TOO LONG LABEL ATTEMPT",
                Point::new(40, 37),
                MonoTextStyle::new(&FONT_6X10, WHITE),
                CENTERED,
            )
            .draw(&mut clipped)
            .map(|cursor| cursor.y),
            Ok(37_i32)
        );
        for y in 28..40 {
            for x in 2..78 {
                let at = (y * 320 + x) * 2;
                check_eq!(
                    preview.rgb565().get(at..at + 2).checked()?,
                    oracle.get(at..at + 2).checked()?
                );
            }
        }

        let mut config = default_config();
        config.widgets.truncate(2);
        let mut updated_editor = Editor::new(config).checked()?;
        check!(
            updated_editor
                .apply(Edit::ResizeWidget {
                    id: 1,
                    span: Span::TwoByTwo
                })
                .is_err()
        );
        check_eq!(
            preview
                .render_diagnostic(
                    updated_editor.preview(),
                    &updated_editor.diagnostic().checked()?,
                    1,
                    PreviewOptions::default(),
                )
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        // The attempted widget's border extends into an otherwise empty bottom row.
        let at = (239 * 320 + 5) * 2;
        check_eq!(
            preview.rgb565().get(at..at + 2).checked()?,
            &GRAY.into_storage().to_be_bytes()
        );
        check_eq!(updated_editor.discard_raw(), Ok(updated_editor.revision()));
        check_eq!(
            preview
                .render(updated_editor.preview(), 1, PreviewOptions::default())
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check_eq!(
            preview.rgb565().get(at..at + 2).checked()?,
            &BLACK.into_storage().to_be_bytes()
        );
        Ok(())
    }

    #[test]
    /// Rejected low-contrast widget and warning colours remain visible beneath the invalid watermark until discarded.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn invisible_widget_and_warning_colours_remain_inspectable_under_invalid_banner() -> Result<(), String> {
        let mut editor = selected()?;
        let mut preview = Preview::new();
        // White background with white text: accepted document stays black.
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(1, WidgetField::Color(ColorRole::Background)),
                "#FFFFFF".into(),
            ),
            Ok(editor.revision())
        );
        check_eq!(
            preview
                .render_diagnostic(
                    editor.preview(),
                    &editor.diagnostic().checked()?,
                    1,
                    PreviewOptions::default(),
                )
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        let at = (130 * 320 + 3) * 2;
        check_eq!(preview.rgb565().get(at..at + 2).checked()?, &[255, 255]);
        check!(editor.export_json().is_err());
        check_eq!(editor.discard_raw(), Ok(editor.revision()));
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::WarningColor { foreground: true },
                "#FF0000".into(),
            ),
            Ok(editor.revision())
        );
        check_eq!(
            preview
                .render_diagnostic(
                    editor.preview(),
                    &editor.diagnostic().checked()?,
                    1,
                    PreviewOptions::default(),
                )
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        // The deliberately unreadable red/red warning sample remains visible.
        let tile_offset = (60 * 320 + 60) * 2;
        check_eq!(preview.rgb565().get(tile_offset..tile_offset + 2).checked()?, &[248, 0]);
        let watermark_offset = (5 * 320 + 5) * 2;
        check_eq!(
            preview.rgb565().get(watermark_offset..watermark_offset + 2).checked()?,
            &[248, 0],
            "invalid watermark background"
        );
        check_eq!(editor.discard_raw(), Ok(editor.revision()));
        check_eq!(
            preview
                .render(editor.preview(), 1, PreviewOptions::default())
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check!(editor.export_json().is_ok());
        Ok(())
    }

    #[test]
    /// An invalid widget warning palette retains that widget colour in diagnostics and blocks save.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn invalid_widget_warning_pair_uses_its_own_diagnostic_colours() -> Result<(), String> {
        let mut editor = selected()?;
        let mut preview = Preview::new();
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(1, WidgetField::Color(ColorRole::WarningBackground)),
                "#FFFFFF".into(),
            ),
            Ok(editor.revision())
        );
        let draft = editor.diagnostic().checked()?;
        check_eq!(draft.affected(editor.preview(), 1), vec![1]);
        check_eq!(
            preview
                .render_diagnostic(editor.preview(), &draft, 1, PreviewOptions::default())
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        let at = (60 * 320 + 60) * 2;
        check_eq!(preview.rgb565().get(at..at + 2).checked()?, &[255, 255]);
        check!(editor.begin_save().is_err());
        Ok(())
    }
    #[test]
    /// Error links retain positional raw-repair authority without changing selection or accepted state; successful
    /// repair retires the link.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn indexed_error_links_keep_actual_raw_authority_without_selection_or_acceptance() -> Result<(), String> {
        use dashboard_configurator::field_registry::{Registry, TargetOwner};
        let mut editor = Editor::new(default_config()).checked()?;
        let selection = editor.selection();
        let index = 1;
        let id = editor.preview().config().widgets.get(index).checked()?.id;
        let owner = editor
            .object_inspection_target(InspectionOwner::Widget { index })
            .checked()?;
        check_eq!(
            editor.set_located_raw(owner, RawField::Widget(id, WidgetField::Label), "bad\n".into()),
            Ok(editor.revision())
        );
        let before = (
            editor.stamp(),
            editor.history_len(),
            editor.raw_fields().to_vec(),
            editor.preview().config().clone(),
        );
        let links = Registry::error_targets(&editor);
        let mut found = None;
        for link in &links {
            if link
                .field
                .is_some_and(|field| field.owner() == TargetOwner::Widget(index))
                && editor.inspect(link.inspection.checked()?).checked()?.raw_index == Some(0)
            {
                found = Some(link);
                break;
            }
        }
        let raw = found.checked().map_err(|error| {
            format!("semantic-invalid retained raw input must keep authentic repair authority: {error}")
        })?;
        check_eq!(
            editor.inspect(raw.inspection.checked()?).checked()?.widget_index,
            Some(index)
        );
        check_eq!(editor.selection(), selection);
        check_eq!(
            (
                editor.stamp(),
                editor.history_len(),
                editor.raw_fields().to_vec(),
                editor.preview().config().clone()
            ),
            before
        );
        check_eq!(
            editor.set_inspected_raw(raw.inspection.checked()?, "Oil".into()),
            Ok(editor.revision())
        );
        check!(editor.inspect(raw.inspection.checked()?).is_err());
        check_eq!(editor.selection(), selection);

        Ok(())
    }
}
