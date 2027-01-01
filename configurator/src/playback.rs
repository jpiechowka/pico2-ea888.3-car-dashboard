//! Deterministic single-owner adapter for the same gestures and dispatcher as firmware.
//! Presentation completion is synthetic; this module does not render screen pixels.
#![cfg_attr(doc, doc = include_str!("playback/examples/producer.md"))]
use alloc::sync::Arc;
use core::num::NonZeroUsize;
use core::sync::atomic::{AtomicUsize, Ordering};
use core::{fmt, mem};

use dashboard_config::startup_asset::{Asset, OwnedAsset};
use dashboard_config::{
    ButtonId,
    Channel,
    ControlAction,
    ControlMap,
    LimitMode,
    ValidatedConfig,
    WidgetChannel,
    decode,
};
use dashboard_config_tools::project::Project;
use dashboard_core::acquisition::{AcquisitionOwner, DashboardSnapshot, ResetRequests};
use dashboard_core::cache_diagnostics::CacheExhaustionStatus;
use dashboard_core::control_session::ControlSession;
use dashboard_core::controls::{ControlBatch, ControlGestures};
use dashboard_core::demo;
use dashboard_core::display::pipeline::FrameToken;
use dashboard_core::ignition::Cylinder;
use dashboard_core::input_model::EncoderBatch;
use dashboard_core::input_trace::Observation;
use dashboard_core::logging::{Level, LogStore};
use dashboard_core::logging_view::LogPage;
use dashboard_core::pages::Page;
use dashboard_core::samples::{Quality, Quantity, Sample, SampleError, SensorId, Source};
use dashboard_core::startup::{Exit, Phase, Startup, StartupProfile};
use dashboard_core::status_led::{LedController, LedDuty, PresentedLed, PresentedScene, PresentedWarning};
use dashboard_core::view_state::{WarningPage, WarningPager};
use dashboard_core::warning_state::{WarningCommand, WarningRequests};
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::channel::Channel as CommandQueue;

use crate::json_input::JsonPreviewProof;

/// Advances the private acquisition and warning state of this control owner.
#[path = "simulation.rs"]
mod simulation;
/// Captured startup presentation replay sharing acquisition but retaining only converted artwork.
struct StartupReplay {
    /// Captured timings, orientations, theme and warning policy.
    profile: StartupProfile,
    /// Completion-driven shared startup phase machine.
    state: Startup,
    /// Immutable converted pixels; absent for procedural themes, no original source payload.
    artwork: Option<OwnedAsset>,
}
/// Single-thread browser acquisition/control owner, with capacity-one warning handoff and completed-scene LED state.
struct Simulation {
    /// Optional captured startup replay; completed replay retains its exit evidence.
    startup: Option<StartupReplay>,
    /// Same immutable document as the acquisition owner throughout this lifetime.
    policy: Arc<ValidatedConfig>,
    /// Shared configured synthetic acquisition, statistics and qualified warning state.
    model: AcquisitionOwner<Arc<ValidatedConfig>>,
    /// Accepted controls/page/view/backlight session.
    session: ControlSession,
    /// Monotonic retained simulation milliseconds, not browser wall time.
    now_ms: u64,
    /// Warning-page ordering/dwell paused outside visible Dashboard warning presentation.
    pager: WarningPager,
    /// Logical RGB duty driven by completed scene and current backlight.
    led: LedController,
    /// Submitted/completed scene identities used for warning acknowledgement and LED visibility.
    presented: PresentedLed,
    /// Count of synthetic submissions admitting no sample, including repeated
    /// timestamps. One batch counts once regardless of channel count.
    rejected_submissions: u64,
    /// Checked warning command issuer and pending/result correlation.
    requests: WarningRequests,
    /// Single-thread capacity-one producer handoff; no blocking sends/receives.
    queue: CommandQueue<NoopRawMutex, WarningCommand, 1>,
    /// Blink origin in simulation milliseconds.
    start_ms: u64,
    /// True requires explicit accepted-pixel completion instead of summary-only backlight completion.
    render_transport: bool,
    /// Last prepared page/view pair for continuity invalidation.
    visible: (Page, u8),
    /// Checked presentation continuity epoch; None permanently disables cache continuity after overflow.
    presentation_epoch: Option<u64>,
    /// Current eligible warning page, absent during startup, feedback or non-Dashboard pages.
    warning: Option<WarningPage>,
}

/// Process-local nonzero source-owner issuer; checked increment permanently refuses reuse at exhaustion.
static NEXT_SOURCE_OWNER: AtomicUsize = AtomicUsize::new(1);
/// Returns a fresh nonzero owner or None at atomic counter exhaustion; never wraps or reclaims dropped owners.
///
/// Equal documents in two simulators cannot share a pending frame. See
/// [`same_content_new_simulator_cannot_consume_previous_owners_pending_pixels`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/preview.rs).
fn issue_source_owner() -> Option<NonZeroUsize> {
    NEXT_SOURCE_OWNER
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |next| next.checked_add(1))
        .ok()
        .and_then(NonZeroUsize::new)
}

/// Opaque semantic source identity. Content, counters and cache IDs cannot construct it.
#[cfg_attr(doc, doc = include_str!("playback/examples/origin.md"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceSessionKey {
    /// Process-unique issued source owner, not a configuration content hash.
    owner: NonZeroUsize,
    /// Checked lifetime generation within the simulator, retired for source/startup replacement.
    generation: u64,
}
mod scenarios;
pub use self::scenarios::*;

/// Separate candidate controls/time without authority over accepted acquisition, statistics or completed warnings.
struct Inspection {
    /// Sealed valid JSON candidate, or None for invalid-map inspection against accepted config.
    candidate: Option<JsonPreviewProof>,
    /// Isolated page/view/feedback/backlight session.
    session: ControlSession,
    /// Isolated debounce/hold state, reset on lifecycle cancellation.
    gestures: ControlGestures,
    /// Candidate bindings retained for read-only behavior inspection.
    map: ControlMap,
    /// Inspection-relative monotonic milliseconds, initially accepted owner's current time.
    now_ms: u64,
    /// Saturating ignored-action count for this inspection session.
    ignored: u32,
    /// Last blocked reset/acknowledgement explanation, or None before one occurs.
    outcome: Option<&'static str>,
}

/// Initial synthetic milliseconds, providing a stable origin for fixtures/log history without claiming boot time.
pub const SAMPLE_START_MS: u64 = 118_000;

/// Persistent synthetic acquisition/control session with explicit frame completion and isolated invalid/candidate
/// inspection.
#[cfg_attr(doc, doc = include_str!("playback/examples/origin.md"))]
pub struct ControlSimulator {
    /// Accepted shared acquisition, controls, warning handoff and presented LED owner.
    simulation: Simulation,
    /// Accepted per-screen bindings.
    map: ControlMap,
    /// Accepted debounce/hold state.
    gestures: ControlGestures,
    /// Shared bounded synthetic log store; no physical device log stream.
    logs: LogStore<NoopRawMutex>,
    /// Saturating accepted-session ignored-action count.
    ignored: u32,
    /// Statistics reset awaits an exact producer acknowledgement.
    reset_pending: bool,
    /// Inspection-only mode blocks accepted injections/completion.
    invalid: bool,
    /// Independent candidate control session, absent during accepted operation.
    inspection: Option<Inspection>,
    /// Checked source generation; None refuses identity-bound work permanently.
    source_epoch: Option<u64>,
    /// Process-unique source issuer identity; None when construction exhausted.
    source_owner: Option<NonZeroUsize>,
    /// Selected deterministic source fixture.
    scenario: Scenario,
    /// Scenario has emitted its initial sample, controlling stale/fault fixtures.
    scenario_seeded: bool,
    /// Last statistics reset request number retained across source restarts.
    reset_requested: u64,
    /// Shared statistics reset issuer/acknowledgement correlation retained across source restarts.
    reset_requests: ResetRequests,
    /// Exact currently pending reset token, or None.
    reset_token: Option<u64>,
    /// Last accepted control refusal explanation, independent of sample outcomes.
    control_outcome: Option<&'static str>,
    /// Current physical-equivalent A/B/X/Y button levels.
    held: [bool; 4],
    /// Latest per-channel typed input result, in SensorId/Channel order.
    outcomes: [Option<InputOutcome>; 8],
    /// Last exact synthetically completed frame, absent after source/startup replacement.
    completed_frame: Option<FrameToken>,
}

impl fmt::Debug for ControlSimulator {
    /// Write bounded state metadata for `ControlSimulator` to `f`.
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `f`.
    ///
    /// The default accepted document starts with a valid synthetic source. See
    /// [`preview_defaults_isolate_invalid_drafts`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/state_contracts.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("ControlSimulator")
            .field("ignored", &self.ignored)
            .field("rejected_submissions", &self.simulation.rejected_submissions)
            .field("invalid", &self.invalid)
            .field("scenario", &self.scenario)
            .finish_non_exhaustive()
    }
}

/// Returns typed canonical quantity for `channel` containing `value`; performs no range/finite validation.
///
/// Out-of-range inputs still pass through the channel gate. See
/// [`scenarios_use_real_gate_without_refreshing_unselected_channels`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/simulator.rs).
const fn quantity(
    channel: Channel,
    value: f32,
) -> Quantity {
    match channel {
        Channel::Boost => Quantity::BoostBar(value),
        Channel::Oil => Quantity::EngineOilC(value),
        Channel::Water => Quantity::CoolantC(value),
        Channel::Dsg => Quantity::TransmissionOilC(value),
        Channel::Iat => Quantity::IntakeC(value),
        Channel::Egt => Quantity::ExhaustC(value),
        Channel::Battery => Quantity::ModuleVolts(value),
        Channel::Lambda => Quantity::Lambda(value),
    }
}

impl ControlSimulator {
    /// Returns cache-exhaustion facts from the persistent accepted acquisition owner.
    #[cfg_attr(doc, doc = include_str!("playback/examples/producer.md"))]
    #[inline]
    pub fn cache_exhaustion_status(&self) -> CacheExhaustionStatus { self.simulation.model.cache_exhaustion_status() }

    /// Returns a new synthetic owner for `config`, attempting a fresh source identity and seeding bounded sample logs.
    /// Identity exhaustion leaves `source_key` unavailable; it never aliases another owner's pending pixels.
    #[cfg_attr(doc, doc = include_str!("playback/examples/origin.md"))]
    #[must_use = "Retain the simulator across input, rendering and completion."]
    #[inline]
    pub fn new(config: ValidatedConfig) -> Self { Self::with_source(config, issue_source_owner()) }

    /// Returns an owner for `config` at `SAMPLE_START_MS` using optional issued `source_owner`; None makes identity
    /// unavailable. Seeds 32 synthetic log records and released control baseline, without ingesting vehicle
    /// samples.
    ///
    /// An unissued identity cannot consume pending pixels. See
    /// [`exhausted_source_cannot_consume_unsubmitted_pixels`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/playback.rs).
    fn with_source(
        config: ValidatedConfig,
        source_owner: Option<NonZeroUsize>,
    ) -> Self {
        let map = config.config().controls;
        let mut simulator = Self {
            simulation: Simulation::new(config, SAMPLE_START_MS),
            map,
            gestures: ControlGestures::new(),
            logs: LogStore::new(),
            ignored: 0,
            reset_pending: false,
            invalid: false,
            inspection: None,
            source_epoch: source_owner.map(|_| 0),
            source_owner,
            scenario: Scenario::Normal,
            scenario_seeded: false,
            reset_requested: 0,
            reset_requests: ResetRequests::default(),
            reset_token: None,
            control_outcome: None,
            held: [false; 4],
            outcomes: [None; 8],
            completed_frame: None,
        };
        for index in 0_u64..32 {
            simulator.logs.push(
                Level::Info,
                SAMPLE_START_MS.strict_sub(32_u64.strict_sub(index).strict_mul(1000)),
                format_args!("Sample log {index}"),
            );
        }
        simulator.sample([false; 4], EncoderBatch::default());
        simulator
    }

    /// Replaces acquisition/control state with `config` under fresh checked source identity, retaining scenario,
    /// render-transport mode and reset issuer history. If generation/owner issuance exhausts, retires source
    /// authority and leaves old config/state.
    #[cfg_attr(doc, doc = include_str!("playback/examples/origin.md"))]
    #[inline]
    pub fn restart(
        &mut self,
        config: ValidatedConfig,
    ) {
        let Some(epoch) = self.source_epoch.and_then(|epoch| epoch.checked_add(1)) else {
            self.source_epoch = None;
            return;
        };
        let Some(owner) = issue_source_owner() else {
            self.source_epoch = None;
            return;
        };
        let scenario = self.scenario;
        let render_transport = self.simulation.render_transport;
        // The reset transport issuer survives source restarts, like the dock's
        // frame issuer. Old delivered acknowledgments must never alias a new request.
        let reset_requests = mem::take(&mut self.reset_requests);
        let reset_requested = self.reset_requested;
        *self = Self::with_source(config, Some(owner));
        self.simulation.render_transport = render_transport;
        self.reset_requests = reset_requests;
        self.reset_requested = reset_requested;
        self.source_epoch = Some(epoch);
        self.scenario = scenario;
    }

    /// Replays `project` startup only when its decoded dashboard equals this accepted config; returns
    /// inspection/project/exhaustion errors. Retires old delivery identity before resetting presentation/gestures;
    /// acquisition/history remain and only converted artwork is retained.
    ///
    /// # Errors
    /// Rejects inspection, invalid or mismatched projects and exhausted delivery identities.
    #[cfg_attr(doc, doc = include_str!("playback/examples/restart-project.md"))]
    #[inline]
    pub fn restart_project(
        &mut self,
        project: &Project,
    ) -> Result<(), SimulationError> {
        if self.invalid {
            return Err(SimulationError::InspectionOnly);
        }
        let config = decode(project.dashboard_bytes()).map_err(|_decode| SimulationError::InvalidProject)?;
        if &config != self.config() {
            return Err(SimulationError::InvalidProject);
        }
        self.retire_startup_delivery()?;
        self.simulation.replay_startup(project);
        self.gestures = ControlGestures::new();
        let baseline = self
            .gestures
            .update_startup(&self.map, self.session().page(), self.held, self.now_ms());
        debug_assert!(
            baseline.actions.is_empty() && baseline.recovery.is_none(),
            "a reset input baseline cannot dispatch"
        );
        Ok(())
    }

    /// Returns success after issuing a fresh source owner/generation and retiring pending/completed presentation.
    /// Returns Exhausted before mutating this simulator if either identity cannot be issued; acquisition remains
    /// untouched.
    ///
    /// Replacing replay invalidates old callbacks. See
    /// [`stalled_startup_frames_expire_without_forging_completion_and_old_replay_is_retired`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/startup_replay.rs).
    ///
    /// # Errors
    /// Rejects source or generation exhaustion before retiring the old delivery.
    fn retire_startup_delivery(&mut self) -> Result<(), SimulationError> {
        let epoch = self
            .source_epoch
            .and_then(|epoch| epoch.checked_add(1))
            .ok_or(SimulationError::Exhausted)?;
        let owner = issue_source_owner().ok_or(SimulationError::Exhausted)?;
        // Retire presentation callbacks without replacing acquisition, history or warning episodes.
        self.source_epoch = Some(epoch);
        self.source_owner = Some(owner);
        self.completed_frame = None;
        self.simulation.presented.retire_pending();
        Ok(())
    }

    /// Cancel a captured startup after a project edit, retaining acquisition and visible metadata.
    /// Retires delivery identity (or disables it on exhaustion), clears startup and suppresses held inputs before
    /// preparing controls.
    #[cfg_attr(doc, doc = include_str!("playback/examples/restart-project.md"))]
    #[inline]
    pub fn cancel_startup_replay(&mut self) {
        if self.retire_startup_delivery().is_err() {
            self.source_epoch = None;
        }
        self.simulation.startup = None;
        self.gestures.suppress_held();
        self.simulation.prepare(true);
    }

    /// Returns current captured startup phase, or Dashboard when no replay is installed.
    #[cfg_attr(doc, doc = include_str!("playback/examples/restart-project.md"))]
    #[inline]
    pub fn startup_phase(&self) -> Phase {
        self.simulation
            .startup
            .as_ref()
            .map_or(Phase::Dashboard, |replay| replay.state.phase())
    }

    /// Returns retained replay exit reason, or None while active/no replay; no physical boot evidence is implied.
    #[cfg_attr(doc, doc = include_str!("playback/examples/restart-project.md"))]
    #[inline]
    pub fn startup_exit(&self) -> Option<Exit> { self.simulation.startup.as_ref()?.state.exit() }

    /// Returns active replay profile, phase, phase-relative elapsed milliseconds and borrowed converted asset, or None
    /// when inactive.
    ///
    /// The newly captured profile starts at its own origin. See
    /// [`replay_uses_a_fresh_relative_clock_and_reports_visible_startup_phase`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/startup_replay.rs).
    pub(crate) fn startup_frame(&self) -> Option<(StartupProfile, Phase, u64, Option<Asset<'_>>)> {
        let startup = self
            .simulation
            .startup
            .as_ref()
            .filter(|replay| replay.state.active())?;
        Some((
            startup.profile,
            startup.state.phase(),
            startup.state.elapsed(self.now_ms()),
            startup.artwork.as_ref().map(|asset| asset.as_asset()),
        ))
    }

    /// Ends any startup replay with a synthetic global fault, suppresses held inputs and retires presentation
    /// continuity. Does not inject a sensor fault or alter accepted configuration.
    #[cfg_attr(doc, doc = include_str!("playback/examples/restart-project.md"))]
    #[inline]
    pub fn startup_fault(&mut self) {
        if let Some(startup) = self.simulation.startup.as_mut() {
            startup.state.finish_at(Exit::Fault, self.simulation.now_ms);
        }
        self.gestures.suppress_held();
        self.simulation.prepare(true);
    }

    /// Installs read-only candidate `map` controls against accepted layout/acquisition, cancelling input edges.
    /// Repeating the same invalid map preserves inspection time/session; it never grants sample/reset/warning
    /// authority.
    #[cfg_attr(doc, doc = include_str!("playback/examples/inspection.md"))]
    #[inline]
    pub fn inspect_invalid(
        &mut self,
        map: ControlMap,
    ) {
        if self
            .inspection
            .as_ref()
            .is_some_and(|inspection| inspection.candidate.is_none() && inspection.map == map)
        {
            return;
        }
        self.begin_inspection(map, None);
    }

    /// Installs valid unapplied `proof` as a separate inspection session sharing its exact sealed projection with
    /// candidate pixels. Repeating the same projection preserves session state; replacement cancels input edges
    /// without replacing acquisition.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-proof.md"))]
    #[inline]
    pub fn inspect_candidate(
        &mut self,
        proof: JsonPreviewProof,
    ) {
        if self.inspection.as_ref().is_some_and(|inspection| {
            inspection
                .candidate
                .as_ref()
                .is_some_and(|installed| installed.projection() == proof.projection())
        }) {
            return;
        }
        self.begin_inspection(proof.config().config().controls, Some(proof));
    }

    /// Returns installed valid candidate proof, or None for accepted operation/invalid-map inspection.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-proof.md"))]
    #[inline]
    pub fn inspection_candidate(&self) -> Option<&JsonPreviewProof> { self.inspection.as_ref()?.candidate.as_ref() }

    /// Creates independent controls/time using `map` and optional valid `candidate`, seeded from accepted FPS/unit
    /// mode. None uses accepted layout; cancels input edges and sets inspection-only before publishing the new
    /// session.
    ///
    /// Candidate navigation leaves accepted statistics unchanged. See
    /// [`candidate_navigation_does_not_mutate_accepted_session_or_statistics`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/simulator.rs).
    fn begin_inspection(
        &mut self,
        map: ControlMap,
        candidate: Option<JsonPreviewProof>,
    ) {
        self.cancel_inputs();
        self.invalid = true;
        let mut inspection = Inspection {
            session: ControlSession::new(
                candidate
                    .as_ref()
                    .map_or_else(|| self.config(), JsonPreviewProof::config),
                self.session().fps(),
                self.session().boost_psi(),
            ),
            candidate,
            gestures: ControlGestures::new(),
            map,
            now_ms: self.now_ms(),
            ignored: 0,
            outcome: None,
        };
        let baseline = inspection
            .gestures
            .update(&map, inspection.session.page(), [false; 4], inspection.now_ms);
        debug_assert!(
            baseline.actions.is_empty() && baseline.recovery.is_none(),
            "a reset input baseline cannot dispatch"
        );
        self.inspection = Some(inspection);
    }

    /// End unchanged-config inspection without sampling candidate side effects
    /// or replacing acquisition, pending presentation, history or warning state.
    #[cfg_attr(doc, doc = include_str!("playback/examples/inspection.md"))]
    #[inline]
    pub fn resume_accepted_bindings(&mut self) {
        self.cancel_inputs();
        self.inspection = None;
        self.invalid = false;
    }

    /// Returns accepted control session even while a separate inspection session is displayed.
    #[cfg_attr(doc, doc = include_str!("playback/examples/input.md"))]
    #[inline]
    pub const fn session(&self) -> &ControlSession { &self.simulation.session }

    /// The live browser must never treat summary updates as pixel completion.
    /// Compatibility summary-only host probes may still use `new`() directly.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-frame.md"))]
    #[inline]
    pub const fn require_frame_completion(&mut self) { self.simulation.render_transport = true; }

    /// Returns synthetic RGB PWM duty from accepted completed-scene policy; not physical LED or vehicle-health
    /// evidence.
    #[cfg_attr(doc, doc = include_str!("playback/examples/logs.md"))]
    #[inline]
    pub const fn led_duty(&self) -> LedDuty { self.simulation.led.duty() }

    /// Returns accepted acquisition/control milliseconds; inspection can have a different displayed clock.
    #[cfg_attr(doc, doc = include_str!("playback/examples/origin.md"))]
    #[inline]
    pub const fn now_ms(&self) -> u64 { self.simulation.now_ms }

    /// Returns saturating ignored-action count of the displayed session.
    #[cfg_attr(doc, doc = include_str!("playback/examples/encoder.md"))]
    #[inline]
    pub fn ignored(&self) -> u32 {
        self.inspection
            .as_ref()
            .map_or(self.ignored, |inspection| inspection.ignored)
    }

    /// Returns isolated inspection controls when installed, otherwise accepted controls.
    #[cfg_attr(doc, doc = include_str!("playback/examples/inspection.md"))]
    #[inline]
    pub fn display_session(&self) -> &ControlSession {
        self.inspection
            .as_ref()
            .map_or_else(|| self.session(), |inspection| &inspection.session)
    }

    /// Returns bindings used by the displayed session, including inspectable invalid candidate mappings.
    #[cfg_attr(doc, doc = include_str!("playback/examples/inspection.md"))]
    #[inline]
    pub fn display_map(&self) -> &ControlMap {
        self.inspection.as_ref().map_or(&self.map, |inspection| &inspection.map)
    }

    /// Returns displayed-session milliseconds, isolated from accepted time during inspection.
    #[cfg_attr(doc, doc = include_str!("playback/examples/inspection.md"))]
    #[inline]
    pub fn display_now_ms(&self) -> u64 {
        self.inspection
            .as_ref()
            .map_or_else(|| self.now_ms(), |inspection| inspection.now_ms)
    }

    /// Returns the last inspection-only blocked-action reason, or None before rejection/outside inspection.
    #[cfg_attr(doc, doc = include_str!("playback/examples/inspection.md"))]
    #[inline]
    pub fn inspection_outcome(&self) -> Option<&'static str> { self.inspection.as_ref()?.outcome }

    /// Returns the retained accepted-control refusal reason, or None before one occurs.
    #[cfg_attr(doc, doc = include_str!("playback/examples/encoder.md"))]
    #[inline]
    pub const fn control_outcome(&self) -> Option<&'static str> { self.control_outcome }

    /// Returns local generation, or None after exhaustion; generation alone is insufficient callback authority.
    #[cfg_attr(doc, doc = include_str!("playback/examples/origin.md"))]
    #[inline]
    pub const fn source_epoch(&self) -> Option<u64> { self.source_epoch }

    /// Returns exact source owner/generation capability, or None if either identity is unavailable/exhausted.
    #[cfg_attr(doc, doc = include_str!("playback/examples/origin.md"))]
    #[inline]
    pub fn source_key(&self) -> Option<SourceSessionKey> {
        Some(SourceSessionKey {
            owner: self.source_owner?,
            generation: self.source_epoch?,
        })
    }

    /// Returns last recorded input outcomes in channel order; None entries have no recorded attempt.
    #[cfg_attr(doc, doc = include_str!("playback/examples/custom.md"))]
    #[inline]
    pub const fn input_outcomes(&self) -> [Option<InputOutcome>; 8] { self.outcomes }

    /// Returns last synthetically completed token, or None before completion/after delivery retirement.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-frame.md"))]
    #[inline]
    pub const fn completed_frame(&self) -> Option<FrameToken> { self.completed_frame }

    /// Returns the exact pending statistics-reset acknowledgement token, or None when no request awaits its producer.
    #[cfg_attr(doc, doc = include_str!("playback/examples/reset.md"))]
    #[inline]
    pub const fn pending_reset_token(&self) -> Option<u64> { self.reset_token }

    /// Returns a bounded synthetic log page at the displayed session's anchor.
    #[cfg_attr(doc, doc = include_str!("playback/examples/logs.md"))]
    #[inline]
    pub fn log_page(&self) -> LogPage { self.log_page_at(self.display_session().log_anchor()) }

    /// Returns a bounded log window at `anchor`, with None selecting the latest page; does not mutate the log/session
    /// cursor.
    #[cfg_attr(doc, doc = include_str!("playback/examples/logs.md"))]
    #[inline]
    pub fn log_page_at(
        &self,
        anchor: Option<u64>,
    ) -> LogPage {
        LogPage::capture(&self.logs, anchor)
    }

    /// Requests acknowledgement of accepted completed warning identity, or records an inspection-only refusal without
    /// dispatch.
    #[cfg_attr(doc, doc = include_str!("playback/examples/inspection.md"))]
    #[inline]
    pub fn acknowledge_warnings(&mut self) {
        if let Some(inspection) = self.inspection.as_mut() {
            inspection.outcome = Some("Inspection only; warning acknowledgment not dispatched");
        } else {
            self.simulation.request_acknowledgment();
        }
    }

    /// Lifecycle cancellation is not a sampled release edge.
    #[cfg_attr(doc, doc = include_str!("playback/examples/input.md"))]
    #[inline]
    pub fn cancel_inputs(&mut self) {
        self.held = [false; 4];
        self.gestures.reset();
        let baseline = self.gestures.update(
            &self.map,
            self.simulation.session.page(),
            [false; 4],
            self.simulation.now_ms,
        );
        debug_assert!(
            baseline.actions.is_empty() && baseline.recovery.is_none(),
            "a reset input baseline cannot dispatch"
        );
        if let Some(inspection) = self.inspection.as_mut() {
            inspection.gestures.reset();
            let inspection_baseline = inspection.gestures.update(
                &inspection.map,
                inspection.session.page(),
                [false; 4],
                inspection.now_ms,
            );
            debug_assert!(
                inspection_baseline.actions.is_empty() && inspection_baseline.recovery.is_none(),
                "a reset input baseline cannot dispatch"
            );
        }
    }

    /// Samples A/B/X/Y levels `pressed` and bounded `encoder` batch at displayed `at_ms` milliseconds.
    /// Ignores backward time or exhausted source authority; otherwise advances only the displayed session and
    /// dispatches gestures. This does not inject sensor samples; inspection effects remain isolated.
    #[cfg_attr(doc, doc = include_str!("playback/examples/input.md"))]
    #[inline]
    pub fn physical_at(
        &mut self,
        pressed: [bool; 4],
        encoder: EncoderBatch,
        at_ms: u64,
    ) {
        if at_ms < self.display_now_ms() || self.source_epoch.is_none() {
            return;
        }
        self.held = pressed;
        if let Some(inspection) = self.inspection.as_mut() {
            inspection.now_ms = at_ms;
        } else {
            self.simulation.now_ms = at_ms;
        }
        self.sample(pressed, encoder);
    }

    /// Returns whether read-only invalid/unapplied inspection blocks accepted source actions and frame completion.
    #[cfg_attr(doc, doc = include_str!("playback/examples/inspection.md"))]
    #[inline]
    pub const fn invalid(&self) -> bool { self.invalid }

    /// Returns whether accepted statistics reset still awaits exact producer acknowledgement.
    #[cfg_attr(doc, doc = include_str!("playback/examples/reset.md"))]
    #[inline]
    pub const fn reset_pending(&self) -> bool { self.reset_pending }

    /// Returns immutable accepted acquisition configuration, never the candidate inspection layout.
    #[cfg_attr(doc, doc = include_str!("playback/examples/origin.md"))]
    #[inline]
    pub fn config(&self) -> &ValidatedConfig { self.simulation.configuration() }

    /// Returns accepted presentation-continuity epoch, or None after exhaustion; not a source-ownership capability.
    ///
    /// An unrendered page round trip still invalidates smoothing. See
    /// [`hidden_control_page_round_trip_without_intermediate_render_snaps_same_view`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/preview.rs).
    pub(crate) const fn presentation_epoch(&self) -> Option<u64> { self.simulation.presentation_epoch }

    /// Dispatches `pressed` levels and `encoder` at the already-selected session time, using shared gestures/control
    /// logic. Inspection records blocked reset/ack intent only; accepted mode ticks warnings, retires startup
    /// inputs, correlates reset requests and prepares presentation. Caller performs time/source admission;
    /// summary-only completion never acknowledges warnings.
    ///
    /// Holding Y triggers recovery at the elapsed threshold. See
    /// [`physical_simultaneous_cancel_and_y_recovery_use_actual_elapsed_boundary`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/simulator.rs).
    fn sample(
        &mut self,
        pressed: [bool; 4],
        mut encoder: EncoderBatch,
    ) {
        if let Some(inspection) = self.inspection.as_mut() {
            inspection.session.expire_feedback(inspection.now_ms);
            let buttons =
                inspection
                    .gestures
                    .update(&inspection.map, inspection.session.page(), pressed, inspection.now_ms);
            let effects = inspection.session.apply(
                inspection
                    .candidate
                    .as_ref()
                    .map_or_else(|| self.simulation.configuration(), JsonPreviewProof::config),
                &inspection.map,
                buttons,
                encoder,
                &self.logs,
                inspection.now_ms,
            );
            inspection.ignored = inspection.ignored.saturating_add(effects.ignored);
            if effects.acknowledge_requested {
                inspection.outcome = Some("Inspection only; warning acknowledgment not dispatched");
            }
            if effects.reset_requested {
                inspection.outcome = Some("Inspection only; reset not dispatched");
            }
            inspection.session.backlight_mut().frame_unchanged(inspection.now_ms);
            return;
        }
        self.simulation.model.tick(self.simulation.now_ms);
        self.simulation.session.expire_feedback(self.simulation.now_ms);
        let was_startup = self.simulation.startup_active();
        let mut buttons = if was_startup {
            self.gestures.update_startup(
                &self.map,
                self.simulation.session.page(),
                pressed,
                self.simulation.now_ms,
            )
        } else {
            self.gestures.update(
                &self.map,
                self.simulation.session.page(),
                pressed,
                self.simulation.now_ms,
            )
        };

        if let Some(startup) = self.simulation.startup.as_mut() {
            startup
                .state
                .consume_inputs(&mut self.gestures, &mut buttons, &mut encoder, self.simulation.now_ms);
        }
        self.filter_exhausted_resets(&mut buttons, &mut encoder);
        let effects = self.simulation.session.apply(
            self.simulation.policy.as_ref(),
            &self.map,
            buttons,
            encoder,
            &self.logs,
            self.simulation.now_ms,
        );
        self.ignored = self.ignored.saturating_add(effects.ignored);
        if effects.reset_requested
            && let Some(next) = self.reset_requested.checked_add(1)
        {
            self.reset_requested = self.reset_requests.request();
            self.reset_token = Some(next);
            self.reset_pending = true;
        }
        if effects.acknowledge_requested {
            self.simulation.request_acknowledgment();
        }
        self.simulation.retry();
        // Summary feedback completes only its backlight model, never warning identity. Off feedback starts here;
        // a later expired popup still requires a separate clear presentation.
        if !self.simulation.render_transport {
            self.simulation
                .session
                .backlight_mut()
                .frame_unchanged(self.simulation.now_ms);
        }
        self.simulation.prepare(effects.navigation.view);
        if was_startup && !self.simulation.startup_active() {
            self.gestures.suppress_held();
        }
    }

    /// Removes only statistics reset actions from `buttons` and `encoder` when no
    /// further reset identity is available. Preserves unrelated controls and records losses.
    ///
    /// At exhaustion no phantom reset reaches the controls. See
    /// [`exhausted_reset_counter_cannot_publish_phantom_session_request`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/playback.rs).
    fn filter_exhausted_resets(
        &mut self,
        buttons: &mut ControlBatch,
        encoder: &mut EncoderBatch,
    ) {
        if self.reset_requested.checked_add(1).is_none() {
            let old = buttons.actions.len();
            buttons
                .actions
                .retain(|event| event.action != ControlAction::ResetStatistics);
            let discarded = old.strict_sub(buttons.actions.len());
            buttons.discarded = buttons
                .discarded
                .saturating_add(u32::try_from(discarded).unwrap_or(u32::MAX));
            let encoder_reset = self
                .map
                .screens
                .get(self.session().page().index())
                .is_some_and(|screen| screen.encoder_click == ControlAction::ResetStatistics)
                && encoder.presses != 0;
            if encoder_reset {
                buttons.discarded = buttons.discarded.saturating_add(u32::from(encoder.presses));
                encoder.presses = 0;
                encoder.button = None;
            }
            if discarded != 0 || encoder_reset {
                self.control_outcome = Some("Statistics reset identity exhausted; request rejected");
            }
        }
    }

    /// Advances accepted acquisition at `now_ms` with optional canonical `values`; None ticks time/results without
    /// readings. Suppresses held controls when startup exits so its gesture cannot leak into Dashboard.
    ///
    /// A held input spanning natural exit must not trigger on release. See
    /// [`naturally_finished_startup_suppresses_a_held_buttons_release`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/startup_replay.rs).
    fn advance_acquisition(
        &mut self,
        now_ms: u64,
        values: Option<[f32; 8]>,
    ) {
        self.advance_signals(now_ms, values, now_ms);
    }

    /// Apply optional scalar `values` and ignition phase `signal_ms` with common receipt `now_ms`.
    /// Suppress any held input if this sample retires the startup screen.
    fn advance_signals(
        &mut self,
        now_ms: u64,
        values: Option<[f32; 8]>,
        signal_ms: u64,
    ) {
        let was_startup = self.simulation.startup_active();
        self.simulation.advance_signals(now_ms, values, signal_ms);
        if was_startup && !self.simulation.startup_active() {
            self.gestures.suppress_held();
        }
    }

    /// Advances accepted acquisition to `now_ms` with optional canonical `Channel::ALL` `values` and the shared
    /// synthetic cylinder generator at that time, preserving actual
    /// warning dwell. None ticks time/results without samples; backdated admission follows shared gates. Updates
    /// feedback/LED and summary-only backlight completion when enabled; low-level caller must enforce
    /// inspection/source policy before using this route.
    #[cfg_attr(doc, doc = include_str!("playback/examples/producer.md"))]
    #[inline]
    pub fn advance_to(
        &mut self,
        now_ms: u64,
        values: Option<[f32; 8]>,
    ) {
        self.advance_acquisition(now_ms, values);
        self.finish_sample();
    }

    /// Expire feedback and publish output at the accepted clock without fabricating a frame receipt.
    fn finish_sample(&mut self) {
        self.simulation.session.expire_feedback(self.simulation.now_ms);
        // Same synthetic summary completion used by the existing controls UI.
        if !self.simulation.render_transport {
            self.simulation
                .session
                .backlight_mut()
                .frame_unchanged(self.simulation.now_ms);
        }
        self.simulation.update_led();
    }

    /// Returns currently prepared eligible warning page, or None while suppressed/not active; not completion evidence.
    ///
    /// Expired feedback can expose a warning immediately. See
    /// [`simulation_feedback_expiry_selects_warning_in_the_same_preparation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/preview.rs).
    pub(crate) const fn warning_page(&self) -> Option<WarningPage> { self.simulation.warning }

    /// Returns warning identity of the completed visible scene, including its empty-rule sentinel when no warning is
    /// visible.
    #[cfg_attr(doc, doc = include_str!("playback/examples/producer.md"))]
    #[inline]
    pub const fn completed_warning(&self) -> PresentedWarning { self.simulation.presented.warning() }

    /// Returns pending acknowledgement command until matching producer result, or None when no request remains.
    #[cfg_attr(doc, doc = include_str!("playback/examples/producer.md"))]
    #[inline]
    pub const fn pending_warning_command(&self) -> Option<WarningCommand> { self.simulation.requests.pending() }

    /// Returns immutable scene metadata to bind to a render; this does not itself claim completion.
    ///
    /// A discarded render cannot change the completed identity. See
    /// [`deadline_interruption_and_dropped_preparation_never_change_completed_identity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/simulator.rs).
    pub(crate) fn presented_scene(&self) -> PresentedScene { self.simulation.scene() }

    /// Returns shared accepted-session blink phase relative to its source origin.
    ///
    /// Simulated warning phase changes at the shared boundary. See
    /// [`shared_blink_boundaries_match_appearance_simulation_and_palette`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/preview.rs).
    pub(crate) const fn blink_on(&self) -> bool { self.simulation.blink_on() }

    /// Returns whether `token` can bind current immutable scene, enabling explicit transport and notifying
    /// startup/backlight submission. False leaves state unchanged; private preview caller first checks source
    /// identity and excludes inspection.
    ///
    /// A failed canvas operation retains the original frame. See
    /// [`canvas_failures_retry_exact_pending_bytes_and_never_complete_new_scratch`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/preview.rs).
    pub(crate) fn accept_rendered(
        &mut self,
        token: FrameToken,
    ) -> bool {
        if !self.simulation.presented.submit(token, self.simulation.scene()) {
            return false;
        }
        self.simulation.render_transport = true;
        if let Some(startup) = self.simulation.startup.as_mut() {
            startup.state.submitted(token);
        }
        self.simulation.session.backlight_mut().frame_submitted(token);
        true
    }

    /// Returns whether presented-scene ownership can accept `token`; caller separately checks source and inspection
    /// authority.
    ///
    /// A pending submission cannot be replaced by a retry. See
    /// [`canvas_failures_retry_exact_pending_bytes_and_never_complete_new_scratch`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/preview.rs).
    pub(crate) const fn can_accept_rendered(
        &self,
        token: FrameToken,
    ) -> bool {
        self.simulation.presented.can_submit(token)
    }

    /// Returns true only when accepted mode completes exact submitted `token`; updates startup/backlight/LED and
    /// completed identity. False leaves those states unchanged. Caller must first prove the consumer accepted the
    /// bound pixels; no physical scanout is implied.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-frame.md"))]
    #[inline]
    pub fn complete_frame(
        &mut self,
        token: FrameToken,
    ) -> bool {
        if self.invalid || !self.simulation.presented.complete(token) {
            return false;
        }
        self.simulation
            .session
            .backlight_mut()
            .frame_completed(token, self.simulation.now_ms);
        if let Some(startup) = self.simulation.startup.as_mut() {
            startup.state.completed(token, self.simulation.now_ms);
        }
        self.simulation.update_led();
        self.completed_frame = Some(token);
        true
    }

    /// Processes optional canonical `values` and queued warning command at current accepted time; None permits
    /// result-only publication. Low-level deterministic producer hook does not perform browser inspection
    /// admission.
    #[cfg_attr(doc, doc = include_str!("playback/examples/producer.md"))]
    #[inline]
    pub fn producer_step(
        &mut self,
        values: Option<[f32; 8]>,
    ) {
        self.advance_acquisition(self.simulation.now_ms, values);
    }

    /// Offers `quality` fault for `sensor` at `now_ms` through the shared owner, then advances timers without readings.
    /// Shared owner may reject stale faults; this low-level hook does not return admission or apply browser inspection
    /// policy.
    #[cfg_attr(doc, doc = include_str!("playback/examples/inject.md"))]
    #[inline]
    pub fn inject_fault(
        &mut self,
        sensor: SensorId,
        quality: Quality,
        now_ms: u64,
    ) {
        let accepted = self.simulation.model.mark_fault(sensor, quality, now_ms);
        self.simulation.record_submission(accepted);
        self.advance_acquisition(now_ms, None);
    }

    /// Returns a coherent accepted acquisition publication, never candidate-generated samples.
    #[cfg_attr(doc, doc = include_str!("playback/examples/inject.md"))]
    #[inline]
    pub fn snapshot(&self) -> DashboardSnapshot { self.simulation.snapshot() }

    /// Advances displayed physical-control time by `milliseconds` with held buttons and no encoder input; overflow is a
    /// no-op.
    #[cfg_attr(doc, doc = include_str!("playback/examples/input.md"))]
    #[inline]
    pub fn advance(
        &mut self,
        milliseconds: u64,
    ) {
        if let Some(at) = self.display_now_ms().checked_add(milliseconds) {
            self.physical_at(self.held, EncoderBatch::default(), at);
        }
    }

    /// Simulates debounced `button` press for `duration_ms` plus release/baseline samples, with 50-ms settling margins.
    /// Saturating timestamp additions cannot wrap; source/inspection policy follows `physical_at`.
    ///
    /// Button gestures can navigate without losing the previous choices. See
    /// [`gestures_navigate_preserve_choices_and_recover_from_off`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/simulator.rs).
    fn press(
        &mut self,
        button: ButtonId,
        duration_ms: u64,
    ) {
        self.advance(50);
        let pressed = ButtonId::ALL.map(|candidate| candidate == button);
        self.physical_at(
            pressed,
            EncoderBatch::default(),
            self.display_now_ms().saturating_add(1),
        );
        self.physical_at(
            pressed,
            EncoderBatch::default(),
            self.display_now_ms().saturating_add(50),
        );
        self.physical_at(
            pressed,
            EncoderBatch::default(),
            self.display_now_ms().saturating_add(duration_ms.saturating_sub(50)),
        );
        self.physical_at(
            [false; 4],
            EncoderBatch::default(),
            self.display_now_ms().saturating_add(1),
        );
        self.advance(50);
        // Let a newly selected page capture a stable released baseline.
        self.advance(50);
    }

    /// Simulates a 100-ms debounced tap of `button` followed by stable release; uses displayed-session bindings.
    #[cfg_attr(doc, doc = include_str!("playback/examples/reset.md"))]
    #[inline]
    pub fn tap(
        &mut self,
        button: ButtonId,
    ) {
        self.press(button, 100);
    }

    /// Simulates `button` hold at configured 400..1500-ms threshold, except reserved Y always lasts two seconds.
    #[cfg_attr(doc, doc = include_str!("playback/examples/input.md"))]
    #[inline]
    pub fn hold(
        &mut self,
        button: ButtonId,
    ) {
        self.press(
            button,
            if button == ButtonId::YGp15 {
                2000
            } else {
                u64::from(self.display_map().hold_ms.clamp(400, 1500))
            },
        );
    }

    /// Simulates reserved two-second Y recovery to Dashboard/Full, including debounced press/release margins.
    #[cfg_attr(doc, doc = include_str!("playback/examples/input.md"))]
    #[inline]
    pub fn recover(&mut self) { self.hold(ButtonId::YGp15); }

    /// Dispatches one bounded encoder batch of signed `delta` detents and `presses` clicks after one simulated
    /// millisecond. Converts observation time to microseconds with checked arithmetic; missing representable timing
    /// remains unavailable.
    #[cfg_attr(doc, doc = include_str!("playback/examples/encoder.md"))]
    #[inline]
    pub fn encoder(
        &mut self,
        delta: i32,
        presses: u8,
    ) {
        self.advance(1);
        let observation = self
            .display_now_ms()
            .checked_mul(1000)
            .and_then(|now| Observation::new(now, now));
        self.sample(
            self.held,
            EncoderBatch {
                delta,
                presses,
                motion: (delta != 0_i32).then_some(observation).flatten(),
                button: (presses != 0).then_some(observation).flatten().map(|mut event| {
                    event.events = u32::from(presses);
                    event
                }),
            },
        );
    }

    /// Dispatches signed `delta` encoder detents through the displayed session without click events.
    #[cfg_attr(doc, doc = include_str!("playback/examples/encoder.md"))]
    #[inline]
    pub fn rotate(
        &mut self,
        delta: i32,
    ) {
        self.encoder(delta, 0);
    }

    /// Dispatches one encoder click through the displayed session without rotation.
    #[cfg_attr(doc, doc = include_str!("playback/examples/encoder.md"))]
    #[inline]
    pub fn click(&mut self) { self.encoder(0, 1); }

    /// Attempts acknowledgement of the current reset token when present; no pending request is a no-op.
    #[cfg_attr(doc, doc = include_str!("playback/examples/reset.md"))]
    #[inline]
    pub fn acknowledge_reset(&mut self) {
        if let Some(token) = self.reset_token {
            let applied = self.acknowledge_reset_token(token);
            debug_assert_eq!(
                applied,
                self.reset_token.is_none(),
                "successful acknowledgment retires the reset"
            );
        }
    }

    /// Returns true after accepted-mode exact pending `token` acknowledgement resets shared statistics and publishes
    /// feedback. False rejects inspection/stale/duplicate tokens or model refusal; issuer acknowledgement precedes
    /// the model call.
    #[cfg_attr(doc, doc = include_str!("playback/examples/reset.md"))]
    #[inline]
    pub fn acknowledge_reset_token(
        &mut self,
        token: u64,
    ) -> bool {
        if self.invalid || self.reset_token != Some(token) || !self.reset_requests.acknowledge(token) {
            return false;
        }
        if !self.simulation.model.reset_statistics(token) {
            return false;
        }
        self.simulation.session.statistics_acknowledged(self.simulation.now_ms);
        self.reset_pending = false;
        self.reset_token = None;
        self.simulation.prepare(false);
        true
    }

    /// Returns displayed synthetic screen/view/brightness/control/time status plus pending reset note; no physical
    /// measurements.
    #[cfg_attr(doc, doc = include_str!("playback/examples/encoder.md"))]
    #[inline]
    pub fn summary(&self) -> String {
        let session = self.display_session();
        let screen = match self.startup_phase() {
            Phase::Status => "Startup status",
            Phase::Splash => "Startup splash",
            Phase::Dashboard => session.page().label(),
        };
        format!(
            "{} \u{b7} view {} \u{b7} {} \u{b7} PWM {} \u{b7} {} \u{b7} {} \u{b7} popup {:?} \u{b7} logs {:?} \u{b7} \
             ignored {} \u{b7} {} ms{}",
            screen,
            session.view_id(),
            session.backlight().brightness().label(),
            session.backlight().compare(),
            session.fps().label(),
            if session.boost_psi() { "PSI" } else { "bar" },
            session.popup(),
            session.log_anchor(),
            self.ignored,
            self.display_now_ms(),
            if self.reset_pending {
                " \u{b7} statistics reset awaiting acknowledgment"
            } else {
                ""
            }
        )
    }

    /// Returns accepted acquisition/LED/reset evidence plus displayed page/view/inspection state without advancing
    /// time.
    #[cfg_attr(doc, doc = include_str!("playback/examples/scenarios.md"))]
    #[inline]
    pub fn projection(&self) -> SimulatorProjection {
        SimulatorProjection {
            scenario: self.scenario,
            source_epoch: self.source_epoch,
            now_ms: self.now_ms(),
            snapshot: self.snapshot(),
            page: self.display_session().page(),
            view: self.display_session().view_id(),
            invalid: self.invalid(),
            reset_token: self.reset_token,
            completed_warning: self.completed_warning(),
            led: self.led_duty(),
            outcomes: self.outcomes,
        }
    }

    /// Restarts the accepted owner under fresh identity for `scenario`; returns `InspectionOnly` or Exhausted if not
    /// admissible. Resets samples/control history even for the same scenario, retaining reset issuer and
    /// explicit-render mode. Generation exhaustion refuses before replacement; owner exhaustion retires source
    /// authority while retaining old data.
    ///
    /// # Errors
    /// Rejects inspection and exhausted source lifetimes before switching scenarios.
    #[cfg_attr(doc, doc = include_str!("playback/examples/scenarios.md"))]
    #[inline]
    pub fn set_scenario(
        &mut self,
        scenario: Scenario,
    ) -> Result<(), SimulationError> {
        if self.invalid {
            return Err(SimulationError::InspectionOnly);
        }
        if self
            .source_epoch
            .and_then(|generation| generation.checked_add(1))
            .is_none()
        {
            return Err(SimulationError::Exhausted);
        }
        self.restart(self.config().clone());
        if self.source_key().is_none() {
            return Err(SimulationError::Exhausted);
        }
        self.scenario = scenario;
        Ok(())
    }

    /// Parses at-most-64-byte `text` for `channel`, requiring finite value inside its test domain, and injects at next
    /// millisecond. Returns parse/policy/shared-gate result; parse/policy failures are recorded per channel, while
    /// early time/identity/inspection refusal can return without replacing its prior outcome. No real vehicle
    /// measurement is created.
    #[cfg_attr(doc, doc = include_str!("playback/examples/custom.md"))]
    #[inline]
    pub fn custom_input(
        &mut self,
        channel: Channel,
        text: &str,
    ) -> InputOutcome {
        let result = if text.len() > 64 {
            InputOutcome::TooLong
        } else {
            match text.trim().parse::<f32>() {
                Err(_) => InputOutcome::Parse,
                Ok(value) if !value.is_finite() => InputOutcome::NotFinite,
                Ok(value) if !(channel.domain().0..=channel.domain().1).contains(&value) => InputOutcome::TestingRange,
                Ok(value) => {
                    let Some(at_ms) = self.now_ms().checked_add(1) else {
                        return InputOutcome::Exhausted;
                    };
                    return self.inject(SimulationInput::Channel { channel, value, at_ms });
                }
            }
        };
        if let Some(slot) = self.outcomes.get_mut(channel.index()) {
            *slot = Some(result);
        } else {
            return InputOutcome::Exhausted;
        }
        result
    }

    /// Parses at-most-64-byte `text` for `channel` and injects at next millisecond, intentionally retaining
    /// nonfinite/out-of-domain values for shared-gate rejection tests. Returns
    /// parse/length/exhaustion/inspection/shared admission outcome. Early time/identity/inspection refusal may
    /// leave the previous per-channel outcome unchanged.
    #[cfg_attr(doc, doc = include_str!("playback/examples/custom.md"))]
    #[inline]
    pub fn diagnostic_input(
        &mut self,
        channel: Channel,
        text: &str,
    ) -> InputOutcome {
        let result = if text.len() > 64 {
            InputOutcome::TooLong
        } else {
            match text.trim().parse::<f32>() {
                Err(_) => InputOutcome::Parse,
                Ok(value) => {
                    let Some(at_ms) = self.now_ms().checked_add(1) else {
                        return InputOutcome::Exhausted;
                    };
                    return self.inject(SimulationInput::Channel { channel, value, at_ms });
                }
            }
        };
        if let Some(slot) = self.outcomes.get_mut(channel.index()) {
            *slot = Some(result);
        } else {
            return InputOutcome::Exhausted;
        }
        result
    }

    /// Injects typed `input` through accepted acquisition and returns the shared admission outcome, without UI
    /// test-domain filtering. Inspection/exhausted source returns before dispatch. Channel input creates checked
    /// Demo sequence and advances time to at least its receipt; exact Sample uses current time. Fault/sample
    /// rejection still ticks nondecreasing acquisition time and records outcome.
    #[cfg_attr(doc, doc = include_str!("playback/examples/inject.md"))]
    #[inline]
    pub fn inject(
        &mut self,
        input: SimulationInput,
    ) -> InputOutcome {
        if self.invalid {
            return InputOutcome::InspectionOnly;
        }
        if self.source_epoch.is_none() {
            return InputOutcome::Exhausted;
        }
        let (sample, now) = match input {
            SimulationInput::Channel { channel, value, at_ms } => {
                let Some(sequence) = self
                    .snapshot()
                    .metadata()
                    .get(channel.index())
                    .and_then(|meta| meta.sequence.checked_add(1))
                else {
                    return InputOutcome::Exhausted;
                };
                (
                    Sample {
                        value: quantity(channel, value),
                        received_at_ms: at_ms,
                        sequence,
                        source: Source::Demo,
                    },
                    self.now_ms().max(at_ms),
                )
            }
            SimulationInput::Sample(sample) => (sample, self.now_ms()),
            SimulationInput::Fault { sensor, quality, at_ms } => {
                let accepted = self.simulation.model.mark_fault(sensor, quality, at_ms);
                self.advance_acquisition(self.now_ms().max(at_ms), None);
                let outcome = if accepted {
                    InputOutcome::Accepted
                } else {
                    InputOutcome::Rejected(SampleError::OutOfOrder)
                };
                if let Some(slot) = self.outcomes.get_mut(sensor.channel().index()) {
                    *slot = Some(outcome);
                } else {
                    return InputOutcome::Exhausted;
                }
                return outcome;
            }
        };
        let channel = sample.value.sensor().channel().index();
        let outcome = match self.simulation.model.ingest_sample(sample, now) {
            Ok(()) => InputOutcome::Accepted,
            Err(error) => InputOutcome::Rejected(error),
        };
        // A rejected sample cannot roll back the simulation clock or evaluate old dwell.
        self.advance_acquisition(now, None);
        if let Some(slot) = self.outcomes.get_mut(channel) {
            *slot = Some(outcome);
        } else {
            return InputOutcome::Exhausted;
        }
        outcome
    }

    /// Returns a canonical warning witness for widget `index`, Disabled for missing/disabled rules, or Unavailable for
    /// unsupported context/nonfinite/out-of-domain witness. This suggests test input only; it does not bypass
    /// source/context/dwell guards.
    #[cfg_attr(doc, doc = include_str!("playback/examples/warning-fixture.md"))]
    #[inline]
    pub fn warning_fixture(
        &self,
        index: usize,
    ) -> WarningFixture {
        let Some(widget) = self.config().config().widgets.get(index) else {
            return WarningFixture::Disabled;
        };
        let w = &widget.warning;
        if !w.enabled {
            return WarningFixture::Disabled;
        }
        if matches!(
            widget.channel,
            WidgetChannel::Battery | WidgetChannel::Lambda | WidgetChannel::Egt
        ) {
            return WarningFixture::Unavailable("Required operating context is not supplied by this typed scenario");
        }
        let (low, high) = widget.channel.domain();
        if widget.channel == WidgetChannel::IgnitionRetard && low >= w.trigger {
            return WarningFixture::Unavailable("No representable cylinder value is strictly below this threshold");
        }
        let witness = match w.mode {
            LimitMode::High => high,
            LimitMode::Low => low,
            LimitMode::OutsideWindow => {
                if low <= w.trigger {
                    low
                } else {
                    high
                }
            }
            LimitMode::InsideWindow => w.trigger.midpoint(w.advanced.trigger_high),
            LimitMode::LambdaDeviation => {
                return WarningFixture::Unavailable("Required lambda target/load context unavailable");
            }
        };
        if witness.is_finite() && (low..=high).contains(&witness) {
            WarningFixture::Available(WarningWitness {
                channel: widget.channel,
                value: witness,
            })
        } else {
            WarningFixture::Unavailable("No finite witness in the synthetic testing range")
        }
    }

    /// Advances selected fixture to `at_ms` milliseconds with at most eight scalar and four cylinder ingests and one
    /// control sample, independent of skips. Returns InspectionOnly/Exhausted/Backdated before effects. Normal uses
    /// shared demo batch context; others use typed fixtures, with missing/stale/fault behavior and a deterministic
    /// warning-witness schedule. Success does not imply every ingest was admitted.
    ///
    /// # Errors
    /// Rejects inspection, unavailable identities and timestamps earlier than accepted time.
    #[cfg_attr(doc, doc = include_str!("playback/examples/scenarios.md"))]
    #[inline]
    pub fn scenario_step(
        &mut self,
        at_ms: u64,
    ) -> Result<(), SimulationError> {
        if self.invalid {
            return Err(SimulationError::InspectionOnly);
        }
        if self.source_epoch.is_none() {
            return Err(SimulationError::Exhausted);
        }
        if at_ms < self.now_ms() {
            return Err(SimulationError::Backdated);
        }
        let elapsed = at_ms.saturating_sub(SAMPLE_START_MS);
        let mut values = demo::values(elapsed);
        if self.scenario == Scenario::Normal {
            // Waveform phase is boot-relative. Timestamps, dwell and logs use the simulator clock.
            self.advance_signals(at_ms, Some(values), elapsed);
            self.finish_sample();
            self.scenario_seeded = true;
            self.physical_at(self.held, EncoderBatch::default(), at_ms);
            return Ok(());
        }
        let mut ignition = demo::ignition_values(at_ms);
        let ingest = match self.scenario {
            Scenario::Missing => false,
            Scenario::Stale => !self.scenario_seeded,
            Scenario::SourceFault if self.scenario_seeded => {
                let outcome = self.inject(SimulationInput::Fault {
                    sensor: SensorId::Water,
                    quality: Quality::TransportError,
                    at_ms,
                });
                self.simulation.record_submission(outcome == InputOutcome::Accepted);
                let fault = self
                    .simulation
                    .model
                    .mark_ignition_fault(Cylinder::Two, Quality::TransportError, at_ms);
                self.simulation.record_submission(fault);
                false
            }
            Scenario::MinMax | Scenario::WidthStress => {
                values = Channel::ALL.map(|channel| {
                    let (lo, hi) = channel.domain();
                    if elapsed.strict_div(2000).is_multiple_of(2) {
                        lo
                    } else {
                        hi
                    }
                });
                let (min, max) = WidgetChannel::IgnitionRetard.domain();
                ignition = if elapsed.strict_div(2000).is_multiple_of(2) {
                    [min; 4]
                } else {
                    [max; 4]
                };
                true
            }
            Scenario::Warnings => {
                // Select one rule in a bounded deterministic elapsed schedule. Conflicting
                // rules on one channel are never promised to activate simultaneously.
                let widgets = &self.config().config().widgets;
                let cycle: u64 = widgets
                    .iter()
                    .map(|w| {
                        u64::from(w.warning.on_ms)
                            .strict_add(u64::from(w.warning.off_ms))
                            .strict_add(4000)
                    })
                    .sum();
                let mut phase = elapsed.checked_rem(cycle).unwrap_or(0);
                for (i, w) in widgets.iter().enumerate() {
                    let span = u64::from(w.warning.on_ms)
                        .strict_add(u64::from(w.warning.off_ms))
                        .strict_add(4000);
                    if phase < span {
                        if let WarningFixture::Available(WarningWitness { channel, value }) = self.warning_fixture(i) {
                            if let Some(scalar) = channel.scalar() {
                                let Some(slot) = values.get_mut(scalar.index()) else {
                                    return Err(SimulationError::Exhausted);
                                };
                                *slot = value;
                            } else {
                                ignition = [value; 4];
                            }
                        }
                        break;
                    }
                    phase = phase.strict_sub(span);
                }
                true
            }
            Scenario::Normal | Scenario::SourceFault | Scenario::DelayedResetAck | Scenario::DroppedCompletion => true,
        };
        if ingest {
            let accepted = self.simulation.model.ingest_ignition_demo(ignition, at_ms);
            self.simulation.record_submission(accepted);
            for (channel, value) in Channel::ALL.into_iter().zip(values) {
                let outcome = self.inject(SimulationInput::Channel { channel, value, at_ms });
                self.simulation.record_submission(outcome == InputOutcome::Accepted);
            }
        }
        self.scenario_seeded = true;
        self.physical_at(self.held, EncoderBatch::default(), at_ms);
        Ok(())
    }
}

#[cfg(test)]
/// Source/reset exhaustion refuses aliasing or phantom requests while preserving recovery/control observability.
mod lifecycle_limits {
    use alloc::format;

    use dashboard_config::{ControlPage, default_config, validate};
    use dashboard_core::display::pipeline::BufferId;

    use super::*;
    use crate::event_adapters::consume_simulation_pixels;
    use crate::fixture_checks::{Checked as _, check, check_eq};
    use crate::rendering::{Preview, PreviewError};
    /// Exhausted source identity cannot authorize unsubmitted scratch bytes or invoke a pixel consumer.
    /// An owner without an identity cannot supply pixels to the callback.
    ///
    /// # Errors
    /// Returns an error if an obsolete callback receives pixels.
    #[test]
    fn exhausted_source_cannot_consume_unsubmitted_pixels() -> Result<(), String> {
        let config = validate(default_config()).checked()?;
        let sim = ControlSimulator::with_source(config, None);
        let preview = Preview::new();
        let token = FrameToken {
            buffer: BufferId::First,
            sequence: 1,
        };
        check!(preview.pending_pixels(&sim, token).is_none());
        let mut consumed = false;
        check!(
            consume_simulation_pixels(&sim, &preview, token, |_| {
                consumed = true;
                Ok(())
            })
            .is_err()
        );
        check!(!consumed);

        Ok(())
    }
    /// Exhausted replacement cannot publish new config, source authority or frame completion.
    ///
    /// # Errors
    /// Returns an error if exhausted generations can replace policy or publish a frame.
    #[test]
    fn exhausted_source_rejects_replacement_before_publishing_config_or_frame() -> Result<(), String> {
        let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
        let before = sim.snapshot().warning_run_id();
        sim.source_epoch = Some(u64::MAX);
        check_eq!(sim.set_scenario(Scenario::Missing), Err(SimulationError::Exhausted));
        check_eq!(sim.snapshot().warning_run_id(), before);
        sim.restart(sim.config().clone());
        check_eq!(sim.source_key(), None);
        let mut preview = Preview::new();
        let token = FrameToken {
            buffer: BufferId::First,
            sequence: 1,
        };
        check_eq!(
            preview.render_simulation_submitted(&mut sim, token),
            Err(PreviewError::TimeOverflow)
        );
        check!(!sim.complete_frame(token));

        Ok(())
    }
    /// Reset counter exhaustion cannot create phantom feedback/request and still permits reserved recovery.
    ///
    /// # Errors
    /// Returns an error if a rejected reset issues feedback or leaves an active request.
    #[test]
    fn exhausted_reset_counter_cannot_publish_phantom_session_request() -> Result<(), String> {
        let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
        sim.reset_requested = u64::MAX;
        sim.tap(ButtonId::BGp13);
        sim.simulation.session.statistics_acknowledged(sim.now_ms());
        check!(sim.session().popup().is_none());
        check!(!sim.reset_pending());
        sim.tap(ButtonId::YGp15);
        sim.recover();
        check_eq!(sim.session().page(), ControlPage::Dashboard);

        Ok(())
    }

    /// The simulator and acquisition owner retain the same immutable policy through restart.
    ///
    /// # Errors
    /// Returns an error on a detached, copied or absent acquisition policy.
    #[test]
    fn restart_keeps_acquisition_and_control_policy_identical() -> Result<(), String> {
        use core::ptr;
        let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
        let old = Arc::clone(&sim.simulation.policy);
        check!(ptr::eq(sim.config(), sim.simulation.model.configuration().checked()?));
        sim.restart(sim.config().clone());
        check!(ptr::eq(sim.config(), sim.simulation.model.configuration().checked()?));
        check!(!Arc::ptr_eq(&old, &sim.simulation.policy));
        Ok(())
    }
}
