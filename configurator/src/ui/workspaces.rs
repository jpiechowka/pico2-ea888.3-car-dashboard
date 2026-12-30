//! Persistent workspace adapters. Studio owns every lifetime and the only dock.
use core::array::from_fn;

use dashboard_configurator::frame_callbacks::FrameCallbacks;
use dashboard_configurator::json_draft::JsonProjection;
use dashboard_configurator::json_input::JsonDraft;
use dashboard_configurator::preview::Preview;
use dashboard_configurator::simulator::{BoundedText, ControlSimulator, SourceSessionKey};
use dashboard_configurator::timing::Playback;
use dashboard_configurator::workspace::{GroupId, TabKey, Workspace, WorkspaceState};
use dashboard_core::display::pipeline::FrameToken;

use super::{
    AcceptedConfigKey,
    AnimationFrameRequestHandle,
    AriaAttributes as _,
    Category,
    Channel,
    ClassAttribute as _,
    CollectView as _,
    Editor,
    EditorStamp,
    Effect,
    ElementChild as _,
    FieldKey,
    FieldTarget,
    Get as _,
    GetUntracked as _,
    GetValue as _,
    GlobalAttributes as _,
    GroupProps,
    IntoView,
    IsDisposed as _,
    JsCast as _,
    LocalStorage,
    Notice,
    OnAttribute as _,
    RawField,
    Registry,
    RwSignal,
    Set as _,
    SetValue as _,
    StorageArea,
    StorageIssue,
    StoredValue,
    TargetOwner,
    TextField,
    Ui,
    Update as _,
    With as _,
    WithUntracked as _,
    browser_warning,
    command_palette,
    component,
    event_target,
    io,
    on_cleanup,
    simulation,
    stage,
    view,
    widget_menu,
};

/// Origin-local storage key for version-one workspace navigation preferences, separate from projects.
pub(super) const PREFERENCES_KEY: &str = "ea888-studio-workspaces-v1";
pub(super) use dashboard_configurator::canvas_frame::PreviewMode;
#[derive(Clone, Copy)]
/// Studio-lifetime preview/simulation owner shared across mounted workspaces; switching tabs does not replace
/// acquisition.
pub(super) struct PreviewDockState {
    /// Persistent accepted acquisition and isolated candidate-control simulator, local to the browser thread.
    pub sim: RwSignal<ControlSimulator, LocalStorage>,
    /// Shared renderer scratch retaining submitted simulation pixels until explicit consumption.
    pub timing: RwSignal<Preview, LocalStorage>,
    /// Checked frame-token sequence retained across source restarts.
    pub sequence: RwSignal<u64>,
    /// Submitted frame awaiting browser consumption/completion, or None.
    pub pending: RwSignal<Option<FrameToken>>,
    /// Pending frame bytes were accepted by canvas; completion can still be intentionally delayed.
    pub consumed: RwSignal<bool>,
    /// Requested dock rendering mode.
    pub mode: RwSignal<PreviewMode>,
    /// Mode of currently displayed pixels, updated only after successful canvas publication.
    pub displayed: RwSignal<PreviewMode>,
    /// Displayed pixels belong to invalid/unapplied inspection rather than accepted presentation.
    pub invalid_pixels: RwSignal<bool>,
    /// Accepted configuration lineage associated with displayed pixels, absent until published.
    pub pixels_key: RwSignal<Option<AcceptedConfigKey>>,
    /// Human-readable latest simulation/render status.
    pub notice: RwSignal<String>,
    /// Selected channel for manual sample input controls.
    pub channel: RwSignal<Channel>,
    /// Playback requested; clock/callback identity still gates actual advancement.
    pub running: RwSignal<bool>,
    /// Browser-held A/B/X/Y levels forwarded to debounced simulator gestures.
    pub held: RwSignal<[bool; 4]>,
    /// Simulation-millisecond release settling deadline, or None outside settling.
    pub release_until: RwSignal<Option<u64>>,
    /// Bounded per-channel raw sample text, independently blocking oversize edits.
    pub inputs: RwSignal<[BoundedText<64>; 8]>,
    /// Bounded raw decimal reset-token input for delayed acknowledgement tests.
    pub ack_text: RwSignal<BoundedText<20>>,
    /// Sole owned animation-frame reservation with checked scheduling/cancellation identity.
    pub callbacks: StoredValue<FrameCallbacks<AnimationFrameRequestHandle>>,
    /// Active playback anchor plus exact simulator source identity; None after cancellation.
    pub playback_clock: StoredValue<Option<(Playback, SourceSessionKey)>>,
    /// Last installed invalid/JSON inspection provenance, including candidate parse epoch when available.
    pub inspection_stamp: RwSignal<Option<(EditorStamp, Option<JsonProjection>)>>,
    /// Project stamp captured for startup replay; edits cancel replay without discarding acquisition.
    pub startup_stamp: StoredValue<Option<EditorStamp>>,
    /// Restart synchronization owned by this dock, opaque to its sibling panels.
    pub lineage: DockLineage,
}

/// Keep installed and reported accepted identities together across preview-mode changes.
#[derive(Clone, Copy)]
pub(super) struct DockLineage {
    /// Accepted config lineage currently installed in the persistent simulator.
    accepted_key: StoredValue<AcceptedConfigKey>,
    /// Last lineage reported as a committed simulation restart, suppressing raw-input event spam.
    reported_key: StoredValue<AcceptedConfigKey>,
}
impl PreviewDockState {
    /// Returns owner-scoped dock signals seeded from accepted `editor` config, requiring explicit frame completion.
    /// Starts stopped in Appearance with no published pixels; requires a live Leptos owner and performs no
    /// render/device I/O.
    pub(super) fn new(editor: &Editor) -> Self {
        let mut simulator = ControlSimulator::new(editor.preview().clone());
        simulator.require_frame_completion();
        Self {
            sim: RwSignal::new_local(simulator),
            timing: RwSignal::new_local(Preview::new()),
            sequence: RwSignal::new(0),
            pending: RwSignal::new(None),
            consumed: RwSignal::new(false),
            mode: RwSignal::new(PreviewMode::Appearance),
            displayed: RwSignal::new(PreviewMode::Appearance),
            invalid_pixels: RwSignal::new(false),
            pixels_key: RwSignal::new(None),
            notice: RwSignal::new("Ready \u{b7} accepted configuration".into()),
            channel: RwSignal::new(Channel::Boost),
            running: RwSignal::new(false),
            held: RwSignal::new([false; 4]),
            release_until: RwSignal::new(None),
            inputs: RwSignal::new(from_fn(|_| BoundedText::default())),
            ack_text: RwSignal::new(BoundedText::default()),
            callbacks: StoredValue::new(FrameCallbacks::new()),
            playback_clock: StoredValue::new(None),
            inspection_stamp: RwSignal::new(None),
            startup_stamp: StoredValue::new(None),
            lineage: DockLineage {
                accepted_key: StoredValue::new(editor.accepted_config_key()),
                reported_key: StoredValue::new(editor.accepted_config_key()),
            },
        }
    }

    /// Synchronizes captured dock against `editor` and browser `ui`; returns false if required signals are disposed,
    /// true otherwise. Accepted-lineage changes restart simulation; stale project stamps cancel startup only.
    /// Invalid/pending JSON installs isolated inspection before cancelling playback, while repair restores accepted
    /// controls without replacing acquisition. Called both reactively and at action time so stale callbacks cannot
    /// borrow new authority.
    pub(super) fn synchronize(
        self,
        ui: &Ui,
        editor: &Editor,
    ) -> bool {
        let key = editor.accepted_config_key();
        let Some(accepted_key) = self.lineage.accepted_key.try_get_value() else {
            return false;
        };
        if self.sim.try_with_untracked(|_| ()).is_none() || self.inspection_stamp.try_get_untracked().is_none() {
            return false;
        }
        let stale_startup = self
            .startup_stamp
            .try_get_value()
            .flatten()
            .is_some_and(|stamp| stamp != editor.stamp());
        if accepted_key != key || stale_startup {
            self.startup_stamp.set_value(None);
            simulation::cancel(ui);
            self.sim.update(|simulator| {
                if accepted_key == key {
                    simulator.cancel_startup_replay();
                } else {
                    simulator.restart(editor.preview().clone());
                }
            });
            self.lineage.accepted_key.set_value(key);
            self.pending.update(|slot| *slot = None);
            self.consumed.update(|slot| *slot = false);
            if !self.notice.is_disposed() {
                self.notice.set(
                    if accepted_key == key {
                        "Startup replay cancelled \u{b7} project changed; acquisition retained"
                    } else {
                        "Simulation restarted \u{b7} accepted configuration changed; render a current frame"
                    }
                    .into(),
                );
            }
        }
        if editor.has_invalid_draft() || editor.has_pending_json() {
            let projection = editor.json_draft().map(JsonDraft::projection);
            let stamp = Some((editor.stamp(), projection));
            if self.inspection_stamp.get_untracked() != stamp {
                let map = if editor.has_pending_json() {
                    match editor.json_draft().map(|draft| draft.state()) {
                        Some(dashboard_configurator::json_draft::JsonState::Candidate { config, report: _ }) => {
                            config.controls
                        }
                        _ => editor.preview().config().controls,
                    }
                } else {
                    editor.diagnostic().map_or_else(
                        || editor.editing_config().controls,
                        |diagnostic| diagnostic.config.controls,
                    )
                };
                // Install inspection before freezing the clock, so cancellation
                // cannot sample accepted state after JSON becomes pending.
                let proof = if editor.has_pending_json() {
                    ui.json.with_candidate(editor, Clone::clone).ok()
                } else {
                    None
                };
                self.sim.update(|simulator| {
                    match proof {
                        Some(candidate) => simulator.inspect_candidate(candidate),
                        None => simulator.inspect_invalid(map),
                    }
                });
                simulation::cancel(ui);
                self.inspection_stamp.update(|slot| *slot = stamp);
            }
            return true;
        }
        if self.inspection_stamp.get_untracked().is_some() || self.sim.with_untracked(ControlSimulator::invalid) {
            simulation::cancel(ui);
            self.sim.update(ControlSimulator::resume_accepted_bindings);
            self.inspection_stamp.update(|slot| *slot = None);
            if !self.notice.is_disposed() {
                self.notice
                    .set("Accepted bindings restored \u{b7} simulation retained".into());
            }
        }
        true
    }

    /// Emits a bounded restart event through `ui` only when installed accepted lineage differs from the last reported
    /// lineage. Call at committed action boundaries; does not restart simulation or log every raw-input update.
    pub(super) fn report_restart(
        self,
        ui: &Ui,
    ) {
        let current = self.lineage.accepted_key.get_value();
        if self.lineage.reported_key.get_value() != current {
            self.lineage.reported_key.set_value(current);
            let revision = ui.editor.with_untracked(|editor| editor.accepted_revision().get());
            ui.event(&Notice::info(
                Category::Simulation,
                "simulation.restarted",
                None,
                format!("Simulation restarted at accepted revision {revision}"),
            ));
        }
    }

    /// Installs owner-scoped cache/existing-editor synchronization effects and playback lifecycle handling for
    /// `handles`. Requires the Studio reactive owner; repeated installation would create duplicate observers/listeners.
    pub(super) fn install(
        self,
        handles: &Ui,
    ) {
        let ui = *handles;
        let effect = Effect::new(move |_| ui.observe_cache(self.sim.with(ControlSimulator::cache_exhaustion_status)));
        on_cleanup(move || effect.stop());
        // This observer only synchronizes the dock. A disposed handle permanently
        // ends observation because it cannot rejoin the current Studio owner.
        let sync_effect = Effect::new(move |active: Option<bool>| {
            active != Some(false) && ui.editor.with(|editor| self.synchronize(&ui, editor))
        });
        on_cleanup(move || sync_effect.stop());
        simulation::install(&ui);
    }
}

/// Returns origin-local preferences, display notice and read outcome; missing key uses defaults without
/// error.
///
/// Invalid JSON yields defaults/Corrupt, storage failure defaults/Failure; never writes or blocks in-session
/// navigation.
pub(super) fn restore() -> (WorkspaceState, String, Result<(), StorageIssue>) {
    let read = io::storage().and_then(|navigation| navigation.get_item(PREFERENCES_KEY).map_err(io::storage_error));
    match read {
        Ok(text) => {
            let (state, error) = WorkspaceState::from_preferences(text.as_deref());
            (
                state,
                error.unwrap_or_default().into(),
                if error.is_some() {
                    Err(StorageIssue::Corrupt)
                } else {
                    Ok(())
                },
            )
        }
        Err(failure) => {
            (
                WorkspaceState::default(),
                "Workspace preferences are unavailable; navigation works in this session".into(),
                Err(StorageIssue::Failure(failure)),
            )
        }
    }
}
/// Serializes `ui` workspace preferences and writes the fixed origin-local key; reports storage outcome and
/// failure notice.
///
/// Failure preserves active in-memory navigation; success clears read/write failure latches. Does not save
/// project data.
pub(super) fn persist(ui: &Ui) {
    let result = ui
        .workspace
        .with_untracked(WorkspaceState::preferences)
        .map_err(|_invalid_preferences| StorageIssue::Corrupt)
        .and_then(|text| {
            let storage = io::storage().map_err(StorageIssue::Failure)?;
            storage
                .set_item(PREFERENCES_KEY, &text)
                .map_err(|error| StorageIssue::Failure(io::storage_error(error)))
        });
    if let Err(issue) = result {
        ui.storage_outcome(StorageArea::Preferences, Err(issue));
        ui.notice
            .set("Workspace preferences could not be saved; navigation remains available".into());
    } else {
        ui.storage_outcome(StorageArea::Preferences, Ok(()));
        ui.storage_read_outcome(StorageArea::Preferences, Ok(()));
    }
}
/// Activates/focuses `workspace` in `ui`, cancelling pending field focus, pointer interaction and context
/// menu, then persists preferences.
///
/// DOM focus and storage are best-effort; accepted project/acquisition remain intact.
pub(super) fn activate(
    ui: &Ui,
    workspace: Workspace,
) {
    command_palette::cancel_focus(ui);
    stage::cancel(ui);
    widget_menu::close(ui, false);
    ui.workspace.update(|navigation| navigation.activate(workspace));
    persist(ui);
    if let Some(element) = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.get_element_by_id(&format!("studio-tab-{}", workspace.id())))
        .and_then(|element| element.dyn_into::<web_sys::HtmlElement>().ok())
        && element.focus().is_err()
    {
        browser_warning("Browser focus unavailable");
    }
}
/// Activates `workspace` in `ui`, expands `group`, and persists resulting navigation state; storage failure leaves
/// memory usable.
pub(super) fn open(
    ui: &Ui,
    workspace: Workspace,
    group: GroupId,
) {
    activate(ui, workspace);
    ui.workspace.update(|navigation| navigation.open(workspace, group));
    persist(ui);
}
/// Delegates guarded field `target` inspection/focus to `ui`'s command-palette adapter, retaining its captured revision
/// authority.
pub(super) fn inspect(
    ui: &Ui,
    target: FieldTarget,
) {
    command_palette::inspect(ui, target);
}

/// Return the Group view for the captured `props` and their owner-bound callbacks.
pub(super) fn group(props: GroupProps) -> impl IntoView {
    let GroupProps { ui, group, children } = props;
    // CLIPPY-LOCAL V135 — The view macro qualifies its generated HTML paths.
    #[expect(
        clippy::absolute_paths,
        reason = "Leptos emits absolute element constructors for group (2 tags)"
    )]
    {
        view! { <details class="workspace-group" id=format!("studio-group-{}",group.id()) open=move ||ui.workspace.with(|navigation|navigation.expanded(group)) on:toggle=move |event|{let element=event_target::<web_sys::Element>(&event);let expanded=element.has_attribute("open");if ui.workspace.with_untracked(|navigation|navigation.expanded(group))!=expanded {ui.workspace.update(|navigation|navigation.set_expanded(group,expanded));persist(&ui);}}><summary>{group.label()}</summary>{children()}</details> }
    }
}

/// Returns the first registry key whose exact visible label equals `label`, or None; no fuzzy or localized matching.
pub(super) fn key_by_label(label: &str) -> Option<FieldKey> {
    Registry::descriptors()
        .iter()
        .find(|descriptor| descriptor.label == label)
        .map(|descriptor| descriptor.key)
}

/// Return the `WorkspaceTabs` view with `ui` bound to this mount.
pub(super) fn workspace_tabs(ui: &Ui) -> impl IntoView + use<> {
    // CLIPPY-LOCAL V312 — WorkspaceTabs has both inherent and Leptos trait builder methods.
    #[expect(
        clippy::same_name_method,
        reason = "WorkspaceTabs has both inherent and Leptos trait builder methods"
    )]
    // CLIPPY-LOCAL V313 — TypedBuilder emits an uninhabited missing-prop marker for WorkspaceTabs.
    #[expect(
        clippy::empty_enums,
        reason = "TypedBuilder emits an uninhabited missing-prop marker for WorkspaceTabs"
    )]
    // CLIPPY-LOCAL V314 — Leptos rebinds the WorkspaceTabs props while unpacking the generated builder.
    #[expect(
        clippy::shadow_reuse,
        reason = "Leptos rebinds the WorkspaceTabs props while unpacking the generated builder"
    )]
    {
        #[component]
        /// Returns manual-activation workspace tabs for `ui`: unmodified arrows/Home/End move focus, Enter/Space/click
        /// activate and persist.
        fn WorkspaceTabs(
            /// Shared workspace preferences, registry inspection and editor authority.
            ui: Ui
        ) -> impl IntoView {
            // CLIPPY-LOCAL V133 — The view macro qualifies its generated HTML paths.
            #[expect(
                clippy::absolute_paths,
                reason = "Leptos emits absolute element constructors for WorkspaceTabs (1 tag)"
            )]
            {
                view! { <nav class="workspace-tabs" role="tablist" aria-label="Studio workspaces">
                        {Workspace::ALL.into_iter().map(move |workspace|{
                // CLIPPY-LOCAL V134 — The view macro qualifies its generated HTML paths.
                #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for WorkspaceTabs (1 tag)")]
                { view! {
                            <button role="tab" id=format!("studio-tab-{}",workspace.id()) aria-controls=format!("studio-panel-{}",workspace.id())
                                tabindex=move ||if ui.workspace.with(|navigation|navigation.focused()==workspace){0_i32}else{-1_i32}
                                aria-selected=move ||ui.workspace.with(|navigation|navigation.active()==workspace).to_string()
                                class:active=move ||ui.workspace.with(|navigation|navigation.active()==workspace)
                                on:click=move |_|activate(&ui,workspace)
                                on:keydown=move |event| {
                                    if event.alt_key()||event.ctrl_key()||event.meta_key()||event.shift_key(){return;}
                                    let key=match event.key().as_str(){"ArrowLeft"=>Some(TabKey::Previous),"ArrowRight"=>Some(TabKey::Next),"Home"=>Some(TabKey::First),"End"=>Some(TabKey::Last),"Enter"|" "=>{event.prevent_default();let focused=ui.workspace.with_untracked(WorkspaceState::focused);activate(&ui,focused);None},_=>None};
                                    if let Some(tab_key)=key { event.prevent_default();ui.workspace.update(|navigation|navigation.focus(tab_key));let focused=ui.workspace.with_untracked(WorkspaceState::focused);if let Some(element)=web_sys::window().and_then(|window|window.document()).and_then(|document|document.get_element_by_id(&format!("studio-tab-{}",focused.id()))).and_then(|current_element|current_element.dyn_into::<web_sys::HtmlElement>().ok())&& element.focus().is_err() { browser_warning("Browser focus unavailable"); } }
                                }>{workspace.label()}</button>
                        } }
                }).collect_view()}
                    </nav> }
            }
        }

        view! { <WorkspaceTabs ui=*ui/> }
    }
}

/// Return the `ChannelHistory` view with `ui` bound to this mount.
pub(super) fn channel_history(ui: &Ui) -> impl IntoView + use<> {
    // CLIPPY-LOCAL V315 — ChannelHistory has both inherent and Leptos trait builder methods.
    #[expect(
        clippy::same_name_method,
        reason = "ChannelHistory has both inherent and Leptos trait builder methods"
    )]
    // CLIPPY-LOCAL V316 — TypedBuilder emits an uninhabited missing-prop marker for ChannelHistory.
    #[expect(
        clippy::empty_enums,
        reason = "TypedBuilder emits an uninhabited missing-prop marker for ChannelHistory"
    )]
    // CLIPPY-LOCAL V317 — Leptos rebinds the ChannelHistory props while unpacking the generated builder.
    #[expect(
        clippy::shadow_reuse,
        reason = "Leptos rebinds the ChannelHistory props while unpacking the generated builder"
    )]
    {
        #[component]
        /// Returns shared per-channel history-duration raw editors for `ui`, preserving exact invalid text and shared
        /// timing bounds.
        fn ChannelHistory(
            /// Shared workspace preferences, registry inspection and editor authority.
            ui: Ui
        ) -> impl IntoView {
            // CLIPPY-LOCAL V136 — The view macro qualifies its generated HTML paths.
            #[expect(
                clippy::absolute_paths,
                reason = "Leptos emits absolute element constructors for ChannelHistory (2 tags)"
            )]
            {
                view! { <p class="hint">"Each channel shares sixty timed buckets across all widgets. Duration changes clear that channel history, preserving extrema."</p><div class="channel-history">{Channel::ALL.into_iter().map(move |channel|view!{<TextField ui field=RawField::HistorySeconds(channel) label=channel.label() hint="10\u{2013}900 seconds"/>}).collect_view()}</div> }
            }
        }

        view! { <ChannelHistory ui=*ui/> }
    }
}

/// Return the `RuleSummary` view with `ui` bound to this mount.
pub(super) fn rule_summary(ui: &Ui) -> impl IntoView + use<> {
    // CLIPPY-LOCAL V318 — RuleSummary has both inherent and Leptos trait builder methods.
    #[expect(
        clippy::same_name_method,
        reason = "RuleSummary has both inherent and Leptos trait builder methods"
    )]
    // CLIPPY-LOCAL V319 — TypedBuilder emits an uninhabited missing-prop marker for RuleSummary.
    #[expect(
        clippy::empty_enums,
        reason = "TypedBuilder emits an uninhabited missing-prop marker for RuleSummary"
    )]
    // CLIPPY-LOCAL V320 — Leptos rebinds the RuleSummary props while unpacking the generated builder.
    #[expect(
        clippy::shadow_reuse,
        reason = "Leptos rebinds the RuleSummary props while unpacking the generated builder"
    )]
    {
        #[component]
        /// Returns candidate-aware warning summary for `ui`, with guarded per-row registry inspection targets and
        /// canonical threshold text.
        fn RuleSummary(
            /// Shared workspace preferences, registry inspection and editor authority.
            ui: Ui
        ) -> impl IntoView {
            // CLIPPY-LOCAL V137 — The view macro qualifies its generated HTML paths.
            #[expect(
                clippy::absolute_paths,
                reason = "Leptos emits absolute element constructors for RuleSummary (5 tags)"
            )]
            {
                view! { <h3>"Configured warning rules"</h3><p class="hint">"Canonical thresholds and priorities. Source qualification, freshness and operating-context guards remain enforced."</p>
                        <div class="workspace-scroll" role="region" aria-label="Configured warning rules" tabindex="0"><table><thead><tr><th>"Widget"</th><th>"Channel"</th><th>"Rule"</th><th>"Priority"</th><th>"Settings"</th></tr></thead><tbody>
                        {move ||ui.editor.with(|editor|Registry::with_candidate(editor,|config|config.widgets.iter().enumerate().map(|(index,widget)|{
                            let target=Registry::target(editor,FieldKey::WarningEnabled,TargetOwner::Widget(index)).ok();
                            // CLIPPY-LOCAL V138 — The view macro qualifies its generated HTML paths.
                #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for RuleSummary (7 tags)")]
                { view! { <tr><td>{widget.label.to_string()}</td><td>{widget.channel.label()}</td><td>{if widget.warning.enabled{format!("{:?}: {} / {}",widget.warning.mode,widget.warning.trigger,widget.warning.clear)}else{"Disabled".into()}}</td><td>{format!("{:?}",widget.warning.advanced.priority)}</td><td><button disabled=target.is_none() on:click=move |_|{if let Some(action_target)=target{inspect(&ui,action_target);}}>"Inspect rule"</button></td></tr> } }
                        }).collect_view()))}
                        </tbody></table></div>
                    }
            }
        }

        view! { <RuleSummary ui=*ui/> }
    }
}

/// Return the `InspectionDetail` view with `ui` bound to this mount.
pub(super) fn inspection_detail(ui: &Ui) -> impl IntoView + use<> {
    // CLIPPY-LOCAL V321 — InspectionDetail has both inherent and Leptos trait builder methods.
    #[expect(
        clippy::same_name_method,
        reason = "InspectionDetail has both inherent and Leptos trait builder methods"
    )]
    // CLIPPY-LOCAL V322 — TypedBuilder emits an uninhabited missing-prop marker for InspectionDetail.
    #[expect(
        clippy::empty_enums,
        reason = "TypedBuilder emits an uninhabited missing-prop marker for InspectionDetail"
    )]
    // CLIPPY-LOCAL V323 — Leptos rebinds the InspectionDetail props while unpacking the generated builder.
    #[expect(
        clippy::shadow_reuse,
        reason = "Leptos rebinds the InspectionDetail props while unpacking the generated builder"
    )]
    {
        #[component]
        /// Returns current field/error inspection details for `ui`, re-resolving target authority and labelling
        /// stale/read-only candidates. Return-to-selection cancels pending focus and clears inspection without editing
        /// the project.
        fn InspectionDetail(
            /// Shared workspace preferences, registry inspection and editor authority.
            ui: Ui
        ) -> impl IntoView {
            // CLIPPY-LOCAL V139 — The view macro qualifies its generated HTML paths.
            #[expect(
                clippy::absolute_paths,
                reason = "Leptos emits absolute element constructors for InspectionDetail (3 tags)"
            )]
            {
                view! { <div id="studio-inspection-detail" tabindex="-1" hidden=move ||ui.inspection.with(Option::is_none)&&ui.error_inspection.with(Option::is_none) class="inspection-detail">
                    <p>{move ||ui.inspection.get().map(|target|ui.editor.with(|editor|match Registry::resolve(editor,target){Ok(field)=>format!("Inspecting {} · {}{}{}",Registry::descriptor(target.key()).label,field.inspection.display_location(),if !field.inspection.id_lookup_unambiguous || editor.has_pending_json(){" \u{b7} read only candidate"}else{""},field.capability.reason().map_or_default(|reason|format!(" · {reason}"))),Err(_)=>"Field changed; find the field again.".into()})).or_else(||ui.error_inspection.get().map(|target|ui.editor.with(|editor|editor.inspect(target).map_or_else(|_| "Field changed; find the field again.".into(), |location| format!("Read-only JSON location · {}",location.display_location()))))).unwrap_or_default()}</p>
                    <button on:click=move |_|{command_palette::cancel_focus(&ui);ui.inspection.set(None);ui.error_inspection.set(None);}>"Return to selected widget"</button>
                </div> }
            }
        }

        view! { <InspectionDetail ui=*ui/> }
    }
}
