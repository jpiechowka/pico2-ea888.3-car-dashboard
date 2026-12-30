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
//! Command availability, deferred focus and exact field-owner navigation contracts.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Command availability, deferred focus and exact field-owner navigation contracts.
    use dashboard_configurator::config::*;
    use dashboard_configurator::diagnostic::collect_candidate;
    use dashboard_configurator::editor::*;
    use dashboard_configurator::preview::Preview;
    use dashboard_configurator::simulator::ControlSimulator;
    use dashboard_configurator::workspace::*;
    use dashboard_core::display::pipeline::{BufferId, FrameToken};

    use super::fixture_checks::{Checked as _, check, check_eq};

    #[test]
    /// Pending JSON and replaced editor ownership reject captured commands without changing draft/history; valid
    /// post-discard command resumes.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn commands_recheck_owner_readiness_and_leave_rejected_state_unchanged() -> Result<(), String> {
        let mut editor = Editor::new(default_config()).checked()?;
        let mut workspace = WorkspaceState::default();
        let command = Command::Undo;
        check_eq!(editor.apply(Edit::SetReducedMotion(true)), Ok(editor.revision()));
        let stamp = editor.stamp();
        check_eq!(command.availability(&editor, stamp), None);
        let handle = editor.open_json().checked()?;
        let text = editor.json_draft().checked()?.text().to_owned();
        let parse_token = editor.set_json_text(handle, text.clone()).checked()?;
        check!(
            editor
                .json_draft()
                .is_some_and(|current| current.is_current_parse(parse_token))
        );
        let before = (editor.stamp(), editor.history_len(), editor.preview().config().clone());
        check_eq!(
            command.availability(&editor, stamp),
            Some("Apply or Discard pending JSON first")
        );
        check!(dispatch(&mut editor, &mut workspace, command, stamp).is_err());
        check_eq!(
            (editor.stamp(), editor.history_len(), editor.preview().config().clone()),
            before
        );
        check_eq!(editor.json_draft().checked()?.text(), text);
        editor.discard_json().checked()?;
        check!(dispatch(&mut editor, &mut workspace, command, stamp).is_ok());
        let original = Editor::new(default_config()).checked()?;
        let original_stamp = original.stamp();
        let mut replacement = Editor::new(default_config()).checked()?;
        check_eq!(original.revision().get(), replacement.revision().get());
        check!(
            dispatch(
                &mut replacement,
                &mut workspace,
                Command::Navigate(Workspace::Device),
                original_stamp
            )
            .is_err()
        );

        Ok(())
    }

    #[test]
    /// A captured duplicate cannot retarget after its widget is deleted, preserving current content/history.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn captured_duplicate_cannot_follow_deleted_widget_or_changed_selection() -> Result<(), String> {
        let mut editor = Editor::new(default_config()).checked()?;
        let mut workspace = WorkspaceState::default();
        let id = editor.preview().config().widgets.first().checked()?.id;
        let view = editor.preview().config().widgets.first().checked()?.view;
        check_eq!(
            editor.select(Selection { view, widget: Some(id) }),
            Ok(editor.revision())
        );
        let command = Command::selected_widget(&editor);
        let stamp = editor.stamp();
        check_eq!(editor.apply(Edit::DeleteWidget(id)), Ok(editor.revision()));
        let before = (editor.history_len(), editor.preview().config().clone());
        check!(dispatch(&mut editor, &mut workspace, command, stamp).is_err());
        check_eq!((editor.history_len(), editor.preview().config().clone()), before);

        Ok(())
    }

    #[test]
    /// Commands use actual duplicate/undo reducers and deny exports/history during import or pointer ownership with
    /// specific reasons.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn duplicate_and_export_use_real_reducers_and_capacity_reasons() -> Result<(), String> {
        let mut config = default_config();
        let widget = config.widgets.first().checked()?.clone();
        config.widgets.clear();
        config.widgets.push(widget).checked()?;
        let mut editor = Editor::new(config).checked()?;
        let view = editor.preview().config().widgets.first().checked()?.view;
        let id = editor.preview().config().widgets.first().checked()?.id;
        check_eq!(
            editor.select(Selection { view, widget: Some(id) }),
            Ok(editor.revision())
        );
        let mut workspace = WorkspaceState::default();
        let stamp = editor.stamp();
        let command = Command::selected_widget(&editor);
        let history = editor.history_len().0;
        check_eq!(
            dispatch(&mut editor, &mut workspace, command, stamp),
            Ok(CommandEffect::Changed)
        );
        check_eq!(editor.preview().config().widgets.len(), 2);
        check_eq!(editor.history_len().0, history + 1);
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.preview().config().widgets.len(), 1);
        let import = editor.begin_import().checked()?;
        let updated_stamp = editor.stamp();
        check_eq!(
            Command::Export(ExportFormat::Eav).availability(&editor, updated_stamp),
            Some("Wait for or cancel the current import")
        );
        let before = (editor.stamp(), editor.history_len());
        check!(
            dispatch(
                &mut editor,
                &mut workspace,
                Command::Export(ExportFormat::Eav),
                updated_stamp
            )
            .is_err()
        );
        check_eq!((editor.stamp(), editor.history_len()), before);
        check!(editor.import_is_current(import));
        editor.cancel_import(import).checked()?;
        let pointer = editor
            .begin_pointer(9, PointerTarget::Library(Channel::Oil.into()))
            .checked()?;
        let next_stamp = editor.stamp();
        check_eq!(
            Command::Undo.availability(&editor, next_stamp),
            Some("Finish or cancel the active pointer gesture")
        );
        check!(dispatch(&mut editor, &mut workspace, Command::Undo, next_stamp).is_err());
        check_eq!(editor.active_pointer(), Some(pointer));
        editor.cancel_pointer(pointer).checked()?;
        let last_stamp = editor.stamp();
        check_eq!(
            dispatch(
                &mut editor,
                &mut workspace,
                Command::Export(ExportFormat::Json),
                last_stamp
            ),
            Ok(CommandEffect::Export(ExportFormat::Json))
        );

        Ok(())
    }

    #[test]
    /// Find expands the relevant workspace group for retained repair without changing editor identity, selection or raw
    /// content.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn find_opens_hidden_group_without_accepting_raw_or_changing_selection() -> Result<(), String> {
        use dashboard_configurator::field_registry::*;
        let mut editor = Editor::new(default_config()).checked()?;
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::ControlHoldMilliseconds, "bad".into()),
            Ok(editor.revision())
        );
        let target = Registry::retained_raw_target(&editor, 0, TargetOwner::Root).checked()?;
        let before = (
            editor.stamp(),
            editor.selection(),
            editor.history_len(),
            editor.raw_fields().to_vec(),
        );
        let mut workspace = WorkspaceState::default();
        workspace.set_expanded(GroupId::Bindings, false);
        let stamp = editor.stamp();
        check_eq!(
            dispatch(&mut editor, &mut workspace, Command::Find(target), stamp),
            Ok(CommandEffect::Inspect(target))
        );
        check_eq!(workspace.active(), Workspace::Device);
        check!(workspace.expanded(GroupId::Bindings));
        check_eq!(
            (
                editor.stamp(),
                editor.selection(),
                editor.history_len(),
                editor.raw_fields().to_vec()
            ),
            before
        );
        for command in [
            Command::CopyAppearance,
            Command::ApplyAppearance(AppearanceScope::AllWidgets),
        ] {
            check!(command.availability(&editor, stamp).is_some());
            check!(dispatch(&mut editor, &mut workspace, command, stamp).is_err());
        }

        Ok(())
    }

    #[test]
    /// Open JSON routes to the existing transaction and Diagnostics without applying pending text or changing accepted
    /// history.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn open_json_command_reuses_the_owned_clean_or_pending_draft() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let mut workspace = WorkspaceState::default();
        let stamp = editor.stamp();
        let key = editor.accepted_config_key();
        let effect = dispatch(&mut editor, &mut workspace, Command::OpenJson, stamp).checked()?;
        let CommandEffect::OpenJson(handle) = effect else {
            return Err("expected owned JSON route".to_owned());
        };
        check!(!editor.has_pending_json());
        check_eq!(workspace.active(), Workspace::Diagnostics);
        let text = editor.json_draft().checked()?.text().to_owned();
        let parse_token = editor.set_json_text(handle, text).checked()?;
        check!(
            editor
                .json_draft()
                .is_some_and(|current| current.is_current_parse(parse_token))
        );
        check_eq!(Command::OpenJson.availability(&editor, stamp), None);
        check_eq!(
            dispatch(&mut editor, &mut workspace, Command::OpenJson, stamp),
            Ok(CommandEffect::OpenJson(handle))
        );
        check!(editor.has_pending_json());
        check_eq!(
            (editor.stamp(), editor.accepted_config_key(), editor.history_len()),
            (stamp, key, (0, 0))
        );
        Ok(())
    }

    #[test]
    /// Palette/undo shortcuts respect composition, editable-native undo, repeated/modifier input and reserved browser
    /// commands.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn shortcuts_preserve_ime_editable_undo_and_browser_commands() -> Result<(), String> {
        let shortcut = |key: &str, editable, composing| {
            shortcut_action(
                key,
                ShortcutModifiers {
                    primary: true,
                    shift: false,
                    alt: false,
                },
                ShortcutContext {
                    repeat: false,
                    composing,
                    editable,
                },
            )
        };
        check_eq!(shortcut("k", true, false), Some(ShortcutAction::Palette));
        check_eq!(shortcut("k", false, true), None);
        check_eq!(shortcut("z", true, false), None);
        check_eq!(shortcut("z", false, false), Some(ShortcutAction::Undo));
        check_eq!(
            shortcut_action(
                "z",
                ShortcutModifiers {
                    primary: true,
                    shift: true,
                    alt: false
                },
                ShortcutContext {
                    repeat: false,
                    composing: false,
                    editable: false
                }
            ),
            Some(ShortcutAction::Redo)
        );
        for key in ["r", "f", "+", "-", "0", "l"] {
            check_eq!(shortcut(key, false, false), None);
        }
        check_eq!(
            shortcut_action(
                "k",
                ShortcutModifiers {
                    primary: true,
                    shift: false,
                    alt: true
                },
                ShortcutContext {
                    repeat: false,
                    composing: false,
                    editable: false
                }
            ),
            None
        );
        check_eq!(
            shortcut_action(
                "k",
                ShortcutModifiers {
                    primary: true,
                    shift: false,
                    alt: false
                },
                ShortcutContext {
                    repeat: true,
                    composing: false,
                    editable: false
                }
            ),
            None
        );
        check_eq!(
            shortcut_action(
                "k",
                ShortcutModifiers {
                    primary: true,
                    shift: true,
                    alt: false
                },
                ShortcutContext {
                    repeat: false,
                    composing: false,
                    editable: false
                }
            ),
            None
        );

        Ok(())
    }

    #[test]
    /// Cancellation and superseding focus requests invalidate older request identities; this case exercises ordinary
    /// generations.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn focus_requests_are_retired_on_close_supersession_and_exhaustion() -> Result<(), String> {
        let mut requests = FocusRequests::default();
        let first = requests.issue().checked()?;
        check!(requests.is_current(first));
        requests.cancel();
        check!(!requests.is_current(first));
        let second = requests.issue().checked()?;
        let third = requests.issue().checked()?;
        check!(!requests.is_current(second));
        check!(requests.is_current(third));

        Ok(())
    }

    #[test]
    /// Full widget grid and eight-view capacity provide specific reasons and reject duplicate commands without history
    /// changes.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn full_grid_and_view_capacity_reject_without_history_movement() -> Result<(), String> {
        let mut config = default_config();
        let widget = config.widgets.first().checked()?.clone();
        config.widgets.clear();
        config.widgets.push(widget).checked()?;
        let mut editor = Editor::new(config).checked()?;
        let selected_widget = editor.preview().config().widgets.first().checked()?;
        check_eq!(
            editor.select(Selection {
                view: selected_widget.view,
                widget: Some(selected_widget.id),
            }),
            Ok(editor.revision())
        );
        let mut workspace = WorkspaceState::default();
        for _ in 0_i32..8_i32 {
            let command = Command::selected_widget(&editor);
            let stamp = editor.stamp();
            if command.availability(&editor, stamp).is_some() {
                break;
            }
            check!(matches!(
                dispatch(&mut editor, &mut workspace, command, stamp),
                Ok(CommandEffect::Changed)
            ));
        }
        let command = Command::selected_widget(&editor);
        let stamp = editor.stamp();
        check_eq!(
            command.availability(&editor, stamp),
            Some("No free space for this widget size in its view")
        );
        let before = (editor.history_len(), editor.preview().config().clone());
        check!(dispatch(&mut editor, &mut workspace, command, stamp).is_err());
        check_eq!((editor.history_len(), editor.preview().config().clone()), before);
        while editor.preview().config().views.len() < MAX_VIEWS {
            check_eq!(
                editor.apply(Edit::AddView { name: "Extra".into() }),
                Ok(editor.revision())
            );
        }
        let view_command = Command::selected_view(&editor);
        let view_stamp = editor.stamp();
        check_eq!(
            view_command.availability(&editor, view_stamp),
            Some("The 8-view limit is reached")
        );
        let before_view = editor.history_len();
        check!(dispatch(&mut editor, &mut workspace, view_command, view_stamp).is_err());
        check_eq!(editor.history_len(), before_view);

        Ok(())
    }

    #[test]
    /// Recovery command routes to the same synthetic behavior as protected Y hold without editing the project.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn simulator_recovery_command_preserves_editor_and_matches_protected_y_hold() -> Result<(), String> {
        let mut editor = Editor::new(default_config()).checked()?;
        let mut workspace = WorkspaceState::default();
        let mut command_sim = ControlSimulator::new(editor.preview().clone());
        let mut button_sim = ControlSimulator::new(editor.preview().clone());
        for sim in [&mut command_sim, &mut button_sim] {
            sim.advance(1500);
            sim.tap(ButtonId::BGp13);
        }
        let before = (
            editor.stamp(),
            editor.selection(),
            editor.history_len(),
            editor.accepted_config_key(),
        );
        let stamp = editor.stamp();
        check_eq!(
            dispatch(&mut editor, &mut workspace, Command::RecoverSimulator, stamp),
            Ok(CommandEffect::RecoverSimulator)
        );
        command_sim.recover();
        button_sim.hold(ButtonId::YGp15);
        check_eq!(command_sim.summary(), button_sim.summary());
        check_eq!(command_sim.now_ms(), button_sim.now_ms());
        check_eq!(
            (
                editor.stamp(),
                editor.selection(),
                editor.history_len(),
                editor.accepted_config_key()
            ),
            before
        );

        Ok(())
    }

    #[test]
    /// Tab focus alone does not activate a workspace; activation/group opening preserves raw drafts, simulator clock
    /// and pending pixels.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn manual_focus_and_activation_are_distinct_and_preserve_editor_and_simulator() -> Result<(), String> {
        let mut editor = Editor::new(default_config()).checked()?;
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::ControlHoldMilliseconds, "bad".into()),
            Ok(editor.revision())
        );
        let stamp = editor.stamp();
        let raw = editor.raw_fields().to_vec();
        let mut sim = ControlSimulator::new(editor.preview().clone());
        sim.advance(2500);
        let time = sim.now_ms();
        let view = sim.session().view_id();
        let mut timing = Preview::new();
        let token = FrameToken {
            buffer: BufferId::First,
            sequence: 1,
        };
        let pending = timing.render_simulation_submitted(&mut sim, token).checked()?.to_vec();
        let mut state = WorkspaceState::default();
        state.focus(TabKey::Next);
        check_eq!(state.active(), Workspace::Views);
        check_eq!(state.focused(), Workspace::Device);
        state.activate_focused();
        check_eq!(state.active(), Workspace::Device);
        state.open(Workspace::Diagnostics, GroupId::Files);
        check!(state.expanded(GroupId::Files));
        check_eq!(editor.stamp(), stamp);
        check_eq!(editor.raw_fields(), raw);
        check_eq!((sim.now_ms(), sim.session().view_id()), (time, view));
        check_eq!(timing.rgba(), pending);
        check!(sim.complete_frame(token));

        Ok(())
    }

    #[test]
    /// Unknown/duplicate/oversized preference records fall back safely; valid bounded preferences restore active groups
    /// and wrap focus.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn strict_preferences_and_bounds_use_safe_defaults() -> Result<(), String> {
        for text in [
            "",
            "{}",
            r#"{"version":2,"active":"Views","expanded":[]}"#,
            r#"{"version":1,"active":"Unknown","expanded":[]}"#,
            r#"{"version":1,"active":"Views","expanded":[],"extra":0}"#,
            r#"{"version":1,"active":"Views","active":"Device","expanded":[]}"#,
            r#"{"version":1,"active":"Views","expanded":["Layout","Layout"]}"#,
        ] {
            check!(WorkspaceState::from_preferences(Some(text)).1.is_some());
            check_eq!(
                WorkspaceState::from_preferences(Some(text)).0.active(),
                Workspace::Views
            );
        }
        check!(WorkspaceState::from_preferences(None).1.is_none());
        check!(WorkspaceState::from_preferences(Some(&" ".repeat(4097))).1.is_some());
        let mut state = WorkspaceState::default();
        state.open(Workspace::Device, GroupId::Indicator);
        let text = state.preferences().checked()?;
        check!(text.len() <= 4096);
        let (restored, error) = WorkspaceState::from_preferences(Some(&text));
        check!(error.is_none());
        check_eq!(restored.active(), Workspace::Device);
        check!(restored.expanded(GroupId::Indicator));
        state.focus(TabKey::Last);
        check_eq!(state.focused(), Workspace::EcuReference);
        state.focus(TabKey::Next);
        check_eq!(state.focused(), Workspace::Views);

        Ok(())
    }

    #[test]
    /// An exact object target can create a raw draft without selection changes; subsequent repair requires fresh
    /// retained-raw authority.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn located_raw_is_clean_exact_and_preserves_selection_then_requires_retained_repair() -> Result<(), String> {
        let mut editor = Editor::new(default_config()).checked()?;
        let selection = editor.selection();
        let id = editor.preview().config().widgets.get(1).checked()?.id;
        let target = editor
            .object_inspection_target(InspectionOwner::Widget { index: 1 })
            .checked()?;
        let stamp = editor.stamp();
        check_eq!(editor.inspect(target).checked()?.field, None);
        check_eq!(editor.stamp(), stamp);
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Widget(id, WidgetField::Label),
                "Oil".into()
            ),
            Err(EditorError::SelectionMismatch)
        );
        check_eq!(
            editor.set_located_raw(target, RawField::Widget(id, WidgetField::Label), "bad\n".into()),
            Ok(editor.revision())
        );
        check_eq!(editor.selection(), selection);
        check!(editor.has_invalid_draft());
        check!(
            editor
                .set_located_raw(target, RawField::Widget(id, WidgetField::Label), "Oil".into())
                .is_err()
        );
        let raw = editor.raw_inspection_target(0).checked()?;
        check_eq!(editor.set_inspected_raw(raw, "Oil".into()), Ok(editor.revision()));
        check!(!editor.has_invalid_draft());
        check_eq!(editor.selection(), selection);
        check_eq!(
            editor.preview().config().widgets.get(1).checked()?.label.as_str(),
            "Oil"
        );
        check_eq!(editor.history_len().0, 1);
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.selection(), selection);

        Ok(())
    }

    #[test]
    /// Located widget/root targets cannot mutate another owner or bypass pending JSON; invalid indices leave editor
    /// stamp unchanged.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn located_object_cannot_authorize_another_owner_or_pending_json() -> Result<(), String> {
        let mut editor = Editor::new(default_config()).checked()?;
        let stamp = editor.stamp();
        let widget = editor
            .object_inspection_target(InspectionOwner::Widget { index: 1 })
            .checked()?;
        let root = editor.object_inspection_target(InspectionOwner::Root).checked()?;
        check!(
            editor
                .set_located_raw(root, RawField::Widget(1, WidgetField::Label), "wrong".into())
                .is_err()
        );
        check!(
            editor
                .set_located_raw(widget, RawField::ViewName(0), "wrong".into())
                .is_err()
        );
        check_eq!(editor.stamp(), stamp);
        check!(
            editor
                .object_inspection_target(InspectionOwner::Widget { index: 64 })
                .is_err()
        );
        let handle = editor.open_json().checked()?;
        let text = editor.json_draft().checked()?.text().to_owned();
        let parse_token = editor.set_json_text(handle, text).checked()?;
        check!(
            editor
                .json_draft()
                .is_some_and(|current| current.is_current_parse(parse_token))
        );
        check_eq!(
            editor.set_located_raw(root, RawField::ControlHoldMilliseconds, "900".into()),
            Err(EditorError::JsonPending)
        );

        Ok(())
    }

    #[test]
    /// Object/semantic/raw authority stays distinct; unavailable fields, oversized text, import, stale revision and
    /// another editor deny located writes.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn every_owner_kind_is_checked_and_nonobject_authority_cannot_create_raw_fields() -> Result<(), String> {
        let mut editor = Editor::new(default_config()).checked()?;
        for owner in [
            InspectionOwner::Root,
            InspectionOwner::View { index: 0 },
            InspectionOwner::Widget { index: 1 },
            InspectionOwner::Channel(Channel::Oil),
        ] {
            let target = editor.object_inspection_target(owner).checked()?;
            let resolved = editor.inspect(target).checked()?;
            check_eq!(resolved.field, None);
            check_eq!(resolved.raw_field, None);
            check!(resolved.id_lookup_unambiguous);
        }
        let mut malformed = default_config();
        malformed.widgets.first_mut().checked()?.label = "bad\n".try_into().checked()?;
        let issue = *collect_candidate(&malformed).issues.first().checked()?;
        let semantic = editor.inspection_target(issue.location).checked()?;
        check_eq!(
            editor.set_located_raw(semantic, RawField::Widget(1, WidgetField::Label), "No".into()),
            Err(EditorError::FieldUnavailable)
        );
        let root = editor.object_inspection_target(InspectionOwner::Root).checked()?;
        let before = (editor.stamp(), editor.history_len(), editor.selection());
        check_eq!(
            editor.set_located_raw(root, RawField::Fuel(FuelField::Ratio), "14.7".into()),
            Err(EditorError::FieldUnavailable)
        );
        check_eq!(
            editor.set_located_raw(root, RawField::ControlHoldMilliseconds, "0".repeat(1025)),
            Err(EditorError::RawTooLong)
        );
        check_eq!((editor.stamp(), editor.history_len(), editor.selection()), before);
        let import = editor.begin_import().checked()?;
        check_eq!(
            editor.set_located_raw(root, RawField::ControlHoldMilliseconds, "900".into()),
            Err(EditorError::ImportPending)
        );
        editor.cancel_import(import).checked()?;
        check_eq!(editor.apply(Edit::SetReducedMotion(true)), Ok(editor.revision()));
        check_eq!(
            editor.set_located_raw(root, RawField::ControlHoldMilliseconds, "900".into()),
            Err(EditorError::StaleToken)
        );
        let target = editor.object_inspection_target(InspectionOwner::Root).checked()?;
        let mut another = Editor::new(default_config()).checked()?;
        check_eq!(
            another.set_located_raw(target, RawField::ControlHoldMilliseconds, "900".into()),
            Err(EditorError::StaleToken)
        );

        Ok(())
    }

    #[test]
    /// Located edits recheck pointer ownership, active field variants/band bounds and exact channel before mutation.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn located_raw_rechecks_pointer_and_fixed_variant_band_bounds() -> Result<(), String> {
        let mut editor = Editor::new(default_config()).checked()?;
        let root = editor.object_inspection_target(InspectionOwner::Root).checked()?;
        let pointer = editor
            .begin_pointer(13, PointerTarget::Library(Channel::Oil.into()))
            .checked()?;
        check_eq!(
            editor.set_located_raw(root, RawField::ControlHoldMilliseconds, "900".into()),
            Err(EditorError::PointerActive)
        );
        editor.cancel_pointer(pointer).checked()?;
        let widget = editor
            .object_inspection_target(InspectionOwner::Widget { index: 0 })
            .checked()?;
        check_eq!(
            editor.set_located_raw(widget, RawField::Widget(1, WidgetField::BandMinimum(0)), "0".into()),
            Err(EditorError::FieldUnavailable)
        );
        check_eq!(
            editor.set_located_raw(widget, RawField::Widget(1, WidgetField::GraphMinimum), "0".into()),
            Err(EditorError::FieldUnavailable)
        );
        let channel = editor
            .object_inspection_target(InspectionOwner::Channel(Channel::Oil))
            .checked()?;
        check_eq!(
            editor.set_located_raw(channel, RawField::HistorySeconds(Channel::Water), "150".into()),
            Err(EditorError::FieldUnavailable)
        );
        check_eq!(
            editor.set_located_raw(channel, RawField::HistorySeconds(Channel::Oil), "150".into()),
            Ok(editor.revision())
        );
        check_eq!(
            *editor
                .preview()
                .config()
                .history_seconds
                .get(Channel::Oil.index())
                .checked()?,
            150
        );

        Ok(())
    }
}
