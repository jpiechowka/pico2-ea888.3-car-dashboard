//! Procedural-profile controls and inspection through Studio's existing canvas.
use alloc::sync::Arc;

use dashboard_config_tools::project;
use dashboard_configurator::artwork_draft::ProjectFeedback;
use dashboard_core::startup::{StartupProfile, StartupStatus, StartupTheme};
use dashboard_startup_tools as conversion;

use super::{
    AnyView,
    AriaAttributes as _,
    Callable as _,
    Callback,
    ClassAttribute as _,
    CollectView as _,
    Editor,
    EditorError,
    ElementChild as _,
    Get as _,
    GetUntracked as _,
    GlobalAttributes as _,
    IntoAny as _,
    IntoView,
    IsDisposed as _,
    OnAttribute as _,
    PreviewMode,
    PropAttribute as _,
    RwSignal,
    Set as _,
    Show,
    Signal,
    StartupNumber,
    Ui,
    Update as _,
    With as _,
    WithUntracked as _,
    component,
    event_target,
    event_target_checked,
    event_target_value,
    io,
    orientation,
    originals,
    simulation,
    stage,
    startup_artwork,
    view,
};

/// Scope both panel and worker feedback without a reactive reset racing publication.
#[derive(Clone, Copy)]
pub(super) struct ProjectMessage {
    /// Current editor used to bind and filter feedback by accepted project identity.
    editor: RwSignal<Editor>,
    /// Last project-bound message, hidden when its captured project is no longer current.
    value: RwSignal<ProjectFeedback>,
}
impl ProjectMessage {
    /// Returns feedback ownership for `editor`, binding initial `text` to its current project.
    pub(super) fn new(
        editor: RwSignal<Editor>,
        text: String,
    ) -> Self {
        Self {
            editor,
            value: RwSignal::new(editor.with_untracked(|model| ProjectFeedback::new(model, text))),
        }
    }

    /// Binds `text` to the current project; disposed editor/message signals are ignored.
    pub(super) fn set(
        self,
        text: String,
    ) {
        self.try_set(text);
    }

    /// Binds `text` only if editor and message owners still exist; disposal is a no-op.
    pub(super) fn try_set(
        self,
        text: String,
    ) {
        if let Some(value) = self
            .editor
            .try_with_untracked(|editor| ProjectFeedback::new(editor, text))
            && !self.value.is_disposed()
        {
            self.value.set(value);
        }
    }

    /// Returns the message only for its current project identity, otherwise an empty string.
    pub(super) fn get(self) -> String {
        self.editor
            .with(|editor| self.value.with(|value| value.text(editor).to_owned()))
    }
}

#[derive(Clone, Copy)]
/// Startup UI projection and preview-only controls; accepted settings live in the editor.
pub(super) struct State {
    /// Reactive accepted startup profile shared with complete-project history.
    pub profile: Signal<StartupProfile>,
    /// Preview-only reduced-motion toggle, initially false; does not rewrite the profile.
    pub reduced: RwSignal<bool>,
    /// Project-scoped panel and worker feedback.
    pub message: ProjectMessage,
}
impl State {
    /// Returns startup projections for `editor`, preview defaults and project-bound guidance.
    pub(super) fn new(editor: RwSignal<Editor>) -> Self {
        Self {
            profile: Signal::derive(move || editor.with(Editor::startup_profile)),
            reduced: RwSignal::new(false),
            message: ProjectMessage::new(
                editor,
                "Startup belongs to the complete Studio project and shares Undo / Redo.".into(),
            ),
        }
    }

    /// Applies `mutate` to the current profile and submits it through `ui` as a project edit.
    /// Reports accepted history semantics or the reducer error without silently changing artwork.
    fn edit(
        self,
        ui: &Ui,
        mutate: impl FnOnce(&mut StartupProfile),
    ) {
        let mut next = self.profile.get_untracked();
        mutate(&mut next);
        if ui.run(|editor| editor.set_startup_profile(next)) {
            self.message
                .set("Startup accepted. Undo restores the previous project state.".into());
        } else {
            self.message.set(ui.notice.get_untracked());
        }
    }
}
/// Cancels `ui`'s placement/simulation callbacks and enters paused Startup inspection
/// at zero milliseconds; this does not replay the full acquisition/control lifecycle.
fn show(ui: &Ui) {
    stage::cancel(ui);
    simulation::cancel(ui);
    ui.playing.set(false);
    ui.sample_ms.set(0);
    ui.dock.mode.set(PreviewMode::Startup);
}
/// Returns `ui`'s retained original artwork and exact conversion recipe projected to
/// worker options, or None without artwork/original bytes or reference. Access is read-only.
fn retained_source(ui: &Ui) -> Option<startup_artwork::RetainedSource> {
    ui.editor.with(|editor| {
        let art = editor.startup_artwork()?;
        let recipe = art.recipe();
        Some(startup_artwork::RetainedSource {
            source: {
                if !art.has_original() {
                    return None;
                }
                Arc::clone(art)
            },
            label: recipe.label.clone(),
            options: conversion::Options {
                geometry: recipe.geometry,
                kind: match recipe.source_kind {
                    project::SourceKind::Png => conversion::SourceKind::Png,
                    project::SourceKind::Gif => conversion::SourceKind::Gif,
                    project::SourceKind::SpriteSheet => conversion::SourceKind::SpriteSheet,
                },
                fit: match recipe.fit {
                    project::Fit::Contain => conversion::Fit::Contain,
                    project::Fit::Cover => conversion::Fit::Cover,
                    project::Fit::Stretch => conversion::Fit::Stretch,
                },
                matte_rgb: recipe.matte_rgb,
                sample_fps: recipe.sample_fps,
                trim_start_ms: recipe.trim_start_ms,
                trim_end_ms: recipe.trim_end_ms,
                sheet: recipe.sheet.as_ref().map(|current_sheet| {
                    conversion::Sheet {
                        columns: current_sheet.columns,
                        rows: current_sheet.rows,
                        frame_ms: current_sheet.frame_ms,
                    }
                }),
                gif_background: match recipe.gif_background {
                    project::GifBackground::Logical => conversion::GifBackground::Logical,
                    project::GifBackground::Transparent => conversion::GifBackground::Transparent,
                },
            },
        })
    })
}
/// Converts worker `input` into a hashed version-two project recipe for `handles`, validates artwork, then
/// externalizes its original under the retained materialization lease.
///
/// Rechecks import authority before/after storage and calls finished with publication success; stale,
/// invalid or failed backing admission cannot replace accepted artwork.
fn accept_artwork(
    handles: &Ui,
    input: startup_artwork::ArtworkImport,
) {
    let ui = *handles;
    let Ok(source_length) = u32::try_from(input.source.len()) else {
        input.finished.run(false);
        ui.startup
            .message
            .set("Original exceeds the project size limit. Current project retained.".into());
        return;
    };
    let options = input.options;
    let recipe = project::Recipe {
        geometry: options.geometry,
        version: 2,
        converter: project::CONVERTER.into(),
        label: input.label,
        source_kind: match options.kind {
            conversion::SourceKind::Png => project::SourceKind::Png,
            conversion::SourceKind::Gif => project::SourceKind::Gif,
            conversion::SourceKind::SpriteSheet => project::SourceKind::SpriteSheet,
        },
        source_sha256: project::digest(&input.source),
        source_length,
        original_included: true,
        asset_sha256: project::digest(&input.converted.asset),
        fit: match options.fit {
            conversion::Fit::Contain => project::Fit::Contain,
            conversion::Fit::Cover => project::Fit::Cover,
            conversion::Fit::Stretch => project::Fit::Stretch,
        },
        matte_rgb: options.matte_rgb,
        sample_fps: options.sample_fps,
        trim_start_ms: options.trim_start_ms,
        trim_end_ms: input.converted.trim_end_ms,
        sheet: options.sheet.map(|current_sheet| {
            project::Sheet {
                columns: current_sheet.columns,
                rows: current_sheet.rows,
                frame_ms: current_sheet.frame_ms,
            }
        }),
        gif_background: match options.gif_background {
            conversion::GifBackground::Logical => project::GifBackground::Logical,
            conversion::GifBackground::Transparent => project::GifBackground::Transparent,
        },
    };
    if let Ok(art) = project::Artwork::new(input.converted.asset.into(), recipe, Some(input.source)) {
        wasm_bindgen_futures::spawn_local(async move {
            let _lease = input.lease;
            if ui
                .editor
                .try_with_untracked(|editor| editor.import_is_current(input.token))
                != Some(true)
            {
                input.finished.run(false);
                return;
            }
            let prepared = originals::externalize(Arc::new(art)).await;
            if ui
                .editor
                .try_with_untracked(|editor| editor.import_is_current(input.token))
                != Some(true)
            {
                input.finished.run(false);
                return;
            }
            if let Ok(retained_artwork) = prepared {
                if ui.run(|editor| editor.complete_artwork_import(input.token, retained_artwork)) {
                    ui.startup.message.set(
                        "Custom artwork accepted with original source. Undo restores the previous project.".into(),
                    );
                    show(&ui);
                    input.finished.run(true);
                } else {
                    input.finished.run(false);
                }
            } else {
                ui.cancel_import(input.token);
                ui.startup.message.set(
                    "Original artwork could not be stored. Current project retained; check browser storage \
                     permissions and space."
                        .into(),
                );
                input.finished.run(false);
            }
        });
    } else {
        ui.cancel_import(input.token);
        input.finished.run(false);
        ui.startup
            .message
            .set("Converted artwork did not pass project validation. Current project retained.".into());
    }
}

/// Build the timing card once for `handles` using the existing draft and profile signals.
///
/// Return a type-erased view so composing the rest of the panel does not copy
/// both timing fields and all their callbacks into every enclosing builder.
fn timing_card(handles: &Ui) -> AnyView {
    // CLIPPY-LOCAL V291 — TimingInput has both inherent and Leptos trait builder methods.
    #[expect(
        clippy::same_name_method,
        reason = "TimingInput has both inherent and Leptos trait builder methods"
    )]
    // CLIPPY-LOCAL V292 — TypedBuilder emits an uninhabited missing-prop marker for TimingInput.
    #[expect(
        clippy::empty_enums,
        reason = "TypedBuilder emits an uninhabited missing-prop marker for TimingInput"
    )]
    // CLIPPY-LOCAL V293 — Leptos rebinds the TimingInput props while unpacking the generated builder.
    #[expect(
        clippy::shadow_reuse,
        reason = "Leptos rebinds the TimingInput props while unpacking the generated builder"
    )]
    {
        /// Returns a draft timing input for `field` in `ui` with `label`; values remain text
        /// until explicit Apply. Bounds UTF-16/UTF-8 copying to 32 and feeds an invalid marker
        /// on overflow so the rejected draft stays visible and blocks snapshots.
        #[component]
        fn TimingInput(
            /// Shared startup draft, artwork, history and synthetic playback state.
            ui: Ui,
            /// Startup timing field and its shared numeric admission limits.
            field: StartupNumber,
            /// Visible and accessible name for the raw timing input.
            label: &'static str,
        ) -> impl IntoView {
            // CLIPPY-LOCAL V122 — The view macro qualifies its generated HTML paths.
            #[expect(
                clippy::absolute_paths,
                reason = "Leptos emits absolute element constructors for TimingInput (2 tags)"
            )]
            {
                view! {<label>{label}<input type="text" inputmode="numeric" maxlength="32" aria-label=label
                aria-invalid=move ||ui.editor.with(|editor|editor.has_startup_draft() && !editor.startup_draft_valid()).to_string()
                prop:value=move ||ui.editor.with(|editor|editor.startup_timing_text(field))
                on:input=move |event| {
                    let input=event_target::<web_sys::HtmlInputElement>(&event);
                    let text=io::bounded_input(&input,32).unwrap_or_else(||"[input exceeds 32-character limit]".into());
                    ui.confirm_feedback(ui.run(|editor|editor.set_startup_number(editor.stamp(),field,&text)));
                }/></label>}
            }
        }

        let ui = *handles;
        let state = ui.startup;
        {
// CLIPPY-LOCAL V123 — The view macro qualifies its generated HTML paths.
#[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for timing_card (13 tags)")]
{ view! {
        <section class="startup-card"><h3>"Playback and timing"</h3><div class="startup-grid"><label>"Animation"<select disabled=move ||ui.snapshot_blocked() aria-label="Startup animation" prop:value=move ||state.profile.get().theme.wire_tag().to_string() on:change=move |event|{if let Ok(code)=event_target_value(&event).parse::<u8>() && let Some(theme)=StartupTheme::from_wire_tag(code) && !theme.is_retired() && (theme != StartupTheme::Custom || ui.editor.with_untracked(|editor| editor.startup_artwork().is_some())) {state.edit(&ui, |profile|profile.theme=theme);}
            event_target::<web_sys::HtmlSelectElement>(&event).set_value(&state.profile.get_untracked().theme.wire_tag().to_string());}>{StartupTheme::ALL.into_iter().map(|current_theme|{
// CLIPPY-LOCAL V124 — The view macro qualifies its generated HTML paths.
#[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for timing_card (1 tag)")]
{ view!{<option value=current_theme.wire_tag().to_string()>{current_theme.label()}</option>} }
}).collect_view()}<Show when=move ||state.profile.get().theme.is_retired() || ui.editor.with(|editor| editor.startup_artwork().is_some())>
            <option disabled=move ||state.profile.get().theme.is_retired() value=move ||state.profile.get().theme.wire_tag().to_string() prop:selected=true>{move ||state.profile.get().theme.label()}</option>
        </Show></select></label>
        <label>"System check"<select aria-label="Startup system check" prop:value=move ||match state.profile.get().status {StartupStatus::Off=>"0",StartupStatus::Brief=>"1",StartupStatus::Detailed=>"2"} on:change=move |event|{let value=match event_target_value(&event).as_str(){"0"=>StartupStatus::Off,"2"=>StartupStatus::Detailed,_=>StartupStatus::Brief};state.edit(&ui, |profile|profile.status=value);}>
            <option value="0">"Off"</option><option value="1">"Brief"</option><option value="2">"Detailed"</option>
        </select></label>
        </div><p class="hint">{move ||if state.profile.get().theme.is_retired() {
            "This project uses a retired animation. Preview and firmware show AEZAKMI. Select a replacement to update the saved choice."
        } else {
            "Shows completed checks and the current OBD state. Configured sources do not prove ECU support or a connection."
        }}</p>
        <div class="startup-grid"><TimingInput ui field=StartupNumber::StatusMilliseconds label="Status duration (ms)"/><TimingInput ui field=StartupNumber::SplashMilliseconds label="Splash duration (ms)"/></div>
        <p class="hint">"Status: 0–2000 ms. Splash: 0–10000 ms; 0 skips the animation independently of the system check."</p>
        <Show when=move ||ui.editor.with(Editor::has_startup_draft)>
            <p role="status">{move ||ui.editor.with(Editor::startup_draft_label).unwrap_or_default()}</p>
            <div class="startup-actions"><button disabled=move ||!ui.editor.with(Editor::startup_draft_valid) on:click=move |_|{ui.confirm_feedback(ui.run(|editor|editor.apply_startup_timing(editor.stamp())));}>"Apply timing"</button><button on:click=move |_|{ui.confirm_feedback(ui.run(|editor|editor.discard_startup_timing(editor.stamp())));}>"Discard timing"</button></div>
            <p class="hint">"Preview keeps the last accepted settings. Apply or discard timing before saving, exporting, building or changing other project settings."</p>
        </Show>
        </section>
    } }
}.into_any()
    }
}

/// Return the Panel view with `ui` bound to this mount.
pub(super) fn panel(ui: &Ui) -> impl IntoView + use<> {
    // CLIPPY-LOCAL V294 — Panel has both inherent and Leptos trait builder methods.
    #[expect(
        clippy::same_name_method,
        reason = "Panel has both inherent and Leptos trait builder methods"
    )]
    // CLIPPY-LOCAL V295 — TypedBuilder emits an uninhabited missing-prop marker for Panel.
    #[expect(
        clippy::empty_enums,
        reason = "TypedBuilder emits an uninhabited missing-prop marker for Panel"
    )]
    // CLIPPY-LOCAL V296 — Leptos rebinds the Panel props while unpacking the generated builder.
    #[expect(
        clippy::shadow_reuse,
        reason = "Leptos rebinds the Panel props while unpacking the generated builder"
    )]
    {
        /// Returns `ui`'s startup profile/artwork editor, transactional timing controls and
        /// preview/replay actions. Imports require exact 16-byte EASP metadata and current import
        /// authority; conversions retain originals before publication. Geometry mismatch stays
        /// visible and blocks save/export/build until repaired, without dropping artwork.
        #[component]
        fn Panel(
            /// Shared startup draft, artwork, history and synthetic playback state.
            ui: Ui
        ) -> impl IntoView {
            let state = ui.startup;
            let retained = Signal::derive(move || retained_source(&ui));
            let on_accept = Callback::new(move |input| accept_artwork(&ui, input));
            // CLIPPY-LOCAL V125 — The view macro qualifies its generated HTML paths.
            #[expect(
                clippy::absolute_paths,
                reason = "Leptos emits absolute element constructors for Panel (20 tags)"
            )]
            {
                view! {
                    <details class="workspace-group startup-panel" id="studio-startup" open><summary>"Startup"</summary><div class="startup-body">
                        <p class="hint startup-intro">"A brief system check, your animation, then the dashboard. Acquisition keeps running throughout."</p>
                        {orientation::picker(&ui, orientation::Scope::Status)}{orientation::picker(&ui, orientation::Scope::Splash)}
                        {timing_card(&ui)}
                        <section class="startup-card"><h3>"During startup"</h3><div class="startup-behavior"><div><label class="startup-toggle"><input type="checkbox" prop:checked=move ||state.profile.get().loop_animation on:change=move |event|state.edit(&ui, |profile|profile.loop_animation=event_target_checked(&event))/>{" Loop animation"}</label>
                        <p class="hint">"With looping off, the animation plays once and holds its last frame until the splash duration ends."</p>
                        </div><div><label class="startup-toggle"><input type="checkbox" prop:checked=move ||state.profile.get().interrupt_on_attention on:change=move |event|state.edit(&ui, |profile|profile.interrupt_on_attention=event_target_checked(&event))/>{" Show dashboard immediately for attention warnings"}</label>
                        <p class="hint">"By default warnings wait for the dashboard. Faults and protected Y recovery always exit startup; a fresh tap or rotation skips it without also activating its usual action."</p>
                        </div><div><label class="startup-toggle"><input type="checkbox" prop:checked=move ||state.profile.get().warning_led on:change=move |event|state.edit(&ui, |profile|profile.warning_led=event_target_checked(&event))/>{" Warning LED during startup"}</label>
                        <p class="hint">"The configured LED pattern can indicate warnings while splash text stays hidden. A hidden warning cannot be acknowledged."</p>
                        </div></div></section><div class="startup-actions"><button on:click=move |_|show(&ui)>"Preview startup"</button><button disabled=move ||ui.snapshot_blocked() on:click=move |_|simulation::replay_startup(&ui)>"Replay full startup"</button>{io::Download::Startup.button(&ui,"Export startup profile",move ||ui.snapshot_blocked(),move ||{
                            if let Some(bytes)=state.profile.get_untracked().encode() && io::download(&ui,io::Download::Startup,"startup.easp","application/octet-stream",&bytes).is_ok(){ui.notice.success("Startup profile download started.".into());}else{ui.notice.error("Could not download the startup profile.".into());}
                        })}</div>
                        <p class="hint">"Preview startup seeks through artwork. Replay full startup runs the shared startup controller with simulated acquisition, controls, warning LED and frame completions."</p>
                        <label>"Import startup profile (.easp)"<input type="file" disabled=move ||ui.snapshot_blocked() accept=".easp" on:change=move |event| {
                            let input=event_target::<web_sys::HtmlInputElement>(&event);
                            let file=input.files().and_then(|files|files.get(0)); input.set_value("");
                            if !ui.snapshot_blocked() && let Some(selected_file)=file {
                                if !io::size_in_range(selected_file.size(),16..=16) {state.message.set("Select a 16-byte .easp startup profile.".into());return;}
                                let mut request=Err(EditorError::InvalidDraft);ui.editor.update(|editor|request=editor.begin_import());let Ok(token)=request else{state.message.set("Finish current edits before importing startup settings.".into());return;};
                                wasm_bindgen_futures::spawn_local(async move {
                                    let result=wasm_bindgen_futures::JsFuture::from(selected_file.array_buffer()).await.ok().and_then(|buffer|StartupProfile::decode(&js_sys::Uint8Array::new(&buffer).to_vec()));
                                    if ui.editor.try_with_untracked(|editor|editor.import_is_current(token))!=Some(true){return;}
                                    ui.cancel_import(token);
                                    match result {Some(profile)=>state.edit(&ui, |current_profile|*current_profile=profile),None=>state.message.set("Invalid startup profile; current settings retained.".into())}
                                });
                            }
                        }/></label>
                        <Show when=move ||ui.editor.with(Editor::artwork_geometry_mismatch)><div class="draft-alert" role="alert"><strong>"Splash artwork needs conversion"</strong><p>"The retained pixels have a different shape from the effective Splash orientation. Save, export and build are blocked. Convert the retained original below, or reimport it if this project contains converted artwork only. Undo restores the complete previous project."</p></div></Show>
                        {startup_artwork::panel(&ui, on_accept, retained)}
                        <p role="status" class="startup-status">{move ||state.message.get()}</p>
                        <p class="hint">"Save a complete .eavp project to keep dashboard, startup and artwork together. Dashboard-only .eav and JSON omit startup. Choosing a procedural theme replaces custom artwork in the current state; Undo restores it."</p>
                    </div></details>
                }
            }
        }

        view! { <Panel ui=*ui/> }
    }
}

/// Return the Playback view with `ui` bound to this mount.
pub(super) fn playback(ui: &Ui) -> impl IntoView + use<> {
    // CLIPPY-LOCAL V297 — Playback has both inherent and Leptos trait builder methods.
    #[expect(
        clippy::same_name_method,
        reason = "Playback has both inherent and Leptos trait builder methods"
    )]
    // CLIPPY-LOCAL V298 — TypedBuilder emits an uninhabited missing-prop marker for Playback.
    #[expect(
        clippy::empty_enums,
        reason = "TypedBuilder emits an uninhabited missing-prop marker for Playback"
    )]
    // CLIPPY-LOCAL V299 — Leptos rebinds the Playback props while unpacking the generated builder.
    #[expect(
        clippy::shadow_reuse,
        reason = "Leptos rebinds the Playback props while unpacking the generated builder"
    )]
    {
        /// Returns `ui`'s Startup inspection play/pause/seek controls and preview-only reduced
        /// motion. Seek timestamps are milliseconds; preview pixels/status do not establish
        /// physical display completion, LED timing or ECU qualification.
        #[component]
        fn Playback(
            /// Shared startup draft, artwork, history and synthetic playback state.
            ui: Ui
        ) -> impl IntoView {
            // CLIPPY-LOCAL V126 — The view macro qualifies its generated HTML paths.
            #[expect(
                clippy::absolute_paths,
                reason = "Leptos emits absolute element constructors for Playback (9 tags)"
            )]
            {
                view! {<div class="startup-playback" hidden=move ||ui.dock.mode.get()!=PreviewMode::Startup>
                    <div class="preview-toolbar"><span>"STARTUP PREVIEW"</span><div>
                        <button on:click=move |_|{if !ui.playing.get_untracked() && ui.sample_ms.get_untracked()>=ui.startup.profile.get_untracked().total_duration(){ui.sample_ms.set(0);}ui.playing.update(|playing|*playing = !*playing);}>{move ||if ui.playing.get(){"Pause"}else{"Play"}}</button>
                        <button on:click=move |_|{ui.playing.set(false);ui.sample_ms.set(0);}>"Restart"</button>
                    </div></div>
                    <label>"Seek startup"<input type="range" min="0" max=move ||ui.startup.profile.get().total_duration().to_string() step="1" prop:value=move ||ui.sample_ms.get().min(ui.startup.profile.get().total_duration()).to_string() on:input=move |event|{ui.playing.set(false);if let Ok(milliseconds)=event_target_value(&event).parse(){ui.sample_ms.set(milliseconds);}}/></label>
                    <label><input type="checkbox" prop:checked=move ||ui.startup.reduced.get() on:change=move |event|ui.startup.reduced.set(event_target_checked(&event))/>{" Reduced-motion preview"}</label>
                    <p class="hint">"Shared Rust pixels with synthetic OBD status. Preview timing does not qualify physical display, controls or LED behavior."</p>
                </div>}
            }
        }

        view! { <Playback ui=*ui/> }
    }
}
