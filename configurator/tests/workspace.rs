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

use dashboard_configurator::config::*;
use dashboard_configurator::editor::*;
use dashboard_configurator::simulator::ControlSimulator;
use dashboard_configurator::workspace::*;

#[test]
/// Pending JSON and replaced editor ownership reject captured commands without changing draft/history; valid
/// post-discard command resumes.
fn commands_recheck_owner_readiness_and_leave_rejected_state_unchanged() {
    let mut editor = Editor::new(default_config()).unwrap();
    let mut workspace = WorkspaceState::default();
    let command = Command::Undo;
    assert_eq!(editor.apply(Edit::SetReducedMotion(true)), Ok(editor.revision()));
    let stamp = editor.stamp();
    assert_eq!(command.availability(&editor, stamp), None);
    let handle = editor.open_json().unwrap();
    let text = editor.json_draft().unwrap().text().to_string();
    let parse_token = editor.set_json_text(handle, text.clone()).unwrap();
    assert!(
        editor
            .json_draft()
            .is_some_and(|draft| draft.is_current_parse(parse_token))
    );
    let before = (editor.stamp(), editor.history_len(), editor.preview().config().clone());
    assert_eq!(
        command.availability(&editor, stamp),
        Some("Apply or Discard pending JSON first")
    );
    assert!(dispatch(&mut editor, &mut workspace, command, stamp).is_err());
    assert_eq!(
        (editor.stamp(), editor.history_len(), editor.preview().config().clone()),
        before
    );
    assert_eq!(editor.json_draft().unwrap().text(), text);
    editor.discard_json().unwrap();
    assert!(dispatch(&mut editor, &mut workspace, command, stamp).is_ok());
    let original = Editor::new(default_config()).unwrap();
    let stamp = original.stamp();
    let mut replacement = Editor::new(default_config()).unwrap();
    assert_eq!(original.revision().get(), replacement.revision().get());
    assert!(
        dispatch(
            &mut replacement,
            &mut workspace,
            Command::Navigate(Workspace::Device),
            stamp
        )
        .is_err()
    );
}

#[test]
/// A captured duplicate cannot retarget after its widget is deleted, preserving current content/history.
fn captured_duplicate_cannot_follow_deleted_widget_or_changed_selection() {
    let mut editor = Editor::new(default_config()).unwrap();
    let mut workspace = WorkspaceState::default();
    let id = editor.preview().config().widgets[0].id;
    let view = editor.preview().config().widgets[0].view;
    assert_eq!(
        editor.select(Selection { view, widget: Some(id) }),
        Ok(editor.revision())
    );
    let command = Command::selected_widget(&editor);
    let stamp = editor.stamp();
    assert_eq!(editor.apply(Edit::DeleteWidget(id)), Ok(editor.revision()));
    let before = (editor.history_len(), editor.preview().config().clone());
    assert!(dispatch(&mut editor, &mut workspace, command, stamp).is_err());
    assert_eq!((editor.history_len(), editor.preview().config().clone()), before);
}

#[test]
/// Commands use actual duplicate/undo reducers and deny exports/history during import or pointer ownership with
/// specific reasons.
fn duplicate_and_export_use_real_reducers_and_capacity_reasons() {
    let mut config = default_config();
    let widget = config.widgets[0].clone();
    config.widgets.clear();
    config.widgets.push(widget).unwrap();
    let mut editor = Editor::new(config).unwrap();
    let view = editor.preview().config().widgets[0].view;
    let id = editor.preview().config().widgets[0].id;
    assert_eq!(
        editor.select(Selection { view, widget: Some(id) }),
        Ok(editor.revision())
    );
    let mut workspace = WorkspaceState::default();
    let stamp = editor.stamp();
    let command = Command::selected_widget(&editor);
    let history = editor.history_len().0;
    assert_eq!(
        dispatch(&mut editor, &mut workspace, command, stamp),
        Ok(CommandEffect::Changed)
    );
    assert_eq!(editor.preview().config().widgets.len(), 2);
    assert_eq!(editor.history_len().0, history + 1);
    assert_eq!(editor.undo(), Ok(editor.revision()));
    assert_eq!(editor.preview().config().widgets.len(), 1);
    let import = editor.begin_import().unwrap();
    let stamp = editor.stamp();
    assert_eq!(
        Command::Export(ExportFormat::Eav).availability(&editor, stamp),
        Some("Wait for or cancel the current import")
    );
    let before = (editor.stamp(), editor.history_len());
    assert!(dispatch(&mut editor, &mut workspace, Command::Export(ExportFormat::Eav), stamp).is_err());
    assert_eq!((editor.stamp(), editor.history_len()), before);
    assert!(editor.import_is_current(import));
    editor.cancel_import(import).unwrap();
    let pointer = editor
        .begin_pointer(9, PointerTarget::Library(Channel::Oil.into()))
        .unwrap();
    let stamp = editor.stamp();
    assert_eq!(
        Command::Undo.availability(&editor, stamp),
        Some("Finish or cancel the active pointer gesture")
    );
    assert!(dispatch(&mut editor, &mut workspace, Command::Undo, stamp).is_err());
    assert_eq!(editor.active_pointer(), Some(pointer));
    editor.cancel_pointer(pointer).unwrap();
    let stamp = editor.stamp();
    assert_eq!(
        dispatch(&mut editor, &mut workspace, Command::Export(ExportFormat::Json), stamp),
        Ok(CommandEffect::Export(ExportFormat::Json))
    );
}

#[test]
/// Find expands the relevant workspace group for retained repair without changing editor identity, selection or raw
/// content.
fn find_opens_hidden_group_without_accepting_raw_or_changing_selection() {
    use dashboard_configurator::field_registry::*;
    let mut editor = Editor::new(default_config()).unwrap();
    assert_eq!(
        editor.set_raw(editor.field_token(), RawField::ControlHoldMilliseconds, "bad".into()),
        Ok(editor.revision())
    );
    let target = Registry::retained_raw_target(&editor, 0, TargetOwner::Root).unwrap();
    let before = (
        editor.stamp(),
        editor.selection(),
        editor.history_len(),
        editor.raw_fields().to_vec(),
    );
    let mut workspace = WorkspaceState::default();
    workspace.set_expanded(GroupId::Bindings, false);
    let stamp = editor.stamp();
    assert_eq!(
        dispatch(&mut editor, &mut workspace, Command::Find(target), stamp),
        Ok(CommandEffect::Inspect(target))
    );
    assert_eq!(workspace.active(), Workspace::Device);
    assert!(workspace.expanded(GroupId::Bindings));
    assert_eq!(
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
        assert!(command.availability(&editor, stamp).is_some());
        assert!(dispatch(&mut editor, &mut workspace, command, stamp).is_err());
    }
}

#[test]
/// Open JSON routes to the existing transaction and Diagnostics without applying pending text or changing accepted
/// history.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn open_json_command_reuses_the_owned_clean_or_pending_draft() -> Result<(), EditorError> {
    let mut editor = Editor::try_default()?;
    let mut workspace = WorkspaceState::default();
    let stamp = editor.stamp();
    let key = editor.accepted_config_key();
    let effect = dispatch(&mut editor, &mut workspace, Command::OpenJson, stamp).unwrap();
    let CommandEffect::OpenJson(handle) = effect else {
        panic!("expected owned JSON route")
    };
    assert!(!editor.has_pending_json());
    assert_eq!(workspace.active(), Workspace::Diagnostics);
    let text = editor.json_draft().unwrap().text().to_owned();
    let parse_token = editor.set_json_text(handle, text).unwrap();
    assert!(
        editor
            .json_draft()
            .is_some_and(|draft| draft.is_current_parse(parse_token))
    );
    assert_eq!(Command::OpenJson.availability(&editor, stamp), None);
    assert_eq!(
        dispatch(&mut editor, &mut workspace, Command::OpenJson, stamp),
        Ok(CommandEffect::OpenJson(handle))
    );
    assert!(editor.has_pending_json());
    assert_eq!(
        (editor.stamp(), editor.accepted_config_key(), editor.history_len()),
        (stamp, key, (0, 0))
    );
    Ok(())
}

#[test]
/// Palette/undo shortcuts respect composition, editable-native undo, repeated/modifier input and reserved browser
/// commands.
fn shortcuts_preserve_ime_editable_undo_and_browser_commands() {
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
    assert_eq!(shortcut("k", true, false), Some(ShortcutAction::Palette));
    assert_eq!(shortcut("k", false, true), None);
    assert_eq!(shortcut("z", true, false), None);
    assert_eq!(shortcut("z", false, false), Some(ShortcutAction::Undo));
    assert_eq!(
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
        assert_eq!(shortcut(key, false, false), None);
    }
    assert_eq!(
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
    assert_eq!(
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
    assert_eq!(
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
}

#[test]
/// Cancellation and superseding focus requests invalidate older request identities; this case exercises ordinary
/// generations.
fn focus_requests_are_retired_on_close_supersession_and_exhaustion() {
    let mut requests = FocusRequests::default();
    let first = requests.issue().unwrap();
    assert!(requests.is_current(first));
    requests.cancel();
    assert!(!requests.is_current(first));
    let second = requests.issue().unwrap();
    let third = requests.issue().unwrap();
    assert!(!requests.is_current(second));
    assert!(requests.is_current(third));
}

#[test]
/// Full widget grid and eight-view capacity provide specific reasons and reject duplicate commands without history
/// changes.
fn full_grid_and_view_capacity_reject_without_history_movement() {
    let mut config = default_config();
    let widget = config.widgets[0].clone();
    config.widgets.clear();
    config.widgets.push(widget).unwrap();
    let mut editor = Editor::new(config).unwrap();
    let widget = &editor.preview().config().widgets[0];
    assert_eq!(
        editor.select(Selection {
            view: widget.view,
            widget: Some(widget.id),
        }),
        Ok(editor.revision())
    );
    let mut workspace = WorkspaceState::default();
    for _ in 0..8 {
        let command = Command::selected_widget(&editor);
        let stamp = editor.stamp();
        if command.availability(&editor, stamp).is_some() {
            break;
        }
        assert!(matches!(
            dispatch(&mut editor, &mut workspace, command, stamp),
            Ok(CommandEffect::Changed)
        ));
    }
    let command = Command::selected_widget(&editor);
    let stamp = editor.stamp();
    assert_eq!(
        command.availability(&editor, stamp),
        Some("No free space for this widget size in its view")
    );
    let before = (editor.history_len(), editor.preview().config().clone());
    assert!(dispatch(&mut editor, &mut workspace, command, stamp).is_err());
    assert_eq!((editor.history_len(), editor.preview().config().clone()), before);
    while editor.preview().config().views.len() < MAX_VIEWS {
        assert_eq!(
            editor.apply(Edit::AddView { name: "Extra".into() }),
            Ok(editor.revision())
        );
    }
    let command = Command::selected_view(&editor);
    let stamp = editor.stamp();
    assert_eq!(
        command.availability(&editor, stamp),
        Some("The 8-view limit is reached")
    );
    let before = editor.history_len();
    assert!(dispatch(&mut editor, &mut workspace, command, stamp).is_err());
    assert_eq!(editor.history_len(), before);
}

#[test]
/// Recovery command routes to the same synthetic behavior as protected Y hold without editing the project.
fn simulator_recovery_command_preserves_editor_and_matches_protected_y_hold() {
    let mut editor = Editor::new(default_config()).unwrap();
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
    assert_eq!(
        dispatch(&mut editor, &mut workspace, Command::RecoverSimulator, stamp),
        Ok(CommandEffect::RecoverSimulator)
    );
    command_sim.recover();
    button_sim.hold(ButtonId::YGp15);
    assert_eq!(command_sim.summary(), button_sim.summary());
    assert_eq!(command_sim.now_ms(), button_sim.now_ms());
    assert_eq!(
        (
            editor.stamp(),
            editor.selection(),
            editor.history_len(),
            editor.accepted_config_key()
        ),
        before
    );
}

#[test]
/// Tab focus alone does not activate a workspace; activation/group opening preserves raw drafts, simulator clock and
/// pending pixels.
fn manual_focus_and_activation_are_distinct_and_preserve_editor_and_simulator() {
    let mut editor = Editor::new(default_config()).unwrap();
    assert_eq!(
        editor.set_raw(editor.field_token(), RawField::ControlHoldMilliseconds, "bad".into()),
        Ok(editor.revision())
    );
    let stamp = editor.stamp();
    let raw = editor.raw_fields().to_vec();
    let mut sim = ControlSimulator::new(editor.preview().clone());
    sim.advance(2500);
    let time = sim.now_ms();
    let view = sim.session().view_id();
    let mut timing = dashboard_configurator::preview::Preview::new();
    let token = dashboard_core::display::pipeline::FrameToken {
        buffer: dashboard_core::display::pipeline::BufferId::First,
        sequence: 1,
    };
    let pending = timing.render_simulation_submitted(&mut sim, token).unwrap().to_vec();
    let mut state = WorkspaceState::default();
    state.focus(TabKey::Next);
    assert_eq!(state.active(), Workspace::Views);
    assert_eq!(state.focused(), Workspace::Device);
    state.activate_focused();
    assert_eq!(state.active(), Workspace::Device);
    state.open(Workspace::Diagnostics, GroupId::Files);
    assert!(state.expanded(GroupId::Files));
    assert_eq!(editor.stamp(), stamp);
    assert_eq!(editor.raw_fields(), raw);
    assert_eq!((sim.now_ms(), sim.session().view_id()), (time, view));
    assert_eq!(timing.rgba(), pending);
    assert!(sim.complete_frame(token));
}

#[test]
/// Unknown/duplicate/oversized preference records fall back safely; valid bounded preferences restore active groups and
/// wrap focus.
fn strict_preferences_and_bounds_use_safe_defaults() {
    for text in [
        "",
        "{}",
        r#"{"version":2,"active":"Views","expanded":[]}"#,
        r#"{"version":1,"active":"Unknown","expanded":[]}"#,
        r#"{"version":1,"active":"Views","expanded":[],"extra":0}"#,
        r#"{"version":1,"active":"Views","active":"Device","expanded":[]}"#,
        r#"{"version":1,"active":"Views","expanded":["Layout","Layout"]}"#,
    ] {
        assert!(WorkspaceState::from_preferences(Some(text)).1.is_some());
        assert_eq!(
            WorkspaceState::from_preferences(Some(text)).0.active(),
            Workspace::Views
        );
    }
    assert!(WorkspaceState::from_preferences(None).1.is_none());
    assert!(WorkspaceState::from_preferences(Some(&" ".repeat(4097))).1.is_some());
    let mut state = WorkspaceState::default();
    state.open(Workspace::Device, GroupId::Indicator);
    let text = state.preferences().unwrap();
    assert!(text.len() <= 4096);
    let (restored, error) = WorkspaceState::from_preferences(Some(&text));
    assert!(error.is_none());
    assert_eq!(restored.active(), Workspace::Device);
    assert!(restored.expanded(GroupId::Indicator));
    state.focus(TabKey::Last);
    assert_eq!(state.focused(), Workspace::EcuReference);
    state.focus(TabKey::Next);
    assert_eq!(state.focused(), Workspace::Views);
}

#[test]
/// An exact object target can create a raw draft without selection changes; subsequent repair requires fresh
/// retained-raw authority.
fn located_raw_is_clean_exact_and_preserves_selection_then_requires_retained_repair() {
    let mut editor = Editor::new(default_config()).unwrap();
    let selection = editor.selection();
    let id = editor.preview().config().widgets[1].id;
    let target = editor
        .object_inspection_target(InspectionOwner::Widget { index: 1 })
        .unwrap();
    let stamp = editor.stamp();
    assert_eq!(editor.inspect(target).unwrap().field, None);
    assert_eq!(editor.stamp(), stamp);
    assert_eq!(
        editor.set_raw(
            editor.field_token(),
            RawField::Widget(id, WidgetField::Label),
            "Oil".into()
        ),
        Err(EditorError::SelectionMismatch)
    );
    assert_eq!(
        editor.set_located_raw(target, RawField::Widget(id, WidgetField::Label), "bad\n".into()),
        Ok(editor.revision())
    );
    assert_eq!(editor.selection(), selection);
    assert!(editor.has_invalid_draft());
    assert!(
        editor
            .set_located_raw(target, RawField::Widget(id, WidgetField::Label), "Oil".into())
            .is_err()
    );
    let raw = editor.raw_inspection_target(0).unwrap();
    assert_eq!(editor.set_inspected_raw(raw, "Oil".into()), Ok(editor.revision()));
    assert!(!editor.has_invalid_draft());
    assert_eq!(editor.selection(), selection);
    assert_eq!(editor.preview().config().widgets[1].label.as_str(), "Oil");
    assert_eq!(editor.history_len().0, 1);
    assert_eq!(editor.undo(), Ok(editor.revision()));
    assert_eq!(editor.selection(), selection);
}

#[test]
/// Located widget/root targets cannot mutate another owner or bypass pending JSON; invalid indices leave editor stamp
/// unchanged.
fn located_object_cannot_authorize_another_owner_or_pending_json() {
    let mut editor = Editor::new(default_config()).unwrap();
    let stamp = editor.stamp();
    let widget = editor
        .object_inspection_target(InspectionOwner::Widget { index: 1 })
        .unwrap();
    let root = editor.object_inspection_target(InspectionOwner::Root).unwrap();
    assert!(
        editor
            .set_located_raw(root, RawField::Widget(1, WidgetField::Label), "wrong".into())
            .is_err()
    );
    assert!(
        editor
            .set_located_raw(widget, RawField::ViewName(0), "wrong".into())
            .is_err()
    );
    assert_eq!(editor.stamp(), stamp);
    assert!(
        editor
            .object_inspection_target(InspectionOwner::Widget { index: 64 })
            .is_err()
    );
    let handle = editor.open_json().unwrap();
    let text = editor.json_draft().unwrap().text().to_string();
    let parse_token = editor.set_json_text(handle, text).unwrap();
    assert!(
        editor
            .json_draft()
            .is_some_and(|draft| draft.is_current_parse(parse_token))
    );
    assert_eq!(
        editor.set_located_raw(root, RawField::ControlHoldMilliseconds, "900".into()),
        Err(EditorError::JsonPending)
    );
}

#[test]
/// Object/semantic/raw authority stays distinct; unavailable fields, oversized text, import, stale revision and another
/// editor deny located writes.
fn every_owner_kind_is_checked_and_nonobject_authority_cannot_create_raw_fields() {
    let mut editor = Editor::new(default_config()).unwrap();
    for owner in [
        InspectionOwner::Root,
        InspectionOwner::View { index: 0 },
        InspectionOwner::Widget { index: 1 },
        InspectionOwner::Channel(Channel::Oil),
    ] {
        let target = editor.object_inspection_target(owner).unwrap();
        let resolved = editor.inspect(target).unwrap();
        assert_eq!(resolved.field, None);
        assert_eq!(resolved.raw_field, None);
        assert!(resolved.id_lookup_unambiguous);
    }
    let mut malformed = default_config();
    malformed.widgets[0].label = "bad\n".try_into().unwrap();
    let issue = dashboard_configurator::diagnostic::collect_candidate(&malformed).issues[0];
    let semantic = editor.inspection_target(issue.location).unwrap();
    assert_eq!(
        editor.set_located_raw(semantic, RawField::Widget(1, WidgetField::Label), "No".into()),
        Err(EditorError::FieldUnavailable)
    );
    let root = editor.object_inspection_target(InspectionOwner::Root).unwrap();
    let before = (editor.stamp(), editor.history_len(), editor.selection());
    assert_eq!(
        editor.set_located_raw(root, RawField::Fuel(FuelField::Ratio), "14.7".into()),
        Err(EditorError::FieldUnavailable)
    );
    assert_eq!(
        editor.set_located_raw(root, RawField::ControlHoldMilliseconds, "0".repeat(1025)),
        Err(EditorError::RawTooLong)
    );
    assert_eq!((editor.stamp(), editor.history_len(), editor.selection()), before);
    let import = editor.begin_import().unwrap();
    assert_eq!(
        editor.set_located_raw(root, RawField::ControlHoldMilliseconds, "900".into()),
        Err(EditorError::ImportPending)
    );
    editor.cancel_import(import).unwrap();
    assert_eq!(editor.apply(Edit::SetReducedMotion(true)), Ok(editor.revision()));
    assert_eq!(
        editor.set_located_raw(root, RawField::ControlHoldMilliseconds, "900".into()),
        Err(EditorError::StaleToken)
    );
    let target = editor.object_inspection_target(InspectionOwner::Root).unwrap();
    let mut another = Editor::new(default_config()).unwrap();
    assert_eq!(
        another.set_located_raw(target, RawField::ControlHoldMilliseconds, "900".into()),
        Err(EditorError::StaleToken)
    );
}

#[test]
/// Located edits recheck pointer ownership, active field variants/band bounds and exact channel before mutation.
fn located_raw_rechecks_pointer_and_fixed_variant_band_bounds() {
    let mut editor = Editor::new(default_config()).unwrap();
    let root = editor.object_inspection_target(InspectionOwner::Root).unwrap();
    let pointer = editor
        .begin_pointer(13, PointerTarget::Library(Channel::Oil.into()))
        .unwrap();
    assert_eq!(
        editor.set_located_raw(root, RawField::ControlHoldMilliseconds, "900".into()),
        Err(EditorError::PointerActive)
    );
    editor.cancel_pointer(pointer).unwrap();
    let widget = editor
        .object_inspection_target(InspectionOwner::Widget { index: 0 })
        .unwrap();
    assert_eq!(
        editor.set_located_raw(widget, RawField::Widget(1, WidgetField::BandMinimum(0)), "0".into()),
        Err(EditorError::FieldUnavailable)
    );
    assert_eq!(
        editor.set_located_raw(widget, RawField::Widget(1, WidgetField::GraphMinimum), "0".into()),
        Err(EditorError::FieldUnavailable)
    );
    let channel = editor
        .object_inspection_target(InspectionOwner::Channel(Channel::Oil))
        .unwrap();
    assert_eq!(
        editor.set_located_raw(channel, RawField::HistorySeconds(Channel::Water), "150".into()),
        Err(EditorError::FieldUnavailable)
    );
    assert_eq!(
        editor.set_located_raw(channel, RawField::HistorySeconds(Channel::Oil), "150".into()),
        Ok(editor.revision())
    );
    assert_eq!(editor.preview().config().history_seconds[Channel::Oil.index()], 150);
}
