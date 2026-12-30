//! One replaceable Rust Worker; editor identity controls acceptance. The ten-second
//!
//! deadline starts after the first file read, covering worker startup/conversion and
//! the subsequent original read until handoff. File reads themselves are not cancelled.
//! See [worker termination](https://html.spec.whatwg.org/multipage/workers.html#dom-worker-terminate).
use alloc::sync::Arc;
#[cfg(feature = "browser-tests")]
use core::cell::Cell;
use core::time::Duration;

use dashboard_config_tools::project::Artwork;
use dashboard_configurator::artwork_draft::{Number, Numbers, WorkerSummary};
use dashboard_startup_tools::{Converted, Fit, GifBackground, MAX_SOURCE_BYTES, Options, Sheet, SourceKind};
use js_sys::Reflect;
use wasm_bindgen::closure::Closure;

use super::{
    AriaAttributes as _,
    Callable as _,
    Callback,
    ClassAttribute as _,
    Editor,
    EditorError,
    EditorStamp,
    Effect,
    ElementChild as _,
    Get as _,
    GetUntracked as _,
    GlobalAttributes as _,
    ImportToken,
    IntoView,
    IsDisposed as _,
    JsCast as _,
    LocalStorage,
    OnAttribute as _,
    PropAttribute as _,
    RwSignal,
    Set as _,
    SetValue as _,
    Signal,
    StoredValue,
    TimeoutHandle,
    Ui,
    Update as _,
    UpdateValue as _,
    With as _,
    WithUntracked as _,
    browser_warning,
    component,
    event_target,
    event_target_value,
    io,
    on_cleanup,
    originals,
    set_timeout_with_handle,
    startup,
    startup_asset,
    untrack_with_diagnostics,
    view,
};

#[derive(Clone)]
/// Original artwork owner and recorded conversion recipe available for reopening.
pub(super) struct RetainedSource {
    /// Immutable artwork handle retaining embedded bytes or an external browser pin.
    pub source: Arc<Artwork>,
    /// Display/file label restored from the accepted recipe.
    pub label: String,
    /// Recorded fit, matte and timing; target geometry is recomputed at conversion.
    pub options: Options,
}
/// Validated worker output and original bytes awaiting transactional project admission.
pub(super) struct ArtworkImport {
    /// Original source bytes, bounded to 8 MiB, shared for project admission.
    pub source: Arc<[u8]>,
    /// Parsed target-sized animation plus worker source/timing summary.
    pub converted: Converted,
    /// Actual conversion recipe including captured effective splash geometry.
    pub options: Options,
    /// Filename sanitized of controls/path separators and truncated to 32 characters.
    pub label: String,
    /// Editor import authority rechecked by the acceptance callback.
    pub token: ImportToken,
    /// Exclusive source-materialization ownership transferred through persistence.
    pub lease: originals::Materialization,
    /// Caller must report acceptance; generation checks suppress obsolete feedback.
    pub finished: Callback<bool>,
}
/// One worker and its callback/deadline ownership; dropping terminates worker execution.
struct Job {
    /// Dedicated browser worker, terminated before original materialization.
    worker: web_sys::Worker,
    /// Owned ready/result handler detached before release.
    _message: Closure<dyn FnMut(web_sys::MessageEvent)>,
    /// Owned runtime-error handler detached before release.
    _error: Closure<dyn FnMut(web_sys::ErrorEvent)>,
    /// Ten-second deadline cleared on disposal.
    timeout: TimeoutHandle,
}
impl Drop for Job {
    /// Detaches callbacks, terminates worker execution and clears its deadline;
    /// transferred buffers are not restored to the sender.
    fn drop(&mut self) {
        self.worker.set_onmessage(None);
        self.worker.set_onerror(None);
        self.worker.terminate();
        self.timeout.clear();
    }
}
#[derive(Clone, Copy)]
/// Replaceable conversion lifecycle bound to editor stamp, generation and import token.
struct Importer {
    /// Shared reporting channel for conversion failures, including hidden workspace completions.
    feedback: super::feedback::Toast,
    /// Current worker resource owner; None during reads or post-worker admission.
    job: StoredValue<Option<Job>, LocalStorage>,
    /// Saturating invalidation epoch; maximum forbids new conversions.
    generation: RwSignal<u64>,
    /// Conversion/read/admission pipeline is active.
    busy: RwSignal<bool>,
    /// Feedback scoped to the accepted project identity.
    message: startup::ProjectMessage,
    /// Editor stamp captured before asynchronous source work.
    stamp: RwSignal<Option<EditorStamp>>,
    /// Current reducer import token cancelled on replacement/disposal.
    token: RwSignal<Option<ImportToken>>,
    /// Materialization lease retained until ownership passes to `ArtworkImport`.
    lease: StoredValue<Option<originals::Materialization>, LocalStorage>,
    /// Editor used to invalidate the import token during cancellation.
    editor: RwSignal<Editor>,
}
impl Importer {
    /// Invalidates this generation, cancels its editor import, drops source/worker
    /// owners and clears busy state; late noncancellable file reads cannot publish.
    fn cancel(self) {
        if self.busy.try_get_untracked() == Some(true) {
            self.message
                .try_set("Conversion cancelled; accepted artwork retained.".into());
        }
        // Each local handle may already be disposed during owner cleanup.
        self.generation
            .update(|generation| *generation = generation.saturating_add(1));
        if let Some(Some(token)) = self.token.try_get_untracked()
            && let Some(Err(error)) = self.editor.try_update(|editor| editor.cancel_import(token))
            && error != EditorError::StaleToken
        {
            browser_warning("Artwork import cancellation failed");
        }
        if !self.token.is_disposed() {
            self.token.set(None);
        }
        self.lease.update_value(|lease| *lease = None);
        self.job.update_value(|job| *job = None);
        if !self.busy.is_disposed() {
            self.busy.set(false);
        }
    }

    /// Return whether `generation` no longer owns `token` at editor `stamp`.
    ///
    /// An obsolete callback cannot cancel a newer generation. Within this
    /// generation, release the job even when another import superseded its token
    /// without changing the project's revision.
    fn stale(
        self,
        generation: u64,
        stamp: EditorStamp,
        token: ImportToken,
    ) -> bool {
        if self.generation.try_get_untracked() != Some(generation) {
            return true;
        }
        if self
            .editor
            .try_with_untracked(|editor| editor.stamp() == stamp && editor.import_is_current(token))
            != Some(true)
        {
            self.fail("Project changed; conversion cancelled.");
            return true;
        }
        false
    }

    /// Cancels the active conversion and publishes `message` with retained-project
    /// feedback; no accepted artwork is changed.
    fn fail(
        self,
        message: &str,
    ) {
        self.cancel();
        let detail = format!("{message} Previous accepted artwork retained.");
        self.feedback.error(detail.clone());
        self.message.try_set(detail);
    }
}
/// Replaces `state`'s conversion of `file` using `options` and `ui`'s effective
/// splash geometry; admitted output transfers its lease/token to `on_accept`.
///
/// Rejects source metadata over 8 MiB, pending inspection, exhausted identity or lease conflict.
/// Every async result checks generation, stamp and token. Serialization, malformed
/// output, worker, read and deadline failures preserve accepted artwork.
fn start(
    ui: &Ui,
    state: Importer,
    file: web_sys::File,
    mut options: Options,
    on_accept: Callback<ArtworkImport>,
) {
    // Capture effective target with the editor stamp; every async boundary checks it.
    options.geometry = ui.editor.with_untracked(|editor| {
        editor
            .startup_profile()
            .effective_splash_orientation(editor.preview().config().orientation)
            .geometry()
    });
    state.cancel();
    if !io::size_in_range(file.size(), 0..=MAX_SOURCE_BYTES) {
        state.fail("Source exceeds 8 MiB.");
        return;
    }
    if ui.inspection_active() {
        state.fail("Resolve the current draft before importing artwork.");
        return;
    }
    if state.generation.get_untracked() == u64::MAX {
        state.fail("Import generation exhausted. Reload Studio after exporting your work.");
        return;
    }
    let Ok(options_text) = serde_json::to_string(&options) else {
        state.fail("Could not serialize artwork conversion options.");
        return;
    };
    let Ok(lease) = originals::Materialization::acquire() else {
        state.fail("Another original-artwork operation is running.");
        return;
    };
    let Some(Ok(token)) = ui.editor.try_update(Editor::begin_import) else {
        state.fail("Finish current edits before importing artwork.");
        return;
    };
    state.token.set(Some(token));
    state.lease.set_value(Some(lease));
    let generation = state.generation.get_untracked();
    let stamp = ui.editor.with_untracked(Editor::stamp);
    state.stamp.set(Some(stamp));
    state.busy.set(true);
    state
        .message
        .set("Converting in a background worker; accepted preview remains unchanged.".into());
    wasm_bindgen_futures::spawn_local(async move {
        let source_result = wasm_bindgen_futures::JsFuture::from(file.array_buffer()).await;
        if state.stale(generation, stamp, token) {
            return;
        }
        let Ok(source) = source_result else {
            state.fail("Could not read image.");
            return;
        };
        let active = Conversion {
            state,
            generation,
            stamp,
            token,
        };
        install_worker(active, file, options, options_text, source, on_accept);
    });
}

/// Immutable ownership checked at each conversion and materialization boundary.
#[derive(Clone, Copy)]
struct Conversion {
    /// Mounted worker resources and the current original-byte lease.
    state: Importer,
    /// Importer epoch before reading the file.
    generation: u64,
    /// Editor instance and revision at admission.
    stamp: EditorStamp,
    /// Exact import request, distinct even on an unchanged revision.
    token: ImportToken,
}

/// Decode the bounded worker asset and summary from `data`, returning None on malformed
/// or oversized replies. The caller must parse the asset and check target geometry.
fn decode_reply(data: &wasm_bindgen::JsValue) -> Option<Converted> {
    let asset = Reflect::get(data, &"asset".into())
        .ok()?
        .dyn_into::<js_sys::ArrayBuffer>()
        .ok()?;
    if usize::try_from(asset.byte_length()).ok()? > startup_asset::MAX_ASSET_BYTES {
        return None;
    }
    let raw_summary = Reflect::get(data, &"summary".into()).ok()?;
    if !raw_summary.is_string() {
        return None;
    }
    let summary: js_sys::JsString = raw_summary.unchecked_into();
    if summary.length() > 512 {
        return None;
    }
    let metadata = serde_json::from_str::<WorkerSummary>(&String::from(summary)).ok()?;
    Some(metadata.with_asset(js_sys::Uint8Array::new(&asset).to_vec()))
}

/// Read `file` again after worker termination and pass `converted` with `options` to `on_accept`.
///
/// Only `active` may transfer its lease. Failed reads, late replies or cancellation
/// cannot replace the accepted project. The job deadline stays armed until handoff.
fn retain_original(
    active: Conversion,
    file: web_sys::File,
    options: Options,
    converted: Converted,
    on_accept: Callback<ArtworkImport>,
) {
    let Conversion {
        state,
        generation,
        stamp,
        token,
    } = active;
    wasm_bindgen_futures::spawn_local(async move {
        let read = wasm_bindgen_futures::JsFuture::from(file.array_buffer()).await;
        if state.stale(generation, stamp, token) {
            return;
        }
        let Ok(original) = read else {
            state.fail("Could not retain original artwork.");
            return;
        };
        let source = js_sys::Uint8Array::new(&original);
        if usize::try_from(source.length()).map_or(true, |length| length > MAX_SOURCE_BYTES) {
            state.fail("Original artwork exceeds the size limit.");
            return;
        }
        let label = file
            .name()
            .chars()
            .filter(|character| !character.is_control() && *character != '/' && *character != '\\')
            .take(32)
            .collect::<String>();
        state.job.update_value(|job| *job = None);
        state
            .message
            .set("Conversion validated; retaining original in browser storage\u{2026}".into());
        let Converted {
            source_width: width,
            source_height: height,
            source_frames: frames,
            zero_delay_frames: zero,
            timing_changed: timing,
            asset: _,
            source_duration_ms: _,
            trim_end_ms: _,
        } = converted;
        let finished = Callback::new(move |accepted| {
            if state.generation.try_get_untracked() != Some(generation) {
                return;
            }
            state.cancel();
            state.message.set(if accepted {
                state.feedback.success("Artwork converted. Preview updated.".into());
                format!(
                    "Conversion accepted: {width}×{height}, {frames} source frames. {}{} sRGB assumed; pixels \
                     composited over the selected matte.",
                    if timing { "Timing resampled. " } else { "" },
                    if zero > 0 {
                        format!("{zero} zero delays treated as 100 ms. ")
                    } else {
                        String::new()
                    }
                )
            } else {
                state
                    .feedback
                    .error("Artwork could not be saved. Check browser storage.".into());
                "Artwork admission failed; previous project retained.".into()
            });
        });
        on_accept.run(ArtworkImport {
            source: Arc::from(source.to_vec()),
            converted,
            options,
            label,
            token,
            finished,
            lease: {
                let Some(Some(lease)) = state.lease.try_update_value(Option::take) else {
                    return;
                };
                lease
            },
        });
    });
}

/// Install the worker and ten-second deadline for `active`.
///
/// Transfer `buffer` and `options_text` once on readiness. A valid reply starts
/// retention of `file` with its `options`, handing ownership to `on_accept`.
/// A worker, message or deadline failure cancels the active job.
fn install_worker(
    active: Conversion,
    file: web_sys::File,
    options: Options,
    options_text: String,
    buffer: wasm_bindgen::JsValue,
    on_accept: Callback<ArtworkImport>,
) {
    let Conversion {
        state,
        generation,
        stamp,
        token,
    } = active;
    let Ok(worker) = web_sys::Worker::new(worker_url()) else {
        state.fail("Artwork worker unavailable.");
        return;
    };
    let sender = worker.clone();
    let mut pending = Some(buffer);
    let message = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |event: web_sys::MessageEvent| {
        if state.stale(generation, stamp, token) {
            return;
        }
        let data = event.data();
        if data.as_string().as_deref() == Some("ready") {
            if let Some(source) = pending.take() {
                let request = js_sys::Object::new();
                if !matches!(Reflect::set(&request, &"source".into(), &source), Ok(true)) {
                    state.fail("Could not prepare artwork worker request.");
                    return;
                }
                if !matches!(
                    Reflect::set(&request, &"options".into(), &options_text.clone().into()),
                    Ok(true)
                ) {
                    state.fail("Could not prepare artwork worker request.");
                    return;
                }
                let transfer = js_sys::Array::of1(&source);
                if sender.post_message_with_transfer(&request, &transfer).is_err() {
                    state.fail("Could not send artwork to worker.");
                }
            }
            return;
        }
        if let Ok(error) = Reflect::get(&data, &"error".into())
            && error.is_string()
        {
            let text: js_sys::JsString = error.unchecked_into();
            if text.length() <= 512 {
                state.fail(&String::from(text));
            } else {
                state.fail("Invalid worker response.");
            }
            return;
        }
        let Some(converted) = decode_reply(&data) else {
            state.fail("Invalid worker response.");
            return;
        };
        if startup_asset::Asset::parse(&converted.asset).map_or(true, |asset| asset.geometry() != options.geometry) {
            state.fail("Converted animation failed validation.");
            return;
        }
        // Stop conversion before materializing the original source for admission.
        sender.terminate();
        retain_original(active, file.clone(), options, converted, on_accept);
    });
    let error = Closure::<dyn FnMut(web_sys::ErrorEvent)>::new(move |_| {
        if !state.stale(generation, stamp, token) {
            state.fail("Artwork worker failed.");
        }
    });
    worker.set_onmessage(Some(message.as_ref().unchecked_ref()));
    worker.set_onerror(Some(error.as_ref().unchecked_ref()));
    let Ok(timeout) = set_timeout_with_handle(
        move || {
            if state.generation.try_get_untracked() == Some(generation) {
                state.fail("Conversion exceeded its 10-second deadline.");
            }
        },
        Duration::from_secs(10),
    ) else {
        worker.terminate();
        state.fail("Could not establish conversion deadline.");
        return;
    };
    state.job.set_value(Some(Job {
        worker,
        _message: message,
        _error: error,
        timeout,
    }));
}

/// Reopens `source` under `state` after verifying its retained bytes, then converts with `options` and
/// `on_accept` against `handles`' current splash geometry.
///
/// Stale stamp/token, verification and File creation failures cannot replace accepted artwork.
fn start_retained(
    handles: &Ui,
    state: Importer,
    source: RetainedSource,
    options: Options,
    on_accept: Callback<ArtworkImport>,
) {
    let ui = *handles;
    state.cancel();
    if state.generation.get_untracked() == u64::MAX {
        state.fail("Import generation exhausted.");
        return;
    }
    let Some(Ok(token)) = ui.editor.try_update(Editor::begin_import) else {
        state.fail("Finish current edits before reopening artwork.");
        return;
    };
    let stamp = ui.editor.with_untracked(Editor::stamp);
    let generation = state.generation.get_untracked();
    state.token.set(Some(token));
    state.stamp.set(Some(stamp));
    state.busy.set(true);
    state.message.set("Verifying retained original\u{2026}".into());
    wasm_bindgen_futures::spawn_local(async move {
        let result = originals::verified_blob(source.source).await;
        if state.stale(generation, stamp, token) {
            return;
        }
        match result {
            Ok(blob) => {
                let parts = js_sys::Array::of1(&blob);
                match web_sys::File::new_with_blob_sequence(&parts, &source.label) {
                    Ok(file) => start(&ui, state, file, options, on_accept),
                    Err(_) => state.fail("Could not reopen retained original."),
                }
            }
            Err(_) => state.fail("Retained original could not be verified."),
        }
    });
}

/// Relative worker entry point emitted by Trunk.
const WORKER_LOADER: &str = "./startup-worker_loader.js";

#[cfg(not(feature = "browser-tests"))]
/// Return the packaged conversion worker URL.
const fn worker_url() -> &'static str { WORKER_LOADER }

#[cfg(feature = "browser-tests")]
/// Return the silent endpoint only while the isolated deadline fixture requests it.
fn worker_url() -> &'static str {
    if SILENT_WORKER.with(Cell::get) {
        "/__silent_worker"
    } else {
        WORKER_LOADER
    }
}
#[cfg(feature = "browser-tests")]
thread_local! {
/// Isolated fixture override; production always uses the generated Rust worker loader.
static SILENT_WORKER: Cell<bool> = const { Cell::new(false) }; }

#[cfg(feature = "browser-tests")]
/// Return the current worker for a simulated message in `state`.
///
/// # Errors
/// Fail if no worker is mounted after the test has observed a ready job.
fn test_worker(state: Importer) -> Result<web_sys::Worker, wasm_bindgen::JsValue> {
    use super::WithValue as _;
    state
        .job
        .with_value(|job| job.as_ref().map(|active| active.worker.clone()))
        .ok_or_else(|| "Worker disappeared before test event".into())
}

#[cfg(feature = "browser-tests")]
/// Verify stale jobs and timeout using `file` and `valid_init` in the isolated `ui`.
///
/// Return success when no late callback published evidence or retained conversion ownership.
///
/// # Errors
/// Fail if `state` leaks a worker or `callback` changes `accepted_callbacks`.
///
/// # Panics
/// Assert the fixture edit advances to the reported revision.
// CLIPPY-LOCAL W041 — The worker race fixture retains JS files and native event objects.
#[expect(
    clippy::future_not_send,
    reason = "The worker race fixture retains JS files and native event objects"
)]
async fn stale_and_timed_out(
    ui: &Ui,
    state: Importer,
    file: web_sys::File,
    callback: Callback<ArtworkImport>,
    accepted_callbacks: RwSignal<usize>,
    valid_init: &web_sys::MessageEventInit,
) -> Result<(), wasm_bindgen::JsValue> {
    use super::browser_tests::{tick, until};
    use super::{RawField, WithValue as _, now};
    start(ui, state, file.clone(), Options::default(), callback);
    until(|| state.job.with_value(Option::is_some)).await?;
    let malformed_worker = test_worker(state)?;
    ui.editor.update(|editor| {
        assert_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::ViewName(editor.selection().view),
                "Worker race".into(),
            ),
            Ok(editor.revision()),
            "race edit must publish the new revision"
        );
    });
    let accepted = ui.editor.with_untracked(Editor::accepted_config_key);
    if !malformed_worker
        .dispatch_event(&web_sys::MessageEvent::new_with_event_init_dict("message", valid_init)?.into())?
    {
        return Err("Browser test event was cancelled".into());
    }
    tick().await?;
    if accepted_callbacks.get_untracked() != 1
        || !state.message.get().contains("Project changed")
        || state.busy.get_untracked()
        || ui.editor.with_untracked(Editor::accepted_config_key) != accepted
    {
        return Err("stale worker completion replaced newer editor".into());
    }
    // A second import replaces the token without changing the editor stamp.
    start(ui, state, file.clone(), Options::default(), callback);
    until(|| state.job.with_value(Option::is_some)).await?;
    let superseded = test_worker(state)?;
    let previous_stamp = ui.editor.with_untracked(Editor::stamp);
    let replacement = ui
        .editor
        .try_update(Editor::begin_import)
        .ok_or("Editor disposed while starting replacement import")?
        .map_err(|error| format!("Replacement import failed: {error:?}"))?;
    if !superseded.dispatch_event(&web_sys::MessageEvent::new_with_event_init_dict("message", valid_init)?.into())? {
        return Err("Browser test event was cancelled".into());
    }
    tick().await?;
    if accepted_callbacks.get_untracked() != 1
        || state.busy.get_untracked()
        || state.job.with_value(Option::is_some)
        || state.lease.with_value(Option::is_some)
        || !ui
            .editor
            .with_untracked(|editor| editor.stamp() == previous_stamp && editor.import_is_current(replacement))
    {
        return Err("superseded artwork job retained resources or reached acceptance".into());
    }
    ui.editor
        .try_update(|editor| editor.cancel_import(replacement))
        .ok_or("Editor disposed before cancellation")?
        .map_err(|error| format!("Replacement import cancellation failed: {error:?}"))?;
    let deadline_started = now();
    start(ui, state, file, Options::default(), callback);
    // Exercise the actual production ten-second timeout, without time compression.
    for _ in 0_i32..1_500_i32 {
        if !state.busy.get_untracked() {
            break;
        }
        tick().await?;
    }
    SILENT_WORKER.with(|value| value.set(false));
    if accepted_callbacks.get_untracked() != 1
        || now() - deadline_started < 9_900.0_f64
        || !state.message.get().contains("deadline")
        || state.busy.get_untracked()
        || state.job.with_value(Option::is_some)
        || ui.editor.with_untracked(Editor::accepted_config_key) != accepted
    {
        return Err("timeout leaked job or replaced accepted project".into());
    }
    let lease = originals::Materialization::acquire()?;
    drop(lease);

    Ok(())
}

#[cfg(feature = "browser-tests")]
/// Returns success after exercising malformed/current/cancelled/stale replies and
/// the packaged worker and actual ten-second deadline through `ui`; the test edits only the isolated editor state.
///
/// # Errors
/// Return JS exceptions or unexpected worker cleanup, deadline and admission results.
///
/// # Panics
/// Asserts that the racing view-name edit publishes its reported revision.
// CLIPPY-LOCAL W023 — The conversion fixture dispatches events to a live browser worker.
#[expect(
    clippy::future_not_send,
    reason = "The conversion fixture dispatches events to a live browser worker"
)]
pub(super) async fn browser_cases(ui: &Ui) -> Result<(), wasm_bindgen::JsValue> {
    use super::WithValue as _;
    use super::browser_tests::{tick, until};
    let state = Importer {
        feedback: ui.notice,
        job: StoredValue::new_local(None),
        generation: RwSignal::new(0),
        busy: RwSignal::new(false),
        message: startup::ProjectMessage::new(ui.editor, String::new()),
        stamp: RwSignal::new(None),
        token: RwSignal::new(None),
        lease: StoredValue::new_local(None),
        editor: ui.editor,
    };
    // Fixed 1x1 red RGBA PNG, standard chunks/CRC, no source decoder double.
    let source: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 31, 21,
        196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 240, 31, 0, 5, 0, 1, 255, 137, 153, 61, 29,
        0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];
    let converted = dashboard_startup_tools::convert(source, &Options::default()).map_err(|error| error.to_string())?;
    let valid_reply = js_sys::Object::new();
    if !Reflect::set(
        &valid_reply,
        &"asset".into(),
        &js_sys::Uint8Array::from(converted.asset.as_slice()).buffer(),
    )? {
        return Err("Browser rejected property assignment".into());
    }
    let summary = serde_json::to_string(&WorkerSummary::from(&converted)).map_err(|error| error.to_string())?;
    if !Reflect::set(&valid_reply, &"summary".into(), &summary.into())? {
        return Err("Browser rejected property assignment".into());
    }
    let valid_init = web_sys::MessageEventInit::new();
    valid_init.set_data(&valid_reply);
    let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(source));
    let file = web_sys::File::new_with_u8_array_sequence(&parts, "red-pixel.png")?;
    let accepted_callbacks = RwSignal::new(0_usize);
    let observed = accepted_callbacks;
    let callback = Callback::new(move |input: ArtworkImport| {
        observed.update(|count| *count = count.saturating_add(1));
        input.finished.run(false);
    });
    SILENT_WORKER.with(|value| value.set(true));
    start(ui, state, file.clone(), Options::default(), callback);
    until(|| state.job.with_value(Option::is_some)).await?;
    let worker = test_worker(state)?;
    let init = web_sys::MessageEventInit::new();
    init.set_data(&"malformed".into());
    if !worker.dispatch_event(&web_sys::MessageEvent::new_with_event_init_dict("message", &init)?.into())? {
        return Err("Browser test event was cancelled".into());
    }
    tick().await?;
    if state.busy.get_untracked() || state.job.with_value(Option::is_some) {
        return Err("malformed worker reply did not clean up job".into());
    }
    start(ui, state, file.clone(), Options::default(), callback);
    until(|| state.job.with_value(Option::is_some)).await?;
    let live_worker = test_worker(state)?;
    // Positive control: a complete current response reaches the real acceptance callback.
    if !live_worker.dispatch_event(&web_sys::MessageEvent::new_with_event_init_dict("message", &valid_init)?.into())? {
        return Err("Browser test event was cancelled".into());
    }
    until(|| accepted_callbacks.get_untracked() == 1).await?;
    start(ui, state, file.clone(), Options::default(), callback);
    until(|| state.job.with_value(Option::is_some)).await?;
    let cancelled_worker = test_worker(state)?;
    state.cancel();
    if !cancelled_worker
        .dispatch_event(&web_sys::MessageEvent::new_with_event_init_dict("message", &valid_init)?.into())?
    {
        return Err("Browser test event was cancelled".into());
    }
    if state.busy.get_untracked() {
        return Err("late cancelled message reactivated job".into());
    }
    stale_and_timed_out(ui, state, file, callback, accepted_callbacks, &valid_init).await?;
    // Check the generated loader, JS glue, Wasm conversion and transferred reply end to end.
    let actual = RwSignal::new(None);
    let response = Callback::new(move |input: ArtworkImport| {
        actual.set(Some((input.source, input.converted.asset)));
        input.finished.run(false);
    });
    let packaged = web_sys::File::new_with_u8_array_sequence(&parts, "packaged-red-pixel.png")?;
    start(ui, state, packaged, Options::default(), response);
    until(|| !state.busy.get_untracked()).await?;
    if !actual.with_untracked(|result| {
        result
            .as_ref()
            .is_some_and(|reply| reply.0.as_ref() == source && reply.1 == converted.asset)
    }) || state.job.with_value(Option::is_some)
        || state.lease.with_value(Option::is_some)
    {
        return Err("packaged conversion lost its source, changed output or leaked a job".into());
    }
    Ok(())
}

/// Private `Panel` builder and its mount call.
// CLIPPY-LOCAL V303 — Panel has both inherent and Leptos trait builder methods.
#[expect(
    clippy::same_name_method,
    reason = "Panel has both inherent and Leptos trait builder methods"
)]
// CLIPPY-LOCAL V304 — TypedBuilder emits an uninhabited missing-prop marker for Panel.
#[expect(
    clippy::empty_enums,
    reason = "TypedBuilder emits an uninhabited missing-prop marker for Panel"
)]
// CLIPPY-LOCAL V305 — Leptos rebinds the Panel props while unpacking the generated builder.
#[expect(
    clippy::shadow_reuse,
    reason = "Leptos rebinds the Panel props while unpacking the generated builder"
)]
mod panel_view {
    use super::*;
    /// Returns conversion controls for `ui`, passing admitted results to `on_accept`
    /// and exposing optional `retained` originals. Disposal/project changes cancel active
    /// work; conversion settings are validated separately from accepted project state.
    #[component]
    fn Panel(
        /// Shared project revision and startup geometry used to admit conversion results.
        ui: Ui,
        /// Callback receiving an admitted conversion plus revision-bound import authority.
        on_accept: Callback<ArtworkImport>,
        /// Optional reactive retained original; absent input omits re-editing, and an inner None means no current
        /// original.
        #[prop(optional)]
        retained: Option<Signal<Option<RetainedSource>>>,
    ) -> impl IntoView {
        // CLIPPY-LOCAL V300 — NumericOption has both inherent and Leptos trait builder methods.
        #[expect(
            clippy::same_name_method,
            reason = "NumericOption has both inherent and Leptos trait builder methods"
        )]
        // CLIPPY-LOCAL V301 — TypedBuilder emits an uninhabited missing-prop marker for NumericOption.
        #[expect(
            clippy::empty_enums,
            reason = "TypedBuilder emits an uninhabited missing-prop marker for NumericOption"
        )]
        // CLIPPY-LOCAL V302 — Leptos rebinds the NumericOption props while unpacking the generated builder.
        #[expect(
            clippy::shadow_reuse,
            reason = "Leptos rebinds the NumericOption props while unpacking the generated builder"
        )]
        {
            /// Returns a raw numeric input for `field` in `numbers`; editing cancels `state`
            /// and retains at most 32 input bytes or an explicit invalid marker for later admission.
            #[component]
            fn NumericOption(
                /// Conversion owner whose current job is cancelled before changing numeric input.
                state: Importer,
                /// Retained raw numeric text, including invalid input awaiting admission.
                numbers: RwSignal<Numbers>,
                /// Conversion option whose label and raw text are displayed.
                field: Number,
            ) -> impl IntoView {
                // CLIPPY-LOCAL V127 — The view macro qualifies its generated HTML paths.
                #[expect(
                    clippy::absolute_paths,
                    reason = "Leptos emits absolute element constructors for NumericOption (2 tags)"
                )]
                {
                    view! {<label>{field.label()}<input type="text" inputmode="numeric" maxlength="32" aria-label=field.label()
                    prop:value=move ||numbers.with(|draft|draft.text(field).to_owned()) on:input=move |event| {
                        state.cancel();
                        let input=event_target::<web_sys::HtmlInputElement>(&event);
                        let text=io::bounded_input(&input,32).unwrap_or_else(||"[input exceeds limit]".into());
                        numbers.update(|draft|draft.set(field,&text));
                    }/></label>}
                }
            }

            let options = RwSignal::new(Options::default());
            let numbers = RwSignal::new(Numbers::new(&Options::default()));
            let admitted = Signal::derive(move || {
                let mut base = options.get();
                base.geometry = ui.editor.with(|editor| {
                    editor
                        .startup_profile()
                        .effective_splash_orientation(editor.preview().config().orientation)
                        .geometry()
                });
                numbers.with(|draft| draft.options(&base))
            });
            let state = Importer {
                feedback: ui.notice,
                job: StoredValue::new_local(None),
                generation: RwSignal::new(0),
                busy: RwSignal::new(false),
                message: startup::ProjectMessage::new(ui.editor, String::new()),
                stamp: RwSignal::new(None),
                token: RwSignal::new(None),
                lease: StoredValue::new_local(None),
                editor: ui.editor,
            };
            let blocked = move || {
                state.busy.get()
                    || ui.file_busy()
                    || ui.inspection_active()
                    || ui.editor.with(Editor::has_startup_draft)
            };
            on_cleanup(move || state.cancel());
            let effect = Effect::new(move |_| {
                let current = ui.editor.with(Editor::stamp);
                if state.busy.get() && state.stamp.get() != Some(current) {
                    state.fail("Project changed; conversion cancelled.");
                }
            });
            on_cleanup(move || effect.stop());
            // CLIPPY-LOCAL V128 — The view macro qualifies its generated HTML paths.
            #[expect(
                clippy::absolute_paths,
                reason = "Leptos emits absolute element constructors for Panel (28 tags)"
            )]
            {
                view! {<details class="workspace-group startup-artwork"><summary>"Custom artwork"</summary><div class="startup-body">
                    <div class="startup-source"><div><strong>{move ||retained.and_then(|retained_source|retained_source.get()).map_or_else(|| "No original selected".into(), |current_source|current_source.label)}</strong><small>{move ||retained.and_then(|retained_source|retained_source.get()).map_or_else(|| "Choose a PNG or GIF to create your animation".into(), |current_source|format!("Retained original · {:.1} KiB",f64::from(current_source.source.recipe().source_length)/1_024.0_f64))}</small></div><span class="startup-limit">"SOURCE ≤ 8 MiB"<br/>"DEVICE ≤ 512 KiB"</span></div>
                    <p class="hint">{move ||ui.editor.with(|editor|{let geometry=editor.startup_profile().effective_splash_orientation(editor.preview().config().orientation).geometry();format!("Conversion target: {} × {}. Restoring recorded settings preserves fit, matte and timing; the current Splash shape remains the target.",geometry.width(),geometry.height())})}</p>
                    <p class="hint">"PNG, PNG sprite sheet or animated GIF. Original artwork is retained with the project; only converted pixels enter the device. Maximum 8 MiB input and 512 KiB animation."</p>
                    <div class="startup-grid startup-grid-three"><label>"Source format"<select prop:value=move ||match options.get().kind{SourceKind::Png=>"png",SourceKind::Gif=>"gif",SourceKind::SpriteSheet=>"sheet"} on:change=move |event|{state.cancel();options.update(|settings|{settings.kind=match event_target_value(&event).as_str(){"gif"=>SourceKind::Gif,"sheet"=>SourceKind::SpriteSheet,_=>SourceKind::Png};settings.sheet=(settings.kind == SourceKind::SpriteSheet).then_some(Sheet{columns:1,rows:1,frame_ms:100});});}><option value="png">"PNG still"</option><option value="gif">"Animated GIF"</option><option value="sheet">"PNG sprite sheet"</option></select></label>
                    <label>"Fit"<select prop:value=move ||match options.get().fit{Fit::Contain=>"contain",Fit::Cover=>"cover",Fit::Stretch=>"stretch"} on:change=move |event|{state.cancel();options.update(|settings|settings.fit=match event_target_value(&event).as_str(){"cover"=>Fit::Cover,"stretch"=>Fit::Stretch,_=>Fit::Contain});}><option value="contain">"Contain"</option><option value="cover">"Crop to fill"</option><option value="stretch">"Stretch"</option></select></label>
                    <label>"Matte"<input type="color" prop:value=move ||{let [red,green,blue]=options.get().matte_rgb;format!("#{red:02x}{green:02x}{blue:02x}")} on:input=move |event|{state.cancel();let value=event_target_value(&event);if let Some(hex)=value.strip_prefix('#') && hex.len()==6 && let Ok(color)=u32::from_str_radix(hex,16){
                        let [_,red,green,blue]=color.to_be_bytes();
                        options.update(|settings|settings.matte_rgb=[red,green,blue]);
                    }}/></label>
                    </div><div class="startup-grid startup-grid-three"><NumericOption state=state numbers=numbers field=Number::Fps/><NumericOption state=state numbers=numbers field=Number::Start/><NumericOption state=state numbers=numbers field=Number::End/></div>
                    <p class="hint">"Select at most 10 seconds. Frames are sampled from the source timeline; very short final intervals merge into the preceding frame. GIF loop counts are informational; the startup Loop setting controls playback."</p>
                    <div class="startup-grid startup-grid-three" hidden=move ||options.get().kind!=SourceKind::SpriteSheet><NumericOption state=state numbers=numbers field=Number::Columns/><NumericOption state=state numbers=numbers field=Number::Rows/><NumericOption state=state numbers=numbers field=Number::Frame/></div>
                    <p role="status" hidden=move ||admitted.get().is_ok()>"INVALID CONVERSION OPTIONS \u{b7} correct the numbers before converting. Accepted artwork remains unchanged."</p>
                    <label hidden=move ||options.get().kind!=SourceKind::Gif>"GIF disposal background"<select prop:value=move ||if options.get().gif_background==GifBackground::Logical{"logical"}else{"transparent"} on:change=move |event|{state.cancel();options.update(|settings|settings.gif_background=if event_target_value(&event)=="transparent"{GifBackground::Transparent}else{GifBackground::Logical});}><option value="logical">"GIF logical background"</option><option value="transparent">"Transparent compatibility"</option></select></label>
                    <div class="startup-actions"><button disabled=move ||blocked()||retained.and_then(|retained_source|retained_source.get()).is_none() on:click=move |_|{if let Some(source)=retained.and_then(|retained_source|retained_source.get_untracked()){state.cancel();numbers.set(Numbers::new(&source.options));options.set(source.options);}}>"Restore original conversion settings"</button>
                    <button disabled=move ||blocked()||retained.and_then(|retained_source|retained_source.get()).is_none()||admitted.get().is_err() on:click=move |_|{if !super::untrack_with_diagnostics(blocked) && let (Some(source),Ok(admitted_options))=(retained.and_then(|retained_source|retained_source.get_untracked()),admitted.get_untracked()){start_retained(&ui,state,source,admitted_options,on_accept);}}>"Convert retained original"</button></div>
                    <button disabled=move ||blocked()||retained.and_then(|retained_source|retained_source.get()).is_none() on:click=move |_|{if !super::untrack_with_diagnostics(blocked) && let Some(source)=retained.and_then(|retained_source|retained_source.get_untracked()){let recorded_options=source.options;start_retained(&ui,state,source,recorded_options,on_accept);}}>"Reconvert original with recorded fit and timing"</button>
                    <p class="hint" hidden=move ||retained.and_then(|retained_source|retained_source.get()).is_some()>"No retained original is available. Reimport the source to change conversion options."</p>
                    <label>"Choose artwork"<input type="file" disabled=move ||blocked()||admitted.get().is_err() accept="image/png,image/gif,.png,.gif" on:change=move |event|{let input=event_target::<web_sys::HtmlInputElement>(&event);let file=input.files().and_then(|files|files.get(0));input.set_value("");if !super::untrack_with_diagnostics(blocked) && let (Some(selected_file),Ok(admitted_options))=(file,admitted.get_untracked()){start(&ui,state,selected_file,admitted_options,on_accept);}}/></label>
                    <button disabled=move ||!state.busy.get() on:click=move |_|{state.cancel();state.message.set("Conversion cancelled; accepted artwork retained.".into());}>"Cancel conversion"</button>
                    <p class="startup-status" class:working=move ||state.busy.get() role="status">{move ||state.message.get()}</p>
                </div></details>}
            }
        }
    }

    /// Return the Panel view with `ui`, `on_accept`, `retained` bound to this mount.
    pub(in super::super) fn panel(
        ui: &Ui,
        on_accept: Callback<ArtworkImport>,
        retained: Signal<Option<RetainedSource>>,
    ) -> impl IntoView + use<> {
        view! { <Panel ui=*ui on_accept retained/> }
    }
}
pub(super) use self::panel_view::panel;
