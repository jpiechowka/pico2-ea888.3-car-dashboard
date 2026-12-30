//! One persistent bounded store, rendered as Leptos text nodes.
use dashboard_configurator::event_adapters::{
    ConsoleSink,
    PauseState,
    TransferFailure,
    checked_wall_clock,
    emit,
    transfer_failure,
};
use dashboard_configurator::events::{ConsoleDisposition, DiagnosticCount, EventFilter, EventStatus, Severity};
use js_sys::Reflect;
use leptos::html;
use num_traits::ToPrimitive as _;
use wasm_bindgen_futures::{JsFuture, spawn_local};

use super::feedback::{self, Availability};
use super::{
    AriaAttributes as _,
    Category,
    ClassAttribute as _,
    CollectView as _,
    Effect,
    ElementChild as _,
    EventStore,
    For,
    Get as _,
    GetUntracked as _,
    GetValue as _,
    GlobalAttributes as _,
    IntoView,
    IsDisposed as _,
    JsCast as _,
    NodeRef,
    NodeRefAttribute as _,
    Notice,
    OnAttribute as _,
    PropAttribute as _,
    RwSignal,
    Set as _,
    SetValue as _,
    StoredValue,
    Track as _,
    Ui,
    Update as _,
    UpdateValue as _,
    With as _,
    WithUntracked as _,
    Workspace,
    WorkspaceState,
    component,
    console,
    event_target,
    event_target_checked,
    event_target_value,
    io,
    now,
    on_cleanup,
    relay,
    request_animation_frame_with_handle,
    view,
};

/// Browser console adapter with bounded accepted-editor context captured at event production.
struct BrowserConsole {
    /// Accepted editor revision, excluding unapplied candidate changes.
    revision: u64,
    /// Active workspace when the event was recorded.
    workspace: Workspace,
}
// The pinned web-sys write_text binding returns a Promise but does not catch a
// synchronous host exception. Keep the same Clipboard API with a caught call.
#[wasm_bindgen::prelude::wasm_bindgen]
extern "C" {
    /// Clipboard API binding catching synchronous host exceptions as well as returning its promise.
    /// See the [Clipboard API draft](https://www.w3.org/TR/clipboard-apis/#dom-clipboard-writetext).
    #[wasm_bindgen::prelude::wasm_bindgen(extends=web_sys::Clipboard,js_name=Clipboard)]
    type ClipboardWriter;
    #[wasm_bindgen::prelude::wasm_bindgen(method,catch,js_name=writeText)]
    /// Starts writing `text` through `this` clipboard; returns its completion promise or synchronous host exception.
    fn write_text(
        this: &ClipboardWriter,
        text: &str,
    ) -> Result<js_sys::Promise, wasm_bindgen::JsValue>;
}
impl ConsoleSink for BrowserConsole {
    /// Emits `text` with `severity` styling and captured workspace/revision; constant console format prevents `%`
    /// injection.
    fn write(
        &mut self,
        severity: Severity,
        text: &str,
    ) {
        let value = wasm_bindgen::JsValue::from_str(&format!(
            "[workspace={} accepted-revision={}] {text}",
            self.workspace.label(),
            self.revision
        ));
        // Constant formatting prevents message '%' sequences becoming directives.
        let format = wasm_bindgen::JsValue::from_str("%c%s");
        let style = wasm_bindgen::JsValue::from_str(match severity {
            Severity::Error => "color:#ff5975;font-weight:600",
            Severity::Warn => "color:#e5aa45;font-weight:600",
            Severity::Info => "color:#51b69d",
            Severity::Debug | Severity::Trace => "color:#8b9dc3",
        });
        match severity {
            Severity::Error => console::error_3(&format, &style, &value),
            Severity::Warn => console::warn_3(&format, &style, &value),
            Severity::Debug | Severity::Trace => console::debug_3(&format, &style, &value),
            Severity::Info => console::info_3(&format, &style, &value),
        }
    }
}

/// Records sanitized `notice` in `ui`'s bounded local store with checked wall/monotonic timestamps.
///
/// Applies console policy and offers newly emitted events to the optional relay; exhaustion reports a
/// bounded notice. Disposed signals are ignored; this does not log raw browser exceptions or recursively
/// report relay failures.
pub(super) fn record(
    ui: &Ui,
    notice: &Notice,
) {
    let elapsed = (now() - ui.mount_started).floor().to_u64().unwrap_or_default();
    let wall = checked_wall_clock(js_sys::Date::now());
    let mut outcome = Ok(());
    let mut relay_event = None;
    let mut console = BrowserConsole {
        revision: ui.editor.with_untracked(|editor| editor.accepted_revision().get()),
        workspace: ui.workspace.with_untracked(WorkspaceState::active),
    };
    let enabled = ui.console_enabled.try_get_untracked().unwrap_or(false);
    if ui.events.try_with_untracked(EventStore::status) != Some(EventStatus::Accepting) {
        if !ui.notice.is_disposed() {
            ui.notice
                .set("Diagnostics recording stopped: sequence exhausted".into());
        }
        return;
    }
    ui.events.update(|store| {
        outcome = emit(store, &mut console, enabled, notice.input(elapsed, wall)).map(|result| {
            if result.console == ConsoleDisposition::Emit {
                relay_event = store.get(result.seq).cloned();
            }
        });
    });
    if let Some(event) = relay_event {
        relay::offer(ui, &event);
    }
    if outcome.is_err() && !ui.notice.is_disposed() {
        ui.notice
            .set("Diagnostics identity exhausted or event tag invalid; recording stopped".into());
    }
}

/// Returns decimal `count`, adding an inexactness suffix only after actual saturation.
fn count(count: DiagnosticCount) -> String {
    format!("{}{}", count.value, if count.saturated { " or more" } else { "" })
}

/// Minimum-severity selector order, indexed by its DOM option values.
const SEVERITIES: [Severity; 5] = [
    Severity::Trace,
    Severity::Debug,
    Severity::Info,
    Severity::Warn,
    Severity::Error,
];
/// Category selector order; DOM zero means unrestricted and entries use one-based values.
const CATEGORIES: [Category; 8] = [
    Category::Editor,
    Category::Validation,
    Category::Storage,
    Category::ImportExport,
    Category::Simulation,
    Category::Rendering,
    Category::HostTools,
    Category::Device,
];

/// Returns bounded `query` filtering with indexed `minimum` and one-based `category`.
/// Invalid severity defaults to Trace; zero/out-of-range category permits all categories.
fn filter(
    query: &str,
    minimum: usize,
    category: usize,
) -> EventFilter {
    let filter = EventFilter::new(query).minimum(SEVERITIES.get(minimum).copied().unwrap_or(Severity::Trace));
    CATEGORIES
        .get(category.wrapping_sub(1))
        .map_or(filter, |selected_category| {
            EventFilter::new(query)
                .minimum(SEVERITIES.get(minimum).copied().unwrap_or(Severity::Trace))
                .category(*selected_category)
        })
}

/// Reports typed transfer `failure` through `ui` notice and local diagnostic event without raw exception data.
fn failed(
    ui: &Ui,
    failure: TransferFailure,
) {
    let event = transfer_failure(failure);
    if !ui.notice.is_disposed() {
        ui.notice.error(event.message.clone());
    }
    ui.event(&event);
}

/// Starts clipboard transfer of UTF-8 `bytes` for `handles` in the current user gesture, setting `busy`
/// until settlement.
///
/// Failure retains selectable text in `fallback`; success clears it. Invalid UTF-8 reports serialization
/// failure. Busy requests are ignored and disposed fallback owners suppress late publication; clipboard
/// writes are not cancellable.
fn copy(
    handles: &Ui,
    bytes: Vec<u8>,
    fallback: RwSignal<String>,
    busy: RwSignal<bool>,
) {
    let ui = *handles;
    let Ok(text) = String::from_utf8(bytes) else {
        failed(&ui, TransferFailure::Serialization);
        return;
    };
    if busy.get_untracked() {
        return;
    }
    busy.set(true);
    // Invoke writeText synchronously in the user gesture. Reflect's caught call
    // also handles unavailable getters and synchronous host exceptions.
    let promise = (|| {
        let navigator = web_sys::window().ok_or(wasm_bindgen::JsValue::NULL)?.navigator();
        let clipboard = Reflect::get(navigator.as_ref(), &"clipboard".into())?;
        if clipboard.is_null() || clipboard.is_undefined() {
            return Err(wasm_bindgen::JsValue::NULL);
        }
        clipboard.unchecked_into::<ClipboardWriter>().write_text(&text)
    })();
    spawn_local(async move {
        let result = match promise {
            Ok(clipboard_promise) => JsFuture::from(clipboard_promise).await,
            Err(error) => Err(error),
        };
        busy.update(|slot| *slot = false);
        if fallback.try_with_untracked(|_| ()).is_none() {
            return;
        }
        if result.is_err() {
            if !fallback.is_disposed() {
                fallback.set(text);
            }
            failed(&ui, TransferFailure::Clipboard);
        } else {
            if !fallback.is_disposed() {
                fallback.set(String::new());
            }
            if !ui.notice.is_disposed() {
                ui.notice.success("Filtered diagnostic JSONL copied.".into());
            }
        }
    });
}

/// Private `EventLog` builder and its mount call.
// CLIPPY-LOCAL V210 — EventLog has both inherent and Leptos trait builder methods.
#[expect(
    clippy::same_name_method,
    reason = "EventLog has both inherent and Leptos trait builder methods"
)]
// CLIPPY-LOCAL V211 — TypedBuilder emits an uninhabited missing-prop marker for EventLog.
#[expect(
    clippy::empty_enums,
    reason = "TypedBuilder emits an uninhabited missing-prop marker for EventLog"
)]
// CLIPPY-LOCAL V212 — Leptos rebinds the EventLog props while unpacking the generated builder.
#[expect(
    clippy::shadow_reuse,
    reason = "Leptos rebinds the EventLog props while unpacking the generated builder"
)]
mod event_log_view {
    use super::*;
    #[component]
    /// Returns bounded diagnostic filters, paused/live rows, console/relay controls and JSONL export for `ui`.
    /// Pause fixes a display anchor while recording continues; eviction is shown as a gap. Text uses escaped DOM nodes.
    fn EventLog(
        /// Persistent Studio owner containing the local diagnostic store and adapters.
        ui: Ui
    ) -> impl IntoView {
        let query = RwSignal::new(String::new());
        let minimum = RwSignal::new(0_usize);
        let category = RwSignal::new(0_usize);
        let pause = RwSignal::new(PauseState::default());
        let debug = RwSignal::new(false);
        let fallback = RwSignal::new(String::new());
        let copy_busy = RwSignal::new(false);
        let filtered = move || {
            ui.events.with_untracked(|store| {
                store
                    .snapshot(&filter(
                        &query.get_untracked(),
                        minimum.get_untracked(),
                        category.get_untracked(),
                    ))
                    .jsonl()
            })
        };
        let rows: NodeRef<html::Div> = NodeRef::new();
        let queued = StoredValue::new(false);
        let effect = Effect::new(move |_| {
            ui.events.track();
            query.track();
            minimum.track();
            category.track();
            if pause.get().is_paused() || rows.get().is_none() || queued.get_value() {
                return;
            }
            queued.set_value(true);
            let result = request_animation_frame_with_handle(move || {
                if queued.try_update_value(|pending| *pending = false).is_none()
                    || pause.try_get_untracked().is_none_or(|state| state.is_paused())
                {
                    return;
                }
                if let Some(Some(element)) = rows.try_get_untracked() {
                    element.set_scroll_top(element.scroll_height());
                }
            });
            if result.is_err() {
                queued.update_value(|pending| *pending = false);
                if !ui.notice.is_disposed() {
                    ui.notice
                        .set("Live log scrolling unavailable; retained rows remain selectable".into());
                }
            }
        });
        on_cleanup(move || effect.stop());
        // CLIPPY-LOCAL V032 — The view macro qualifies its generated HTML paths.
        #[expect(
            clippy::absolute_paths,
            reason = "Leptos emits absolute element constructors for EventLog (21 tags)"
        )]
        {
            view! {
                    <section class="event-log" aria-label="Diagnostic events">
                        <h2>"Event log"</h2>
                        <p class="hint">"512 retained events · local only · helper job logs are separate. Routine samples, keystrokes and successful frames are quiet."</p>
                        <div class="event-filters">
                            <label class="field"><span>"Minimum severity"</span><select on:change=move |event|minimum.set(event_target_value(&event).parse().unwrap_or(0))>
                                {SEVERITIES.into_iter().enumerate().map(|(index,severity)|{
            // CLIPPY-LOCAL V033 — The view macro qualifies its generated HTML paths.
            #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for EventLog (1 tag)")]
            { view!{<option value=index.to_string()>{format!("{severity:?}")}</option>} }
            }).collect_view()}
                            </select></label>
                            <label class="field"><span>"Category"</span><select on:change=move |event|category.set(event_target_value(&event).parse().unwrap_or(0))><option value="0">"All categories"</option>
                                {CATEGORIES.into_iter().enumerate().map(|(index,selected_category)|{
            // CLIPPY-LOCAL V034 — The view macro qualifies its generated HTML paths.
            #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for EventLog (1 tag)")]
            { view!{<option value=(index.saturating_add(1)).to_string()>{selected_category.label()}</option>} }
            }).collect_view()}
                            </select></label>
                            <label class="field"><span>"Search retained events"</span><input type="search" maxlength="128" prop:value=move ||query.get() on:input=move |event|{
                                let input=event_target::<web_sys::HtmlInputElement>(&event);if let Some(text)=io::bounded_input(&input,128){query.set(text);}else{input.set_value(&query.get_untracked());}
                            }/></label>
                        </div>
                        <div class="event-actions">
                            <button disabled=move ||pause.get().is_paused() on:click=move |_|{let snapshot=ui.events.with_untracked(|store|store.snapshot(&EventFilter::default().limit(0)));pause.update(|state|state.pause(&snapshot));}>"Pause"</button>
                            <button disabled=move ||!pause.get().is_paused() on:click=move |_|pause.update(PauseState::resume)>"Resume live"</button>
                            <button disabled=move ||copy_busy.get() on:click=move |_|{ui.events.update(EventStore::clear);fallback.set(String::new());}>"Clear retained events"</button>
                            {feedback::button("event-copy",||"Copy filtered JSONL","Copying\u{2026}",
                                move ||if copy_busy.get(){Availability::Busy}else{Availability::Ready},
                                move ||match filtered() {Ok(bytes)=>copy(&ui,bytes,fallback,copy_busy),Err(_)=>failed(&ui,TransferFailure::Serialization)})}
                            {io::Download::Events.button(&ui,"Download filtered JSONL",||false,
                                move ||match filtered() {
                                    Ok(bytes)=>if io::download(&ui,io::Download::Events,"studio-events.jsonl","application/x-ndjson",&bytes).is_err(){
                                        failed(&ui,TransferFailure::Download);
                                    }else{
                                        ui.notice.success("Event log download started.".into());
                                    },
                                    Err(_)=>failed(&ui,TransferFailure::Serialization)
                                })}
                        </div>
                        {relay::controls(&ui)}
                        <div class="event-console">
                            <label><input type="checkbox" prop:checked=move ||ui.console_enabled.get() on:change=move |event|ui.console_enabled.set(event_target_checked(&event))/><span>"Browser console output (Warn/Error by default)"</span></label>
                            <label><input type="checkbox" prop:checked=move ||debug.get() on:change=move |event|{let enabled=event_target_checked(&event);debug.set(enabled);ui.events.update(|store|store.set_debug_console(enabled));}/><span>"Opt in to Debug/Trace console · shared 10 per rolling second"</span></label>
                        </div>
                        <p class="hint" role="status">{move ||ui.events.with(|store|{
                            let view=store.snapshot(&filter(&query.get(),minimum.get(),category.get()));let report=pause.get().report(store);
                            format!("{} retained · {} matching · {} omitted · {} evicted · {} repeated · {} console suppressed{}{}{}",view.retained(),view.matching(),view.omitted(),count(view.counters().dropped),count(view.counters().repeated),count(view.counters().console_suppressed),if view.status()==EventStatus::Exhausted{" \u{b7} RECORDING EXHAUSTED"}else{""},if report.paused {format!(" · PAUSED · {} new events",count(report.new_events))}else{" \u{b7} LIVE".into()},if report.gap {report.anchor.map_or_else(||" \u{b7} GAP: paused anchor evicted; no retained records".into(), |seq|format!(" · GAP: paused anchor evicted; oldest retained #{}",seq.get()))}else{String::new()})
                        })}</p>
                        <div class="event-rows" node_ref=rows role="log" aria-label="Retained diagnostic rows" aria-live="off">
                            <For each=move ||ui.events.with(|store|{
                                let snapshot=store.snapshot(&filter(&query.get(),minimum.get(),category.get()));let report=pause.get().report(store);
                                snapshot.records().iter().filter(|event|!report.paused || report.anchor.is_some_and(|anchor|event.seq.get()<=anchor.get())).cloned().collect::<Vec<_>>()
                            }) key=|event|event.seq.get() children=move |event|{let seq=event.seq;{
            // CLIPPY-LOCAL V035 — The view macro qualifies its generated HTML paths.
            #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for EventLog (8 tags)")]
            { view!{
                                <article class="event-row" class:warning=event.severity==Severity::Warn class:error=event.severity==Severity::Error class:info=event.severity==Severity::Info><header><strong>{format!("#{} {:?} {}",event.seq.get(),event.severity,event.category.label())}</strong><span>{move ||ui.events.with(|store|store.get(seq).map_or_default(|log_entry|format!("{} ms · {} ×",log_entry.last_elapsed_ms,count(log_entry.count))))}</span></header>
                                    <code>{event.code.get()}</code><b>{event.subject.unwrap_or_default()}</b><p>{event.message}</p>
                                    <small>{if event.message_truncated || event.subject_truncated {"Text truncated at its UTF-8 byte limit"}else{""}}</small>
                                </article>
                            } }
            }}/>
                        </div>
                        <label class="field event-fallback" hidden=move ||fallback.get().is_empty()><span>"Clipboard failed: select and copy this JSONL"</span><textarea readonly rows="8" prop:value=move ||fallback.get()></textarea></label>
                    </section>
                }
        }
    }

    /// Return the `EventLog` view with `ui` bound to this mount.
    pub(in super::super) fn event_log(ui: &Ui) -> impl IntoView + use<> {
        view! { <EventLog ui=*ui/> }
    }
}
pub(super) use self::event_log_view::event_log;
