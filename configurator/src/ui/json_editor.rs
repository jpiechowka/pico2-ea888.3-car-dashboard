//! One mounted textarea for the Editor-owned draft; browser undo remains native.
use core::time::Duration;

use dashboard_configurator::json_diff::{DiffKind, DiffReport, ValueSummary, diff_configs};
use dashboard_configurator::json_draft::{JsonPhase, JsonPreviewProof, JsonProjection, JsonState};
use dashboard_configurator::json_input::JsonDraft;
use leptos::html;

use super::{
    AriaAttributes as _,
    Category,
    ClassAttribute as _,
    CollectView as _,
    Editor,
    EditorError,
    Effect,
    ElementChild as _,
    Get as _,
    GetUntracked as _,
    GetValue as _,
    GlobalAttributes as _,
    GroupId,
    IntoView,
    JsonDraftHandle,
    JsonParseToken,
    MAX_JSON_BYTES,
    Memo,
    NodeRef,
    NodeRefAttribute as _,
    Notice,
    OnAttribute as _,
    PropAttribute as _,
    RwSignal,
    Set as _,
    SetValue as _,
    StoredValue,
    TimeoutHandle,
    Track as _,
    Ui,
    Update as _,
    UpdateValue as _,
    With as _,
    WithUntracked as _,
    WithValue as _,
    Workspace,
    browser_warning,
    command_palette,
    component,
    error_text,
    event_target_checked,
    on_cleanup,
    set_timeout_with_handle,
    view,
    workspaces,
};

#[derive(Clone, Copy)]
/// Browser-owned textarea/cache/timer handles; the editor alone owns draft text and authority.
pub(super) struct State {
    /// Single mounted textarea retained to preserve native undo across reactive updates.
    area: NodeRef<html::Textarea>,
    /// Exact projection/parse token plus optional 250 ms timer; a missing handle
    /// retains authority for explicit Apply after browser scheduling failure.
    timer: StoredValue<Option<(JsonProjection, JsonParseToken, Option<TimeoutHandle>)>>,
    /// Draft identity currently represented by the mounted textarea.
    binding: StoredValue<Option<JsonDraftHandle>>,
    /// Last pre-input selection/scroll snapshot for rejected input restoration.
    caret: StoredValue<Caret>,
    /// Local browser/admission error, separate from editor syntax/semantic diagnostics.
    error: RwSignal<String>,
    /// Shared immutable proof cached only for an exact current projection.
    proof: StoredValue<Option<JsonPreviewProof>>,
    /// JSON projection whose canvas pixels were published; absent before successful drawing.
    pixels: RwSignal<Option<JsonProjection>>,
}
#[derive(Clone, Copy, Default)]
/// Browser selection snapshot applicable only to its captured draft identity.
struct Caret {
    /// Draft bound when selection was captured; absence cannot restore a live draft.
    handle: Option<JsonDraftHandle>,
    /// Selection start in DOM UTF-16 code units; unreadable selection defaults to zero.
    start: u32,
    /// Selection end in DOM UTF-16 code units.
    end: u32,
    /// Browser selection direction: forward, backward or none.
    direction: &'static str,
    /// Textarea vertical scroll offset in CSS pixels.
    scroll: i32,
}
impl State {
    /// Return whether inspection pixels are published, without subscribing.
    pub(super) fn has_pixels(self) -> bool { self.pixels.get_untracked().is_some() }

    /// Bind the completed canvas to `projection`, or clear the inspection identity.
    pub(super) fn publish_pixels(
        self,
        projection: Option<JsonProjection>,
    ) {
        self.pixels.set(projection);
    }

    /// Returns empty owner-local handles, no timer/draft/proof and no published JSON pixels.
    pub(super) fn new() -> Self {
        Self {
            area: NodeRef::new(),
            timer: StoredValue::new(None),
            binding: StoredValue::new(None),
            caret: StoredValue::new(Caret::default()),
            error: RwSignal::new(String::new()),
            proof: StoredValue::new(None),
            pixels: RwSignal::new(None),
        }
    }

    /// Run `render` on the exact immutable proof for `editor`'s draft and return its output.
    ///
    /// The draw cache cannot change the accepted or editable configuration.
    ///
    /// # Errors
    /// Reject missing drafts or unavailable proofs before rendering.
    pub(super) fn with_candidate<T>(
        self,
        editor: &Editor,
        render: impl FnOnce(&JsonPreviewProof) -> T,
    ) -> Result<T, EditorError> {
        let draft = editor.json_draft().ok_or(EditorError::StaleToken)?;
        let projection = draft.projection();
        if !self.proof.with_value(|proof| {
            proof
                .as_ref()
                .is_some_and(|current_proof| current_proof.projection() == projection)
        }) {
            self.proof.set_value(Some(draft.preview_proof()?));
        }
        self.proof.with_value(|proof| {
            proof
                .as_ref()
                .filter(|current| current.projection() == projection)
                .map(render)
                .ok_or(EditorError::StaleToken)
        })
    }

    /// Removes parse authority and clears its timer if installed; disposed storage is ignored.
    fn cancel(self) {
        self.timer.update_value(|timer| {
            if let Some((_, _, Some(handle))) = timer.take() {
                handle.clear();
            }
        });
    }

    /// Captures mounted textarea selection/scroll before input; selection API failures
    /// fall back to zero offsets and no direction. Missing textarea leaves the old snapshot.
    fn remember(self) {
        let Some(area) = self.area.get_untracked() else {
            return;
        };
        let direction = match area.selection_direction().ok().flatten().as_deref() {
            Some("backward") => "backward",
            Some("forward") => "forward",
            _ => "none",
        };
        self.caret.set_value(Caret {
            handle: self.binding.get_value(),
            start: area.selection_start().ok().flatten().unwrap_or(0),
            end: area.selection_end().ok().flatten().unwrap_or(0),
            direction,
            scroll: area.scroll_top(),
        });
    }

    /// Replaces mounted textarea text from `ui`'s current draft and restores selection/scroll
    /// only for the same captured draft handle; unavailable nodes/drafts are ignored.
    fn restore(
        self,
        ui: &Ui,
    ) {
        let Some(area) = self.area.get_untracked() else {
            return;
        };
        let caret = self.caret.get_value();
        ui.editor.with_untracked(|editor| {
            if let Some(draft) = editor.json_draft() {
                area.set_value(draft.text());
                if caret.handle == Some(draft.handle()) {
                    if area
                        .set_selection_range_with_direction(caret.start, caret.end, caret.direction)
                        .is_err()
                    {
                        browser_warning("Text selection unavailable");
                    }
                    area.set_scroll_top(caret.scroll);
                }
            }
        });
    }
}

/// Returns `ui`'s current draft projection, or `None` without a draft; subscribes to editor changes.
pub(super) fn projection(ui: &Ui) -> Option<JsonProjection> {
    ui.editor.with(|editor| editor.json_draft().map(JsonDraft::projection))
}
/// Returns `ui`'s current JSON phase label, or an empty string without a draft.
pub(super) fn label(ui: &Ui) -> &'static str {
    projection(ui).map_or("", |current_projection| current_projection.phase().label())
}

/// Opens/reuses an editor-owned JSON draft in `ui` and focuses it; admission errors show a notice.
pub(super) fn open(ui: &Ui) {
    let mut outcome = Err(EditorError::StaleToken);
    ui.editor.update(|editor| outcome = editor.open_json());
    match outcome {
        Ok(handle) => focus(ui, handle),
        Err(error) => ui.notice.set(error_text(error)),
    }
}
/// Opens Diagnostics/Files in `ui` and schedules focus guarded by exact draft `handle`.
pub(super) fn focus(
    ui: &Ui,
    handle: JsonDraftHandle,
) {
    workspaces::open(ui, Workspace::Diagnostics, GroupId::Files);
    command_palette::focus_json(ui, handle);
}

/// Admits the mounted text into `handles`' exact bound draft, rejecting oversized UTF-16 length before
/// copying and enforcing UTF-8 bounds in the reducer.
///
/// Rejection restores text/selection; success replaces a 250 ms parse timer. Scheduling failure retains the
/// admitted token for Apply; stale/disposed callbacks do nothing.
fn input(handles: &Ui) {
    let ui = *handles;
    let state = ui.json;
    let Some(area) = state.area.get_untracked() else {
        return;
    };
    let Some(handle) = state.binding.get_value() else {
        return;
    };
    // A native code-unit precheck bounds the temporary UTF-8 bridge allocation.
    if usize::try_from(area.text_length()).map_or(true, |length| length > MAX_JSON_BYTES) {
        state.restore(&ui);
        state
            .error
            .set("JSON is limited to 128 KiB of UTF-8. Previous text and selection retained.".into());
        return;
    }
    let text = area.value();
    let mut outcome = Err(EditorError::StaleToken);
    ui.editor.update(|editor| outcome = editor.set_json_text(handle, text));
    let token = match outcome {
        Ok(token) => token,
        Err(error) => {
            state.restore(&ui);
            state.error.set(if error == EditorError::JsonTooLong {
                "JSON is limited to 128 KiB of UTF-8. Previous text and selection retained.".into()
            } else {
                error_text(error)
            });
            return;
        }
    };
    state.error.set(String::new());
    state.cancel();
    let Some(identity) = projection(&ui) else {
        state.error.set(error_text(EditorError::StaleToken));
        return;
    };
    if let Ok(timer) = set_timeout_with_handle(
        move || {
            if state
                .timer
                .try_with_value(|timer| timer.as_ref().is_some_and(|pending| pending.1 == token))
                != Some(true)
            {
                return;
            }
            let mut result = Err(EditorError::StaleToken);
            if ui
                .editor
                .try_update(|editor| result = editor.finish_json_parse(token))
                .is_none()
            {
                return;
            }
            // Callback authority is the original parse token, even after cancellation.
            if result.is_ok() {
                state.timer.set_value(None);
            }
        },
        Duration::from_millis(250),
    ) {
        state.timer.set_value(Some((identity, token, Some(timer))));
    } else {
        // Retain the original admitted token for explicit synchronous Apply.
        state.timer.set_value(Some((identity, token, None)));
        state.error.set(
            "Parsing could not be scheduled. Apply validates the current text; editing retries scheduling.".into(),
        );
    }
}

/// Parses any retained pending token and applies `ui`'s exact current JSON as one undo entry.
///
/// Failure preserves the draft and reports its error; success clears timer, local error and inspection and
/// emits an accepted-apply event.
fn apply(ui: &Ui) {
    if let Some(token) = ui
        .json
        .timer
        .with_value(|timer| timer.as_ref().map(|pending| pending.1))
    {
        let mut parsed = Err(EditorError::StaleToken);
        ui.editor.update(|editor| parsed = editor.finish_json_parse(token));
        if let Err(error) = parsed {
            ui.notice.set(error_text(error));
            return;
        }
    }
    // The reducer reparses and validates the exact current owned text.
    if ui.run(Editor::apply_json) {
        ui.json.cancel();
        ui.json.error.set(String::new());
        ui.inspection.set(None);
        ui.error_inspection.set(None);
        ui.event(&Notice::info(
            Category::Editor,
            "json.applied",
            None,
            "JSON applied as one accepted undo entry",
        ));
    }
}
/// Cancels `ui`'s parse timer, requests draft discard and clears local error/inspection.
/// Emits a discard event even if no draft exists; accepted configuration stays unchanged.
fn discard(ui: &Ui) {
    ui.json.cancel();
    match ui.editor.try_update(Editor::discard_json) {
        Some(Ok(())) => {}
        Some(Err(error)) => {
            ui.json.error.set(error_text(error));
            return;
        }
        None => return,
    }
    ui.json.error.set(String::new());
    ui.inspection.set(None);
    ui.error_inspection.set(None);
    ui.event(&Notice::info(
        Category::Editor,
        "json.discarded",
        None,
        "JSON draft discarded; accepted configuration retained",
    ));
}

/// Returns display rows for bounded `report`, labelling pointer sides, ambiguity,
/// missing values and truncated summaries; omitted differences remain an explicit count.
fn diff_view(report: DiffReport) -> impl IntoView {
    let omitted = report.omitted;
    let count = report.changes.len();
    // CLIPPY-LOCAL V087 — The view macro qualifies its generated HTML paths.
    #[expect(
        clippy::absolute_paths,
        reason = "Leptos emits absolute element constructors for diff_view (2 tags)"
    )]
    {
        view! {
                <p class="hint">{format!("{count} retained changed paths · {omitted} omitted. Each pointer is labelled accepted or candidate JSON. IDs are labels only.")}</p>
                <ol class="json-diff">{report.changes.into_iter().map(|entry| {
                    let kind = match entry.kind { DiffKind::Added=>"Added", DiffKind::Removed=>"Removed", DiffKind::Changed=>"Changed", DiffKind::Reordered=>"Reordered", DiffKind::Ambiguous=>"Ambiguous (array index)" };
                    let pointer_side = entry.pointer_side().label();
                    let value = |summary: Option<ValueSummary>| summary.map_or_else(|| "Absent".into(), |part|format!("{}{}",part.text,if part.truncated{" \u{2026} [truncated]"}else{""}));
                    // CLIPPY-LOCAL V088 — The view macro qualifies its generated HTML paths.
        #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for diff_view (9 tags)")]
        { view! { <li><strong>{kind}</strong><small>{pointer_side}</small><code>{entry.pointer}</code><small>{entry.object_label}</small><div><span>"Before: "</span><code>{value(entry.before)}</code></div><div><span>"After: "</span><code>{value(entry.after)}</code></div></li> } }
                }).collect_view()}</ol>
            }
    }
}

/// Private `JsonEditor` builder and its mount call.
// CLIPPY-LOCAL V261 — JsonEditor has both inherent and Leptos trait builder methods.
#[expect(
    clippy::same_name_method,
    reason = "JsonEditor has both inherent and Leptos trait builder methods"
)]
// CLIPPY-LOCAL V262 — TypedBuilder emits an uninhabited missing-prop marker for JsonEditor.
#[expect(
    clippy::empty_enums,
    reason = "TypedBuilder emits an uninhabited missing-prop marker for JsonEditor"
)]
// CLIPPY-LOCAL V263 — Leptos rebinds the JsonEditor props while unpacking the generated builder.
#[expect(
    clippy::shadow_reuse,
    reason = "Leptos rebinds the JsonEditor props while unpacking the generated builder"
)]
mod json_editor_view {
    use super::*;
    /// Returns `ui`'s single retained textarea, parse diagnostics, Apply/Discard and
    /// bounded structural diff. Reactive updates invalidate stale proof/timers and rewrite
    /// DOM text only when needed, preserving native undo during ordinary input. Cleanup
    /// cancels the timer; phase logging excludes keystrokes and document payloads.
    #[component]
    fn JsonEditor(
        /// Shared JSON draft, parser scheduling and read-only inspection state.
        ui: Ui
    ) -> impl IntoView {
        let state = ui.json;
        let wrap_lines = RwSignal::new(true);
        let key = Memo::new(move |_| projection(&ui));
        let last_phase = StoredValue::new(None::<JsonPhase>);
        let effect = Effect::new(move |_| {
            let current = key.get();
            let Some(area) = state.area.get() else {
                return;
            };
            let phase = current.map(JsonProjection::phase);
            if state.proof.with_value(|proof| {
                proof
                    .as_ref()
                    .is_some_and(|current_proof| Some(current_proof.projection()) != current)
            }) {
                state.proof.set_value(None);
            }
            // Per-state transition summaries, never keystrokes or full document text.
            if phase != Some(JsonPhase::Pending) && last_phase.get_value() != phase {
                last_phase.set_value(phase);
                if let Some(candidate_phase) =
                    phase.filter(|current_phase| !matches!(current_phase, JsonPhase::Clean | JsonPhase::Pending))
                {
                    ui.event(&Notice::info(
                        Category::Editor,
                        "json.parse-state",
                        None,
                        candidate_phase.label(),
                    ));
                }
            }
            if state
                .timer
                .with_value(|timer| timer.as_ref().is_some_and(|pending| Some(pending.0) != current))
            {
                state.cancel();
            }
            ui.editor.with_untracked(|editor| {
                let draft = editor.json_draft();
                if state.binding.get_value() != draft.map(JsonDraft::handle) {
                    state.error.set(String::new());
                    state.caret.set_value(Caret::default());
                }
                state.binding.set_value(draft.map(JsonDraft::handle));
                if let Some(current_draft) = draft {
                    // Normal input already updated the native value: no rewrite/undo history.
                    if usize::try_from(area.text_length()).map_or(true, |length| length > MAX_JSON_BYTES)
                        || area.value() != current_draft.text()
                    {
                        area.set_value(current_draft.text());
                    }
                }
            });
        });
        on_cleanup(move || effect.stop());
        on_cleanup(move || state.cancel());
        let diff = Memo::new(move |_| {
            key.track();
            ui.editor.with_untracked(|editor| {
                match editor.json_draft().map(|draft| draft.state()) {
                    Some(JsonState::Candidate { config, report: _ }) => {
                        diff_configs(editor.preview().config(), config).ok()
                    }
                    _ => None,
                }
            })
        });
        // CLIPPY-LOCAL V089 — The view macro qualifies its generated HTML paths.
        #[expect(
            clippy::absolute_paths,
            reason = "Leptos emits absolute element constructors for JsonEditor (13 tags)"
        )]
        {
            view! {
                <section class="json-editor" aria-label="Owned JSON editor">
                    <button id="studio-open-json" on:click=move |_|open(&ui)>"Open JSON"</button>
                    <div hidden=move ||key.get().is_none()>
                        <h3>"Configuration JSON"</h3>
                        <p id="studio-json-state" role="status">{move ||label(&ui)}</p>
                        <label for="studio-json-text">"Current version JSON · 128 KiB UTF-8 maximum"</label>
                        <label class="json-wrap-option"><input type="checkbox" prop:checked=move ||wrap_lines.get() on:change=move |event|wrap_lines.set(event_target_checked(&event))/>"Wrap long lines for reading"</label>
                        <textarea id="studio-json-text" node_ref=state.area class:wrap-lines=move ||wrap_lines.get() rows="16" spellcheck="false" autocomplete="off" aria-describedby="studio-json-state studio-json-errors" readonly=move ||ui.editor.with(|editor|editor.json_draft().is_none_or(JsonDraft::is_read_only))
                            on:beforeinput=move |_|state.remember() on:select=move |_|state.remember() on:input=move |_|input(&ui)></textarea>
                        <p id="studio-json-errors" class="control-error" role="status">{move ||ui.editor.with(|editor|match editor.json_draft().map(|draft|draft.state()){Some(JsonState::SyntaxError{message,line: _, column: _})=>message.to_owned(),Some(JsonState::Candidate{report,config: _}) if !report.issues.is_empty()=>format!("{} semantic issues shown · {} omitted. Repair or Discard before applying.",report.issues.len(),report.omitted),_=>String::new()})}</p>
                        <p class="control-error" role="alert" hidden=move ||state.error.get().is_empty()>{move ||state.error.get()}</p>
                        <div class="json-actions"><button class="primary" id="studio-json-apply" disabled=move ||key.get().is_none_or(|projection|!matches!(projection.phase(),JsonPhase::ValidUnapplied|JsonPhase::Pending)) on:click=move |_|apply(&ui)>"Apply JSON"</button><button id="studio-json-discard" on:click=move |_|discard(&ui)>"Discard JSON"</button></div>
                        <p class="hint">"Typing keeps accepted configuration and undo history intact. Apply or Discard to unlock visual edits, saving and export. Ctrl / Cmd + Z edits this textarea. Use Import for legacy files."</p>
                        <details><summary>"Structural diff against accepted configuration"</summary>{move ||diff.get().map(diff_view)}</details>
                    </div>
                </section>
            }
        }
    }

    /// Return the `JsonEditor` view with `ui` bound to this mount.
    pub(in super::super) fn json_editor(ui: &Ui) -> impl IntoView + use<> {
        view! { <JsonEditor ui=*ui/> }
    }
}
pub(super) use self::json_editor_view::json_editor;
