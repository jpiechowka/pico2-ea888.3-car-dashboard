//! Native modal and fixed typed command adapters; Studio owns focus lifetime.
use dashboard_configurator::field_registry::SearchQuery;
use dashboard_configurator::json_input::JsonDraft;
use dashboard_configurator::workspace::{
    CommandEffect,
    ExportFormat,
    FocusRequests,
    ShortcutAction,
    ShortcutContext,
    ShortcutModifiers,
    dispatch_with_appearance,
    shortcut_action,
};
use js_sys::Reflect;
use leptos::{ev, html};

use super::{
    AnimationFrameRequestHandle,
    AppearanceOffer,
    AppearanceRequest,
    AppearanceSession,
    AriaAttributes as _,
    ClassAttribute as _,
    CollectView as _,
    Command,
    Editor,
    EditorError,
    EditorStamp,
    ElementChild as _,
    FieldTarget,
    Get as _,
    GetUntracked as _,
    GetValue as _,
    GlobalAttributes as _,
    GroupId,
    InspectionTarget,
    IntoAny as _,
    IntoView,
    JsCast as _,
    JsonDraftHandle,
    LocalStorage,
    NodeRef,
    NodeRefAttribute as _,
    OnAttribute as _,
    PresetError,
    PropAttribute as _,
    Registry,
    RwSignal,
    Set as _,
    SetValue as _,
    StoredValue,
    TargetOwner,
    Ui,
    Update as _,
    UpdateValue as _,
    With as _,
    WithUntracked as _,
    Workspace,
    WorkspaceState,
    browser_warning,
    component,
    controls,
    io,
    json_editor,
    on_cleanup,
    request_animation_frame_with_handle,
    view,
    window_event_listener,
    workspaces,
};

#[derive(Default)]
/// Single browser animation-frame owner plus nonreused focus request identity.
pub(super) struct FocusState {
    /// Checked focus generation; exhaustion permanently rejects new requests.
    requests: FocusRequests,
    /// Scheduled callback cancelled when superseded; absent before scheduling or after consumption.
    frame: Option<AnimationFrameRequestHandle>,
}
/// Invalidates pending focus authority in `ui` and cancels its owned frame, if any;
/// disposed state is ignored so cleanup can safely run after teardown.
pub(super) fn cancel_focus(ui: &Ui) {
    ui.focus.update(|state| {
        state.requests.cancel();
        if let Some(frame) = state.frame.take() {
            frame.cancel();
        }
    });
}
/// Returns HTML element with exact `id`, or `None` without window/document, a match
/// or an HTML-compatible node. Labels are never interpolated into a CSS selector.
fn element(id: &str) -> Option<web_sys::HtmlElement> {
    web_sys::window()?.document()?.get_element_by_id(id)?.dyn_into().ok()
}
/// Returns whether `element` is connected, enabled, nonzero-sized and outside hidden,
/// inert or closed-dialog ancestors. A failed closest lookup is treated as no such ancestor.
fn usable(element: &web_sys::HtmlElement) -> bool {
    let rect = element.get_bounding_client_rect();
    element.is_connected()
        && !element.has_attribute("disabled")
        && (rect.width() > 0.0 || rect.height() > 0.0)
        && element
            .closest("[hidden], [inert], dialog:not([open])")
            .ok()
            .flatten()
            .is_none()
}
/// Requests focus on `element` without automatic scrolling; browser rejection is ignored.
fn focus(element: &web_sys::HtmlElement) {
    if element
        .focus_with_options(&{
            let options = web_sys::FocusOptions::new();
            options.set_prevent_scroll(true);
            options
        })
        .is_err()
    {
        browser_warning("Browser focus unavailable");
    }
}
/// Focuses `ui`'s active workspace tab if state and element still exist.
pub(super) fn focus_tab(ui: &Ui) {
    if let Some(active) = ui.workspace.try_with_untracked(WorkspaceState::active)
        && let Some(tab) = element(&format!("studio-tab-{}", active.id()))
    {
        focus(&tab);
    }
}
/// Replaces `handles`' pending focus with next-frame inspection of `target` in `workspace`.
///
/// Optional `field` selects an editable DOM destination only after fresh authority checks; pending JSON
/// opens its editor and unavailable controls fall back to read-only detail. Stale/lifetime/workspace changes
/// abandon the callback; scheduling/exhaustion reports a notice.
fn schedule_inspection(
    handles: &Ui,
    target: InspectionTarget,
    field: Option<FieldTarget>,
    workspace: Workspace,
) {
    let ui = *handles;
    cancel_focus(&ui);
    let mut issued = None;
    ui.focus.update(|state| issued = state.requests.issue());
    let Some(token) = issued else {
        ui.notice
            .set("Focus identity exhausted; reopen Studio to navigate".into());
        return;
    };
    let result = request_animation_frame_with_handle(move || {
        if ui.focus.try_with_untracked(|state| state.requests.is_current(token)) != Some(true)
            || ui.workspace.try_with_untracked(WorkspaceState::active) != Some(workspace)
            || ui.error_inspection.try_get_untracked() != Some(Some(target))
        {
            return;
        }
        ui.focus.update(|state| state.frame = None);
        let resolved = ui.editor.try_with_untracked(|editor| editor.inspect(target));
        let Some(Ok(inspection)) = resolved else {
            if !ui.notice.is_disposed() {
                ui.notice.set("Field changed; refresh commands and results".into());
            }
            return;
        };
        let id = field.and_then(|target_field| {
            ui.editor
                .try_with_untracked(|editor| {
                    Registry::resolve(editor, target_field)
                        .ok()
                        .filter(|_| inspection.id_lookup_unambiguous && !editor.has_pending_json())
                        .map(|resolved_field| resolved_field.dom_id)
                })
                .flatten()
        });
        let destination = id.as_deref().and_then(element);
        let visible_destination = destination.filter(|node| !node.has_attribute("disabled"));
        if ui.editor.try_with_untracked(Editor::has_pending_json) == Some(true) {
            json_editor::open(&ui);
            return;
        }
        if let Some(node) = visible_destination {
            let mut parent = node.parent_element();
            while let Some(ancestor) = parent {
                if ancestor.tag_name() == "DETAILS" && ancestor.set_attribute("open", "").is_err() {
                    browser_warning("Could not open settings group");
                }
                parent = ancestor.parent_element();
            }
            if usable(&node) {
                focus(&node);
                node.scroll_into_view();
                return;
            }
        }
        if let Some(detail) = element("studio-inspection-detail").filter(usable) {
            focus(&detail);
        }
    });
    if let Ok(frame) = result {
        ui.focus.update(|state| state.frame = Some(frame));
    } else {
        cancel_focus(&ui);
        ui.notice.set("The browser could not schedule field focus".into());
    }
}

/// Schedules `handles`' JSON textarea focus for exact draft `handle`; newer focus requests,
/// draft replacement or leaving Diagnostics invalidate it. Scheduling failure shows a notice.
pub(super) fn focus_json(
    handles: &Ui,
    handle: JsonDraftHandle,
) {
    let ui = *handles;
    cancel_focus(&ui);
    let mut issued = None;
    ui.focus.update(|state| issued = state.requests.issue());
    let Some(token) = issued else {
        ui.notice.set("Focus identity exhausted; reopen Studio".into());
        return;
    };
    match request_animation_frame_with_handle(move || {
        if ui.focus.try_with_untracked(|state| state.requests.is_current(token)) != Some(true)
            || ui.workspace.try_with_untracked(WorkspaceState::active) != Some(Workspace::Diagnostics)
            || ui
                .editor
                .try_with_untracked(|editor| editor.json_draft().map(JsonDraft::handle))
                != Some(Some(handle))
        {
            return;
        }
        ui.focus.update(|state| state.frame = None);
        if let Some(node) = element("studio-json-text").filter(usable) {
            focus(&node);
            node.scroll_into_view();
        }
    }) {
        Ok(frame) => ui.focus.update(|state| state.frame = Some(frame)),
        Err(_) => {
            ui.notice
                .set("The browser could not focus JSON; use its visible editor".into());
        }
    }
}
/// Reveals static region `id` in `handles` after `workspace` has rendered.
///
/// A newer request or workspace switch cancels authority; missing/unusable elements are ignored and
/// scheduling/identity exhaustion reports a notice.
pub(super) fn focus_region(
    handles: &Ui,
    workspace: Workspace,
    id: &'static str,
) {
    let ui = *handles;
    cancel_focus(&ui);
    let mut issued = None;
    ui.focus.update(|state| issued = state.requests.issue());
    let Some(token) = issued else {
        ui.notice.set("Focus identity exhausted; reopen Studio".into());
        return;
    };
    if let Ok(frame) = request_animation_frame_with_handle(move || {
        if ui.focus.try_with_untracked(|state| state.requests.is_current(token)) != Some(true)
            || ui.workspace.try_with_untracked(WorkspaceState::active) != Some(workspace)
        {
            return;
        }
        ui.focus.update(|state| state.frame = None);
        if let Some(node) = element(id).filter(usable) {
            focus(&node);
            node.scroll_into_view();
        }
    }) {
        ui.focus.update(|state| state.frame = Some(frame));
    } else {
        cancel_focus(&ui);
        ui.notice.set("The browser could not focus the requested panel".into());
    }
}
/// Resolves `target` in `ui`, opens its workspace/group and schedules inspection focus.
/// Stale targets only show a notice; successful channel inspection updates the source-channel tab.
pub(super) fn inspect(
    ui: &Ui,
    target: FieldTarget,
) {
    let resolved = ui.editor.with_untracked(|editor| Registry::resolve(editor, target));
    match resolved {
        Ok(field) => {
            ui.inspection.set(Some(target));
            ui.error_inspection.set(Some(target.inspection()));
            if let TargetOwner::Channel(channel) = target.owner() {
                ui.source_channel.set(channel);
            }
            workspaces::open(ui, field.workspace, field.group);
            schedule_inspection(ui, target.inspection(), Some(target), field.workspace);
        }
        Err(_) => ui.notice.set("Field changed; refresh commands and results".into()),
    }
}
/// Opens exact `target` in `ui`'s Diagnostics workspace after validating its authority.
///
/// Existing JSON is focused preferentially; otherwise schedules read-only detail. Rejected locations show a
/// notice without changing inspection state.
pub(super) fn inspect_location(
    ui: &Ui,
    target: InspectionTarget,
) {
    if ui.editor.with_untracked(|editor| editor.inspect(target).is_ok()) {
        ui.inspection.set(None);
        ui.error_inspection.set(Some(target));
        workspaces::open(ui, Workspace::Diagnostics, GroupId::Files);
        if let Some(handle) = ui
            .editor
            .with_untracked(|editor| editor.json_draft().map(JsonDraft::handle))
        {
            focus_json(ui, handle);
            return;
        }
        schedule_inspection(ui, target, None, Workspace::Diagnostics);
    } else {
        ui.notice.set("Field changed; refresh commands and results".into());
    }
}
/// Schedules focus for `request` in `handles` only while its appearance session, editor authority and Views
/// workspace remain current; opens containing disclosure groups.
///
/// New focus requests cancel it and scheduling/exhaustion failures report a notice.
fn schedule_appearance(
    handles: &Ui,
    request: AppearanceRequest,
) {
    let ui = *handles;
    cancel_focus(&ui);
    let mut issued = None;
    ui.focus.update(|state| issued = state.requests.issue());
    let Some(token) = issued else {
        ui.notice.set("Focus identity exhausted; reopen Studio".into());
        return;
    };
    if let Ok(frame) = request_animation_frame_with_handle(move || {
        if ui.focus.try_with_untracked(|state| state.requests.is_current(token)) != Some(true)
            || ui.workspace.try_with_untracked(WorkspaceState::active) != Some(Workspace::Views)
            || ui.appearance.try_with_untracked(AppearanceSession::request) != Some(Some(request))
        {
            return;
        }
        ui.focus.update(|state| state.frame = None);
        if ui
            .editor
            .try_with_untracked(|editor| editor.appearance_preview(request).is_ok())
            != Some(true)
        {
            return;
        }
        if let Some(node) = element("studio-appearance-preview") {
            let mut parent = node.parent_element();
            while let Some(ancestor) = parent {
                if ancestor.tag_name() == "DETAILS" && ancestor.set_attribute("open", "").is_err() {
                    browser_warning("Could not open settings group");
                }
                parent = ancestor.parent_element();
            }
            if usable(&node) {
                focus(&node);
                node.scroll_into_view();
            }
        }
    }) {
        ui.focus.update(|state| state.frame = Some(frame));
    } else {
        cancel_focus(&ui);
        ui.notice.set("The browser could not schedule appearance focus".into());
    }
}
/// Returns the current appearance source offer in `ui` bound to caller-captured `stamp`.
/// The offer must still be validated before dispatch; this function does not apply it.
pub(super) fn offer(
    ui: &Ui,
    stamp: EditorStamp,
) -> AppearanceOffer {
    ui.appearance
        .with(|session| ui.editor.with(|editor| session.offer(editor, stamp)))
}
/// Closes `request` in `handles` only with matching `captured` appearance authority, then schedules return
/// focus to its surviving scope control/source/tab.
///
/// Stale closure reports a notice; later editor/session/workspace changes invalidate return focus.
pub(super) fn close_appearance(
    handles: &Ui,
    request: AppearanceRequest,
    captured: &AppearanceOffer,
) {
    let ui = *handles;
    let mut closed = Err(PresetError::Stale);
    ui.appearance
        .update(|session| closed = session.close_preview(request, *captured));
    let scope = match closed {
        Ok(scope) => scope,
        Err(error) => {
            ui.notice.set(error.message().into());
            return;
        }
    };
    // Reuse Studio's one focus request/RAF owner after the confirmation's
    // controls disappear. The destination is a fixed surviving scope control
    // for both visible-control and palette invocation.
    cancel_focus(&ui);
    let stamp = ui.editor.with_untracked(Editor::stamp);
    let returned = offer(&ui, stamp);
    let mut issued = None;
    ui.focus.update(|state| issued = state.requests.issue());
    let Some(token) = issued else {
        ui.notice.set("Focus identity exhausted; reopen Studio".into());
        return;
    };
    if let Ok(frame) = request_animation_frame_with_handle(move || {
        if ui.focus.try_with_untracked(|state| state.requests.is_current(token)) != Some(true)
            || ui.workspace.try_with_untracked(WorkspaceState::active) != Some(Workspace::Views)
            || ui.editor.try_with_untracked(Editor::stamp) != Some(stamp)
            || ui
                .appearance
                .try_with_untracked(|session| session.can_return_focus(returned))
                != Some(true)
        {
            return;
        }
        ui.focus.update(|state| state.frame = None);
        if let Some(node) = element(scope.preview_control_id())
            .filter(usable)
            .or_else(|| element("studio-appearance-source").filter(usable))
        {
            focus(&node);
            node.scroll_into_view();
        } else {
            focus_tab(&ui);
        }
    }) {
        ui.focus.update(|state| state.frame = Some(frame));
    } else {
        cancel_focus(&ui);
        ui.notice.set("The browser could not return appearance focus".into());
    }
}
/// Returns a blocking reason for `command` in `ui` at `stamp` with appearance `offer`, or `None` when
/// dispatch is currently allowed.
///
/// Appearance application additionally requires the session offer to remain current.
pub(super) fn availability(
    ui: &Ui,
    command: Command,
    stamp: EditorStamp,
    offer: &AppearanceOffer,
) -> Option<&'static str> {
    if let Command::Export(kind) = command
        && io::Download::Dashboard(kind == ExportFormat::Json).recent(ui)
    {
        return Some("Download already started");
    }
    if matches!(command, Command::Export(_)) && ui.project_store.restoring() {
        return Some("Wait for the saved project to load");
    }
    if matches!(command, Command::ApplyAppearance(_)) && !ui.appearance.with(|session| session.is_current(*offer)) {
        return Some("Appearance source changed; refresh this action");
    }
    ui.editor
        .with(|editor| command.availability_with_appearance(editor, stamp, Some(*offer)))
}
/// Captures fresh editor/source authority in `ui` and dispatches `command`; returns
/// whether dispatch and any appearance staging succeeded, not async export completion.
pub(super) fn execute_current(
    ui: &Ui,
    command: Command,
) -> bool {
    let stamp = ui.editor.with_untracked(Editor::stamp);
    execute(ui, command, stamp, &offer(ui, stamp))
}

/// Executes `command` in `ui` only with current `stamp` and appearance `offer`.
///
/// Returns false with a notice on admission/dispatch/staging failure; true means the effect was dispatched,
/// not that asynchronous export succeeded. Rejected commands preserve import/pointer/draft state. A missing
/// dispatch outcome fails closed.
///
/// # Panics
/// Debug builds assert that the editor admission and synchronous command outcome agree.
pub(super) fn execute(
    ui: &Ui,
    command: Command,
    stamp: EditorStamp,
    offer: &AppearanceOffer,
) -> bool {
    if let Some(reason) = availability(ui, command, stamp, offer) {
        ui.notice.set(reason.into());
        return false;
    }
    // Ui::run retains normal save/latency behavior. The pure dispatch is the
    // authority; a rejected command cannot cancel import/pointer/draft state.
    let mut workspace = ui.workspace.get_untracked();
    let mut outcome = None;
    let admitted = ui.run(|editor| {
        let result = dispatch_with_appearance(editor, &mut workspace, command, stamp, Some(*offer));
        let revision = editor.revision();
        let ok = result.is_ok();
        outcome = Some(result);
        if ok { Ok(revision) } else { Err(EditorError::StaleToken) }
    });
    debug_assert_eq!(
        admitted,
        outcome.as_ref().is_some_and(Result::is_ok),
        "command admission must match dispatch success"
    );
    let Some(dispatched) = outcome else {
        ui.notice.set("Command could not be dispatched.".into());
        return false;
    };
    match dispatched {
        Ok(effect) => {
            match effect {
                CommandEffect::CopiedAppearance(snapshot) => {
                    let mut result = Ok(());
                    ui.appearance.update(|session| result = session.copy(snapshot));
                    match result {
                        Ok(()) => {
                            ui.notice
                                .success("Appearance copied. Choose Copied appearance to use it.".into());
                        }
                        Err(error) => ui.notice.error(error.message().into()),
                    }
                }
                CommandEffect::PreviewAppearance(request) => {
                    let mut result = Ok(());
                    ui.appearance.update(|session| result = session.stage(request, *offer));
                    if let Err(error) = result {
                        ui.notice.set(error.message().into());
                        return false;
                    }
                    workspaces::open(ui, Workspace::Views, GroupId::Appearance);
                    schedule_appearance(ui, request);
                }
                CommandEffect::Navigate(destination_workspace) => workspaces::activate(ui, destination_workspace),
                CommandEffect::Inspect(target) => inspect(ui, target),
                CommandEffect::Changed => {}
                CommandEffect::Export(format) => io::export(ui, format == ExportFormat::Json),
                CommandEffect::OpenJson(handle) => json_editor::focus(ui, handle),
                CommandEffect::RecoverSimulator => controls::recover(ui),
            }
            true
        }
        Err(error) => {
            ui.notice.set(error.message());
            false
        }
    }
}
/// Returns whether `event` targets an input/select/textarea or inherited editable HTML.
/// Missing/non-element targets conservatively suppress editing shortcuts.
fn editable(event: &web_sys::KeyboardEvent) -> bool {
    let Some(target) = event
        .target()
        .and_then(|element| element.dyn_into::<web_sys::Element>().ok())
    else {
        return true;
    };
    if target.closest("input, textarea, select").ok().flatten().is_some() {
        return true;
    }
    // isContentEditable respects inherited true and explicit false boundaries.
    let mut node = Some(target);
    while let Some(element) = node {
        if let Some(html) = element.dyn_ref::<web_sys::HtmlElement>() {
            return html.is_content_editable();
        }
        node = element.parent_element();
    }
    false
}
/// Returns `input`'s value only if its JS length is at most 128 UTF-16 code units;
/// reflection/type/conversion failures return `None`.
///
/// The query model separately enforces 128 UTF-8 bytes after this preallocation bound.
fn search_text(input: &web_sys::HtmlInputElement) -> Option<String> {
    // Check JS string length before copying it into Rust. A paste of arbitrary
    // size is rejected without allocating that entire DOM value in the model.
    let value = Reflect::get(input.as_ref(), &"value".into()).ok()?;
    if !value.is_string() {
        return None;
    }
    let text: js_sys::JsString = value.unchecked_into();
    if text.length() > 128 {
        return None;
    }
    text.as_string()
}

#[derive(Clone, Copy)]
/// Owner-local native modal, checked session lifetime and return-focus destination.
struct Palette {
    /// Native dialog element, absent until mounted or after teardown.
    dialog: NodeRef<html::Dialog>,
    /// Bounded query input focused after successful modal opening.
    search: NodeRef<html::Input>,
    /// Studio-owned open state used to ignore duplicate queued native close events.
    active: RwSignal<bool>,
    /// Checked modal session issuer; exhaustion prevents reopening.
    sessions: StoredValue<FocusRequests>,
    /// Original focus destination; local browser reference cleared on closure/failure.
    invoker: StoredValue<Option<web_sys::HtmlElement>, LocalStorage>,
}
impl Palette {
    /// Returns the mounted native dialog, or `None` after disposal or type mismatch.
    fn native(self) -> Option<web_sys::HtmlDialogElement> {
        let node = self.dialog.try_get_untracked().flatten()?;
        (*node).clone().dyn_into().ok()
    }

    /// Opens the modal for `ui` once, cancelling pending field focus and remembering
    /// the active invoker. Missing dialog, session exhaustion or showModal failure
    /// reports a notice; successful opening focuses the search input if mounted.
    fn open(
        self,
        ui: &Ui,
    ) {
        if self.active.get_untracked() {
            return;
        }
        let Some(dialog) = self.native() else {
            ui.notice.set("Command dialog is unavailable".into());
            return;
        };
        let mut session = None;
        self.sessions.update_value(|palette| session = palette.issue());
        if session.is_none() {
            ui.notice.set("Command dialog identity exhausted".into());
            return;
        }
        cancel_focus(ui);
        self.invoker.set_value(
            web_sys::window()
                .and_then(|window| window.document())
                .and_then(|document| document.active_element())
                .and_then(|element| element.dyn_into().ok()),
        );
        if dialog.show_modal().is_ok() {
            self.active.set(true);
            if let Some(search) = self.search.get_untracked()
                && search.focus().is_err()
            {
                browser_warning("Browser focus unavailable");
            }
        } else {
            self.sessions.update_value(FocusRequests::cancel);
            self.invoker.set_value(None);
            ui.notice.set("The browser could not open the command dialog".into());
        }
    }

    /// Closes the active modal in `ui`, invalidates its session/focus and restores
    /// a usable invoker or active workspace tab. Duplicate native close events do nothing.
    fn close(
        self,
        ui: &Ui,
    ) {
        // Native close events are queued: a duplicate close after activation
        // must not cancel the new Studio-owned destination focus request.
        if !self.active.get_untracked() {
            return;
        }
        self.sessions.update_value(FocusRequests::cancel);
        cancel_focus(ui);
        self.active.set(false);
        if let Some(dialog) = self.native() {
            dialog.close();
        }
        let invoker = self.invoker.get_value();
        self.invoker.set_value(None);
        if let Some(previous_focus) = invoker.filter(usable) {
            focus(&previous_focus);
        } else {
            focus_tab(ui);
        }
    }
}

/// Private `CommandPalette` builder and its mount call.
// CLIPPY-LOCAL V192 — CommandPalette has both inherent and Leptos trait builder methods.
#[expect(
    clippy::same_name_method,
    reason = "CommandPalette has both inherent and Leptos trait builder methods"
)]
// CLIPPY-LOCAL V193 — TypedBuilder emits an uninhabited missing-prop marker for CommandPalette.
#[expect(
    clippy::empty_enums,
    reason = "TypedBuilder emits an uninhabited missing-prop marker for CommandPalette"
)]
// CLIPPY-LOCAL V194 — Leptos rebinds the CommandPalette props while unpacking the generated builder.
#[expect(
    clippy::shadow_reuse,
    reason = "Leptos rebinds the CommandPalette props while unpacking the generated builder"
)]
mod command_palette_view {
    use super::*;
    /// Returns `ui`'s native modal command/field search and installs keyboard shortcuts.
    /// Queries retain their last valid value above 128 UTF-8 bytes; commands/field results
    /// capture authority and revalidate on activation. Cleanup removes the listener,
    /// cancels owned focus and closes the modal without dispatching editor actions.
    #[component]
    fn CommandPalette(
        /// Shared registry navigation, command authority and deferred-focus owner.
        ui: Ui
    ) -> impl IntoView {
        let palette = Palette {
            dialog: NodeRef::new(),
            search: NodeRef::new(),
            active: RwSignal::new(false),
            sessions: StoredValue::new(FocusRequests::default()),
            invoker: StoredValue::new_local(None),
        };
        let query = RwSignal::new(String::new());
        let bounded_query = StoredValue::new(SearchQuery::default());
        let query_notice = RwSignal::new(String::new());
        let listener = window_event_listener(ev::keydown, move |event| {
            if event.default_prevented() {
                return;
            }
            let Some(action) = shortcut_action(
                &event.key(),
                ShortcutModifiers {
                    primary: event.ctrl_key() || event.meta_key(),
                    shift: event.shift_key(),
                    alt: event.alt_key(),
                },
                ShortcutContext {
                    repeat: event.repeat(),
                    composing: event.is_composing(),
                    editable: editable(&event),
                },
            ) else {
                return;
            };
            if action == ShortcutAction::Palette {
                event.prevent_default();
                palette.open(&ui);
                return;
            }
            if !palette.active.get_untracked() {
                let command = if action == ShortcutAction::Undo {
                    Command::Undo
                } else {
                    Command::Redo
                };
                let stamp = ui.editor.with_untracked(Editor::stamp);
                if ui
                    .editor
                    .with_untracked(|editor| command.availability(editor, stamp).is_none())
                {
                    event.prevent_default();
                    ui.confirm_feedback(execute(&ui, command, stamp, &offer(&ui, stamp)));
                }
            }
        });
        on_cleanup(move || {
            listener.remove();
            cancel_focus(&ui);
            palette.sessions.update_value(FocusRequests::cancel);
            if let Some(dialog) = palette.native() {
                dialog.close();
            }
        });
        // CLIPPY-LOCAL V013 — The view macro qualifies its generated HTML paths.
        #[expect(
            clippy::absolute_paths,
            reason = "Leptos emits absolute element constructors for CommandPalette (7 tags)"
        )]
        {
            view! {
                    <button id="studio-command-launcher" aria-haspopup="dialog" aria-controls="studio-command-dialog" on:click=move |_|palette.open(&ui)>"Find / Commands"<small>"Ctrl / ⌘ K"</small></button>
                    <dialog node_ref=palette.dialog id="studio-command-dialog" class="command-dialog" aria-labelledby="studio-command-title"
                        on:cancel=move |event: web_sys::Event|{event.prevent_default();palette.close(&ui);}
                        on:close=move |_|{if palette.native().is_none_or(|dialog|!dialog.open()){palette.close(&ui);}}
                        on:keydown=move |event|{if event.key()=="Escape"{event.stop_propagation();}}>
                        <div class="command-heading"><h2 id="studio-command-title">"Find settings and commands"</h2><button aria-label="Close command palette" on:click=move |_|palette.close(&ui)>"\u{d7} Close"</button></div>
                        <label for="studio-command-search">"Search fields, labels, sensors or actions"</label>
                        <input node_ref=palette.search id="studio-command-search" type="search" autocomplete="off" autofocus=true
                            prop:value=move ||query.get() on:input=move |_| {
                                let text=palette.search.get_untracked().and_then(|input|search_text(&input));
                                if let Some(candidate)=text && bounded_query.try_update_value(|current|current.set(&candidate).is_ok())==Some(true) {
                                    query.set(candidate);
                                    query_notice.set(String::new());
                                }
                                else {if let Some(search)=palette.search.get_untracked(){search.set_value(&query.get_untracked());}query_notice.set("Search is limited to 128 UTF-8 bytes; previous query retained".into());}
                            }/>
                        <p role="status" hidden=move ||query_notice.get().is_empty()>{move ||query_notice.get()}</p>
                        <div class="command-results">
                            <h3>"Commands"</h3>
                            {move || {
                                let search_filter=query.get().to_lowercase();
                                ui.editor.with(|editor| {
                                    let stamp=editor.stamp();
                                    Command::inventory(editor).into_iter().filter(|command|search_filter.split_whitespace().all(|token|command.label().to_lowercase().contains(token)))
                                        .map(|command| {let source=offer(&ui,stamp); {
            // CLIPPY-LOCAL V014 — The view macro qualifies its generated HTML paths.
            #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for CommandPalette (3 tags)")]
            { view!{<button class="command-result" disabled=move ||availability(&ui,command,stamp,&source).is_some()
                                            on:click=move |_|{if availability(&ui,command,stamp,&source).is_none(){palette.close(&ui);ui.confirm_feedback(execute(&ui,command,stamp,&source));}else{ui.notice.set("Command changed; refresh commands and results".into());}}>
                                            <span>{command.label()}</span><small>{move ||availability(&ui,command,stamp,&source).unwrap_or("Ready")}</small></button>} }
            }}).collect_view()
                                })
                            }}
                            <h3>"Settings"</h3>
                            {move ||ui.editor.with(|editor| {
                                match Registry::search(editor,&query.get()) {
                                    Ok(page)=> {
                                        let stamp=editor.stamp();
                                        let omitted=page.omitted;
                                        let rows=page.results.into_iter().map(|target| {
                                            let descriptor=Registry::descriptor(target.key());
                                            let context=Registry::search_context(editor,target).unwrap_or_else(|_|"Field changed".into());
                                            let reason=Registry::resolve(editor,target).ok().and_then(|resolved|resolved.capability.reason()).unwrap_or("Inspect setting");
                                            // CLIPPY-LOCAL V015 — The view macro qualifies its generated HTML paths.
            #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for CommandPalette (4 tags)")]
            { view!{<button class="command-result" disabled=move ||ui.editor.with(|candidate_editor|Command::Find(target).availability(candidate_editor,stamp).is_some())
                                                on:click=move |_|{palette.close(&ui);ui.confirm_feedback(execute(&ui,Command::Find(target),stamp,&offer(&ui,stamp)));}>
                                                <span>{descriptor.label}</span><small>{format!("{} / {} · {context}",descriptor.workspace.label(),descriptor.group.label())}</small><small>{reason}</small></button>} }
                                        }).collect_view();
                                        {
            // CLIPPY-LOCAL V016 — The view macro qualifies its generated HTML paths.
            #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for CommandPalette (2 tags)")]
            { view!{<div>{rows}<p class="hint">{if omitted>0{format!("{omitted} more settings; refine the search")}else{"All matching settings shown".into()}}</p></div>} }
            }.into_any()
                                    },
                                    Err(_)=>{
            // CLIPPY-LOCAL V017 — The view macro qualifies its generated HTML paths.
            #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for CommandPalette (1 tag)")]
            { view!{<p>"Fields changed; refresh the search"</p>} }
            }.into_any(),
                                }
                            })}
                        </div>
                    </dialog>
                }
        }
    }

    /// Return the `CommandPalette` view with `ui` bound to this mount.
    pub(in super::super) fn command_palette(ui: &Ui) -> impl IntoView + use<> {
        view! { <CommandPalette ui=*ui/> }
    }
}
pub(super) use self::command_palette_view::command_palette;
