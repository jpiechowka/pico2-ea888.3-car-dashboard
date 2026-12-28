//! One replaceable Rust Worker; editor identity controls acceptance. The ten-second
//! deadline starts after the first file read, covering worker startup/conversion and
//! the subsequent original read until handoff. File reads themselves are not cancelled.
//! See [worker termination](https://html.spec.whatwg.org/multipage/workers.html#dom-worker-terminate).
use std::sync::Arc;

use dashboard_configurator::artwork_draft::{Number, Numbers, WorkerSummary};
use dashboard_startup_tools::{Converted, Fit, GifBackground, MAX_SOURCE_BYTES, Options, Sheet, SourceKind};
use wasm_bindgen::closure::Closure;

use super::*;

#[derive(Clone)]
/// Original artwork owner and recorded conversion recipe available for reopening.
pub(super) struct RetainedSource {
    /// Immutable artwork handle retaining embedded bytes or an external browser pin.
    pub source: Arc<dashboard_config_tools::project::Artwork>,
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
    /// Materialization lease retained until ownership passes to ArtworkImport.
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
        let _ = self.generation.try_update(|n| *n = n.saturating_add(1));
        if let Some(Some(token)) = self.token.try_get_untracked() {
            let _ = self.editor.try_update(|e| {
                let _ = e.cancel_import(token);
            });
        }
        let _ = self.token.try_set(None);
        let _ = self.lease.try_update_value(|lease| *lease = None);
        let _ = self.job.try_update_value(|job| *job = None);
        let _ = self.busy.try_set(false);
    }

    /// Returns whether `generation` or `ui`'s editor `stamp` has changed or disposed;
    /// a stamp mismatch also cancels resources and reports project-change failure.
    fn stale(
        self,
        ui: Ui,
        generation: u64,
        stamp: EditorStamp,
    ) -> bool {
        if self.generation.try_get_untracked() != Some(generation) {
            return true;
        }
        if ui.editor.try_with_untracked(Editor::stamp) != Some(stamp) {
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
        self.message
            .try_set(format!("{message} Previous accepted artwork retained."));
    }
}
/// Replaces `state`'s conversion of `file` using `options` and `ui`'s effective
/// splash geometry; admitted output transfers its lease/token to `on_accept`. Rejects
/// source metadata over 8 MiB, pending inspection, exhausted identity or lease conflict.
/// Every async result checks generation/stamp; malformed output, worker/read/deadline
/// failures preserve accepted artwork. Panics only if fixed Options serialization fails.
fn start(
    ui: Ui,
    state: Importer,
    file: web_sys::File,
    mut options: Options,
    on_accept: Callback<ArtworkImport>,
) {
    // Capture effective target with the editor stamp; every async boundary checks it.
    options.geometry = ui.editor.with_untracked(|e| {
        e.startup_profile()
            .effective_splash_orientation(e.preview().config().orientation)
            .geometry()
    });
    state.cancel();
    if file.size() > MAX_SOURCE_BYTES as f64 {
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
    let lease = match originals::Materialization::acquire() {
        Ok(v) => v,
        Err(_) => {
            state.fail("Another original-artwork operation is running.");
            return;
        }
    };
    let mut token = Err(EditorError::InvalidDraft);
    ui.editor.update(|e| token = e.begin_import());
    let Ok(token) = token else {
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
        if state.stale(ui, generation, stamp) {
            return;
        }
        let source = match source_result {
            Ok(value) => value,
            Err(_) => {
                state.fail("Could not read image.");
                return;
            }
        };
        if state.stale(ui, generation, stamp) {
            return;
        }
        let worker = match web_sys::Worker::new(worker_url()) {
            Ok(worker) => worker,
            Err(_) => {
                state.fail("Artwork worker unavailable.");
                return;
            }
        };
        let sender = worker.clone();
        let options_text = serde_json::to_string(&options).expect("bounded options");
        let mut pending = Some(source);
        let message = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |event: web_sys::MessageEvent| {
            if state.stale(ui, generation, stamp) {
                return;
            }
            let data = event.data();
            if data.as_string().as_deref() == Some("ready") {
                if let Some(source) = pending.take() {
                    let request = js_sys::Object::new();
                    if !matches!(js_sys::Reflect::set(&request, &"source".into(), &source), Ok(true)) {
                        state.fail("Could not prepare artwork worker request.");
                        return;
                    };
                    if !matches!(
                        js_sys::Reflect::set(&request, &"options".into(), &options_text.clone().into()),
                        Ok(true)
                    ) {
                        state.fail("Could not prepare artwork worker request.");
                        return;
                    };
                    let transfer = js_sys::Array::of1(&source);
                    if sender.post_message_with_transfer(&request, &transfer).is_err() {
                        state.fail("Could not send artwork to worker.");
                    }
                }
                return;
            }
            if let Ok(error) = js_sys::Reflect::get(&data, &"error".into())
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
            let result = (|| -> Option<Converted> {
                let asset = js_sys::Reflect::get(&data, &"asset".into())
                    .ok()?
                    .dyn_into::<js_sys::ArrayBuffer>()
                    .ok()?;
                if asset.byte_length() as usize > startup_asset::MAX_ASSET_BYTES {
                    return None;
                }
                let summary = js_sys::Reflect::get(&data, &"summary".into()).ok()?;
                if !summary.is_string() {
                    return None;
                }
                let summary: js_sys::JsString = summary.unchecked_into();
                if summary.length() > 512 {
                    return None;
                }
                let metadata = serde_json::from_str::<WorkerSummary>(&String::from(summary)).ok()?;
                Some(metadata.with_asset(js_sys::Uint8Array::new(&asset).to_vec()))
            })();
            let Some(converted) = result else {
                state.fail("Invalid worker response.");
                return;
            };
            if startup_asset::Asset::parse(&converted.asset).map_or(true, |asset| asset.geometry() != options.geometry)
            {
                state.fail("Converted animation failed validation.");
                return;
            }
            let file = file.clone();
            let options = options.clone();
            // The converted payload is bounded and geometry-checked before the original is retained.
            // Terminate before materializing the one original for project acceptance.
            sender.terminate();
            wasm_bindgen_futures::spawn_local(async move {
                let original = wasm_bindgen_futures::JsFuture::from(file.array_buffer()).await;
                if state.stale(ui, generation, stamp) {
                    return;
                }
                let Ok(original) = original else {
                    state.fail("Could not retain original artwork.");
                    return;
                };
                let source = js_sys::Uint8Array::new(&original);
                if source.length() as usize > MAX_SOURCE_BYTES {
                    state.fail("Original artwork exceeds the size limit.");
                    return;
                }
                let label = file
                    .name()
                    .chars()
                    .filter(|c| !c.is_control() && *c != '/' && *c != '\\')
                    .take(32)
                    .collect::<String>();
                state.job.update_value(|job| *job = None);
                state
                    .message
                    .set("Conversion validated; retaining original in browser storage…".into());
                let Converted {
                    source_width: width,
                    source_height: height,
                    source_frames: frames,
                    zero_delay_frames: zero,
                    timing_changed: timing,
                    ..
                } = converted;
                let finished = Callback::new(move |accepted| {
                    if state.generation.try_get_untracked() != Some(generation) {
                        return;
                    }
                    state.cancel();
                    state.message.set(if accepted {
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
                        let mut lease = None;
                        state.lease.update_value(|v| lease = v.take());
                        let Some(lease) = lease else {
                            return;
                        };
                        lease
                    },
                });
            });
        });
        let error = Closure::<dyn FnMut(web_sys::ErrorEvent)>::new(move |_| {
            if !state.stale(ui, generation, stamp) {
                state.fail("Artwork worker failed.");
            }
        });
        worker.set_onmessage(Some(message.as_ref().unchecked_ref()));
        worker.set_onerror(Some(error.as_ref().unchecked_ref()));
        let timeout = match set_timeout_with_handle(
            move || {
                if state.generation.try_get_untracked() == Some(generation) {
                    state.fail("Conversion exceeded its 10-second deadline.");
                }
            },
            std::time::Duration::from_secs(10),
        ) {
            Ok(handle) => handle,
            Err(_) => {
                worker.terminate();
                state.fail("Could not establish conversion deadline.");
                return;
            }
        };
        state.job.set_value(Some(Job {
            worker,
            _message: message,
            _error: error,
            timeout,
        }));
    });
}

/// Reopens `source` under `state` after verifying its retained bytes, then converts
/// with `options` and `on_accept` against `ui`'s current splash geometry. Stale stamp/token,
/// verification and File creation failures cannot replace accepted artwork.
fn start_retained(
    ui: Ui,
    state: Importer,
    source: RetainedSource,
    options: Options,
    on_accept: Callback<ArtworkImport>,
) {
    state.cancel();
    if state.generation.get_untracked() == u64::MAX {
        state.fail("Import generation exhausted.");
        return;
    }
    let mut token = Err(EditorError::InvalidDraft);
    ui.editor.update(|e| token = e.begin_import());
    let Ok(token) = token else {
        state.fail("Finish current edits before reopening artwork.");
        return;
    };
    let stamp = ui.editor.with_untracked(Editor::stamp);
    let generation = state.generation.get_untracked();
    state.token.set(Some(token));
    state.stamp.set(Some(stamp));
    state.busy.set(true);
    state.message.set("Verifying retained original…".into());
    wasm_bindgen_futures::spawn_local(async move {
        let result = originals::verified_blob(source.source).await;
        if state.stale(ui, generation, stamp)
            || ui.editor.try_with_untracked(|e| e.import_is_current(token)) != Some(true)
        {
            return;
        }
        match result {
            Ok(blob) => {
                let parts = js_sys::Array::of1(&blob);
                match web_sys::File::new_with_blob_sequence(&parts, &source.label) {
                    Ok(file) => start(ui, state, file, options, on_accept),
                    Err(_) => state.fail("Could not reopen retained original."),
                }
            }
            Err(_) => state.fail("Retained original could not be verified."),
        }
    });
}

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
    view! {<label>{field.label()}<input type="text" inputmode="numeric" maxlength="32" aria-label=field.label()
    prop:value=move ||numbers.with(|n|n.text(field).to_owned()) on:input=move |event| {
        state.cancel();
        let input=event_target::<web_sys::HtmlInputElement>(&event);
        let text=io::bounded_input(&input,32).unwrap_or_else(||"[input exceeds limit]".into());
        numbers.update(|n|n.set(field,&text));
    }/></label>}
}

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
    let options = RwSignal::new(Options::default());
    let numbers = RwSignal::new(Numbers::new(&Options::default()));
    let admitted = Signal::derive(move || {
        let mut base = options.get();
        base.geometry = ui.editor.with(|e| {
            e.startup_profile()
                .effective_splash_orientation(e.preview().config().orientation)
                .geometry()
        });
        numbers.with(|n| n.options(&base))
    });
    let state = Importer {
        job: StoredValue::new_local(None),
        generation: RwSignal::new(0),
        busy: RwSignal::new(false),
        message: startup::ProjectMessage::new(ui.editor, String::new()),
        stamp: RwSignal::new(None),
        token: RwSignal::new(None),
        lease: StoredValue::new_local(None),
        editor: ui.editor,
    };
    on_cleanup(move || state.cancel());
    let effect = Effect::new(move |_| {
        let current = ui.editor.with(Editor::stamp);
        if state.busy.get() && state.stamp.get() != Some(current) {
            state.fail("Project changed; conversion cancelled.");
        }
    });
    on_cleanup(move || effect.stop());
    view! {<details class="workspace-group startup-artwork"><summary>"Custom artwork"</summary><div class="startup-body">
        <div class="startup-source"><div><strong>{move ||retained.and_then(|r|r.get()).map_or("No original selected".into(), |s|s.label)}</strong><small>{move ||retained.and_then(|r|r.get()).map_or("Choose a PNG or GIF to create your animation".into(), |s|format!("Retained original · {:.1} KiB",s.source.recipe().source_length as f64/1024.0))}</small></div><span class="startup-limit">"SOURCE ≤ 8 MiB"<br/>"DEVICE ≤ 512 KiB"</span></div>
        <p class="hint">{move ||ui.editor.with(|e|{let g=e.startup_profile().effective_splash_orientation(e.preview().config().orientation).geometry();format!("Conversion target: {} × {}. Restoring recorded settings preserves fit, matte and timing; the current Splash shape remains the target.",g.width(),g.height())})}</p>
        <p class="hint">"PNG, PNG sprite sheet or animated GIF. Original artwork is retained with the project; only converted pixels enter the device. Maximum 8 MiB input and 512 KiB animation."</p>
        <div class="startup-grid startup-grid-three"><label>"Source format"<select prop:value=move ||match options.get().kind{SourceKind::Png=>"png",SourceKind::Gif=>"gif",SourceKind::SpriteSheet=>"sheet"} on:change=move |e|{state.cancel();options.update(|o|{o.kind=match event_target_value(&e).as_str(){"gif"=>SourceKind::Gif,"sheet"=>SourceKind::SpriteSheet,_=>SourceKind::Png};o.sheet=if o.kind==SourceKind::SpriteSheet{Some(Sheet{columns:1,rows:1,frame_ms:100})}else{None};});}><option value="png">"PNG still"</option><option value="gif">"Animated GIF"</option><option value="sheet">"PNG sprite sheet"</option></select></label>
        <label>"Fit"<select prop:value=move ||match options.get().fit{Fit::Contain=>"contain",Fit::Cover=>"cover",Fit::Stretch=>"stretch"} on:change=move |e|{state.cancel();options.update(|o|o.fit=match event_target_value(&e).as_str(){"cover"=>Fit::Cover,"stretch"=>Fit::Stretch,_=>Fit::Contain});}><option value="contain">"Contain"</option><option value="cover">"Crop to fill"</option><option value="stretch">"Stretch"</option></select></label>
        <label>"Matte"<input type="color" prop:value=move ||{let c=options.get().matte_rgb;format!("#{:02x}{:02x}{:02x}",c[0],c[1],c[2])} on:input=move |e|{state.cancel();let value=event_target_value(&e);if value.len()==7&&value.starts_with('#')&& let Ok(color)=u32::from_str_radix(&value[1..],16){options.update(|o|o.matte_rgb=[(color>>16)as u8,(color>>8)as u8,color as u8]);}}/></label>
        </div><div class="startup-grid startup-grid-three"><NumericOption state=state numbers=numbers field=Number::Fps/><NumericOption state=state numbers=numbers field=Number::Start/><NumericOption state=state numbers=numbers field=Number::End/></div>
        <p class="hint">"Select at most 10 seconds. Frames are sampled from the source timeline; very short final intervals merge into the preceding frame. GIF loop counts are informational; the startup Loop setting controls playback."</p>
        <div class="startup-grid startup-grid-three" hidden=move ||options.get().kind!=SourceKind::SpriteSheet><NumericOption state=state numbers=numbers field=Number::Columns/><NumericOption state=state numbers=numbers field=Number::Rows/><NumericOption state=state numbers=numbers field=Number::Frame/></div>
        <p role="status" hidden=move ||admitted.get().is_ok()>"INVALID CONVERSION OPTIONS · correct the numbers before converting. Accepted artwork remains unchanged."</p>
        <label hidden=move ||options.get().kind!=SourceKind::Gif>"GIF disposal background"<select prop:value=move ||if options.get().gif_background==GifBackground::Logical{"logical"}else{"transparent"} on:change=move |e|{state.cancel();options.update(|o|o.gif_background=if event_target_value(&e)=="transparent"{GifBackground::Transparent}else{GifBackground::Logical});}><option value="logical">"GIF logical background"</option><option value="transparent">"Transparent compatibility"</option></select></label>
        <div class="startup-actions"><button disabled=move ||retained.and_then(|r|r.get()).is_none() on:click=move |_|{if let Some(source)=retained.and_then(|r|r.get_untracked()){state.cancel();numbers.set(Numbers::new(&source.options));options.set(source.options);}}>"Restore original conversion settings"</button>
        <button disabled=move ||retained.and_then(|r|r.get()).is_none()||admitted.get().is_err() on:click=move |_|{if let (Some(source),Ok(options))=(retained.and_then(|r|r.get_untracked()),admitted.get_untracked()){start_retained(ui,state,source,options,on_accept);}}>"Convert retained original"</button></div>
        <button disabled=move ||retained.and_then(|r|r.get()).is_none() on:click=move |_|{if let Some(source)=retained.and_then(|r|r.get_untracked()){let options=source.options.clone();start_retained(ui,state,source,options,on_accept);}}>"Reconvert original with recorded fit and timing"</button>
        <p class="hint" hidden=move ||retained.and_then(|r|r.get()).is_some()>"No retained original is available. Reimport the source to change conversion options."</p>
        <label>"Choose artwork"<input type="file" disabled=move ||admitted.get().is_err() accept="image/png,image/gif,.png,.gif" on:change=move |e|{let input=event_target::<web_sys::HtmlInputElement>(&e);let file=input.files().and_then(|files|files.get(0));input.set_value("");if let (Some(file),Ok(options))=(file,admitted.get_untracked()){start(ui,state,file,options,on_accept);}}/></label>
        <button disabled=move ||!state.busy.get() on:click=move |_|{state.cancel();state.message.set("Conversion cancelled; accepted artwork retained.".into());}>"Cancel conversion"</button>
        <p class="startup-status" role="status">{move ||state.message.get()}</p>
    </div></details>}
}

/// Returns the relative generated worker loader, or the silent isolated endpoint
/// while the browser failure fixture explicitly enables it.
fn worker_url() -> &'static str {
    #[cfg(feature = "browser-tests")]
    if SILENT_WORKER.with(std::cell::Cell::get) {
        return "/__silent_worker";
    }
    "./startup-worker_loader.js"
}
#[cfg(feature = "browser-tests")]
thread_local! {
/// Isolated fixture override; production always uses the generated Rust worker loader.
static SILENT_WORKER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

#[cfg(feature = "browser-tests")]
/// Returns success after exercising malformed/current/cancelled/stale replies and
/// the actual ten-second deadline through `ui`; failures return JS errors, fixture
/// assumptions may panic, and the test edits the isolated editor state.
pub(super) async fn browser_cases(ui: Ui) -> Result<(), wasm_bindgen::JsValue> {
    use super::browser_tests::{tick, until};
    let state = Importer {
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
    let converted = dashboard_startup_tools::convert(source, &Options::default()).unwrap();
    let valid_reply = js_sys::Object::new();
    if !js_sys::Reflect::set(
        &valid_reply,
        &"asset".into(),
        &js_sys::Uint8Array::from(converted.asset.as_slice()).buffer(),
    )? {
        return Err("Browser rejected property assignment".into());
    };
    let summary = serde_json::to_string(&WorkerSummary::from(&converted)).unwrap();
    if !js_sys::Reflect::set(&valid_reply, &"summary".into(), &summary.into())? {
        return Err("Browser rejected property assignment".into());
    };
    let valid_init = web_sys::MessageEventInit::new();
    valid_init.set_data(&valid_reply);
    let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(source));
    let file = web_sys::File::new_with_u8_array_sequence(&parts, "red-pixel.png")?;
    let accepted_callbacks = RwSignal::new(0usize);
    let observed = accepted_callbacks;
    let callback = Callback::new(move |input: ArtworkImport| {
        observed.update(|count| *count += 1);
        input.finished.run(false);
    });
    SILENT_WORKER.with(|value| value.set(true));
    start(ui, state, file.clone(), Options::default(), callback);
    until(|| state.job.with_value(|job| job.is_some())).await;
    let worker = state.job.with_value(|job| job.as_ref().unwrap().worker.clone());
    let init = web_sys::MessageEventInit::new();
    init.set_data(&"malformed".into());
    if !worker.dispatch_event(&web_sys::MessageEvent::new_with_event_init_dict("message", &init)?.into())? {
        return Err("Browser test event was cancelled".into());
    };
    tick().await;
    if state.busy.get_untracked() || state.job.with_value(|job| job.is_some()) {
        return Err("malformed worker reply did not clean up job".into());
    }
    start(ui, state, file.clone(), Options::default(), callback);
    until(|| state.job.with_value(|job| job.is_some())).await;
    let worker = state.job.with_value(|job| job.as_ref().unwrap().worker.clone());
    // Positive control: a complete current response reaches the real acceptance callback.
    if !worker.dispatch_event(&web_sys::MessageEvent::new_with_event_init_dict("message", &valid_init)?.into())? {
        return Err("Browser test event was cancelled".into());
    };
    until(|| accepted_callbacks.get_untracked() == 1).await;
    start(ui, state, file.clone(), Options::default(), callback);
    until(|| state.job.with_value(|job| job.is_some())).await;
    let worker = state.job.with_value(|job| job.as_ref().unwrap().worker.clone());
    state.cancel();
    if !worker.dispatch_event(&web_sys::MessageEvent::new_with_event_init_dict("message", &valid_init)?.into())? {
        return Err("Browser test event was cancelled".into());
    };
    if state.busy.get_untracked() {
        return Err("late cancelled message reactivated job".into());
    }
    start(ui, state, file.clone(), Options::default(), callback);
    until(|| state.job.with_value(|job| job.is_some())).await;
    let worker = state.job.with_value(|job| job.as_ref().unwrap().worker.clone());
    ui.editor.update(|e| {
        assert_eq!(
            e.set_raw(
                e.field_token(),
                RawField::ViewName(e.selection().view),
                "Worker race".into(),
            )
            .unwrap(),
            e.revision()
        );
    });
    let accepted = ui.editor.with_untracked(Editor::accepted_config_key);
    if !worker.dispatch_event(&web_sys::MessageEvent::new_with_event_init_dict("message", &valid_init)?.into())? {
        return Err("Browser test event was cancelled".into());
    };
    tick().await;
    if accepted_callbacks.get_untracked() != 1
        || !state.message.get().contains("Project changed")
        || state.busy.get_untracked()
        || ui.editor.with_untracked(Editor::accepted_config_key) != accepted
    {
        return Err("stale worker completion replaced newer editor".into());
    }
    let deadline_started = now();
    start(ui, state, file, Options::default(), callback);
    // Exercise the actual production ten-second timeout, without time compression.
    for _ in 0..1500 {
        if !state.busy.get_untracked() {
            break;
        }
        tick().await;
    }
    SILENT_WORKER.with(|value| value.set(false));
    if accepted_callbacks.get_untracked() != 1
        || now() - deadline_started < 9900.0
        || !state.message.get().contains("deadline")
        || state.busy.get_untracked()
        || state.job.with_value(|job| job.is_some())
        || ui.editor.with_untracked(Editor::accepted_config_key) != accepted
    {
        return Err("timeout leaked job or replaced accepted project".into());
    }
    let lease = originals::Materialization::acquire()?;
    drop(lease);
    Ok(())
}

/// Return the Panel view with `ui`, `on_accept`, `retained` bound to this mount.
pub(super) fn panel(
    ui: Ui,
    on_accept: Callback<ArtworkImport>,
    retained: Signal<Option<RetainedSource>>,
) -> impl IntoView {
    view! { <Panel ui on_accept retained/> }
}
