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
//! Grouped ignition editing, repair and synthetic acquisition regressions.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Grouped ignition editing, repair and synthetic acquisition regressions.
    use core::cmp::Ordering;

    use dashboard_config_tools::project::ExportMode;
    use dashboard_configurator::config::*;
    use dashboard_configurator::editor::*;
    use dashboard_configurator::field_registry::{FieldKey, Registry, TargetOwner};
    use dashboard_configurator::preview::{Preview, PreviewError, PreviewOptions, SampleSet};
    use dashboard_configurator::simulator::{ControlSimulator, Scenario};
    use dashboard_core::demo::values as demo_values;
    use dashboard_core::ignition::Cylinder;
    use dashboard_core::samples::{DataMode, Quality};
    use embedded_graphics::mock_display::MockDisplay;
    use embedded_graphics::pixelcolor::BinaryColor;

    use super::fixture_checks::{Checked as _, check, check_eq};

    /// Returns an editor with an empty first view, keeping normal source and control defaults.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn empty_editor() -> Result<Editor, String> {
        let mut editor = Editor::try_default().checked()?;
        let ids: Vec<_> = editor.preview().config().widgets.iter().map(|w| w.id).collect();
        for id in ids {
            check_eq!(editor.apply(Edit::DeleteWidget(id)), Ok(editor.revision()));
        }
        Ok(editor)
    }

    /// Adds a default group to `editor`'s first view and returns its fresh widget ID.
    /// Panics if the fixture cannot admit the same reducer edit used by the library button.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn add_group(editor: &mut Editor) -> Result<u16, String> {
        check_eq!(
            editor.apply(Edit::AddWidget {
                view: 1,
                channel: WidgetChannel::IgnitionRetard,
                placement: Placement {
                    column: 0,
                    row: 0,
                    span: Span::OneByOne,
                },
            }),
            Ok(editor.revision())
        );
        editor.selection().widget.checked()
    }

    #[test]
    /// Group defaults, all modes and precision survive real edit history and persisted import.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn grouped_modes_roundtrip_and_undo_preserve_all_cylinders() -> Result<(), String> {
        let mut editor = empty_editor()?;
        let id = add_group(&mut editor)?;
        let widget = editor.preview().config().widgets.first().checked()?;
        check_eq!(widget.channel, WidgetChannel::IgnitionRetard);
        check!(widget.warning.enabled);
        check_eq!(widget.warning.message, "Ignition retarded");
        check_eq!((widget.warning.trigger).partial_cmp(&(0.0)), Some(Ordering::Equal));
        check_eq!((widget.warning.clear).partial_cmp(&(0.0)), Some(Ordering::Equal));
        check!(!widget.display.graph);
        check_eq!(widget.advanced.readout, Readout::IgnitionStatusAndNumber);
        for mode in [
            Readout::IgnitionStatus,
            Readout::IgnitionStatusAndNumber,
            Readout::IgnitionNumeric,
        ] {
            let before = editor.preview().config().widgets.first().checked()?.clone();
            let mut updated_widget = before.clone();
            updated_widget.advanced.readout = mode;
            updated_widget.display.decimals = 3;
            check_eq!(
                editor.apply(Edit::UpdateWidget(updated_widget.clone())),
                Ok(editor.revision())
            );
            check_eq!(editor.undo(), Ok(editor.revision()));
            check_eq!(*editor.preview().config().widgets.first().checked()?, before);
            check_eq!(editor.redo(), Ok(editor.revision()));
            check_eq!(*editor.preview().config().widgets.first().checked()?, updated_widget);
            let bytes = editor.export_json().checked()?;
            let import = editor.begin_import().checked()?;
            check_eq!(
                editor.complete_import(import, ImportFormat::Json, bytes.as_bytes()),
                Ok(editor.revision())
            );
            check_eq!(*editor.preview().config().widgets.first().checked()?, updated_widget);
        }
        check_eq!(editor.preview().config().widgets.first().checked()?.id, id);
        check_eq!(editor.preview().config().sources.len(), 8);
        Ok(())
    }

    #[test]
    /// Rejected scalar graph/smoothing options remain editable and block exports until repaired.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn grouped_scalar_options_remain_repairable_without_losing_mode() -> Result<(), String> {
        let mut editor = empty_editor()?;
        check_eq!(Some(add_group(&mut editor)?), editor.selection().widget);
        let mut widget = editor.preview().config().widgets.first().checked()?.clone();
        widget.advanced.readout = Readout::IgnitionStatusAndNumber;
        check_eq!(editor.apply(Edit::UpdateWidget(widget.clone())), Ok(editor.revision()));
        widget.display.graph = true;
        widget.advanced.smoothing_ms = 250;
        check!(editor.apply(Edit::UpdateWidget(widget)).is_err());
        check!(editor.export_binary().is_err());
        check!(editor.editing_config().widgets.first().checked()?.display.graph);
        check_eq!(
            editor.editing_config().widgets.first().checked()?.advanced.smoothing_ms,
            250
        );
        check_eq!(Registry::validation_key(Field::Graph), Some(FieldKey::Graph));
        check_eq!(Registry::validation_key(Field::Smoothing), Some(FieldKey::Smoothing));
        let mut repair = editor.editing_config().widgets.first().checked()?.clone();
        repair.display.graph = false;
        repair.advanced.smoothing_ms = 0;
        check_eq!(editor.apply(Edit::UpdateWidget(repair)), Ok(editor.revision()));
        check!(editor.export_binary().is_ok());
        check_eq!(
            editor.preview().config().widgets.first().checked()?.advanced.readout,
            Readout::IgnitionStatusAndNumber
        );
        Ok(())
    }

    #[test]
    /// Shared warning threshold/message and global versus cylinder lines survive edits, undo and JSON import.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn ignition_warning_settings_and_presentation_roundtrip_without_scalar_leakage() -> Result<(), String> {
        let mut editor = empty_editor()?;
        check_eq!(Some(add_group(&mut editor)?), editor.selection().widget);
        let before = editor.preview().config().widgets.first().checked()?.clone();
        let mut widget = before.clone();
        widget.advanced.ignition_warning = IgnitionWarningPresentation::CylinderLines;
        widget.warning.trigger = -2.0;
        widget.warning.clear = -1.0;
        widget.warning.message = "Check ignition".try_into().checked()?;
        check_eq!(editor.apply(Edit::UpdateWidget(widget.clone())), Ok(editor.revision()));
        check_eq!(
            Registry::validation_key(Field::IgnitionWarningPresentation),
            Some(FieldKey::IgnitionWarningPresentation)
        );
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(*editor.preview().config().widgets.first().checked()?, before);
        check_eq!(editor.redo(), Ok(editor.revision()));
        let text = editor.export_json().checked()?;
        let import = editor.begin_import().checked()?;
        check_eq!(
            editor.complete_import(import, ImportFormat::Json, text.as_bytes()),
            Ok(editor.revision())
        );
        check_eq!(*editor.preview().config().widgets.first().checked()?, widget);
        let bytes = editor.export_project(ExportMode::Complete).checked()?;
        let project_import = editor.begin_import().checked()?;
        check_eq!(
            editor.complete_project_import(project_import, &bytes),
            Ok(editor.revision())
        );
        check_eq!(*editor.preview().config().widgets.first().checked()?, widget);
        check_eq!(editor.preview().config().sources.len(), 8);
        Ok(())
    }

    #[test]
    /// Pointer insertion uses grouped defaults and one undo removes the exact newly allocated widget.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn group_library_pointer_placement_is_undoable_and_uses_shared_defaults() -> Result<(), String> {
        let mut editor = empty_editor()?;
        let pointer = editor
            .begin_pointer(17, PointerTarget::Library(WidgetChannel::IgnitionRetard))
            .checked()?;
        check_eq!(
            editor.commit_pointer(
                pointer,
                17,
                Placement {
                    column: 1,
                    row: 1,
                    span: Span::OneByOne,
                },
            ),
            Ok(editor.revision())
        );
        let widget = editor.preview().config().widgets.first().checked()?;
        check_eq!(widget.channel, WidgetChannel::IgnitionRetard);
        check_eq!(widget.placement.column, 1);
        check_eq!(widget.warning.message, "Ignition retarded");
        check_eq!(editor.undo(), Ok(editor.revision()));
        check!(editor.preview().config().widgets.is_empty());
        check_eq!(editor.redo(), Ok(editor.revision()));
        check_eq!(
            editor.preview().config().widgets.first().checked()?.channel,
            WidgetChannel::IgnitionRetard
        );
        Ok(())
    }

    #[test]
    /// Group layout uses normal resize, duplication and deletion history for every mounting.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn grouped_layout_history_preserves_widget_identity() -> Result<(), String> {
        for orientation in [
            Orientation::Landscape,
            Orientation::LandscapeInverted,
            Orientation::Portrait,
            Orientation::PortraitInverted,
        ] {
            let mut editor = empty_editor()?;
            check_eq!(editor.apply(Edit::SetOrientation(orientation)), Ok(editor.revision()));
            let id = add_group(&mut editor)?;
            for span in [Span::TwoByOne, Span::TwoByTwo, Span::OneByOne] {
                check_eq!(editor.apply(Edit::ResizeWidget { id, span }), Ok(editor.revision()));
                check_eq!(
                    editor.preview().config().widgets.first().checked()?.placement.span,
                    span
                );
            }
            check_eq!(
                editor.apply(Edit::DuplicateWidget {
                    id,
                    view: 1,
                    placement: Placement {
                        column: 1,
                        row: 0,
                        span: Span::OneByOne,
                    },
                }),
                Ok(editor.revision())
            );
            let duplicate = editor.selection().widget.checked()?;
            check!(duplicate != id);
            check_eq!(editor.apply(Edit::DeleteWidget(duplicate)), Ok(editor.revision()));
            check_eq!(editor.undo(), Ok(editor.revision()));
            check_eq!(editor.preview().config().widgets.len(), 2);
            check!(
                editor
                    .preview()
                    .config()
                    .widgets
                    .iter()
                    .all(|w| w.channel == WidgetChannel::IgnitionRetard)
            );
        }
        Ok(())
    }

    #[test]
    /// Live samples populate every cylinder, and timer-only advancement lets them expire independently of scalar UI.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn live_demo_populates_group_and_silence_expires_it() -> Result<(), String> {
        let mut editor = empty_editor()?;
        check_eq!(Some(add_group(&mut editor)?), editor.selection().widget);
        let mut simulator = ControlSimulator::new(editor.preview().clone());
        let now = simulator.now_ms();
        simulator.advance_to(now, Some(demo_values(now)));
        let snapshot = simulator.snapshot();
        let values = Cylinder::ALL
            .into_iter()
            .map(|cylinder| snapshot.ignition().value_at(cylinder, DataMode::Demo, now).checked())
            .collect::<Result<Vec<_>, _>>()?;
        check!(values.iter().any(|value| *value < 0.0));
        check!(
            values
                .iter()
                .zip(values.iter().skip(1))
                .any(|(left, right)| left.partial_cmp(right) != Some(Ordering::Equal))
        );
        simulator.advance_to(now + 501, None);
        for cylinder in Cylinder::ALL {
            check_eq!(
                simulator.snapshot().ignition().quality_at(cylinder, now + 501),
                Quality::Stale
            );
            check_eq!(
                simulator
                    .snapshot()
                    .ignition()
                    .value_at(cylinder, DataMode::Demo, now + 501),
                None
            );
        }
        Ok(())
    }

    #[test]
    /// Appearance reconstruction admits the final cylinder sample after the replay window, avoiding stale placeholders.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn appearance_final_sample_keeps_every_cylinder_fresh() -> Result<(), String> {
        let mut editor = empty_editor()?;
        check_eq!(Some(add_group(&mut editor)?), editor.selection().widget);
        let mut preview = Preview::new();
        check_eq!(
            preview
                .render_appearance(editor.preview(), 1, PreviewOptions::default())
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        let snapshot = preview.snapshot().checked()?;
        for cylinder in Cylinder::ALL {
            check_eq!(
                snapshot
                    .ignition()
                    .quality_at(cylinder, preview.rendered_at_ms().checked()?),
                Quality::Valid
            );
            check!(
                snapshot
                    .ignition()
                    .value_at(cylinder, DataMode::Demo, preview.rendered_at_ms().checked()?)
                    .is_some()
            );
        }
        Ok(())
    }

    /// The browser's portrait extreme case paints complete numbers and must not inherit scalar lane warnings.
    #[test]
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn portrait_ignition_extremes_fit_actual_pixels_and_have_no_scalar_advisory() -> Result<(), String> {
        use embedded_graphics::mono_font::MonoTextStyle;
        use embedded_graphics::mono_font::iso_8859_1::FONT_6X10;
        use embedded_graphics::prelude::*;
        use embedded_graphics::text::{Baseline, Text};
        let mut raw = default_config();
        raw.orientation = Orientation::Portrait;
        raw.widgets.clear();
        let mut widget = default_ignition_widget(
            9,
            1,
            Placement {
                column: 0,
                row: 0,
                span: Span::OneByOne,
            },
        );
        widget.display.decimals = 3;
        widget.warning.enabled = false;
        raw.widgets.push(widget).checked()?;
        let config = validate(raw).checked()?;
        let mut preview = Preview::new();
        check_eq!(
            preview
                .render_appearance(
                    &config,
                    1,
                    PreviewOptions {
                        ignition_values: SampleSet::WidthStress.ignition_values(),
                        ..PreviewOptions::default()
                    },
                )
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        // Check actual glyph pixels independently of the fit-advisory implementation.
        for number in ["-327.680\u{b0}", "327.670\u{b0}"] {
            let mut glyphs = MockDisplay::new();
            check_eq!(
                Text::with_baseline(
                    number,
                    Point::zero(),
                    MonoTextStyle::new(&FONT_6X10, BinaryColor::On),
                    Baseline::Top,
                )
                .draw(&mut glyphs)
                .map(|cursor| cursor.y),
                Ok(0_i32)
            );
            let points: Vec<_> = glyphs
                .affected_area()
                .points()
                .filter(|point| glyphs.get_pixel(*point) == Some(BinaryColor::On))
                .collect();
            check!(!points.is_empty());
            let pixels = preview.rgba();
            let mut matched = false;
            'search: for row in 26_usize..90 {
                for column in 0_usize..120 {
                    let mut complete = true;
                    for point in &points {
                        let top = row.checked_add(usize::try_from(point.y).checked()?).checked()?;
                        let left = column.checked_add(usize::try_from(point.x).checked()?).checked()?;
                        let offset = top
                            .checked_mul(240)
                            .checked()?
                            .checked_add(left)
                            .checked()?
                            .checked_mul(4)
                            .checked()?;
                        if pixels.get(offset..offset.checked_add(3).checked()?).checked()? != [255, 255, 255] {
                            complete = false;
                            break;
                        }
                    }
                    if complete {
                        matched = true;
                        break 'search;
                    }
                }
            }
            check!(matched, "complete number {number} must appear in actual raster");
        }
        check!(
            preview.fit_issues().is_empty(),
            "group must not use scalar lanes: {:?}",
            preview.fit_issues()
        );

        Ok(())
    }

    /// Every admitted group geometry/mode/precision keeps its own rendering policy, including reserved warning badges.
    #[test]
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn ignition_fit_advisory_matrix_preserves_scalar_slot_indices() -> Result<(), String> {
        let mut preview = Preview::new();
        for orientation in Orientation::ALL {
            for span in [Span::OneByOne, Span::TwoByOne, Span::TwoByTwo] {
                for readout in [
                    Readout::IgnitionNumeric,
                    Readout::IgnitionStatus,
                    Readout::IgnitionStatusAndNumber,
                ] {
                    for decimals in 0..=3 {
                        for warnings in [false, true] {
                            let mut raw = default_config();
                            raw.orientation = orientation;
                            raw.widgets.clear();
                            let mut widget = default_ignition_widget(
                                9,
                                1,
                                Placement {
                                    column: 0,
                                    row: 0,
                                    span,
                                },
                            );
                            widget.advanced.readout = readout;
                            widget.display.decimals = decimals;
                            widget.warning.enabled = warnings;
                            raw.widgets.push(widget).checked()?;
                            let config = validate(raw).checked()?;
                            check_eq!(
                                preview
                                    .render_appearance(
                                        &config,
                                        1,
                                        PreviewOptions {
                                            warnings,
                                            ignition_values: SampleSet::WidthStress.ignition_values(),
                                            ..PreviewOptions::default()
                                        },
                                    )
                                    .map(<[u8]>::len),
                                Ok(320 * 240 * 4)
                            );
                            check!(
                                preview.fit_issues().is_empty(),
                                "{orientation:?}/{span:?}/{readout:?}/{decimals}/{warnings}"
                            );
                            let snapshot = preview.snapshot().checked()?;
                            check_eq!(
                                snapshot.ignition().value_at(
                                    Cylinder::One,
                                    DataMode::Demo,
                                    preview.rendered_at_ms().checked()?
                                ),
                                Some(-327.68)
                            );
                        }
                    }
                }
            }
        }
        check_scalar_indices(&mut preview)?;

        Ok(())
    }

    #[test]
    /// Mode search/navigation owns the group widget and rejects callbacks after a subsequent edit.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn group_mode_registry_targets_and_stale_edits_keep_revision_authority() -> Result<(), String> {
        let mut editor = empty_editor()?;
        check_eq!(Some(add_group(&mut editor)?), editor.selection().widget);
        let target = Registry::target(&editor, FieldKey::Readout, TargetOwner::Widget(0)).checked()?;
        check!(Registry::resolve(&editor, target).checked()?.capability.is_active());
        for key in [FieldKey::Graph, FieldKey::Smoothing, FieldKey::GaugeStyle] {
            let widget_target = Registry::target(&editor, key, TargetOwner::Widget(0)).checked()?;
            check!(
                !Registry::resolve(&editor, widget_target)
                    .checked()?
                    .capability
                    .is_active()
            );
        }
        let token = editor.field_token();
        let mut widget = editor.preview().config().widgets.first().checked()?.clone();
        widget.advanced.readout = Readout::IgnitionStatus;
        check_eq!(editor.apply(Edit::UpdateWidget(widget.clone())), Ok(editor.revision()));
        widget.advanced.readout = Readout::IgnitionStatusAndNumber;
        check_eq!(
            editor.apply_if_current(token, Edit::UpdateWidget(widget)),
            Err(EditorError::StaleToken)
        );
        check!(Registry::resolve(&editor, target).is_err());
        check_eq!(
            editor.preview().config().widgets.first().checked()?.advanced.readout,
            Readout::IgnitionStatus
        );
        Ok(())
    }

    #[test]
    /// Typed scenario paths seed independent cylinders too; faulting cylinder two never erases its siblings.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn nonnormal_demo_scenarios_preserve_independent_cylinder_quality() -> Result<(), String> {
        let mut editor = empty_editor()?;
        check_eq!(Some(add_group(&mut editor)?), editor.selection().widget);
        let mut simulator = ControlSimulator::new(editor.preview().clone());
        simulator.set_scenario(Scenario::MinMax).checked()?;
        let now = simulator.now_ms();
        simulator.scenario_step(now).checked()?;
        for cylinder in Cylinder::ALL {
            check_eq!(
                simulator.snapshot().ignition().value_at(cylinder, DataMode::Demo, now),
                Some(-327.68)
            );
        }
        simulator.set_scenario(Scenario::SourceFault).checked()?;
        let step_time = simulator.now_ms();
        simulator.scenario_step(step_time).checked()?;
        simulator.scenario_step(step_time + 1).checked()?;
        check_eq!(
            simulator.snapshot().ignition().quality_at(Cylinder::Two, step_time + 1),
            Quality::TransportError
        );
        for cylinder in [Cylinder::One, Cylinder::Three, Cylinder::Four] {
            check_eq!(
                simulator.snapshot().ignition().quality_at(cylinder, step_time + 1),
                Quality::Valid
            );
        }
        simulator.set_scenario(Scenario::Missing).checked()?;
        let next_time = simulator.now_ms();
        simulator.scenario_step(next_time).checked()?;
        for cylinder in Cylinder::ALL {
            check_eq!(
                simulator
                    .snapshot()
                    .ignition()
                    .value_at(cylinder, DataMode::Demo, next_time),
                None
            );
        }
        Ok(())
    }

    #[test]
    /// An invalid group still produces a bounded diagnostic scene while accepted bytes remain unchanged.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn invalid_group_projection_retains_raw_settings_and_inspectable_pixels() -> Result<(), String> {
        let mut editor = empty_editor()?;
        check_eq!(Some(add_group(&mut editor)?), editor.selection().widget);
        let accepted = editor.export_binary().checked()?;
        let mut widget = editor.preview().config().widgets.first().checked()?.clone();
        widget.display.graph = true;
        widget.advanced.readout = Readout::Psi;
        check!(editor.apply(Edit::UpdateWidget(widget)).is_err());
        let draft = editor.diagnostic().checked()?;
        let mut preview = Preview::new();
        check_eq!(
            preview
                .render_diagnostic(editor.preview(), &draft, 1, PreviewOptions::default())
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check!(editor.editing_config().widgets.first().checked()?.display.graph);
        check_eq!(
            editor.editing_config().widgets.first().checked()?.advanced.readout,
            Readout::Psi
        );
        check_eq!(editor.discard_raw(), Ok(editor.revision()));
        check_eq!(editor.export_binary().checked()?, accepted);
        Ok(())
    }

    #[test]
    /// Appearance stress choices cover group endpoints/zero, while invalid overrides preserve the previous pixels.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn group_appearance_overrides_are_bounded_and_atomic() -> Result<(), String> {
        let mut editor = empty_editor()?;
        check_eq!(Some(add_group(&mut editor)?), editor.selection().widget);
        let mut preview = Preview::new();
        for (set, expected) in [
            (SampleSet::Minimum, -327.68),
            (SampleSet::Maximum, 327.67),
            (SampleSet::Zero, 0.0),
        ] {
            check_eq!(
                preview
                    .render_appearance(
                        editor.preview(),
                        1,
                        PreviewOptions {
                            ignition_values: set.ignition_values(),
                            ..Default::default()
                        },
                    )
                    .map(<[u8]>::len),
                Ok(320 * 240 * 4)
            );
            let snapshot = preview.snapshot().checked()?;
            for cylinder in Cylinder::ALL {
                check_eq!(
                    snapshot
                        .ignition()
                        .value_at(cylinder, DataMode::Demo, preview.rendered_at_ms().checked()?),
                    Some(expected)
                );
            }
        }
        let before = preview.rgba().to_vec();
        let snapshot = *preview.snapshot().checked()?;
        for value in [f32::NAN, f32::INFINITY, -327.69, 327.68] {
            check_eq!(
                preview
                    .render_appearance(
                        editor.preview(),
                        1,
                        PreviewOptions {
                            ignition_values: Some([0.0, value, 0.0, 0.0]),
                            ..Default::default()
                        }
                    )
                    .err(),
                Some(PreviewError::InvalidIgnitionSample(Cylinder::Two))
            );
            check_eq!(preview.rgba(), before);
            check_eq!(preview.snapshot(), Some(&snapshot));
        }
        Ok(())
    }

    /// Use `preview` to compare scalar fit issues before and after inserting a grouped widget.
    ///
    /// # Errors
    /// Returns invalid fixture data, a render error or a change to the scalar indices.
    fn check_scalar_indices(preview: &mut Preview) -> Result<(), String> {
        let mut raw = default_config();
        raw.orientation = Orientation::Portrait;
        raw.widgets.clear();
        raw.widgets
            .push(default_widget(
                Channel::Lambda,
                8,
                1,
                Placement {
                    column: 1,
                    row: 0,
                    span: Span::OneByOne,
                },
            ))
            .checked()?;
        raw.widgets.first_mut().checked()?.warning.enabled = true;
        raw.widgets.first_mut().checked()?.display.average = true;
        raw.widgets.first_mut().checked()?.display.extrema = true;
        let options = PreviewOptions {
            values: SampleSet::WidthStress.values(),
            ..PreviewOptions::default()
        };
        check_eq!(
            preview
                .render_appearance(&validate(raw.clone()).checked()?, 1, options)
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        let scalar_issues = preview.fit_issues().to_vec();
        check_eq!(scalar_issues, [8], "fixture must exercise a real scalar fit advisory");
        raw.widgets
            .insert(
                0,
                default_ignition_widget(
                    9,
                    1,
                    Placement {
                        column: 0,
                        row: 0,
                        span: Span::OneByOne,
                    },
                ),
            )
            .checked()?;
        check_eq!(
            preview
                .render_appearance(&validate(raw).checked()?, 1, options)
                .map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check_eq!(preview.fit_issues(), scalar_issues);
        Ok(())
    }
}
