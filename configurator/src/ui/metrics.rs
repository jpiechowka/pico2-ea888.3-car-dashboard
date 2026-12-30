//! Opt-in, bounded browser evidence. No telemetry is transmitted.
use alloc::rc::Rc;
use core::cell::RefCell;

use dashboard_configurator::event_adapters::{TransferFailure, transfer_failure};
use dashboard_configurator::timing::{TraceCapture, TraceError, TracePermit, TraceSample, TraceStatus};
use js_sys::Reflect;
use serde::Serialize;
use wasm_bindgen::closure::Closure;

use super::{
    ClassAttribute as _,
    Dispose as _,
    ElementChild as _,
    Get as _,
    GetUntracked as _,
    GlobalAttributes as _,
    ImportFormat,
    IntoView,
    IsDisposed as _,
    JsCast as _,
    OnAttribute as _,
    RenderLane,
    Set as _,
    StoredValue,
    Ui,
    Update as _,
    With as _,
    WithUntracked as _,
    WithValue as _,
    component,
    io,
    now,
    on_cleanup,
    request_animation_frame,
    request_animation_frame_with_handle,
    view,
};

#[derive(Default, Serialize)]
/// Browser-only local trace export, with operation summaries and bounded interaction evidence.
pub(super) struct Trace {
    /// Most recent startup/file operation observations, outside interaction-run resets.
    operations: Operations,
    /// Whether this browser successfully installed the long-task observer.
    long_tasks_supported: bool,
    /// Capability-owned interaction recording; serialized fields are flattened.
    #[serde(flatten)]
    capture: TraceCapture,
}

#[derive(Clone, Default, Serialize)]
/// Small fixed set of local operation timings; repeated operations replace prior values.
struct Operations {
    /// First successful preview's later browser animation opportunity, if observed.
    startup: Option<Startup>,
    /// Last successful imported file timing, if any.
    last_import: Option<FileTiming>,
    /// Last JSON export timing, if any.
    export_json: Option<FileTiming>,
    /// Last non-JSON export timing, including complete projects, if any.
    export_binary: Option<FileTiming>,
}

#[derive(Clone, Serialize)]
/// One first-preview opportunity observation, not a physical display completion.
struct Startup {
    /// Browser performance time at the later animation callback, in milliseconds.
    navigation_to_preview_ms: f64,
    /// Nonnegative elapsed milliseconds from Studio mount to that callback.
    mount_to_preview_ms: f64,
    /// Accepted widget count captured before scheduling the callback.
    widgets: usize,
    /// Accepted view count captured before scheduling the callback.
    views: usize,
}

#[derive(Clone, Serialize)]
/// File operation's local browser duration and encoded byte count.
struct FileTiming {
    /// Stable format tag: `eavp`, `json` or `eav`.
    format: &'static str,
    /// Encoded file byte count reported by the import/export caller.
    bytes: usize,
    /// Nonnegative browser milliseconds elapsed since the caller's start observation.
    elapsed_ms: f64,
}

/// Schedule first-preview opportunity evidence for `handles` only while absent.
///
/// The later callback publishes at most once and tolerates disposed trace signals; scheduling does not prove
/// browser presentation or hardware scanout.
pub(super) fn first_frame(handles: &Ui) {
    let ui = *handles;
    if ui.trace.with_untracked(|trace| trace.operations.startup.is_some()) {
        return;
    }
    let (widgets, views) = ui.editor.with_untracked(|editor| {
        (
            editor.preview().config().widgets.len(),
            editor.preview().config().views.len(),
        )
    });
    request_animation_frame(move || {
        let boundary = now();
        ui.trace.update(|trace| {
            if trace.operations.startup.is_none() {
                trace.operations.startup = Some(Startup {
                    navigation_to_preview_ms: boundary,
                    mount_to_preview_ms: (boundary - ui.mount_started).max(0.0),
                    widgets,
                    views,
                });
            }
        });
    });
}

/// Retain the latest operation timing in `ui`: `import` selects the import slot, otherwise `format` selects
/// JSON versus binary/project export.
///
/// `bytes` is encoded length and `started` is browser performance milliseconds. Clamps negative elapsed time
/// to zero; requires live signals and performs no file operation itself.
pub(super) fn file_operation(
    ui: &Ui,
    import: bool,
    format: ImportFormat,
    bytes: usize,
    started: f64,
) {
    let timing = FileTiming {
        format: match format {
            ImportFormat::Project => "eavp",
            ImportFormat::Json => "json",
            ImportFormat::Binary => "eav",
        },
        bytes,
        elapsed_ms: (now() - started).max(0.0),
    };
    ui.trace.update(|trace| {
        if import {
            trace.operations.last_import = Some(timing);
        } else if matches!(format, ImportFormat::Json) {
            trace.operations.export_json = Some(timing);
        } else {
            trace.operations.export_binary = Some(timing);
        }
    });
}

/// Returns a trace permit for browser `input` milliseconds in `ui`, or `None` when
/// run admission rejects it. Callers must finish/abandon returned permits exactly once.
pub(super) fn begin(
    ui: &Ui,
    input: f64,
) -> Option<TracePermit> {
    let mut permit = None;
    ui.trace.update(|trace| {
        permit = trace.capture.begin(input).ok();
    });
    permit
}

/// The shared cell contains one non-clone permit, never a second authority.
///
/// Explicit scheduling failure abandons immediately; dropping a canceled callback also abandons. Disposal
/// uses fallible signal access.
struct PendingTrace {
    /// Owning Studio signal handles, accessed fallibly after asynchronous disposal.
    ui: Ui,
    /// Sole unconsumed permit; taking it prevents duplicate completion/abandonment.
    permit: Option<TracePermit>,
}

impl PendingTrace {
    /// Take and abandon the permit if its trace still exists; stale/disposed state is ignored.
    fn abandon(&mut self) {
        if let Some(mut permit) = self.permit.take()
            && let Some(Err(error)) = self.ui.trace.try_update(|trace| trace.capture.abandon(&mut permit))
            && error != TraceError::StalePermit
        {
            self.ui.render_outcome(RenderLane::Timing, false);
        }
    }
}

impl Drop for PendingTrace {
    /// Release outstanding trace accounting when the last callback owner is dropped.
    fn drop(&mut self) { self.abandon(); }
}

/// Schedule the existing presentation-opportunity callback once.
///
/// Leptos's no-handle helper discards errors and frees uncanceled callback captures only when invoked/GC'd,
/// so keep an explicit error-side reference to the permit. `input`/`canvas` are browser timestamps, `render`
/// is elapsed milliseconds, `dimensions` is `(widget_count, view_count)`, and `warnings` marks synthetic
/// warning preview. `None` `permit` is a no-op. Scheduling failure abandons the permit and reports through
/// `handles`; completion consumes it even if timing is invalid.
pub(super) fn schedule_record(
    handles: &Ui,
    permit: Option<TracePermit>,
    input: f64,
    canvas: f64,
    render: f64,
    dimensions: (usize, usize),
    warnings: bool,
) {
    let ui = *handles;
    let Some(issued) = permit else {
        return;
    };
    let pending = Rc::new(RefCell::new(PendingTrace {
        ui,
        permit: Some(issued),
    }));
    let callback_pending = Rc::clone(&pending);
    let result = request_animation_frame_with_handle(move || {
        let Some(mut pending_permit) = callback_pending.borrow_mut().permit.take() else {
            return;
        };
        let sample = TraceSample {
            input_ms: input,
            canvas_ms: canvas,
            presentation_boundary_ms: now(),
            render_ms: render,
            widgets: dimensions.0,
            views: dimensions.1,
            warning_preview: warnings,
        };
        if let Some(result) = ui
            .trace
            .try_update(|trace| trace.capture.finish(&mut pending_permit, sample))
            && result != Err(TraceError::StalePermit)
        {
            ui.render_outcome(RenderLane::Timing, result.is_ok());
        }
    });
    if result.is_err() {
        ui.render_outcome(RenderLane::Timing, false);
        pending.borrow_mut().abandon();
        if !ui.notice.is_disposed() {
            ui.notice.error("Could not schedule browser performance timing".into());
        }
    }
}

/// Offer observer `entries` to `ui`'s current trace as start/duration milliseconds.
///
/// Ignore disposed observers and entries outside the current run. Exhaustion stops this batch,
/// invalid timing reports failure, and capacity losses are counted by the capture itself.
fn record_tasks(
    ui: &Ui,
    entries: &js_sys::Array,
) {
    ui.trace.update(|trace| {
        for value in entries.iter() {
            let entry = value.unchecked_into::<web_sys::PerformanceEntry>();
            match trace.capture.record_long_task(entry.start_time(), entry.duration()) {
                Ok(()) | Err(TraceError::OutsideRun) => {}
                Err(TraceError::Exhausted(_)) => break,
                Err(TraceError::StalePermit | TraceError::InvalidTime) => {
                    ui.render_outcome(RenderLane::Timing, false);
                }
            }
        }
    });
}

/// Drain any pending long-task observer records into the active trace owned by `ui`.
fn drain(ui: &Ui) {
    if let Some(observer) = ui.observer.get_untracked() {
        record_tasks(ui, &observer.take_records());
    }
}

/// Install a long-task observer for `handles` only when the browser advertises support.
///
/// Retains callback ownership until Leptos cleanup, which disconnects and disposes it.
/// Unsupported/constructor failure leaves observation unavailable, not zero.
pub(super) fn install(handles: &Ui) {
    let ui = *handles;
    let observer_type = Reflect::get(&js_sys::global(), &"PerformanceObserver".into()).ok();
    let supported = observer_type
        .and_then(|observer_constructor| Reflect::get(&observer_constructor, &"supportedEntryTypes".into()).ok())
        .is_some_and(|types| js_sys::Array::from(&types).includes(&"longtask".into(), 0));
    if !supported {
        return;
    }
    let callback = Closure::<dyn FnMut(web_sys::PerformanceObserverEntryList)>::new(
        move |list: web_sys::PerformanceObserverEntryList| {
            record_tasks(&ui, &list.get_entries());
        },
    );
    let Ok(observer) = web_sys::PerformanceObserver::new(callback.as_ref().unchecked_ref()) else {
        return;
    };
    let types = js_sys::Array::of1(&"longtask".into());
    observer.observe(&web_sys::PerformanceObserverInit::new(&types));
    ui.trace.update(|trace| trace.long_tasks_supported = true);
    ui.observer.set(Some(observer.clone()));
    let owned = StoredValue::new_local((observer, callback));
    on_cleanup(move || {
        if !owned.is_disposed() {
            owned.with_value(|observation| observation.0.disconnect());
            owned.dispose();
        }
    });
}

/// Returns count, nearest-rank p95 and maximum input-to-opportunity milliseconds
/// from `trace`, plus long-task availability. Empty traces return a no-data label.
fn summary(trace: &Trace) -> String {
    let mut values = trace
        .capture
        .samples()
        .iter()
        .map(|sample| sample.presentation_boundary_ms - sample.input_ms)
        .collect::<Vec<_>>();
    values.sort_by(f64::total_cmp);
    let Some(maximum) = values.last() else {
        return "No recorded interactions".into();
    };
    // Nearest rank ceil(0.95 * n) skips floor(n / 20) samples from the top.
    let Some(percentile) = values
        .len()
        .checked_div(20)
        .and_then(|skip| values.iter().rev().nth(skip))
    else {
        return "Interaction percentile unavailable".into();
    };
    format!(
        "{} inputs · p95 {:.1} ms · max {:.1} ms · {} long tasks{}",
        values.len(),
        percentile,
        maximum,
        trace.capture.long_tasks().len(),
        if trace.long_tasks_supported {
            ""
        } else {
            " (unsupported)"
        }
    )
}

/// Return the Measurements view with `ui` bound to this mount.
pub(super) fn measurements(ui: &Ui) -> impl IntoView + use<> {
    // CLIPPY-LOCAL V270 — Measurements has both inherent and Leptos trait builder methods.
    #[expect(
        clippy::same_name_method,
        reason = "Measurements has both inherent and Leptos trait builder methods"
    )]
    // CLIPPY-LOCAL V271 — TypedBuilder emits an uninhabited missing-prop marker for Measurements.
    #[expect(
        clippy::empty_enums,
        reason = "TypedBuilder emits an uninhabited missing-prop marker for Measurements"
    )]
    // CLIPPY-LOCAL V272 — Leptos rebinds the Measurements props while unpacking the generated builder.
    #[expect(
        clippy::shadow_reuse,
        reason = "Leptos rebinds the Measurements props while unpacking the generated builder"
    )]
    {
        #[component]
        /// Returns local trace start/stop/export controls for `ui`; export waits for stopped
        /// collection, consumed permits and no pending input. No telemetry is transmitted.
        fn Measurements(
            /// Live Studio owner of browser trace, observer and download state.
            ui: Ui
        ) -> impl IntoView {
            // CLIPPY-LOCAL V092 — The view macro qualifies its generated HTML paths.
            #[expect(
                clippy::absolute_paths,
                reason = "Leptos emits absolute element constructors for Measurements (8 tags)"
            )]
            {
                view! {
                    <details class="measurements"><summary>"Browser performance trace"</summary>
                        <p class="hint">"Warm the preview, then record edits. Measures handler entry to the next browser frame opportunity after canvas submission and CPU work. Up to 512 inputs and 512 long tasks, kept locally."</p>
                        <p class="trace-summary">{move ||ui.trace.with(summary)}</p>
                        <p class="hint">{move ||ui.trace.with(|current_trace|current_trace.operations.startup.as_ref().map_or_else(||"Waiting for first preview".into(), |summary|format!("First preview: {:.1} ms after navigation; {:.1} ms after Rust mount. File operation timings are included in the exported trace.",summary.navigation_to_preview_ms,summary.mount_to_preview_ms)))}</p>
                        <div class="field-pair"><button on:click=move |_|{
                            ui.pending_at.set(None);
                            drain(&ui);
                            if let Some(Err(error))=ui.trace.try_update(|trace|trace.capture.start(now())){ui.notice.error(format!("Could not start trace: {error:?}"));}
                        } disabled=move ||ui.trace.with(|current_trace|current_trace.capture.status()!=TraceStatus::Stopped)>"Start new trace"</button><button disabled=move ||ui.trace.with(|trace|trace.capture.status()!=TraceStatus::Recording) on:click=move |_|{if let Some(Err(error))=ui.trace.try_update(|trace|trace.capture.stop(now())){ui.notice.error(format!("Could not stop trace: {error:?}"));}drain(&ui);}>"Stop trace"</button></div>
                        <p class="hint" class:working=move ||ui.trace.with(|trace|trace.capture.status()==TraceStatus::Recording) role="status">{move ||ui.trace.with(|trace|match trace.capture.status(){TraceStatus::Recording=>"Recording interactions",TraceStatus::Stopped=>"Recording stopped",TraceStatus::Exhausted(_)=>"Trace capacity exhausted; collection stopped. Reload Studio to record again."})}</p>
                        <p class="hint">{move ||ui.trace.with(|current_trace|{let dropped=current_trace.capture.dropped();format!("{}{} trace records omitted",dropped.value,if dropped.saturated{" or more"}else{""})})}</p>
                        {io::Download::Trace.button(&ui,"Export performance trace",move ||ui.trace.with(|trace|trace.capture.status()==TraceStatus::Recording || trace.capture.in_flight()!=0) || ui.pending_at.get().is_some(),move ||{
                            drain(&ui);
                            let json=ui.trace.with_untracked(serde_json::to_vec_pretty);
                            if let Ok(bytes) = json {if io::download(&ui,io::Download::Trace,"studio-performance.json","application/json",&bytes).is_err(){ui.event(&transfer_failure(TransferFailure::Download));ui.notice.error("Could not download performance trace".into());}else{ui.notice.success("Performance trace download started.".into());}} else {ui.event(&transfer_failure(TransferFailure::Serialization));ui.notice.error("Could not serialize performance trace".into())}
                        })}
                    </details>
                }
            }
        }

        view! { <Measurements ui=*ui/> }
    }
}
