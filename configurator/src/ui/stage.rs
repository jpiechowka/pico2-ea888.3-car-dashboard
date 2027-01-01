//! Pointer-owned placement and revision-checked publication of shared-renderer canvas pixels.

use core::iter::repeat_with;
use core::time::Duration;

use dashboard_configurator::canvas_frame::PublishedCanvas;
use dashboard_configurator::diagnostic::Draft;
use dashboard_configurator::geometry::{self, ContentRect, DragGesture, GrabOffset};
use dashboard_configurator::json_draft::JsonPhase;
use dashboard_configurator::preview::{Preview, PreviewError, PreviewOptions};
use dashboard_configurator::simulator::ControlSimulator;
use dashboard_configurator::timing::Playback;
use dashboard_configurator::widget_actions::Direction;

use super::{
    AriaAttributes as _,
    ClassAttribute as _,
    CollectView as _,
    Edit,
    Editor,
    EditorError,
    Effect,
    ElementChild as _,
    For,
    Geometry,
    Get as _,
    GetUntracked as _,
    GlobalAttributes as _,
    GroupId,
    IntoView,
    JsCast as _,
    Memo,
    NodeRefAttribute as _,
    OnAttribute as _,
    Orientation,
    Placement,
    PointerTarget,
    PointerToken,
    PreviewMode,
    RenderIssue,
    RenderLane,
    RwSignal,
    SaveStatus,
    Selection,
    Set as _,
    Span,
    StyleAttribute as _,
    Track as _,
    Ui,
    Update as _,
    UpdateValue as _,
    WidgetChannel,
    With as _,
    WithUntracked as _,
    Workspace,
    browser_warning,
    component,
    event_target_value,
    io,
    json_editor,
    metrics,
    now,
    on_cleanup,
    request_animation_frame_with_handle,
    set_interval_with_handle,
    simulation,
    view,
    widget_menu,
    workspaces,
};

/// One captured pointer gesture tied to the rendered geometry and editor token.
#[derive(Clone, Copy)]
pub(super) struct Drag {
    /// Reducer authority; another pointer or changed revision cannot commit it.
    token: PointerToken,
    /// Geometry of the canvas from which the gesture started.
    geometry: Geometry,
    /// Widget cell footprint, or 1×1 for a library insertion.
    span: Span,
    /// Grab position within the widget in shared display coordinates.
    offset: GrabOffset,
    /// CSS-pixel threshold state distinguishing selection from an actual drag.
    gesture: DragGesture,
    /// Whether pointer start changed the persistent selected widget.
    selection_changed: bool,
    /// Latest mapped placement; None outside the grid or below the drag threshold.
    position: Option<Placement>,
    /// Whether the candidate placement passes current draft drop validation.
    valid: bool,
}

/// Returns the mounted canvas bounds in CSS viewport pixels for `ui`, or None
/// before mounting; geometry helpers reject unusable dimensions.
fn content_rect(ui: &Ui) -> Option<ContentRect> {
    let canvas = ui.canvas.get_untracked()?;
    let bounds = canvas.get_bounding_client_rect();
    Some(ContentRect {
        left: bounds.left(),
        top: bounds.top(),
        width: bounds.width(),
        height: bounds.height(),
    })
}

/// Begins a primary-button gesture from `event` for `target` in `ui` only with coherent canvas
/// identity/geometry and no active drag.
///
/// Acquires pointer capture before reducer selection; failures release capture or leave layout unchanged.
fn start(
    ui: &Ui,
    event: &web_sys::PointerEvent,
    target: PointerTarget,
) {
    if !ui.canvas_current() || event.button() != 0 || !event.is_primary() {
        return;
    }
    // Primary is per pointer type. One mouse/touch/pen owns a drag at a time.
    if ui.drag.get_untracked().is_some() {
        return;
    }
    let Ok(gesture) = DragGesture::new(f64::from(event.client_x()), f64::from(event.client_y())) else {
        return;
    };
    event.prevent_default();
    event.stop_propagation();
    widget_menu::close(ui, false);
    let geometry = ui.pixel_geometry.get_untracked();
    if ui.editor.with_untracked(|editor| {
        editor
            .editing_config()
            .view_orientation(editor.selection().view)
            .map(Orientation::geometry)
    }) != Some(geometry)
    {
        return;
    }
    let (span, offset) = match target {
        PointerTarget::Library(_) => (Span::OneByOne, GrabOffset::center_in(geometry, Span::OneByOne)),
        PointerTarget::Widget(id) => {
            let Some(widget) = ui.canvas_widget(id) else {
                return;
            };
            let Some(rect) = content_rect(ui) else {
                return;
            };
            let Ok(offset) = geometry::grab_offset_in(
                geometry,
                rect,
                f64::from(event.client_x()),
                f64::from(event.client_y()),
                widget.placement,
            ) else {
                return;
            };
            (widget.placement.span, offset)
        }
    };
    let Some(element) = event
        .current_target()
        .and_then(|event_target| event_target.dyn_into::<web_sys::Element>().ok())
    else {
        return;
    };
    if element.set_pointer_capture(event.pointer_id()).is_err() {
        ui.notice
            .set("Pointer capture is unavailable. Use the + button or position fields.".into());
        return;
    }
    let mut accepted = None;
    let selection_before = ui.editor.with_untracked(Editor::selection);
    let pixels_before = ui.canvas_identity();
    // Selecting a widget is persistent even when its drag is cancelled or
    // commits the same placement. Replace any pending save at selection time.
    let admitted = ui.run(|editor| {
        accepted = Some(editor.begin_pointer(event.pointer_id(), target)?);
        Ok(editor.revision())
    });
    debug_assert_eq!(
        admitted,
        accepted.is_some(),
        "admitted pointer actions must carry an accepted outcome"
    );
    match accepted {
        Some(token) => {
            ui.canvas_selection(pixels_before);
            if matches!(target, PointerTarget::Widget(_)) {
                ui.inspection.set(None);
            }
            if let Some(button) = element.dyn_ref::<web_sys::HtmlElement>() {
                let options = web_sys::FocusOptions::new();
                options.set_prevent_scroll(true);
                if button.focus_with_options(&options).is_err() {
                    ui.notice.set("Widget selected; browser focus was unavailable.".into());
                }
            }
            ui.capture.set(Some((event.pointer_id(), element)));
            ui.drag.set(Some(Drag {
                token,
                geometry,
                span,
                offset,
                gesture,
                selection_changed: ui.editor.with_untracked(Editor::selection) != selection_before,
                position: None,
                valid: false,
            }));
            drag_move(ui, event);
        }
        None => {
            if element.release_pointer_capture(event.pointer_id()).is_err() {
                browser_warning("Pointer capture already retired");
            }
        }
    }
}

/// Schedules persistence in `ui` when `drag` changed selection, the project is
/// dirty and ready, and no storage conflict exists; layout edits use the normal save path.
fn save_selection(
    ui: &Ui,
    drag: Drag,
) {
    // Start cannot serialize while its pointer is active. After a legitimate
    // changed selection resolves without a layout edit, schedule that save now.
    if drag.selection_changed
        && !ui.conflict.get_untracked()
        && ui.editor.with_untracked(|editor| {
            editor.save_status() == SaveStatus::Dirty && editor.action_readiness().block.is_none()
        })
    {
        io::save(ui, false);
    }
}

/// Cancels the active reducer pointer in `ui`, clears drag/capture, and persists
/// an admitted selection change; stale pointer cancellation cannot commit placement.
pub(super) fn cancel(ui: &Ui) {
    let drag = ui.drag.get_untracked();
    let mut cancelled = false;
    if let Some(active_drag) = drag {
        ui.editor.update(|editor| {
            cancelled = editor.cancel_pointer(active_drag.token).is_ok();
        });
        ui.drag.set(None);
    }
    release_capture(ui);
    if cancelled && let Some(cancelled_drag) = drag {
        save_selection(ui, cancelled_drag);
    }
}

/// Clears `ui` capture ownership before best-effort browser release, making
/// reentrant lost-capture events harmless; browser release errors are ignored.
fn release_capture(ui: &Ui) {
    let owner = ui.capture.get_untracked();
    ui.capture.set(None);
    if let Some((id, element)) = owner
        && element.release_pointer_capture(id).is_err()
    {
        browser_warning("Pointer capture already retired");
    }
}

/// Cancels `ui` dragging only when `event` belongs to its captured pointer;
/// unrelated pointer cancellation leaves the owner intact.
pub(super) fn cancel_event(
    ui: &Ui,
    event: &web_sys::PointerEvent,
) {
    if ui
        .drag
        .get_untracked()
        .is_some_and(|drag| drag.token.pointer_id() == event.pointer_id())
    {
        cancel(ui);
    }
}

/// Updates the drop candidate in `ui` from `event` CSS coordinates for the owning pointer.
///
/// Stale canvas/token/geometry cancels; invalid or outside placements never mutate the project and remain
/// distinguishable in the drop guide.
pub(super) fn drag_move(
    ui: &Ui,
    event: &web_sys::PointerEvent,
) {
    let Some(mut drag) = ui.drag.get_untracked() else {
        return;
    };
    if event.pointer_id() != drag.token.pointer_id() {
        return;
    }
    if !ui.canvas_current()
        || ui.editor.with_untracked(Editor::active_pointer) != Some(drag.token)
        || ui.pixel_geometry.get_untracked() != drag.geometry
    {
        cancel(ui);
        return;
    }
    event.prevent_default();
    drag.position = content_rect(ui).and_then(|rect| {
        drag.gesture
            .placement_in(
                drag.geometry,
                rect,
                (f64::from(event.client_x()), f64::from(event.client_y())),
                drag.token.target(),
                drag.span,
                drag.offset,
            )
            .ok()
            .flatten()
    });
    drag.valid = drag.position.is_some_and(|target_position| {
        ui.editor.with_untracked(|editor| {
            geometry::validate_draft_drop(
                editor.editing_config(),
                editor.selection().view,
                drag.token.target(),
                target_position,
            )
            .is_ok()
        })
    });
    ui.drag.set(Some(drag));
}

/// Resamples the owning `event`, releases `ui` capture, then asks the editor to commit its placement; absent
/// placement cancels.
///
/// Reducer admission rechecks the full drop even when the displayed guide was valid.
pub(super) fn drag_end(
    ui: &Ui,
    event: web_sys::PointerEvent,
) {
    let Some(drag) = ui.drag.get_untracked() else {
        return;
    };
    if event.pointer_id() != drag.token.pointer_id() {
        return;
    }
    drag_move(ui, &event);
    let Some(selected_drag) = ui.drag.get_untracked() else {
        return;
    };
    ui.drag.set(None);
    release_capture(ui);
    if let Some(position) = selected_drag.position {
        if ui.run(move |editor| editor.commit_pointer(selected_drag.token, event.pointer_id(), position)) {
            save_selection(ui, selected_drag);
        }
    } else {
        let mut cancelled = false;
        ui.editor.update(|editor| {
            cancelled = editor.cancel_pointer(selected_drag.token).is_ok();
        });
        if cancelled {
            save_selection(ui, selected_drag);
        }
        if selected_drag.gesture.is_dragging() {
            ui.notice
                .set("Drop inside the display grid. Your layout is unchanged.".into());
        }
    }
}

/// Installs `handles` effects that cancel stale drags and sample playback every 50 ms from monotonic elapsed
/// time.
///
/// Cleanup stops the interval and preserves paused time; startup clamps to its duration, and timer creation
/// failure disables playback.
pub(super) fn install_playback(handles: &Ui) {
    let ui = *handles;
    let effect = Effect::new(move |_| {
        let current = ui.canvas_current();
        let pointer = ui.editor.with(Editor::active_pointer);
        let geometry = ui.pixel_geometry.get();
        if ui
            .drag
            .get_untracked()
            .is_some_and(|drag| !current || Some(drag.token) != pointer || drag.geometry != geometry)
        {
            cancel(&ui);
        }
    });
    on_cleanup(move || effect.stop());
    let playback_effect = Effect::new(move |_| {
        if !ui.playing.get() {
            return;
        }
        let mut clock = Playback::new(ui.sample_ms.get_untracked());
        clock.start(now());
        let playback_clock = RwSignal::new(clock);
        // The interval only schedules draws. Samples come from monotonic time,
        // so stalls/background throttling do not slow the simulated engine.
        if let Ok(handle) = set_interval_with_handle(
            move || {
                playback_clock.update(|current_clock| {
                    let mut sample = current_clock.sample(now());
                    if ui.dock.mode.get_untracked() == PreviewMode::Startup {
                        let end = ui.startup.profile.get_untracked().total_duration();
                        sample = sample.min(end);
                        if sample == end {
                            ui.playing.update(|slot| *slot = false);
                        }
                    }
                    ui.sample_ms.update(|slot| *slot = sample);
                });
            },
            Duration::from_millis(50),
        ) {
            on_cleanup(move || {
                handle.clear();
                playback_clock.update(|current_clock| {
                    let sample = current_clock.pause(now());
                    let updated_sample = if ui.dock.mode.get_untracked() == PreviewMode::Startup {
                        sample.min(ui.startup.profile.get_untracked().total_duration())
                    } else {
                        sample
                    };
                    ui.sample_ms.update(|slot| *slot = updated_sample);
                });
            });
        } else {
            ui.playing.set(false);
            ui.notice.set("Playback timer unavailable. Use Next sample.".into());
        }
    });
    on_cleanup(move || playback_effect.stop());
}

/// Adds `channel` to the first free 1×1 cell of `ui`'s selected view through editor
/// admission; a full grid produces a notice without changing the project.
fn add(
    ui: &Ui,
    channel: WidgetChannel,
) {
    if let Some(placement) = ui.free(Span::OneByOne, None) {
        let view = ui.editor.with_untracked(|editor| editor.selection().view);
        ui.apply(Edit::AddWidget {
            view,
            channel,
            placement,
        });
    } else {
        ui.notice
            .set("This view is full. Remove a widget or add a new view first.".into());
    }
}

/// Returns percentage-based overlay CSS for `placement` within `geometry`, or
/// display:none when the footprint cannot be represented in that grid.
fn style(
    geometry: Geometry,
    placement: Placement,
) -> String {
    placement.rect_in(geometry).map_or_else(
        || "display:none".into(),
        |rect| {
            format!(
                "left:{}%;top:{}%;width:{}%;height:{}%",
                f64::from(rect.x) * 100.0_f64 / f64::from(geometry.width()),
                f64::from(rect.y) * 100.0_f64 / f64::from(geometry.height()),
                f64::from(rect.width) * 100.0_f64 / f64::from(geometry.width()),
                f64::from(rect.height) * 100.0_f64 / f64::from(geometry.height())
            )
        },
    )
}

/// Return the Library view with `ui` bound to this mount.
pub(super) fn library(ui: &Ui) -> impl IntoView + use<> {
    // CLIPPY-LOCAL V285 — Library has both inherent and Leptos trait builder methods.
    #[expect(
        clippy::same_name_method,
        reason = "Library has both inherent and Leptos trait builder methods"
    )]
    // CLIPPY-LOCAL V286 — TypedBuilder emits an uninhabited missing-prop marker for Library.
    #[expect(
        clippy::empty_enums,
        reason = "TypedBuilder emits an uninhabited missing-prop marker for Library"
    )]
    // CLIPPY-LOCAL V287 — Leptos rebinds the Library props while unpacking the generated builder.
    #[expect(
        clippy::shadow_reuse,
        reason = "Leptos rebinds the Library props while unpacking the generated builder"
    )]
    {
        /// Returns searchable sensor insertion controls for `ui`, supporting captured
        /// pointer drags and keyboard/button insertion; inspection disables mutation buttons.
        #[component]
        fn Library(
            /// Shared canvas publication, layout editor and pointer-transaction ownership.
            ui: Ui
        ) -> impl IntoView {
            let search = RwSignal::new(String::new());
            // CLIPPY-LOCAL V116 — The view macro qualifies its generated HTML paths.
            #[expect(
                clippy::absolute_paths,
                reason = "Leptos emits absolute element constructors for Library (6 tags)"
            )]
            {
                view! {
                        <aside class="library panel"><div class="panel-heading"><p class="eyebrow">"SENSOR LIBRARY"</p><h2>"Start with a signal."</h2><p>"Drag onto the grid, or use + to add."</p></div>
                            <label class="search"><span aria-hidden="true">"⌕"</span><input type="search" aria-label="Find a sensor" placeholder="Find a sensor" on:input=move |event|search.set(event_target_value(&event))/></label>
                            <div class="library-list"><For each=move || {WidgetChannel::ALL.into_iter().filter(|current_channel|format!("{} {:?}",current_channel.label(),current_channel).to_lowercase().contains(&search.get().to_lowercase())).collect::<Vec<_>>()} key=|current_channel|current_channel.label() children=move |channel|{
                // CLIPPY-LOCAL V117 — The view macro qualifies its generated HTML paths.
                #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Library (7 tags)")]
                { view!{
                                <div class="library-item"><button class="sensor-drag" aria-label=format!("Drag {}",channel.label()) disabled=move ||ui.inspection_active()
                                    on:pointerdown=move |event|start(&ui,&event,PointerTarget::Library(channel)) on:click=move |event|{if event.detail()==0_i32{add(&ui,channel);}}>
                                    <span class="sensor-mark" aria-hidden="true">{match channel{WidgetChannel::Boost=>"\u{2197}",WidgetChannel::Lambda=>"\u{3bb}",WidgetChannel::Battery=>"\u{3df}",WidgetChannel::Oil | WidgetChannel::Water | WidgetChannel::Dsg | WidgetChannel::Iat | WidgetChannel::Egt | WidgetChannel::IgnitionRetard=>"\u{b0}"}}</span>
                                    <span><b>{channel.label()}</b><small>{match channel{WidgetChannel::Boost=>"Relative pressure",WidgetChannel::Lambda=>"Mixture + optional AFR",WidgetChannel::Battery=>"ECU module voltage",WidgetChannel::Water=>"Coolant temperature",WidgetChannel::Oil=>"Engine oil temperature",WidgetChannel::Dsg=>"DSG oil temperature",WidgetChannel::Iat=>"Intake air temperature",WidgetChannel::Egt=>"Exhaust temperature",WidgetChannel::IgnitionRetard=>"Four cylinders \u{b7} synthetic Demo only"}}</small></span>
                                    <span class="grip" aria-hidden="true">"⠿"</span>
                                </button><button class="library-add" aria-label=format!("Add {}",channel.label()) disabled=move ||ui.inspection_active() on:click=move |_|add(&ui,channel)>"+"</button></div>
                            } }
                }/></div>
                            <div class="library-note"><span class="chip">"HARDWARE BOUNDS"</span><p>"Eight cells. Three sizes. Every view checked before export."</p><div class="mini-grid" style=move ||format!("grid-template-columns:repeat({},1fr)",ui.pixel_geometry.get().columns()) aria-hidden="true">{repeat_with(||{
                // CLIPPY-LOCAL V118 — The view macro qualifies its generated HTML paths.
                #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Library (1 tag)")]
                { view!{<i></i>} }
                }).take(8).collect_view()}</div><p class="hint">"Encoder: rotate for views, click for Full / Dim / Off. Debug and Logs keep their controls."</p></div>
                        </aside>
                    }
            }
        }

        view! { <Library ui=*ui/> }
    }
}

/// Private `Canvas` builder and its mount call.
// CLIPPY-LOCAL V288 — Canvas has both inherent and Leptos trait builder methods.
#[expect(
    clippy::same_name_method,
    reason = "Canvas has both inherent and Leptos trait builder methods"
)]
// CLIPPY-LOCAL V289 — TypedBuilder emits an uninhabited missing-prop marker for Canvas.
#[expect(
    clippy::empty_enums,
    reason = "TypedBuilder emits an uninhabited missing-prop marker for Canvas"
)]
// CLIPPY-LOCAL V290 — Leptos rebinds the Canvas props while unpacking the generated builder.
#[expect(
    clippy::shadow_reuse,
    reason = "Leptos rebinds the Canvas props while unpacking the generated builder"
)]
mod canvas_view {
    use super::*;
    /// Returns `ui`'s shared-renderer canvas, diagnostic banners and matching hit targets.
    /// Coalesced animation callbacks recheck source identity before rendering; only a
    /// successful canvas write publishes geometry/identity. Failures disable hit targets.
    /// Inspection rendering preserves timing candidates and does not acknowledge scanout.
    #[component]
    fn Canvas(
        /// Shared canvas publication, layout editor and pointer-transaction ownership.
        ui: Ui
    ) -> impl IntoView {
        let preview = RwSignal::new(Preview::default());
        let outline = Memo::new(move |_| ui.build.with(|build| build.options.simple_outline));
        let revision = Memo::new(move |_| ui.editor.with(Editor::revision));
        let json = Memo::new(move |_| json_editor::projection(&ui));
        let source = Memo::new(move |_| ui.dock.sim.with(ControlSimulator::source_key));
        let effect = Effect::new(move |_| {
            revision.track();
            outline.track();
            json.track();
            source.track();
            ui.dock.inspection_stamp.track();
            ui.psi.track();
            ui.warnings.track();
            ui.sample_ms.track();
            ui.sample_set.track();
            ui.startup.profile.track();
            ui.startup.reduced.track();
            ui.dock.mode.track();
            if ui.dock.mode.get_untracked() == PreviewMode::Simulation && ui.inspection_active() {
                ui.dock.sim.track();
            }
            if ui.dock.mode.get_untracked() == PreviewMode::Simulation
                && !ui.inspection_active()
                && !ui.json.has_pixels()
            {
                return;
            }
            // JSON changes have their own identity; enter the bounded controls
            // projection before capturing a source callback, without new accepted state.
            if !ui.editor.with_untracked(|editor| ui.dock.synchronize(&ui, editor)) {
                return;
            }
            // Mount/readiness is reactive too. Multiple input events share one draw.
            if ui.canvas.get().is_none() {
                return;
            }
            let Some(callback) = simulation::capture_callback(&ui) else {
                return;
            };
            let mut request = None;
            ui.dock
                .callbacks
                .update_value(|callbacks| request = callbacks.queue_appearance());
            let Some(reservation) = request else {
                return;
            };
            if let Ok(handle) = request_animation_frame_with_handle(move || {
                if !simulation::current_callback(&ui, callback) {
                    return;
                }
                let mut admitted = false;
                ui.dock
                    .callbacks
                    .update_value(|callbacks| admitted = callbacks.finish_appearance(reservation));
                if !admitted {
                    return;
                }
                let Some(_canvas) = ui.canvas.get_untracked() else {
                    return;
                };
                if ui.dock.mode.get_untracked() == PreviewMode::Simulation
                    && !ui.inspection_active()
                    && !ui.json.has_pixels()
                {
                    return;
                }
                // Appearance/invalid inspection pixels never consume the retained timing candidate.
                ui.dock.consumed.set(false);
                let started = now();
                let result = ui.editor.with_untracked(|editor| {
                    let options = PreviewOptions {
                        sample_ms: ui.sample_ms.get_untracked(),
                        boost_psi: ui.psi.get_untracked(),
                        warnings: ui.warnings.get_untracked(),
                        values: ui.sample_set.get_untracked().values(),
                        ignition_values: ui.sample_set.get_untracked().ignition_values(),
                    };
                    let mut result = Ok(());
                    preview.update(|current_preview| {
                        current_preview.select_outline(outline.get_untracked());
                        result = (|| {
                            let simulation = ui.dock.mode.get_untracked() == PreviewMode::Simulation;
                            let draft = editor.diagnostic();
                            if ui.dock.mode.get_untracked() == PreviewMode::Startup {
                                current_preview
                                    .render_startup_validated(
                                        editor.preview(),
                                        editor.selection().view,
                                        ui.startup.profile.get_untracked(),
                                        ui.sample_ms.get_untracked(),
                                        ui.startup.reduced.get_untracked() || editor.preview().config().reduced_motion,
                                        editor.startup_artwork().map(|action| action.asset()),
                                    )
                                    .map(|_| ())
                            } else if editor.has_pending_json() {
                                use dashboard_configurator::json_draft::{JsonState, inspection_view};
                                match editor.json_draft().map(|candidate| candidate.state()) {
                                    Some(JsonState::Candidate { config, report: _ }) => {
                                        let preferred = if simulation {
                                            ui.dock.sim.with_untracked(|sim| sim.display_session().view_id())
                                        } else {
                                            editor.selection().view
                                        };
                                        let view = inspection_view(config, preferred)
                                            .unwrap_or_else(|| editor.selection().view);
                                        match ui.json.with_candidate(editor, |candidate| {
                                            if simulation {
                                                ui.dock.sim.with_untracked(|sim| {
                                                    current_preview
                                                        .render_candidate_simulation(sim, candidate)
                                                        .map(|_| ())
                                                })
                                            } else {
                                                current_preview.render(candidate.config(), view, options).map(|_| ())
                                            }
                                        }) {
                                            Ok(rendered) => rendered,
                                            Err(EditorError::Validation(error)) => {
                                                let candidate = Draft {
                                                    config: config.clone(),
                                                    raw: Vec::new(),
                                                    error: EditorError::Validation(error),
                                                };
                                                if simulation {
                                                    ui.dock.sim.with_untracked(|sim| {
                                                        current_preview
                                                            .render_inspection(sim, Some(&candidate))
                                                            .map(|_| ())
                                                    })
                                                } else {
                                                    current_preview
                                                        .render_diagnostic(editor.preview(), &candidate, view, options)
                                                        .map(|_| ())
                                                }
                                            }
                                            Err(_) => Err(PreviewError::InspectionOnly),
                                        }
                                    }
                                    // No former candidate can stand in for current unparsed/invalid text.
                                    _ if simulation => {
                                        ui.dock
                                            .sim
                                            .with_untracked(|sim| current_preview.render_simulation(sim).map(|_| ()))
                                    }
                                    _ => {
                                        current_preview
                                            .render(editor.preview(), editor.selection().view, options)
                                            .map(|_| ())
                                    }
                                }
                            } else if simulation && ui.invalid() {
                                ui.dock.sim.with_untracked(|sim| {
                                    current_preview.render_inspection(sim, draft.as_ref()).map(|_| ())
                                })
                            } else if simulation && ui.json.has_pixels() {
                                // Discard / identical Apply restores read-only accepted pixels;
                                // timing pending bytes and completion metadata remain untouched.
                                ui.dock
                                    .sim
                                    .with_untracked(|sim| current_preview.render_simulation(sim).map(|_| ()))
                            } else {
                                match draft.as_ref() {
                                    Some(parsed_candidate) => {
                                        current_preview.render_diagnostic(
                                            editor.preview(),
                                            parsed_candidate,
                                            editor.selection().view,
                                            options,
                                        )
                                    }
                                    None => current_preview.render(editor.preview(), editor.selection().view, options),
                                }
                                .map(|_| ())
                            }
                            .map_err(RenderIssue::Preview)?;
                            ui.write_canvas(
                                current_preview.rgba(),
                                current_preview.geometry(),
                                ui.dock.mode.get_untracked(),
                            )?;
                            ui.pixel_fit_issues.set(current_preview.fit_issues().to_vec());
                            Ok(())
                        })();
                        ui.observe_cache(current_preview.cache_exhaustion_status());
                    });
                    result
                });
                if let Err(error) = result {
                    ui.published_canvas.update(PublishedCanvas::fail);
                    ui.render_issue(RenderLane::Appearance, Err(error));
                    ui.preview_error.set(Some(error.to_string()));
                    return;
                }
                ui.render_outcome(RenderLane::Appearance, true);
                ui.preview_error.set(None);
                ui.dock
                    .pixels_key
                    .set(Some(ui.editor.with_untracked(Editor::accepted_config_key)));
                ui.json
                    .publish_pixels(json_editor::projection(&ui).filter(|_| ui.json_pending()));
                ui.dock
                    .displayed
                    .set(if ui.dock.mode.get_untracked() == PreviewMode::Startup {
                        PreviewMode::Startup
                    } else if ui.dock.mode.get_untracked() == PreviewMode::Simulation && !ui.inspection_active() {
                        PreviewMode::Simulation
                    } else {
                        PreviewMode::Appearance
                    });
                ui.dock.invalid_pixels.set(
                    ui.invalid()
                        || json_editor::projection(&ui)
                            .is_some_and(|projection| matches!(projection.phase(), JsonPhase::SemanticInvalid)),
                );
                metrics::first_frame(&ui);
                let submitted = now();
                let render = submitted - started;
                ui.render_ms.set(render);
                if let Some(start) = ui.pending_at.get_untracked() {
                    ui.pending_at.set(None);
                    let (widgets, views) = ui.editor.with_untracked(|editor| {
                        (
                            editor.preview().config().widgets.len(),
                            editor.preview().config().views.len(),
                        )
                    });
                    let warnings = ui.warnings.get_untracked();
                    let trace_permit = metrics::begin(&ui, start);
                    // Next animation boundary includes the browser's opportunity
                    // to present the canvas, not just Rust rendering duration.
                    metrics::schedule_record(&ui, trace_permit, start, submitted, render, (widgets, views), warnings);
                }
            }) {
                ui.dock.callbacks.update_value(|callbacks| {
                    if let Err(orphaned_handle) = callbacks.set_appearance_handle(reservation, handle) {
                        orphaned_handle.cancel();
                    }
                });
            } else {
                ui.dock.callbacks.update_value(|callbacks| {
                    let retired = callbacks.finish_appearance(reservation);
                    debug_assert!(retired, "scheduler failure must retire the reserved request");
                });
                ui.published_canvas.update(PublishedCanvas::fail);
                ui.render_issue(RenderLane::Appearance, Err(RenderIssue::Generic));
            }
        });
        on_cleanup(move || effect.stop());
        // CLIPPY-LOCAL V119 — The view macro qualifies its generated HTML paths.
        #[expect(
            clippy::absolute_paths,
            reason = "Leptos emits absolute element constructors for Canvas (21 tags)"
        )]
        {
            view! {
                    <div class="invalid-preview-heading" hidden=move ||!ui.editor.with(Editor::artwork_geometry_mismatch) role="alert"><strong>"SPLASH SHAPE MISMATCH"</strong><span>{move ||ui.editor.with(Editor::artwork_repair_hint).unwrap_or_default()}" Save, export and build are blocked."</span><button on:click=move |_|workspaces::open(&ui,Workspace::Device,GroupId::Bindings)>"Open Device settings"</button></div>
                    <div class="json-preview-status" hidden=move ||json.get().is_none() role="status"><strong>{move ||json_editor::label(&ui)}</strong><span hidden=move ||!ui.json_pending()>"Apply or Discard to resume accepted edits, export and timing completion."</span><button hidden=move ||!ui.json_pending() on:click=move |_|json_editor::open(&ui)>"Resolve JSON edits"</button></div>
                    <div class="invalid-preview-heading" hidden=move ||!ui.editor.with(Editor::has_startup_draft) role="status"><strong>{move ||ui.editor.with(Editor::startup_draft_label).unwrap_or_default()}</strong><span>"Apply or discard timing in Device → Startup. Save, export and build blocked."</span></div>
                    <div class="invalid-preview-heading" hidden=move || !ui.invalid() && !ui.dock.invalid_pixels.get() role="status"><strong>"INVALID PREVIEW"</strong><span>{move ||if ui.invalid(){"Rejected draft \u{b7} save and export blocked"}else{"Last inspection pixels \u{b7} restore timing pixels in Diagnostics"}}</span></div>
                    <p class="hint">{move ||if ui.dock.displayed.get()==PreviewMode::Startup{"Startup preview \u{b7} shared Rust pixels \u{b7} synthetic OBD status"}else if ui.invalid() ||ui.dock.invalid_pixels.get(){"INVALID SIMULATION / PREVIEW \u{b7} candidate only; accepted acquisition and pending pixels retained"}else if ui.dock.pixels_key.get()!=Some(ui.editor.with(Editor::accepted_config_key)){"Last frame \u{b7} configuration changed \u{b7} submit a current frame in Diagnostics"}else if ui.dock.displayed.get()==PreviewMode::Simulation {"Synthetic Dashboard / Debug / Logs \u{b7} browser completion is not physical scanout"}else if ui.dock.mode.get()==PreviewMode::Simulation {"Last appearance frame \u{b7} submit or restore timing pixels in Diagnostics"}else{"Appearance preview \u{b7} generated history"}}</p>
                    <p class="draft-alert" role="status" hidden=move ||ui.pixel_fit_issues.get().is_empty()>{move ||format!("Content fit needs review in widgets {:?}. The current sample with reserved warning space exceeds a compact lane. FIT! marks an overflowing value; try a larger tile or fewer detail lanes. Other runtime values can have different widths.",ui.pixel_fit_issues.get())}</p>
                    <div class="display-stage" class:portrait=move ||ui.pixel_geometry.get()==Geometry::Portrait class:invalid-preview=move ||ui.invalid() ||ui.dock.invalid_pixels.get()><div class="display-rails" aria-hidden="true"><span>"A"</span><span>"B"</span></div>
                        <div class="display-frame"><div class="screen">
                            <canvas id="studio-preview-canvas" node_ref=ui.canvas width="320" height="240" aria-label=move ||ui.editor.with(Editor::startup_draft_label).unwrap_or_else(||if ui.json_pending(){json_editor::label(&ui)}else if ui.invalid() ||ui.dock.invalid_pixels.get(){"INVALID SIMULATION / PREVIEW. Inspection pixels; retained timing pixels require explicit restoration."}else if ui.dock.displayed.get()==PreviewMode::Simulation{"Persistent all-screen synthetic timing simulation"}else{"Exact Pico dashboard appearance with synthetic values"})></canvas>
                            <div class="preview-error" hidden=move ||ui.preview_error.get().is_none() role="alert"><strong>"PREVIEW ERROR"</strong><p>{move ||ui.preview_error.get().unwrap_or_default()}</p><p>"Canvas unavailable or showing an earlier frame. Widget interaction is disabled until a current frame is published. Change test values or reload to retry."</p></div>
                            <div id="widget-grid" class="canvas-hits" tabindex="-1" aria-label="Widget placement grid" hidden=move ||!ui.canvas_current()>
                                <For each=move ||ui.editor.with(|editor|editor.editing_config().widgets.iter().filter(|widget|widget.view==editor.selection().view).map(|widget|widget.id).collect::<Vec<_>>()) key=|id|*id children=move |id|{
            // CLIPPY-LOCAL V120 — The view macro qualifies its generated HTML paths.
            #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Canvas (1 tag)")]
            { view!{
                                    <button id=format!("widget-{id}") class="widget-hit" disabled=move ||ui.layout_locked() class:selected=move ||ui.editor.with(|editor|editor.selection().widget==Some(id))
                                        style=move ||ui.canvas_widget(id).map_or_else(|| "display:none".into(), |widget|style(ui.pixel_geometry.get(),widget.placement))
                                        aria-label=move ||ui.canvas_widget(id).map_or(String::new(),|item|format!("Select {} widget",item.label))
                                        title="Drag to move. Right-click or Shift+F10 for actions. Arrow keys move one cell. Delete removes."
                                        aria-haspopup="menu" aria-expanded=move ||ui.menu.with(|menu|menu.as_ref().is_some_and(|current_menu|current_menu.target()==id)).to_string()
                                        on:contextmenu=move |event|{ui.inspection.set(None);widget_menu::open_pointer(&ui,id,&event)}
                                        on:pointerdown=move |event|start(&ui,&event,PointerTarget::Widget(id))
                                        on:click=move |event|{if ui.canvas_current() && event.detail()==0_i32 && ui.run(move |editor|editor.select(Selection{view:editor.selection().view,widget:Some(id)})) {ui.inspection.set(None);}}
                                        on:keydown=move |event|{
                                            if !ui.canvas_current() {return;}
                                            if event.key()=="ContextMenu" || (event.key()=="F10" && event.shift_key()) { event.prevent_default(); event.stop_propagation(); ui.inspection.set(None); widget_menu::open_keyboard(&ui,id); return; }
                                            if event.key()=="Delete"{event.prevent_default();ui.apply(Edit::DeleteWidget(id));return;}
                                            let direction=match event.key().as_str(){"ArrowLeft"=>Direction::Left,"ArrowRight"=>Direction::Right,"ArrowUp"=>Direction::Up,"ArrowDown"=>Direction::Down,_=>return};
                                            event.prevent_default();
                                            if let Some(placement)=ui.canvas_widget(id).and_then(|widget|direction.placement_in(ui.pixel_geometry.get(),widget.placement)){ui.apply(Edit::PlaceWidget{id,placement});}
                                        }><span class="selection-corner"></span></button>
                                } }
            }/>
                                <div class="drop-guide" class:invalid=move ||ui.drag.get().is_some_and(|drag|!drag.valid)
                                    style=move ||ui.drag.get().and_then(|drag|drag.position).map_or_else(|| "display:none".into(), |target_position|style(ui.pixel_geometry.get(),target_position)) aria-hidden="true"></div>
                                {move ||ui.editor.with(|editor|editor.diagnostic().map(|draft|{
                                    let ids=draft.affected(editor.preview(),editor.selection().view);
                                    draft.config.widgets.iter().filter(|widget|widget.view==editor.selection().view && ids.contains(&widget.id)).map(|item|{
            // CLIPPY-LOCAL V121 — The view macro qualifies its generated HTML paths.
            #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Canvas (2 tags)")]
            { view!{
                                        <div class="invalid-widget" style=style(ui.pixel_geometry.get(),item.placement)><span>{format!("! INVALID #{}",item.id)}</span></div>
                                    } }
            }).collect_view()
                                }))}
                            </div>
                        </div></div><div class="display-rails" aria-hidden="true"><span>"X"</span><span>"Y"</span></div>
                    </div>
                }
        }
    }

    /// Return the Canvas view with `ui` bound to this mount.
    pub(in super::super) fn canvas(ui: &Ui) -> impl IntoView + use<> {
        view! { <Canvas ui=*ui/> }
    }
}
pub(super) use self::canvas_view::canvas;
