//! Studio browser adapters.
//!
//! Mounted reactive handles connect editor authority, rendering, storage and explicit helper actions.
//! [Component props](https://book.leptos.dev/view/03_components.html) carry static values
//! or reactive handles; prop rustdoc also describes the macro-generated builder fields.

/// Widget bands, readouts, smoothing and warning acknowledgment controls.
mod advanced;
/// Configuration and synthetic BLE diagnostic panels.
mod ble;
/// Build options and current-image status presentation.
mod build_flash;
/// Revision-bound command offers, search and deferred focus.
mod command_palette;
/// Device bindings and synthetic timing/canvas controls.
mod controls;
/// Offline documentary ECU evidence and catalogue references.
mod ecu_reference;
/// Bounded contextual browser diagnostics and filtering.
mod event_log;
/// Shared native actions, operation states and foreground confirmations.
mod feedback;
/// Raw and typed controls with retained invalid input and target ownership.
mod fields;
/// Explicit loopback helper authentication and one request/poll chain.
mod helper;
/// IndexedDB request/open/transaction lifetime and deadline ownership.
mod idb;
/// Widget, source, fuel, warning and appearance editors.
mod inspector;
/// Bounded file imports/downloads and legacy/preset storage.
mod io;
/// Retained textarea drafts, debounce parsing and explicit apply/discard.
mod json_editor;
/// Shared LED policy controls and previews.
mod led;
/// Browser render/interaction timing without physical scanout claims.
mod metrics;
/// Device/screen/view orientation and artwork-mismatch repair.
mod orientation;
/// Origin-locked original blobs, live ownership pins and materialization leases.
mod originals;
/// Complete-project persistence, conflict checks and captured exports.
mod project_io;
/// Optional bounded diagnostic relay with separate cancellation ownership.
mod relay;
/// Accepted configuration resource and image admission summaries.
mod resources;
/// Owned timing callbacks and synthetic display completion.
mod simulation;
/// Captured pointer placement and appearance/inspection canvas publication.
mod stage;
/// Startup profile, preview and project-level artwork admission.
mod startup;
/// Replaceable bounded Rust worker conversion of original artwork.
mod startup_artwork;
/// Revision-bound widget actions and context-menu interaction.
mod widget_menu;
/// Workspace navigation, registry focus and persistent preview dock.
mod workspaces;

use dashboard_config_tools::project::ExportMode;
use dashboard_configurator::appearance_presets::{
    AppearanceOffer,
    AppearanceRequest,
    AppearanceScope,
    AppearanceSession,
    AppearanceSource,
    ColorPalette,
    MAX_PRESET_BYTES,
    PRESET_STORAGE_KEY,
    PresetError,
    PresetStatus,
    PresetStore,
};
use dashboard_configurator::build_flash::BuildSelection;
use dashboard_configurator::cache_reporting::report as report_cache_exhaustion;
use dashboard_configurator::canvas_frame::{CanvasFrame, PublishedCanvas};
use dashboard_configurator::config::{
    Applicability,
    BLE_CONNECT_TIMEOUT_MAX_MS,
    BLE_CONNECT_TIMEOUT_MIN_MS,
    BLE_POLL_GAP_MAX_MS,
    BLE_POLL_GAP_MIN_MS,
    BLE_RESPONSE_TIMEOUT_MAX_MS,
    BLE_RESPONSE_TIMEOUT_MIN_MS,
    Band,
    BleAddressKind,
    BleProfile,
    BleSettings,
    Blend,
    BlendBasis,
    ButtonId,
    Channel,
    Color,
    ColorRole,
    CompositionOrigin,
    ConfigError,
    ControlAction,
    ControlError,
    ControlMap,
    ControlPage,
    DEFINITIONS,
    DefinitionId,
    DensityReference,
    DisplayOptions,
    ErrorCode,
    Field,
    Fuel,
    GaugeKind,
    Geometry,
    GraphRange,
    IgnitionWarningPresentation,
    LedPatternKind,
    LedSettings,
    LimitMode,
    MAX_JSON_BYTES,
    MAX_VIEW_NAME_BYTES,
    MAX_WARNING_MESSAGE_BYTES,
    MAX_WIDGET_LABEL_BYTES,
    Orientation,
    PeakSelection,
    Placement,
    Poll,
    Priority,
    Readout,
    ReferenceMode,
    RotationAction,
    Route,
    Secondary,
    Span,
    ValidationError,
    WarningMode,
    WarningScope,
    Widget,
    WidgetChannel,
    definition,
    minimum_period,
    startup_asset,
    validate_controls,
};
use dashboard_configurator::ecu_reference::ReferenceState;
use dashboard_configurator::editor::{
    AcceptedConfigKey,
    ActionBlock,
    BleField,
    Edit,
    Editor,
    EditorError,
    EditorStamp,
    FieldToken,
    FuelField,
    ImportFormat,
    ImportToken,
    InspectionOwner,
    InspectionTarget,
    JsonDraftHandle,
    JsonParseToken,
    LedField,
    MAX_SAVED_BYTES,
    PointerTarget,
    PointerToken,
    RawField,
    Revision,
    SaveStatus,
    SaveToken,
    Selection,
    SourceField,
    StartupNumber,
    StorageFailure,
    WidgetField,
};
use dashboard_configurator::event_adapters::{
    AdapterState,
    Notice,
    RenderIssue,
    RenderLane,
    SimulationObservation,
    StorageArea,
    StorageIssue,
    simulation_changes,
    validation_transition,
};
use dashboard_configurator::events::{Category, EventStore, Severity};
use dashboard_configurator::field_registry::{FieldId, FieldKey, FieldTarget, Registry, Scope, TargetOwner};
use dashboard_configurator::geometry::first_free_placement;
use dashboard_configurator::preview::SampleSet;
use dashboard_configurator::resources::{ResourceCache, ResourceReport};
use dashboard_configurator::simulator::ControlSimulator;
use dashboard_configurator::workspace::{Command, GroupId, Workspace, WorkspaceState};
use dashboard_core::cache_diagnostics::{CacheExhaustionSeen, CacheExhaustionStatus};
use leptos::either::Either;
use leptos::leptos_dom::helpers::{event_target_checked, event_target_value};
use leptos::prelude::*;
use leptos::reactive::graph::untrack_with_diagnostics;
use leptos::{ev, html};
use wasm_bindgen::JsCast;
use web_sys::console;

use self::fields::{choices, error_text};
use self::workspaces::{PreviewDockState, PreviewMode};

// Component bodies stay private because Leptos also emits a public implementation
// function for visible components. Sibling modules expose scoped view constructors.
// Shared field components live here so their props are available to all descendants.
/// Copyable handles to one mounted editor/session; copying does not clone project assets.
#[derive(Clone, Copy)]
struct Ui {
    /// Performance timestamp in milliseconds captured before initial restore.
    mount_started: f64,
    /// Deduplicates each cache-identity exhaustion cause for this mount.
    cache_seen: RwSignal<CacheExhaustionSeen>,
    /// Accepted project, revisioned drafts, selection and undo/redo authority.
    editor: RwSignal<Editor>,
    /// Current build options, independently revisioned by the helper state.
    build: RwSignal<BuildSelection>,
    /// Ephemeral capability, native operation observation and explicit selection.
    helper: helper::State,
    /// Optional diagnostic queue with independent cancellation.
    relay: relay::State,
    /// Memoized accepted-project resource analysis.
    resources: StoredValue<ResourceCache>,
    /// Textarea draft projection, parse timer and inspection pixels identity.
    json: json_editor::State,
    /// Current user-facing transient message, never a project payload log.
    notice: feedback::Toast,
    /// Bounded local event history and filters.
    events: RwSignal<EventStore>,
    /// Transition deduplication for storage/render diagnostic events.
    event_adapters: StoredValue<AdapterState>,
    /// Whether bounded events are also mirrored to browser console.
    console_enabled: RwSignal<bool>,
    /// One repeat guard per download category, independent of stored project state.
    recent_files: RwSignal<Vec<io::Download>>,
    /// At most 16 object URLs retained until delayed revocation.
    downloads: StoredValue<io::Downloads, LocalStorage>,
    /// Stored draft differs from the observed persistence base.
    conflict: RwSignal<bool>,
    /// Observed legacy JSON storage record, None when absent.
    saved_bytes: RwSignal<Option<String>>,
    /// Copied/preset appearance snapshot and current preview offer.
    appearance: RwSignal<AppearanceSession>,
    /// Bounded named-preset list and explicit persistence state.
    presets: RwSignal<PresetStore>,
    /// Active preset write, carrying explicit replacement intent until lock settlement.
    preset_lock_busy: RwSignal<Option<bool>>,
    /// One bounded preset file read is in flight.
    preset_import_busy: RwSignal<bool>,
    /// Current browser-lock `AbortController` retained as a JS object.
    preset_abort: StoredValue<Option<web_sys::AbortController>, LocalStorage>,
    /// Synthetic appearance boost toggle; fixed configured units remain fixed.
    psi: RwSignal<bool>,
    /// Whether appearance rendering shows synthetic warnings.
    warnings: RwSignal<bool>,
    /// Synthetic sample position in milliseconds, independent of frame count.
    sample_ms: RwSignal<u64>,
    /// Demo/minimum/maximum/width/zero synthetic value selection.
    sample_set: RwSignal<SampleSet>,
    /// Last appearance/canvas failure until a successful current render.
    preview_error: RwSignal<Option<String>>,
    /// First pending interaction performance timestamp in milliseconds.
    pending_at: RwSignal<Option<f64>>,
    /// Last appearance render duration in browser milliseconds.
    render_ms: RwSignal<f64>,
    /// Mounted shared-renderer canvas node, absent before mount/disposal.
    canvas: NodeRef<html::Canvas>,
    /// Geometry of the last successfully written canvas.
    pixel_geometry: RwSignal<Geometry>,
    /// Exact editor/mode/geometry identity permitted for interaction.
    published_canvas: RwSignal<PublishedCanvas>,
    /// Widget IDs whose current rendered sample exceeds reserved lanes.
    pixel_fit_issues: RwSignal<Vec<u16>>,
    /// One pointer gesture tied to canvas geometry and editor authority.
    drag: RwSignal<Option<stage::Drag>>,
    /// Native pointer ID and element whose capture must be released.
    capture: RwSignal<Option<(i32, web_sys::Element)>>,
    /// Current widget context menu with captured action identity.
    menu: RwSignal<Option<widget_menu::Menu>>,
    /// Appearance/startup elapsed-time playback enabled.
    playing: RwSignal<bool>,
    /// Startup timing drafts, accepted profile and feedback.
    startup: startup::State,
    /// `IndexedDB` restore/save/conflict operation state.
    project_store: project_io::State,
    /// Active workspace and stored group preferences.
    workspace: RwSignal<WorkspaceState>,
    /// Registry field target, including revision and candidate position.
    inspection: RwSignal<Option<FieldTarget>>,
    /// Validation diagnostic target offered for repair navigation.
    error_inspection: RwSignal<Option<InspectionTarget>>,
    /// Cancelable deferred focus request identity and handle.
    focus: RwSignal<command_palette::FocusState>,
    /// Channel shown in shared source controls.
    source_channel: RwSignal<Channel>,
    /// Offline documentary reference search/filter/selection state.
    reference: RwSignal<ReferenceState>,
    /// Persistent synthetic simulator and frame ownership across workspaces.
    dock: PreviewDockState,
    /// Bounded browser interaction timing measurements.
    trace: RwSignal<metrics::Trace>,
    /// Optional browser performance observer detached on cleanup.
    observer: RwSignal<Option<web_sys::PerformanceObserver>>,
}

/// Returns `performance.now()` milliseconds, or zero when Window/Performance is absent;
/// consumers handle unavailable/time-reversal observations without physical timing claims.
fn now() -> f64 {
    web_sys::window()
        .and_then(|window| window.performance())
        .map_or(0.0, |performance| performance.now())
}

impl Ui {
    /// Returns the current candidate selection/mode/geometry identity, or None when
    /// its selected view has no resolvable orientation.
    fn canvas_identity(&self) -> Option<CanvasFrame> {
        self.editor.with(|editor| {
            let geometry = editor
                .editing_config()
                .view_orientation(editor.selection().view)?
                .geometry();
            Some(CanvasFrame::capture(editor, self.dock.mode.get(), geometry))
        })
    }

    /// Returns whether Views permits layout editing and its exact current identity
    /// matches successfully published pixels; failures/pending drafts deny hit targets.
    fn canvas_current(&self) -> bool {
        self.workspace.with(|workspace| workspace.active() == Workspace::Views)
            && self.editor.with(Editor::can_edit_layout)
            && self
                .canvas_identity()
                .is_some_and(|identity| self.published_canvas.with(|pixels| pixels.permits(identity)))
    }

    /// Advances published selection from `before` only when current identity differs
    /// in permitted selection metadata; absent/mismatched identities remain untrusted.
    fn canvas_selection(
        &self,
        before: Option<CanvasFrame>,
    ) {
        if let Some((previous, after)) = before.zip(self.canvas_identity()) {
            self.published_canvas.update(|pixels| pixels.selected(previous, after));
        }
    }

    /// Writes RGBA `pixels` for `geometry`/`mode`, returning canvas errors without
    /// publishing new geometry. Records success/failure against the captured editor
    /// identity; browser submission does not prove physical display completion.
    ///
    /// # Errors
    /// Report a failed canvas write without advancing the published geometry.
    fn write_canvas(
        &self,
        pixels: &[u8],
        geometry: Geometry,
        mode: PreviewMode,
    ) -> Result<(), RenderIssue> {
        let identity = self
            .editor
            .with_untracked(|editor| CanvasFrame::capture(editor, mode, geometry));
        let result = controls::write_timing_canvas(self.canvas, pixels, geometry);
        self.published_canvas
            .try_update(|published| published.publish(identity, result))
            .ok_or(RenderIssue::CanvasContext)??;
        self.pixel_geometry.set(geometry);
        Ok(())
    }

    /// Return the cached resource analysis for the accepted project.
    ///
    /// # Errors
    /// Return the editor admission error or a stale token if the cache was disposed.
    fn resource_report(&self) -> Result<ResourceReport, EditorError> {
        self.editor.with(|editor| {
            self.resources
                .try_update_value(|cache| cache.inspect(editor))
                .ok_or(EditorError::StaleToken)?
        })
    }

    /// Records bounded contextual `notice` locally and through enabled diagnostic sinks.
    fn event(
        &self,
        notice: &Notice,
    ) {
        event_log::record(self, notice);
    }

    /// Reports changed write outcome `result` for `area`, suppressing repeated
    /// identical states and safely ignoring a disposed adapter.
    fn storage_outcome(
        &self,
        area: StorageArea,
        result: Result<(), StorageIssue>,
    ) {
        if let Some(Some(event)) = self
            .event_adapters
            .try_update_value(|state| state.storage(area, result))
        {
            self.event(&event);
        }
    }

    /// Reports changed restore/read `result` for `area` independently of write
    /// outcomes; disposed adapters emit nothing.
    fn storage_read_outcome(
        &self,
        area: StorageArea,
        result: Result<(), StorageIssue>,
    ) {
        if let Some(Some(event)) = self
            .event_adapters
            .try_update_value(|state| state.storage_read(area, result))
        {
            self.event(&event);
        }
    }

    /// Records boolean `success` for rendering `lane`, emitting only adapter
    /// transitions instead of per-frame diagnostic spam.
    fn render_outcome(
        &self,
        lane: RenderLane,
        success: bool,
    ) {
        if let Some(Some(event)) = self
            .event_adapters
            .try_update_value(|state| state.render(lane, success))
        {
            self.event(&event);
        }
    }

    /// Records detailed rendering `result` for `lane`, emitting bounded changes
    /// while retaining failure classification for recovery.
    fn render_issue(
        &self,
        lane: RenderLane,
        result: Result<(), RenderIssue>,
    ) {
        if let Some(Some(event)) = self
            .event_adapters
            .try_update_value(|state| state.render_result(lane, result))
        {
            self.event(&event);
        }
    }

    /// Compares accepted identity with `before`; a new valid configuration emits
    /// `subject` feedback and synchronizes/reports simulator restart. Draft-only changes
    /// do not become accepted-configuration events.
    fn accepted_field(
        &self,
        before: AcceptedConfigKey,
        subject: &'static str,
    ) {
        if let Some(revision) = self
            .editor
            .try_with_untracked(|editor| {
                (editor.accepted_config_key() != before && !editor.has_invalid_draft())
                    .then(|| editor.accepted_revision().get())
            })
            .flatten()
        {
            self.event(&Notice::info(
                Category::Editor,
                "editor.accepted",
                Some(subject),
                format!("Accepted configuration revision {revision}"),
            ));
            if !self.editor.with_untracked(|editor| self.dock.synchronize(self, editor)) {
                return;
            }
            self.dock.report_restart(self);
        }
    }

    /// Synchronizes simulator ownership, applies `action` once, then records bounded
    /// before/after state transitions; callers decide whether inspection permits action.
    fn simulate(
        &self,
        action: impl FnOnce(&mut ControlSimulator),
    ) {
        if !self.editor.with_untracked(|editor| self.dock.synchronize(self, editor)) {
            return;
        }
        self.dock.report_restart(self);
        let mut events = Vec::new();
        self.dock.sim.update(|sim| {
            let before = SimulationObservation::capture(sim);
            action(sim);
            events = simulation_changes(&before, &SimulationObservation::capture(sim));
        });
        for event in events {
            self.event(&event);
        }
    }

    /// Applies sampling/producer `action` only after synchronizing and rechecking
    /// pending inspection; blocked actions are no-ops. Physical controls use their
    /// separate bounded inspection route.
    fn simulate_accepted(
        &self,
        action: impl FnOnce(&mut ControlSimulator),
    ) {
        if !self.editor.with_untracked(|editor| self.dock.synchronize(self, editor)) {
            return;
        }
        if self.inspection_active() {
            return;
        }
        self.simulate(action);
    }

    /// Return whether shared original-artwork bytes or an active import prevent another read.
    fn file_busy(&self) -> bool {
        self.project_store.materializing()
            || self
                .editor
                .with(|editor| editor.history_readiness().block == Some(ActionBlock::ImportPending))
    }

    /// Returns whether current action readiness blocks save/export/build snapshots.
    fn snapshot_blocked(&self) -> bool {
        self.project_store.restoring() || self.editor.with(|editor| editor.action_readiness().block.is_some())
    }

    /// Returns the capability explanation for widget-scoped registry `label`, or
    /// None for unknown/non-widget labels, missing widget, or a usable capability.
    fn control_reason(
        &self,
        label: &str,
    ) -> Option<&'static str> {
        let key = workspaces::key_by_label(label)?;
        match Registry::descriptor(key).scope {
            Scope::Widget => {
                let widget = self.inspected_widget().and_then(|(id, _)| self.widget(id))?;
                Registry::widget_capability(key, &widget).reason()
            }
            Scope::Root
            | Scope::View
            | Scope::Channel
            | Scope::Band
            | Scope::Led
            | Scope::ButtonTap
            | Scope::ButtonHold
            | Scope::Encoder => None,
        }
    }

    /// Returns inspected candidate ID/channel only when registry identity is current
    /// and unambiguous, otherwise None; absent inspection uses the editing selection.
    fn inspected_widget(&self) -> Option<(u16, WidgetChannel)> {
        self.editor.with(|editor| {
            if let Some(target) = self.inspection.get() {
                let resolved = Registry::resolve(editor, target).ok()?;
                if !resolved.inspection.id_lookup_unambiguous {
                    return None;
                }
                let index = resolved.inspection.widget_index?;
                return Registry::candidate_widget(editor, index).map(|widget| (widget.id, widget.channel));
            }
            let id = editor.selection().widget?;
            editor
                .editing_config()
                .widgets
                .iter()
                .find(|widget| widget.id == id)
                .map(|widget| (id, widget.channel))
        })
    }

    /// Returns the unambiguous current inspected candidate view ID, falling back to
    /// editor selection if the target is absent, stale or unresolved.
    fn inspected_view(&self) -> u8 {
        self.editor.with(|editor| {
            self.inspection
                .get()
                .and_then(|target| Registry::resolve(editor, target).ok())
                .filter(|resolved| resolved.inspection.id_lookup_unambiguous)
                .and_then(|resolved| resolved.inspection.view_index)
                .and_then(|index| Registry::candidate_view_id(editor, index))
                .unwrap_or_else(|| editor.selection().view)
        })
    }

    /// Returns registry-resolved DOM identity for raw `field`, or its legacy field ID
    /// fallback when the current editor cannot resolve that target.
    fn raw_dom(
        &self,
        field: RawField,
    ) -> String {
        self.editor.with(|editor| {
            FieldId::Raw(field)
                .resolve(editor)
                .unwrap_or_else(|_| fields::field_id(field))
        })
    }

    /// Returns the registry DOM ID for `label` at its current root/widget/channel
    /// owner; unsupported scope, unknown label or missing owner returns an empty string.
    fn control_id(
        &self,
        label: &str,
    ) -> String {
        let Some(key) = workspaces::key_by_label(label) else {
            return String::new();
        };
        let scope = Registry::descriptor(key).scope;
        let owner = match scope {
            Scope::Widget => {
                return self.inspected_widget().map_or_default(|(id, _)| {
                    self.editor
                        .with(|editor| FieldId::Widget { id, key }.resolve(editor).unwrap_or_default())
                });
            }
            Scope::Channel => Some(TargetOwner::Channel(self.source_channel.get())),
            Scope::Root => Some(TargetOwner::Root),
            Scope::View | Scope::Band | Scope::Led | Scope::ButtonTap | Scope::ButtonHold | Scope::Encoder => None,
        };
        owner.map_or_default(|current_owner| Registry::dom_id(key, current_owner))
    }

    /// Returns whether pending JSON or a stale/ambiguous inspected target forbids
    /// typed repair; ordinary invalid raw drafts can remain editable.
    fn inspect_read_only(&self) -> bool {
        self.editor.with(|editor| {
            editor.has_pending_json()
                || self.inspection.get().is_some_and(|target| {
                    Registry::resolve(editor, target)
                        .map_or(true, |resolved| !resolved.inspection.id_lookup_unambiguous)
                })
        })
    }

    /// Rebinds `target`'s key/owner to current editor identity when resolvable;
    /// failure leaves the old target for downstream stale-target guards.
    fn refresh_inspection(
        &self,
        target: FieldTarget,
    ) {
        if let Ok(next) = self
            .editor
            .with_untracked(|editor| Registry::target(editor, target.key(), target.owner()))
        {
            self.inspection.set(Some(next));
        }
    }

    /// Reports each newly exhausted cache identity in `status` once for this mount,
    /// updating notice and a warning event before later observations can repeat it.
    fn observe_cache(
        &self,
        status: CacheExhaustionStatus,
    ) {
        self.cache_seen.update(|seen| {
            report_cache_exhaustion(
                seen,
                status,
                |cause| self.notice.set(cause.to_string()),
                |cause| {
                    self.event(&Notice {
                        category: Category::Rendering,
                        severity: Severity::Warn,
                        code: "cache.exhausted",
                        subject: None,
                        message: cause.to_string(),
                    });
                },
            );
        });
    }

    /// Returns whether the editor retains a rejected raw/structural draft.
    fn invalid(&self) -> bool { self.editor.with(Editor::has_invalid_draft) }

    /// Returns whether unapplied JSON text blocks accepted-state actions.
    fn json_pending(&self) -> bool { self.editor.with(Editor::has_pending_json) }

    /// Returns whether invalid editor draft or pending JSON requires inspection
    /// routing instead of accepted simulation acquisition.
    fn inspection_active(&self) -> bool { self.invalid() || self.json_pending() }

    /// Returns whether editor readiness currently denies layout changes.
    fn layout_locked(&self) -> bool { self.editor.with(|editor| !editor.can_edit_layout()) }

    /// Runs `action` through normal feedback/persistence and returns true on success;
    /// newly accepted configuration identity also triggers acceptance/restart events.
    fn run(
        &self,
        action: impl FnOnce(&mut Editor) -> Result<Revision, EditorError>,
    ) -> bool {
        let before = self.editor.with_untracked(Editor::accepted_config_key);
        let success = self.run_quiet(action);
        if success {
            self.accepted_field(before, "Configuration");
        }
        success
    }

    /// Applies `action` once and returns whether it succeeded. Tracks revision/selection
    /// and validation transitions, clears stale focus, schedules conflict-free valid saves
    /// and retains rejected drafts with error feedback. Success need not imply a change.
    fn run_quiet(
        &self,
        action: impl FnOnce(&mut Editor) -> Result<Revision, EditorError>,
    ) -> bool {
        let started = now();
        let mut result = Ok(());
        let mut changed = false;
        let mut selection_changed = false;
        let mut validation = None;
        self.editor.update(|editor| {
            let before = editor.revision();
            let selection = editor.selection();
            let invalid = editor.has_invalid_draft();
            result = action(editor).map(|_| ());
            changed = before != editor.revision();
            selection_changed = selection != editor.selection();
            validation = validation_transition(invalid, editor.has_invalid_draft());
        });
        if let Some(event) = validation {
            self.event(&event);
        }
        if selection_changed || (changed && !self.editor.with_untracked(Editor::has_invalid_draft)) {
            self.inspection.set(None);
            self.error_inspection.set(None);
            command_palette::cancel_focus(self);
        }
        if changed && self.pending_at.get_untracked().is_none() {
            self.pending_at.set(Some(started));
        }
        match result {
            Ok(()) => {
                self.notice.set(String::new());
                if changed && !self.editor.with_untracked(Editor::has_invalid_draft) && !self.conflict.get_untracked() {
                    io::save(self, false);
                }
                true
            }
            Err(error) => {
                self.notice.error(error_text(error));
                false
            }
        }
    }

    /// Ensure rejected one-shot UI actions remain visible even if the
    /// originating adapter supplied no detail. `accepted` never authorizes a retry.
    fn confirm_feedback(
        &self,
        accepted: bool,
    ) {
        if !accepted && self.notice.empty() {
            self.notice
                .set("Action could not be applied. Review the current selection and draft.".into());
        }
    }

    /// Captures the first pending input timestamp until a successful render consumes it.
    fn input_started(&self) {
        if self.pending_at.get_untracked().is_none() {
            self.pending_at.set(Some(now()));
        }
    }

    /// Submits `edit` through normal editor admission, feedback and eligible persistence.
    fn apply(
        &self,
        edit: Edit,
    ) {
        self.confirm_feedback(self.run(move |editor| editor.apply(edit)));
    }

    /// Submits `edit` only under current `token` and unambiguous inspection authority;
    /// successful inspected edits refresh the target identity. Rejected values remain
    /// subject to editor draft semantics and are reported through quiet feedback.
    fn typed(
        &self,
        token: FieldToken,
        edit: Edit,
    ) {
        let inspection = self.inspection.get_untracked();
        let success = self.run_quiet(move |editor| {
            if let Some(target) = inspection {
                let resolved = Registry::resolve(editor, target).map_err(|_invalid_target| EditorError::StaleToken)?;
                if !resolved.inspection.id_lookup_unambiguous {
                    return Err(EditorError::AmbiguousTarget);
                }
            }
            editor.apply_if_current(token, edit)
        });
        if success && let Some(target) = inspection {
            self.refresh_inspection(target);
        }
    }

    /// Returns a layout-safe unique widget `id` for canvas interactions, or None
    /// when missing/ambiguous/unavailable in the editor layout projection.
    fn canvas_widget(
        &self,
        id: u16,
    ) -> Option<Widget> {
        self.editor.with(|editor| Registry::layout_widget(editor, id))
    }

    /// Returns widget `id` from the resolved inspected candidate position when present,
    /// otherwise the editing configuration; stale inspection or mismatched ID returns None.
    fn widget(
        &self,
        id: u16,
    ) -> Option<Widget> {
        self.editor.with(|editor| {
            if let Some(target) = self.inspection.get() {
                let resolved = Registry::resolve(editor, target).ok()?;
                if let Some(index) = resolved.inspection.widget_index {
                    return Registry::candidate_widget(editor, index).filter(|widget| widget.id == id);
                }
            }
            editor
                .editing_config()
                .widgets
                .iter()
                .find(|widget| widget.id == id)
                .cloned()
        })
    }

    /// Applies `mutate` once to existing widget `id`'s placement, submitting it under
    /// `token`; absent widget is a no-op and shared admission checks geometry/overlap.
    fn place_widget(
        &self,
        token: FieldToken,
        id: u16,
        mutate: impl FnOnce(&mut Placement),
    ) {
        let Some(widget) = self.widget(id) else {
            return;
        };
        let mut placement = widget.placement;
        mutate(&mut placement);
        self.typed(token, Edit::PlaceWidget { id, placement });
    }

    /// Applies `mutate` once to a copy of widget `id`, submitting it under `token`;
    /// missing widget is a no-op and rejected complete edits remain repairable drafts.
    fn update_widget(
        &self,
        token: FieldToken,
        id: u16,
        mutate: impl FnOnce(&mut Widget),
    ) {
        if let Some(mut widget) = self.widget(id) {
            mutate(&mut widget);
            self.typed(token, Edit::UpdateWidget(widget));
        }
    }

    /// Retire `token` without invalidating a superseding import.
    ///
    /// An already-retired token or disposed editor has no remaining work.
    fn cancel_import(
        &self,
        token: ImportToken,
    ) {
        if let Some(Err(error)) = self.editor.try_update(|editor| editor.cancel_import(token))
            && error != EditorError::StaleToken
        {
            browser_warning("Could not retire the import request");
        }
    }

    /// Returns current save/conflict status, distinguishing pending JSON, artwork
    /// shape mismatch, quota failure and unavailable browser storage.
    fn save_label(&self) -> String {
        if self.project_store.restoring() {
            return "Checking browser storage\u{2026}".into();
        }
        if self.conflict.get() {
            return "Browser draft changed in another tab".into();
        }
        self.editor.with(|editor| {
            match editor.save_status() {
                SaveStatus::Saved => "Saved in this browser".into(),
                SaveStatus::Dirty => "Unsaved changes".into(),
                SaveStatus::InvalidDraft if editor.has_pending_json() => "Pending JSON \u{b7} not saved".into(),
                SaveStatus::InvalidDraft if editor.artwork_geometry_mismatch() => {
                    "Splash needs conversion \u{b7} not saved".into()
                }
                SaveStatus::InvalidDraft => "Invalid edits \u{b7} not saved".into(),
                SaveStatus::Saving => "Saving\u{2026}".into(),
                SaveStatus::Failed(StorageFailure::Quota) => "Storage full \u{b7} export to keep changes".into(),
                SaveStatus::Failed(_) => "Browser storage unavailable \u{b7} export to keep changes".into(),
            }
        })
    }

    /// Returns first accepted-layout placement for `span` in the selected view,
    /// ignoring widget `except` when supplied; None means no admissible free footprint.
    fn free(
        &self,
        span: Span,
        except: Option<u16>,
    ) -> Option<Placement> {
        self.editor.with_untracked(|editor| {
            first_free_placement(editor.preview().config(), editor.selection().view, span, except)
        })
    }
}

/// Validated startup state before opening the current project store.
struct RestoredDraft {
    /// A fully admitted editor with a unique callback owner.
    editor: Editor,
    /// Legacy read or migration message, empty on an ordinary start.
    notice: String,
    /// Observed envelope for conflict detection, including invalid data.
    saved: Option<String>,
    /// Original read outcome for diagnostics.
    status: Result<(), StorageIssue>,
}

/// Return `handles`' project actions, command palette and live display dimensions.
fn masthead(handles: &Ui) -> AnyView {
    let ui = *handles;
    {
// CLIPPY-LOCAL V142 — The view macro qualifies its generated HTML paths.
#[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for masthead (6 tags)")]
{ view! {
        <header class="masthead">
            <a class="brand" href="./" aria-label="EA888 View Studio"><b>"EA"<span>"888"</span></b><div>"VIEW STUDIO"<small>"PICO 2 W / DNUC"</small></div></a>
            <div class="device-spec"><span class="dot"></span>{move ||format!("{} × {}",ui.pixel_geometry.get().width(),ui.pixel_geometry.get().height())}<span>{move ||format!("{} × {} GRID",ui.pixel_geometry.get().columns(),ui.pixel_geometry.get().rows())}</span></div>
            <div class="header-actions">
                {command_palette::command_palette(&ui)}
                <button title="Undo accepted edit" disabled=move || ui.editor.with(|editor| Command::Undo.availability(editor, editor.stamp()).is_some()) on:click=move |_| { ui.confirm_feedback(command_palette::execute_current(&ui, Command::Undo)); }>"\u{21b6} Undo"</button>
                <button title="Redo accepted edit" disabled=move || ui.editor.with(|editor| Command::Redo.availability(editor, editor.stamp()).is_some()) on:click=move |_| { ui.confirm_feedback(command_palette::execute_current(&ui, Command::Redo)); }>"\u{21b7} Redo"</button>
                {project_io::export_button(&ui, ExportMode::Complete, "Export project")}
            </div>
        </header>
    } }
}.into_any()
}

/// Return all workspaces for `handles` with a shared inspector and a single preview dock.
///
/// These are eager children of the same mount. Leptos carries each concrete
/// view's nested callbacks by value. Erasing each completed section keeps
/// that aggregate out of the parent Wasm frame without remounting hidden tabs.
/// The browser suite's [`persistent_panel_cases`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/ui/browser_tests.rs)
/// checks that the same canvas and invalid startup input survive a tab cycle.
fn workspace_layout(handles: &Ui) -> AnyView {
    let ui = *handles;
    // CLIPPY-LOCAL V143 — The view macro qualifies its generated HTML paths.
    #[expect(
        clippy::absolute_paths,
        reason = "Leptos emits absolute element constructors for workspace_layout (1 tag)"
    )]
    {
        view! {
            <div class="workspace-layout" data-workspace=move ||ui.workspace.with(|navigation|navigation.active().id())>
                {views_panel(&ui)}
                {device_panel(&ui)}
                {data_panel(&ui)}
                {diagnostics_panel(&ui)}
                {ecu_panel(&ui)}
                {build_panel(&ui)}
                {preview_dock(&ui)}
                {inspector::inspector(&ui)}
            </div>
        }
    }
    .into_any()
}

/// Private `Views` builder and its mount call.
// CLIPPY-LOCAL V156 — Views has both inherent and Leptos trait builder methods.
#[expect(
    clippy::same_name_method,
    reason = "Views has both inherent and Leptos trait builder methods"
)]
// CLIPPY-LOCAL V157 — TypedBuilder emits an uninhabited missing-prop marker for Views.
#[expect(
    clippy::empty_enums,
    reason = "TypedBuilder emits an uninhabited missing-prop marker for Views"
)]
// CLIPPY-LOCAL V158 — Leptos rebinds the Views props while unpacking the generated builder.
#[expect(
    clippy::shadow_reuse,
    reason = "Leptos rebinds the Views props while unpacking the generated builder"
)]
mod views_panel_view {
    use super::{
        AnyView,
        AriaAttributes as _,
        ClassAttribute as _,
        CollectView as _,
        Edit,
        Editor,
        ElementChild as _,
        FieldKey,
        For,
        GlobalAttributes as _,
        IntoAny as _,
        IntoView,
        MAX_VIEW_NAME_BYTES,
        OnAttribute as _,
        RawField,
        Registry,
        Selection,
        TargetOwner,
        TextField,
        Ui,
        With as _,
        WithUntracked as _,
        Workspace,
        component,
        error_text,
        orientation,
        stage,
        view,
    };
    /// Returns accepted view navigation and inspected-view fields for `ui`; selection,
    /// duplication, ordering and deletion use shared editor admission and preserve repair paths.
    #[component]
    fn Views(
        /// Shared view selection, layout candidate and accepted editor history.
        ui: Ui
    ) -> impl IntoView {
        // CLIPPY-LOCAL V152 — The view macro qualifies its generated HTML paths.
        #[expect(
            clippy::absolute_paths,
            reason = "Leptos emits absolute element constructors for Views (2 tags)"
        )]
        {
            view! {
                    <div class="view-tabs" role="navigation" aria-label="Dashboard views">
                        <For each=move || ui.editor.with(|editor| editor.preview().config().views.iter().map(|view| view.id).collect::<Vec<_>>()) key=|id| *id children=move |id| {
                            // CLIPPY-LOCAL V153 — The view macro qualifies its generated HTML paths.
            #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Views (2 tags)")]
            { view! { <button class:active=move || ui.editor.with(|editor| editor.selection().view==id) disabled=move || ui.inspection_active()
                                on:click=move |_| { ui.confirm_feedback(ui.run(move |editor| editor.select(Selection { view:id,widget:None }))); }>
                                {move || ui.editor.with(|editor| editor.preview().config().views.iter().find(|view|view.id==id).map_or_default(|view|view.name.to_string()))}
                                <small>{move || ui.editor.with(|editor| if editor.preview().config().boot_view==id { "BOOT" } else { "" })}</small>
                            </button> } }
                        }/>
                        <button class="add-view" title="Add empty view" disabled=move || ui.inspection_active() || ui.editor.with(|editor|editor.preview().config().views.len()>=8)
                            on:click=move |_| ui.apply(Edit::AddView { name:"New view".into() })>"+ View"</button>
                    </div>
                    <For each=move || vec![ui.inspected_view()] key=|id| *id children=move |id| {
            // CLIPPY-LOCAL V154 — The view macro qualifies its generated HTML paths.
            #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Views (7 tags)")]
            { view! {
                        <div class="view-controls">
                            <TextField ui field=RawField::ViewName(id) label="View name" hint=format!("1–{MAX_VIEW_NAME_BYTES} ASCII characters")/>{orientation::picker(&ui, orientation::Scope::View(id))}
                            <div class="view-tools">
                                <button id=Registry::dom_id(FieldKey::BootView,TargetOwner::Root) disabled=move || ui.inspection_active() on:click=move |_| ui.apply(Edit::SetBootView(id))>"Set as boot"</button>
                                <button disabled=move || ui.inspection_active() on:click=move |_| ui.apply(Edit::DuplicateView { id,name:"Copy".into() })>"Duplicate"</button>
                                <button title="Move view earlier in encoder order" disabled=move || ui.inspection_active() on:click=move |_| {
                                    let index=ui.editor.with_untracked(|editor|editor.preview().config().views.iter().position(|view|view.id==id).unwrap_or(0));
                                    ui.apply(Edit::ReorderView { id,index:index.saturating_sub(1) });
                                }>"\u{2190}"</button>
                                <button title="Move view later in encoder order" disabled=move || ui.inspection_active() on:click=move |_| {
                                    let index=ui.editor.with_untracked(|editor| {let candidate_config=editor.preview().config();candidate_config.views.iter().position(|view|view.id==id).unwrap_or(0).saturating_add(1).min(candidate_config.views.len().saturating_sub(1))});
                                    ui.apply(Edit::ReorderView { id,index });
                                }>"\u{2192}"</button>
                                <button class="danger-text" disabled=move || ui.inspection_active() || ui.editor.with(|editor|editor.preview().config().views.len()==1) on:click=move |_| ui.apply(Edit::DeleteView(id))>"Delete"</button>
                            </div>
                        </div>
                    } }
            }/>
                }
        }
    }

    /// Return the views panel, including `handles`' candidate repair controls and widget library.
    pub(super) fn views_panel(handles: &Ui) -> AnyView {
        let ui = *handles;
        {
// CLIPPY-LOCAL V144 — The view macro qualifies its generated HTML paths.
#[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for views_panel (9 tags)")]
{ view! {
        <section class="workspace-panel views-panel" id="studio-panel-views" role="tabpanel" aria-labelledby="studio-tab-views" tabindex="0" hidden=move ||ui.workspace.with(|navigation|navigation.active()!=Workspace::Views)>
            {stage::library(&ui)}
            <main class="view-settings">
                <div class="section-heading"><div><p class="eyebrow">"YOUR DASHBOARD"</p><h1>"Build your view."</h1></div><span class="chip">{move ||ui.editor.with(|editor|format!("{} / 8 views",editor.preview().config().views.len()))}</span></div>
                <Views ui/>
            <div class="draft-alert" hidden=move || !ui.invalid() role="alert">
                <strong>"INVALID PREVIEW · inspection only"</strong>
                <p>{move || ui.editor.with(|editor| editor.draft_error().map_or_default(error_text))}</p>
                <p>"Rejected labels, styles and sizes are shown, including overlaps. Outside-grid positions project to the nearest valid position. Invalid numbers use safe bounds; source and fuel use the last valid settings. Parsed widget and band colours are shown even when unreadable. Edited warning colours show a sample popup. Live warning simulation is suspended. Unsupported glyphs appear as ? and long text is clipped. Exact rejected inputs and fallbacks are listed below."</p>
                <p>{move ||if ui.layout_locked(){"Repair highlighted values or change the affected option, reference mode, band or control binding. Unrelated raw text stays visible; saving and export unlock only when every error is resolved. Discard returns to the accepted configuration."}else{"Repair fields or options, drag, resize or remove widgets. Right-click an overlap to select a covered widget. Save and export unlock once every error is resolved."}}</p>
                <ul class="draft-details">{move ||ui.editor.with(|editor|editor.diagnostic().map(|draft|draft.descriptions(editor.preview()).into_iter().map(|line|{
// CLIPPY-LOCAL V145 — The view macro qualifies its generated HTML paths.
#[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for views_panel (1 tag)")]
{ view!{<li>{line}</li>} }
}).collect_view()))}</ul>
                <button on:click=move |_| { ui.confirm_feedback(ui.run(Editor::discard_raw)); }>"Discard invalid edits"</button>
            </div>
            </main>
        </section>
    } }
}.into_any()
    }
}
use self::views_panel_view::views_panel;

/// Return `handles`' persistent device, indicator and startup settings without recreating editor state.
fn device_panel(handles: &Ui) -> AnyView {
    let ui = *handles;
    {
// CLIPPY-LOCAL V146 — The view macro qualifies its generated HTML paths.
#[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for device_panel (3 tags)")]
{ view! {
        <section class="workspace-panel settings-panel" id="studio-panel-device" role="tabpanel" aria-labelledby="studio-tab-device" tabindex="0" hidden=move ||ui.workspace.with(|navigation|navigation.active()!=Workspace::Device)>
            <Group ui group=GroupId::Bindings>{orientation::picker(&ui, orientation::Scope::Device)}{controls::device_controls(&ui)}</Group>
            <Group ui group=GroupId::Ble>{ble::ble_panel(&ui)}</Group>
            <Group ui group=GroupId::Indicator>{led::led_panel(&ui)}</Group>
            {startup::panel(&ui)}
            <div class="resource-navigation"><p>"Review configuration resources in Diagnostics and firmware artifacts in Build & Flash."</p><button on:click=move |_|workspaces::activate(&ui,Workspace::BuildFlash)>"Open Build & Flash"</button></div>
        </section>
    } }
}.into_any()
}

/// Return `handles`' data and warning panels with the existing group preference owners.
fn data_panel(handles: &Ui) -> AnyView {
    let ui = *handles;
    {
// CLIPPY-LOCAL V147 — The view macro qualifies its generated HTML paths.
#[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for data_panel (1 tag)")]
{ view! {
        <section class="workspace-panel settings-panel" id="studio-panel-data-warnings" role="tabpanel" aria-labelledby="studio-tab-data-warnings" tabindex="0" hidden=move ||ui.workspace.with(|navigation|navigation.active()!=Workspace::DataWarnings)>
            <h1>"Data & warnings"</h1>
            <Group ui group=GroupId::Channels>{workspaces::channel_history(&ui)}</Group>
            <Group ui group=GroupId::Sources>{inspector::source_settings(&ui)}</Group>
            <Group ui group=GroupId::Fuel>{inspector::fuel_settings(&ui)}</Group>
            <Group ui group=GroupId::CombinedWarnings>{inspector::warning_settings_panel(&ui)}{workspaces::rule_summary(&ui)}</Group>
        </section>
    } }
}.into_any()
}

/// Return `handles`' diagnostics and simulation controls, retaining real file and measurement handlers.
fn diagnostics_panel(handles: &Ui) -> AnyView {
    let ui = *handles;
    {
// CLIPPY-LOCAL V148 — The view macro qualifies its generated HTML paths.
#[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for diagnostics_panel (1 tag)")]
{ view! {
        <section class="workspace-panel settings-panel" id="studio-panel-diagnostics" role="tabpanel" aria-labelledby="studio-tab-diagnostics" tabindex="0" hidden=move ||ui.workspace.with(|navigation|navigation.active()!=Workspace::Diagnostics)>
            <h1>"Diagnostics"</h1>
            {event_log::event_log(&ui)}
            <Group ui group=GroupId::Simulation>{controls::simulation_controls(&ui)}{ble::ble_simulation_panel(&ui)}</Group>
            <Group ui group=GroupId::Files>{io::files(&ui)}</Group>
            <Group ui group=GroupId::Measurements>{resources::resources(&ui)}</Group>
        </section>
    } }
}.into_any()
}

/// Return the offline reference panel for `handles` without changing the persistent preview.
fn ecu_panel(handles: &Ui) -> AnyView {
    let ui = *handles;
    {
// CLIPPY-LOCAL V149 — The view macro qualifies its generated HTML paths.
#[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for ecu_panel (1 tag)")]
{ view! {
        <section class="workspace-panel settings-panel" id="studio-panel-ecu-reference" role="tabpanel" aria-labelledby="studio-tab-ecu-reference" tabindex="0" hidden=move ||ui.workspace.with(|navigation|navigation.active()!=Workspace::EcuReference)>{ecu_reference::reference_workspace(&ui)}</section>
    } }
}.into_any()
}

/// Return `handles`' Build & Flash panel. Mounting it does not start a build or device operation.
fn build_panel(handles: &Ui) -> AnyView {
    let ui = *handles;
    {
// CLIPPY-LOCAL V150 — The view macro qualifies its generated HTML paths.
#[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for build_panel (1 tag)")]
{ view! {
        <section class="workspace-panel settings-panel" id="studio-panel-build-flash" role="tabpanel" aria-labelledby="studio-tab-build-flash" tabindex="0" hidden=move ||ui.workspace.with(|navigation|navigation.active()!=Workspace::BuildFlash)>{build_flash::build_flash(&ui)}</section>
    } }
}.into_any()
}

/// Return `handles`' single persistent preview, sharing its canvas and playback controls across workspaces.
fn preview_dock(handles: &Ui) -> AnyView {
    let ui = *handles;
    {
// CLIPPY-LOCAL V151 — The view macro qualifies its generated HTML paths.
#[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for preview_dock (16 tags)")]
{ view! {
        <section class="preview-dock" id="studio-preview-dock" aria-label="Persistent display preview">
            {workspaces::inspection_detail(&ui)}
            <div class="preview-mode"><button id="studio-mode-appearance" class:active=move ||ui.dock.mode.get()==PreviewMode::Appearance on:click=move |_|{stage::cancel(&ui);simulation::cancel(&ui);ui.dock.mode.set(PreviewMode::Appearance);}>"Appearance"</button><button id="studio-mode-simulation" class:active=move ||ui.dock.mode.get()==PreviewMode::Simulation on:click=move |_|{stage::cancel(&ui);simulation::cancel(&ui);ui.dock.mode.set(PreviewMode::Simulation);workspaces::open(&ui,Workspace::Diagnostics,GroupId::Simulation);}>"Simulation"</button></div>
            <div hidden=move ||ui.dock.mode.get()!=PreviewMode::Appearance>
            <div class="preview-toolbar"><span><i class="status-light"></i>"SYNTHETIC PREVIEW"</span><div>
                <button class:active=move || ui.psi.get() on:click=move |_| {ui.input_started();ui.psi.update(|checked| *checked = !*checked);}>{move || if ui.psi.get() { "PSI / bar" } else { "bar / PSI" }}</button>
                <button class:active=move || ui.warnings.get() on:click=move |_| {ui.input_started();ui.warnings.update(|checked| *checked = !*checked);}>"Warnings"</button>
                <button class:active=move ||ui.playing.get() on:click=move |_|ui.playing.update(|checked|*checked = !*checked)>{move ||if ui.playing.get(){"Pause"}else{"Play"}}</button>
                <button title="Advance synthetic demo values by one second" disabled=move ||ui.playing.get() on:click=move |_| {ui.input_started();ui.sample_ms.update(|milliseconds| *milliseconds=milliseconds.saturating_add(1000));}>"Next sample \u{2192}"</button>
            </div></div>
            <label class="preview-samples">"Test values"
                <select aria-label="Preview test values" on:change=move |event|{
                    use dashboard_configurator::preview::SampleSet;
                    ui.input_started();
                    ui.sample_set.set(match event_target_value(&event).as_str(){"minimum"=>SampleSet::Minimum,"maximum"=>SampleSet::Maximum,"width"=>SampleSet::WidthStress,"zero"=>SampleSet::Zero,_=>SampleSet::Demo});
                }>
                    <option value="demo">"Animated demo"</option><option value="minimum">"Channel minima"</option><option value="maximum">"Channel maxima"</option><option value="width">"Extreme digit widths"</option><option value="zero">"Zero / unavailable AFR"</option>
                </select><span>"Synthetic only · not operating limits"</span>
            </label>
            </div>
            {startup::playback(&ui)}
            {stage::canvas(&ui)}
            <div class="canvas-caption"><span>{move ||if ui.dock.mode.get()==PreviewMode::Appearance && ui.workspace.with(|navigation|navigation.active()==Workspace::Views){"Drag to place \u{b7} right-click for actions \u{b7} arrows to move \u{b7} Esc to cancel"}else{"Synthetic device display \u{b7} controls in Diagnostics"}}</span><span>{move ||if ui.dock.mode.get()==PreviewMode::Appearance{format!("Appearance preview render {:.1} ms",ui.render_ms.get())}else{"Synthetic frame \u{b7} no physical timing measurement".into()}}</span></div>
        </section>
    } }
}.into_any()
}

#[cfg(feature = "browser-tests")]
/// Isolated browser integration/failure suite gated by origin handshake.
mod browser_tests;

#[cfg(feature = "browser-tests")]
/// Real DOM BLE field and synthetic-fixture regressions.
mod ble_browser_tests;

/// Private `Studio` builder and its mount call.
// CLIPPY-LOCAL V155 — Studio has both inherent and Leptos trait builder methods.
#[expect(
    clippy::same_name_method,
    reason = "Studio has both inherent and Leptos trait builder methods"
)]
mod mount_view {
    #[cfg(feature = "browser-tests")]
    use super::browser_tests;
    use super::{
        AdapterState,
        AppearanceSession,
        BuildSelection,
        CacheExhaustionSeen,
        Category,
        Channel,
        ClassAttribute as _,
        EditorError,
        Either,
        ElementChild as _,
        EventStore,
        Geometry,
        GlobalAttributes as _,
        IntoView,
        NodeRef,
        Notice,
        OnAttribute as _,
        PRESET_STORAGE_KEY,
        PreviewDockState,
        PublishedCanvas,
        ReferenceState,
        ResourceCache,
        RestoredDraft,
        RwSignal,
        SampleSet,
        StorageArea,
        StoredValue,
        Ui,
        command_palette,
        component,
        ev,
        fields,
        helper,
        io,
        json_editor,
        masthead,
        metrics,
        mount_to_body,
        now,
        on_cleanup,
        project_io,
        relay,
        resources,
        simulation,
        stage,
        startup,
        view,
        widget_menu,
        window_event_listener,
        workspace_layout,
        workspaces,
    };
    /// Returns the mounted Studio editor with restored browser preferences/projects,
    /// persistent preview and explicit helper controls. A failed initialization offers a fresh page load
    /// without installing editor callbacks or changing storage. Registers owned listeners/timers
    /// and cleanup; native helper connection, device operations and flashing require actions.
    #[component]
    fn Studio() -> impl IntoView {
        let mount_started = now();
        let RestoredDraft {
            editor,
            notice: initial_notice,
            saved: saved_bytes,
            status: draft_storage,
        } = match io::restore() {
            Ok(draft) => draft,
            Err(error) => {
                let reason = if error == EditorError::CounterExhausted {
                    "This page has run out of editor identities. Reload to start a new session."
                } else {
                    "The built-in dashboard failed validation. Reload Studio or install a corrected build."
                };
                return Either::Left({
                    // CLIPPY-LOCAL V140 — The view macro qualifies its generated HTML paths.
                    #[expect(
                        clippy::absolute_paths,
                        reason = "Leptos emits absolute element constructors for Studio (2 tags)"
                    )]
                    {
                        view! {
                            <main role="alert">
                                <h1>"Studio could not start"</h1>
                                <p>{reason}</p>
                                <p>"No saved projects or drafts were changed."</p>
                                <a href="./">"Reload Studio"</a>
                            </main>
                        }
                    }
                });
            }
        };
        let (workspace, preference_notice, preference_storage) = workspaces::restore();
        let (presets, preset_storage) = io::restore_presets();
        let dock = PreviewDockState::new(&editor);
        let mounted_editor = RwSignal::new(editor);
        let ui = Ui {
            cache_seen: RwSignal::new(CacheExhaustionSeen::new()),
            mount_started,
            editor: mounted_editor,
            build: RwSignal::new(BuildSelection::default()),
            helper: helper::State::new(),
            relay: relay::State::new(),
            resources: StoredValue::new(ResourceCache::default()),
            json: json_editor::State::new(),
            events: RwSignal::new(EventStore::default()),
            event_adapters: StoredValue::new(AdapterState::default()),
            console_enabled: RwSignal::new(true),
            downloads: StoredValue::new_local(io::Downloads::default()),
            recent_files: RwSignal::new(Vec::new()),
            notice: super::feedback::Toast::new(if preference_notice.is_empty() {
                initial_notice
            } else {
                preference_notice
            }),
            conflict: RwSignal::new(false),
            saved_bytes: RwSignal::new(saved_bytes),
            appearance: RwSignal::new(AppearanceSession::default()),
            presets: RwSignal::new(presets),
            preset_lock_busy: RwSignal::new(None),
            preset_import_busy: RwSignal::new(false),
            preset_abort: StoredValue::new_local(None),
            psi: RwSignal::new(false),
            warnings: RwSignal::new(false),
            sample_ms: RwSignal::new(118_000),
            sample_set: RwSignal::new(SampleSet::Demo),
            preview_error: RwSignal::new(None),
            pending_at: RwSignal::new(None),
            render_ms: RwSignal::new(0.0_f64),
            canvas: NodeRef::new(),
            pixel_geometry: RwSignal::new(Geometry::Landscape),
            published_canvas: RwSignal::new(PublishedCanvas::default()),
            pixel_fit_issues: RwSignal::new(Vec::new()),
            drag: RwSignal::new(None),
            capture: RwSignal::new(None),
            menu: RwSignal::new(None),
            playing: RwSignal::new(false),
            startup: startup::State::new(mounted_editor),
            project_store: project_io::State::new(),
            workspace: RwSignal::new(workspace),
            inspection: RwSignal::new(None),
            error_inspection: RwSignal::new(None),
            focus: RwSignal::new(command_palette::FocusState::default()),
            source_channel: RwSignal::new(Channel::Oil),
            reference: RwSignal::new(ReferenceState::default()),
            dock,
            trace: RwSignal::new(metrics::Trace::default()),
            observer: RwSignal::new(None),
        };
        #[cfg(feature = "browser-tests")]
        browser_tests::launch(&ui);
        project_io::restore(&ui);
        ui.event(&Notice::info(
            Category::Editor,
            "studio.initialized",
            None,
            "Studio initialized; diagnostics retained locally",
        ));
        ui.storage_read_outcome(StorageArea::Draft, draft_storage);
        ui.storage_read_outcome(StorageArea::Preferences, preference_storage);
        ui.storage_read_outcome(StorageArea::Presets, preset_storage);
        dock.install(&ui);
        ui.helper.install();
        ui.relay.install(&ui);
        stage::install_playback(&ui);
        widget_menu::install(&ui);
        metrics::install(&ui);
        let storage_listener = window_event_listener(ev::storage, move |event| {
            if event.key().as_deref().is_none_or(|key| key == io::STORAGE_KEY) {
                io::storage_changed(&ui);
            }
            if event.key().as_deref().is_none_or(|key| key == PRESET_STORAGE_KEY) {
                io::presets_changed(&ui);
            }
        });
        on_cleanup(move || {
            storage_listener.remove();
            io::cancel_presets(&ui);
        });
        Either::Right({
            // CLIPPY-LOCAL V141 — The view macro qualifies its generated HTML paths.
            #[expect(
                clippy::absolute_paths,
                reason = "Leptos emits absolute element constructors for Studio (7 tags)"
            )]
            {
                view! {
                    <div class="studio" on:pointermove=move |event| stage::drag_move(&ui, &event)
                        on:pointerup=move |event| stage::drag_end(&ui,event) on:pointercancel=move |event| {stage::cancel_event(&ui,&event);simulation::cancel(&ui);}
                        on:lostpointercapture=move |event| {stage::cancel_event(&ui,&event);simulation::cancel(&ui);}
                        on:keydown=move |event| { if event.key() == "Escape" { stage::cancel(&ui); widget_menu::close(&ui, true); } }>
                        {masthead(&ui)}
                        {workspaces::workspace_tabs(&ui)}
                        {fields::diagnostic_focus(&ui)}
                        {workspace_layout(&ui)}
                        <footer class="statusbar"><div><span class="dot" class:error=move || ui.inspection_active()></span><span>{move || ui.save_label()}</span><span>{move ||json_editor::label(&ui)}</span>
                            {project_io::save_button(&ui)}</div>
                            <span>{move || ui.resource_report().map_or_else(|_| "configuration resources unavailable".into(), |report| resources::footer(&report))}</span>
                        </footer>
                        {ui.notice.view()}
                        {widget_menu::popup(&ui)}
                    </div>
                }
            }
        })
    }

    /// Mount the root Studio component in the browser body.
    // CLIPPY-LOCAL W043 — Only the crate entry point mounts this private component.
    #[expect(
        clippy::redundant_pub_crate,
        reason = "Explicit crate visibility keeps the Studio mount inside this binary"
    )]
    pub(in super::super) fn mount() { mount_to_body(Studio); }
}
// CLIPPY-LOCAL W044 — Re-export the private browser mount only to the binary entry point.
#[expect(
    clippy::redundant_pub_crate,
    reason = "The main entry point needs the mount without exporting a public API"
)]
pub(super) use self::mount_view::mount;

/// Report a fixed, payload-free browser failure `message`. This remains
/// available during reactive disposal, including cleanup of storage callbacks.
fn browser_warning(message: &'static str) { console::warn_1(&message.into()); }

// Shared controls cross module boundaries. Keep the same Leptos Props contract,
// required and optional setters, and untracked construction without exporting
// the component macro's public implementation functions.
/// Generated property builder for the shared `TextField` control.
// CLIPPY-LOCAL V324 — TextField implements the Leptos builder method via TypedBuilder.
#[expect(
    clippy::same_name_method,
    reason = "TextField implements the Leptos builder method via TypedBuilder"
)]
// CLIPPY-LOCAL V325 — TypedBuilder emits an uninhabited missing-prop marker for TextField.
#[expect(
    clippy::empty_enums,
    reason = "TypedBuilder emits an uninhabited missing-prop marker for TextField"
)]
// CLIPPY-LOCAL V326 — TypedBuilder rebinds each TextField input when constructing its props.
#[expect(
    clippy::shadow_reuse,
    reason = "TypedBuilder rebinds each TextField input when constructing its props"
)]
// CLIPPY-LOCAL V327 — TypedBuilder accepts convertible hint text for the shared TextField setter.
#[expect(
    clippy::impl_trait_in_params,
    reason = "TypedBuilder accepts convertible hint text for the shared TextField setter"
)]
mod text_field_props {
    use leptos::component::Props;
    use leptos::typed_builder_macro::TypedBuilder;

    use super::{RawField, Signal, Ui};

    /// Builder inputs for a raw text control in `ui` for `field` with visible `label`/`hint`.
    ///
    /// `id` overrides the current registry ID when nonempty; `accessible_label` overrides
    /// screen-reader text and `disabled` adds a reactive lock. Input retains numeric prefixes
    /// only across its own acknowledged edits; external revisions replace local text.
    /// DOM length is 1024 characters; the reducer independently enforces byte/schema bounds.
    #[derive(TypedBuilder)]
    #[builder(crate_module_path=::leptos::typed_builder)]
    pub(super) struct TextFieldProps {
        /// Shared editor, diagnostics and inspection signals.
        pub ui: Ui,
        /// Raw parser field and stable object identity.
        pub field: RawField,
        /// Visible label and accepted-edit event context.
        pub label: &'static str,
        /// Owned supplemental field guidance, including formatted shared limits; empty by default.
        #[builder(default = String::new(), setter(into))]
        pub hint: String,
        /// Explicit DOM ID; empty resolves the registry binding each render.
        #[builder(default = String::new())]
        pub id: String,
        /// Optional accessible label independent of visible text.
        #[builder(default = None, setter(strip_option))]
        pub accessible_label: Option<String>,
        /// Optional additional disabled condition; absence leaves binding guards in charge.
        #[builder(default = None, setter(strip_option))]
        pub disabled: Option<Signal<bool>>,
    }

    impl Props for TextFieldProps {
        /// Builder enforcing the required control fields.
        type Builder = TextFieldPropsBuilder;

        /// Return the empty builder used by the view macro.
        fn builder() -> Self::Builder { Self::builder() }
    }
}
use self::text_field as TextField;
use self::text_field_props::TextFieldProps;

/// Return the mounted `TextField` built from `props` outside the caller's reactive tracking scope.
fn text_field(props: TextFieldProps) -> impl IntoView { untrack_with_diagnostics(move || fields::text_field(props)) }

/// Generated property builder for the shared `Choice` control.
// CLIPPY-LOCAL V328 — Choice implements the Leptos builder method via TypedBuilder.
#[expect(
    clippy::same_name_method,
    reason = "Choice implements the Leptos builder method via TypedBuilder"
)]
// CLIPPY-LOCAL V329 — TypedBuilder emits an uninhabited missing-prop marker for Choice.
#[expect(
    clippy::empty_enums,
    reason = "TypedBuilder emits an uninhabited missing-prop marker for Choice"
)]
// CLIPPY-LOCAL V330 — TypedBuilder rebinds each Choice input when constructing its props.
#[expect(
    clippy::shadow_reuse,
    reason = "TypedBuilder rebinds each Choice input when constructing its props"
)]
mod choice_props {
    use leptos::component::Props;
    use leptos::typed_builder_macro::TypedBuilder;

    use super::{Callback, FieldToken, Signal, Ui};

    /// Builder inputs for a select control in `ui` with `label`, reactive `value`, and value/label
    /// `options`.
    ///
    /// `on_change` receives current field authority and selected text; the DOM
    /// is then restored from model state. `layout` selects layout locks, while
    /// `repair_invalid_draft` permits repair controls through the ordinary invalid guard.
    ///
    /// `dynamic_id` precedes nonempty `id` and inferred label binding; `accessible_label`,
    /// `disabled` and `disabled_values` add presentation/accessibility constraints.
    /// A retained value outside `options` remains visible as a disabled unsupported option for inspection and repair.
    #[derive(TypedBuilder)]
    #[builder(crate_module_path=::leptos::typed_builder)]
    pub(super) struct ChoiceProps {
        /// Shared editor and inspection state.
        pub ui: Ui,
        /// Visible text and inferred registry binding name.
        pub label: &'static str,
        /// Current model selection, restored after every callback.
        pub value: Signal<String>,
        /// Ordered (serialized value, visible label) choices.
        pub options: Vec<(String, String)>,
        /// Reducer callback responsible for validating captured authority and value.
        pub on_change: Callback<(FieldToken, String)>,
        /// Use layout readiness instead of the general invalid-state lock.
        #[builder(default = false)]
        pub layout: bool,
        /// Allow invalid-draft repair; read-only inspection and explicit locks still apply.
        #[builder(default = false)]
        pub repair_invalid_draft: bool,
        /// Static DOM ID; empty falls back to label binding.
        #[builder(default = String::new())]
        pub id: String,
        /// Reactive DOM ID taking precedence over the static ID.
        #[builder(default = None, setter(strip_option))]
        pub dynamic_id: Option<Signal<String>>,
        /// Optional screen-reader label.
        #[builder(default = None, setter(strip_option))]
        pub accessible_label: Option<String>,
        /// Optional additional lock for the whole select.
        #[builder(default = None, setter(strip_option))]
        pub disabled: Option<Signal<bool>>,
        /// Values whose individual options cannot be selected in the browser.
        #[builder(default = None, setter(strip_option))]
        pub disabled_values: Option<Signal<Vec<String>>>,
    }

    impl Props for ChoiceProps {
        /// Builder enforcing the required control fields.
        type Builder = ChoicePropsBuilder;

        /// Return the empty builder used by the view macro.
        fn builder() -> Self::Builder { Self::builder() }
    }
}
use self::choice as Choice;
use self::choice_props::ChoiceProps;

/// Return the mounted `Choice` built from `props` outside the caller's reactive tracking scope.
fn choice(props: ChoiceProps) -> impl IntoView { untrack_with_diagnostics(move || fields::choice(props)) }

/// Generated property builder for the shared `Toggle` control.
// CLIPPY-LOCAL V331 — Toggle implements the Leptos builder method via TypedBuilder.
#[expect(
    clippy::same_name_method,
    reason = "Toggle implements the Leptos builder method via TypedBuilder"
)]
// CLIPPY-LOCAL V332 — TypedBuilder emits an uninhabited missing-prop marker for Toggle.
#[expect(
    clippy::empty_enums,
    reason = "TypedBuilder emits an uninhabited missing-prop marker for Toggle"
)]
// CLIPPY-LOCAL V333 — TypedBuilder rebinds each Toggle input when constructing its props.
#[expect(
    clippy::shadow_reuse,
    reason = "TypedBuilder rebinds each Toggle input when constructing its props"
)]
mod toggle_props {
    use leptos::component::Props;
    use leptos::typed_builder_macro::TypedBuilder;

    use super::{Callback, FieldToken, Signal, Ui};

    /// Builder inputs for a checkbox in `ui` with `label` and reactive `value`; `on_change` receives
    /// captured field authority and the new boolean. The DOM is restored from model state.
    ///
    /// `repair_invalid_draft` bypasses the ordinary invalid guard; `disabled` and read-only
    /// inspection still lock it. Nonempty `id` overrides the inferred registry binding.
    #[derive(TypedBuilder)]
    #[builder(crate_module_path=::leptos::typed_builder)]
    pub(super) struct ToggleProps {
        /// Shared editor and inspection state.
        pub ui: Ui,
        /// Visible text and inferred registry binding name.
        pub label: &'static str,
        /// Model boolean restored after callback completion.
        pub value: Signal<bool>,
        /// Reducer callback receiving current authority and requested value.
        pub on_change: Callback<(FieldToken, bool)>,
        /// Permit retained repairs while the draft is invalid.
        #[builder(default = false)]
        pub repair_invalid_draft: bool,
        /// Explicit DOM ID, or empty for registry lookup.
        #[builder(default = String::new())]
        pub id: String,
        /// Additional reactive lock independent of editor readiness.
        #[builder(default = None, setter(strip_option))]
        pub disabled: Option<Signal<bool>>,
    }

    impl Props for ToggleProps {
        /// Builder enforcing the required control fields.
        type Builder = TogglePropsBuilder;

        /// Return the empty builder used by the view macro.
        fn builder() -> Self::Builder { Self::builder() }
    }
}
use self::toggle as Toggle;
use self::toggle_props::ToggleProps;

/// Return the mounted `Toggle` built from `props` outside the caller's reactive tracking scope.
fn toggle(props: ToggleProps) -> impl IntoView { untrack_with_diagnostics(move || fields::toggle(props)) }

/// Generated property builder for the shared `ColorField` control.
// CLIPPY-LOCAL V334 — ColorField implements the Leptos builder method via TypedBuilder.
#[expect(
    clippy::same_name_method,
    reason = "ColorField implements the Leptos builder method via TypedBuilder"
)]
// CLIPPY-LOCAL V335 — TypedBuilder emits an uninhabited missing-prop marker for ColorField.
#[expect(
    clippy::empty_enums,
    reason = "TypedBuilder emits an uninhabited missing-prop marker for ColorField"
)]
// CLIPPY-LOCAL V336 — TypedBuilder rebinds each ColorField input when constructing its props.
#[expect(
    clippy::shadow_reuse,
    reason = "TypedBuilder rebinds each ColorField input when constructing its props"
)]
mod color_field_props {
    use leptos::component::Props;
    use leptos::typed_builder_macro::TypedBuilder;

    use super::{RawField, Ui};

    /// Both picker and text entry use the same transactional raw-field path.
    ///
    /// Builder inputs for paired controls for `field` in `ui` with `label`; invalid colour text is
    /// retained while the picker displays black as a fallback. Accepted changes emit grouped feedback.
    #[derive(TypedBuilder)]
    #[builder(crate_module_path=::leptos::typed_builder)]
    pub(super) struct ColorFieldProps {
        /// Shared editor and inspection state.
        pub ui: Ui,
        /// RGB raw field used by both text entry and picker.
        pub field: RawField,
        /// Visible text and picker accessibility label.
        pub label: &'static str,
    }

    impl Props for ColorFieldProps {
        /// Builder enforcing the required control fields.
        type Builder = ColorFieldPropsBuilder;

        /// Return the empty builder used by the view macro.
        fn builder() -> Self::Builder { Self::builder() }
    }
}
use self::color_field as ColorField;
use self::color_field_props::ColorFieldProps;

/// Return the mounted `ColorField` built from `props` outside the caller's reactive tracking scope.
fn color_field(props: ColorFieldProps) -> impl IntoView {
    untrack_with_diagnostics(move || fields::color_field(&props))
}

/// Generated property builder for the shared `Group` control.
// CLIPPY-LOCAL V337 — Group implements the Leptos builder method via TypedBuilder.
#[expect(
    clippy::same_name_method,
    reason = "Group implements the Leptos builder method via TypedBuilder"
)]
// CLIPPY-LOCAL V338 — TypedBuilder emits an uninhabited missing-prop marker for Group.
#[expect(
    clippy::empty_enums,
    reason = "TypedBuilder emits an uninhabited missing-prop marker for Group"
)]
// CLIPPY-LOCAL V339 — TypedBuilder rebinds each Group input when constructing its props.
#[expect(
    clippy::shadow_reuse,
    reason = "TypedBuilder rebinds each Group input when constructing its props"
)]
mod group_props {
    use leptos::component::Props;
    use leptos::typed_builder_macro::TypedBuilder;

    use super::{Children, GroupId, Ui};

    /// Builder inputs for persistent collapsible `group` for `ui` around `children`; native toggle changes update
    /// preferences only when state differs.
    #[derive(TypedBuilder)]
    #[builder(crate_module_path=::leptos::typed_builder)]
    pub(super) struct GroupProps {
        /// Shared workspace preferences, registry inspection and editor authority.
        pub ui: Ui,
        /// Stable preference key and visible title for this collapsible section.
        pub group: GroupId,
        /// One-shot factory for the section body, invoked when the component is created.
        pub children: Children,
    }

    impl Props for GroupProps {
        /// Builder enforcing the required control fields.
        type Builder = GroupPropsBuilder;

        /// Return the empty builder used by the view macro.
        fn builder() -> Self::Builder { Self::builder() }
    }
}
use self::group as Group;
use self::group_props::GroupProps;

/// Return the mounted `Group` built from `props` outside the caller's reactive tracking scope.
fn group(props: GroupProps) -> impl IntoView { untrack_with_diagnostics(move || workspaces::group(props)) }
