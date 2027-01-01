//! Single-owner acquisition, startup, warning handoff and LED updates for Studio.
use alloc::sync::Arc;

use dashboard_config::ValidatedConfig;
use dashboard_config_tools::project::Project;
use dashboard_core::acquisition::{AcquisitionOwner, DashboardSnapshot};
use dashboard_core::control_session::ControlSession;
use dashboard_core::dashboard::Overlay;
use dashboard_core::pages::Page;
use dashboard_core::render::FpsMode;
use dashboard_core::startup::Startup;
use dashboard_core::status_led::{LedController, PresentedLed, PresentedScene};
use dashboard_core::view_state::WarningPager;
use dashboard_core::warning_state::{WarningFeedback, WarningRequests};
use dashboard_core::{animations, demo};
use embassy_sync::channel::{Channel, TrySendError};

use super::{Simulation, StartupReplay};
impl Simulation {
    /// Returns a new shared synthetic owner for `config` at `now_ms` milliseconds, without startup replay or initial
    /// samples. Starts Dashboard controls, empty warning handoff and epoch zero; actual canvas completion remains
    /// caller-managed.
    ///
    /// On restart both consumers share the replacement policy. See
    /// [`restart_keeps_acquisition_and_control_policy_identical`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/playback.rs).
    pub(super) fn new(
        config: ValidatedConfig,
        now_ms: u64,
    ) -> Self {
        let policy = Arc::new(config);
        let session = ControlSession::new(&policy, FpsMode::Off, false);
        let visible = (session.page(), session.view_id());
        Self {
            startup: None,
            visible,
            presentation_epoch: Some(0),
            model: AcquisitionOwner::demo_configured(Arc::clone(&policy)),
            policy,
            session,
            now_ms,
            pager: WarningPager::new(),
            led: LedController::new(),
            presented: PresentedLed::new(),
            rejected_submissions: 0,
            requests: WarningRequests::new(),
            queue: Channel::new(),
            start_ms: now_ms,
            render_transport: false,
            warning: None,
        }
    }

    /// Returns the immutable policy shared with acquisition.
    ///
    /// Control and acquisition still return the same reference after a restart. See
    /// [`restart_keeps_acquisition_and_control_policy_identical`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/playback.rs).
    pub(super) fn configuration(&self) -> &ValidatedConfig { &self.policy }

    /// Preserve rejected simulation work in diagnostics without changing the
    /// producer clock. `accepted` indicates at least one admitted entry.
    ///
    /// Rejected samples cannot fill gaps in the history. See
    /// [`missing_stale_fault_and_rejected_samples_keep_factual_gaps_and_raw_extrema`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/simulator.rs).
    pub(super) const fn record_submission(
        &mut self,
        accepted: bool,
    ) {
        if !accepted {
            self.rejected_submissions = self.rejected_submissions.saturating_add(1);
        }
    }

    /// Processes at most one canonical `Channel::ALL` `values` batch, one shared synthetic cylinder batch and one
    /// queued warning command at `now_ms` milliseconds, then ticks state and prepares presentation. None advances
    /// timers/results without inventing samples. Backdated sample admission follows the shared gate; retained time
    /// never decreases and no elapsed-proportional replay runs.
    ///
    /// Advancing time without samples can still deliver a command result. See
    /// [`capacity_one_queue_keeps_identity_and_publishes_result_without_samples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/simulation.rs).
    #[cfg(test)]
    pub(super) fn advance_to(
        &mut self,
        now_ms: u64,
        values: Option<[f32; 8]>,
    ) {
        self.advance_signals(now_ms, values, now_ms);
    }

    /// Admit optional scalar `values` and cylinders generated at `signal_ms` together.
    /// Use `now_ms` for both receipt times, command results, freshness and expiry.
    /// The normal scenario starts its waveform at zero despite the synthetic log offset.
    pub(super) fn advance_signals(
        &mut self,
        now_ms: u64,
        values: Option<[f32; 8]>,
        signal_ms: u64,
    ) {
        // At most one real sample per call. No replay proportional to elapsed time.
        // Preserve the shared model's rejection semantics for backdated readings.
        if let Some(batch) = values {
            let scalar = self.model.ingest_batch(batch, now_ms);
            self.record_submission(scalar);
            let ignition = self
                .model
                .ingest_ignition_demo(demo::ignition_values(signal_ms), now_ms);
            self.record_submission(ignition);
        }
        if let Ok(command) = self.queue.try_receive() {
            let result = self.model.apply_warning_command(command, now_ms);
            debug_assert_eq!(result.request_id, command.request_id, "warning request identity");
            debug_assert_eq!(
                result.accepted | result.rejected,
                command.rules,
                "complete warning mask"
            );
            debug_assert_eq!(result.accepted & result.rejected, 0, "disjoint warning outcomes");
        }
        self.model.tick(now_ms);
        self.advance_startup(now_ms);
        self.now_ms = self.now_ms.max(now_ms);
        self.observe_result();
        self.session.expire_feedback(self.now_ms);
        self.prepare(false);
    }

    /// Captures `project` startup/profile and converted artwork, resets controls/paging and retires pending
    /// presentation. Caller must ensure the project's dashboard matches this owner. Acquisition/history/warning
    /// episodes remain intact; checked continuity exhaustion becomes None rather than recycling identity.
    ///
    /// A fresh replay resets the relative startup clock. See
    /// [`replay_uses_a_fresh_relative_clock_and_reports_visible_startup_phase`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/startup_replay.rs).
    pub(super) fn replay_startup(
        &mut self,
        project: &Project,
    ) {
        self.session = ControlSession::new(self.configuration(), FpsMode::Off, false);
        self.pager = WarningPager::new();
        self.warning = None;
        self.visible = (self.session.page(), self.session.view_id());
        self.presentation_epoch = self.presentation_epoch.and_then(|epoch| epoch.checked_add(1));
        self.presented.retire_pending();
        self.startup = Some(StartupReplay {
            profile: project.profile(),
            state: Startup::new(project.profile(), self.now_ms),
            artwork: project.artwork().map(|artwork| artwork.owned_asset()),
        });
        self.prepare(false);
    }

    /// Returns whether a captured replay remains in an active startup phase.
    ///
    /// Startup ends even if a pending frame stalls. See
    /// [`stalled_startup_frames_expire_without_forging_completion_and_old_replay_is_retired`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/startup_replay.rs).
    pub(super) fn startup_active(&self) -> bool { self.startup.as_ref().is_some_and(|replay| replay.state.active()) }

    /// Advances captured startup at `now` milliseconds using current qualified attention and no injected global fault.
    /// Phase changes retire continuity; this does not acknowledge a pending frame or advance acquisition.
    ///
    /// A stalled frame cannot manufacture a completion. See
    /// [`stalled_startup_frames_expire_without_forging_completion_and_old_replay_is_retired`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/startup_replay.rs).
    fn advance_startup(
        &mut self,
        now: u64,
    ) {
        if !self.startup_active() {
            return;
        }
        let attention = PresentedScene::capture(
            self.configuration(),
            &self.snapshot(),
            self.session.page(),
            self.session.view_id(),
            None,
            now,
        )
        .attention;
        if let Some(startup) = self.startup.as_mut() {
            let phase = startup.state.phase();
            startup.state.advance(startup.profile, now, false, attention);
            if phase != startup.state.phase() {
                self.presentation_epoch = self.presentation_epoch.and_then(|epoch| epoch.checked_add(1));
            }
        }
    }

    /// Prepares warning paging and LED state at retained time; sticky `view_changed` also retires same-batch round-trip
    /// continuity. Startup, button feedback and non-Dashboard pages pause warning paging. Epoch overflow
    /// permanently disables continuity.
    ///
    /// Visibility exhaustion prevents reusing an old page trajectory. See
    /// [`exhausted_visibility_epoch_never_recycles_old_continuity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/simulation.rs).
    pub(super) fn prepare(
        &mut self,
        view_changed: bool,
    ) {
        // Accepted view actions can return to the starting view in one batch.
        // Preserve their sticky effect as well as transitions between calls.
        // Exhaustion permanently disables continuity.
        let visible = (self.session.page(), self.session.view_id());
        if view_changed || self.visible != visible {
            self.presentation_epoch = self.presentation_epoch.and_then(|epoch| epoch.checked_add(1));
            self.visible = visible;
        }
        self.advance_startup(self.now_ms);
        let snapshot = self.model.snapshot();
        self.warning =
            if !self.startup_active() && self.session.page() == Page::Dashboard && self.session.popup().is_none() {
                self.pager.select(
                    self.policy.as_ref(),
                    &snapshot,
                    self.session.view_id(),
                    self.now_ms,
                    self.blink_on(),
                )
            } else {
                self.pager.pause(self.now_ms);
                None
            };
        self.update_led();
    }

    /// Updates logical RGB duty from last completed scene, backlight, reduced-motion policy and retained time; no
    /// hardware I/O.
    ///
    /// A completed warning changes LED duty before shutdown. See
    /// [`led_follows_completed_warning_and_actual_backlight_shutdown`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/simulator.rs).
    pub(super) fn update_led(&mut self) {
        let config = self.policy.as_ref().config();
        let duty = self.led.update(
            &config.led,
            self.presented.visible(),
            self.session.backlight().compare() != 0,
            self.now_ms,
            config.reduced_motion,
        );
        debug_assert!(
            duty.red <= 10_000 && duty.green <= 10_000 && duty.blue <= 10_000,
            "bounded LED duty"
        );
    }

    /// Returns the shared blink phase at saturating elapsed milliseconds since this owner's origin.
    ///
    /// An elapsed boundary flips phase in sync with the preview. See
    /// [`shared_blink_boundaries_match_appearance_simulation_and_palette`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/preview.rs).
    pub(super) const fn blink_on(&self) -> bool { animations::blink_on(self.now_ms.saturating_sub(self.start_ms)) }

    /// Requests acknowledgement only for the completed visible warning identity, publishes immediate request feedback
    /// and retries handoff. A full queue retains the pending request for retry; this does not directly mutate
    /// acquisition warning state.
    ///
    /// An unseen warning cannot be acknowledged. See
    /// [`warnings_require_render_acceptance_and_matching_completion_before_ack`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/simulator.rs).
    pub(super) fn request_acknowledgment(&mut self) {
        let result = self.requests.request_presented(self.presented.warning());
        self.session
            .warning_feedback(WarningFeedback::requested(result), self.now_ms);
        self.retry();
    }

    /// Tries to enqueue the same pending warning command without blocking; a full queue leaves ownership pending for
    /// later retry.
    ///
    /// A full slot does not replace the first command. See
    /// [`capacity_one_queue_keeps_identity_and_publishes_result_without_samples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/simulation.rs).
    pub(super) fn retry(&self) {
        if let Some(command) = self.requests.pending()
            && let Err(TrySendError::Full(deferred)) = self.queue.try_send(command)
        {
            debug_assert_eq!(
                self.requests.pending(),
                Some(deferred),
                "a full queue retains the same request for retry"
            );
        }
    }

    /// Consumes a matching published warning-command result and updates control feedback at retained time; unrelated
    /// results do nothing.
    ///
    /// Command completion is visible even on an empty sample tick. See
    /// [`capacity_one_queue_keeps_identity_and_publishes_result_without_samples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/simulation.rs).
    pub(super) fn observe_result(&mut self) {
        if let Some(feedback) = self.requests.observe(&self.model.snapshot()) {
            self.session.warning_feedback(feedback, self.now_ms);
        }
    }

    /// Returns immutable current scene metadata, with startup warning-LED policy while replay is active; does not mark
    /// it completed.
    ///
    /// Only the matching completion can authorize an acknowledgment. See
    /// [`warnings_require_render_acceptance_and_matching_completion_before_ack`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/simulator.rs).
    pub(super) fn scene(&self) -> PresentedScene {
        let overlay = Overlay::configured_for_page(
            self.session.page(),
            self.session.overlay(self.configuration()),
            self.warning,
        );
        let scene = PresentedScene::capture(
            self.configuration(),
            &self.snapshot(),
            self.session.page(),
            self.session.view_id(),
            overlay,
            self.now_ms,
        );
        self.startup
            .as_ref()
            .filter(|replay| replay.state.active())
            .map_or(scene, |replay| scene.startup(replay.profile.warning_led))
    }

    /// Returns one coherent acquisition publication, including sample quality, statistics and warning command result.
    ///
    /// A restart begins a new sample history. See
    /// [`persistent_samples_keep_history_and_restart_resets_origin`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/simulator.rs).
    pub(super) fn snapshot(&self) -> DashboardSnapshot { self.model.snapshot() }
}

#[cfg(test)]
/// Presentation continuity remains permanently unavailable after identity exhaustion.
mod tests {

    use alloc::format;

    use dashboard_config::{default_config, validate};

    use super::*;
    use crate::fixture_checks::{Checked as _, check_eq};
    /// Visibility changes at MAX retire continuity to None and subsequent changes never recycle an old epoch.
    ///
    /// # Errors
    /// Returns an error for an invalid fixture or a reused presentation epoch.
    #[test]
    fn exhausted_visibility_epoch_never_recycles_old_continuity() -> Result<(), String> {
        let mut simulation = Simulation::new(validate(default_config()).checked()?, 0);
        simulation.presentation_epoch = Some(u64::MAX);
        simulation.prepare(true);
        check_eq!(simulation.presentation_epoch, None);
        simulation.visible = (Page::Logs, 1);
        simulation.prepare(false);
        check_eq!(simulation.presentation_epoch, None);

        Ok(())
    }
}

#[cfg(test)]
/// Shared warning handoff ordering, retry identity and episode-sensitive acknowledgement regressions.
mod warning_transport_tests {
    use alloc::format;

    use dashboard_config::{default_config, validate};
    use dashboard_core::status_led::PresentedWarning;
    use dashboard_core::warning_state::Attention;
    use embassy_sync::channel::TryReceiveError;

    use super::*;
    use crate::fixture_checks::{Checked as _, check, check_eq};
    /// A full one-slot queue retains command identity; result publication needs no sample and duplicate delivery is
    /// idempotent.
    ///
    /// # Errors
    /// Returns an error for a duplicate delivery, lost acknowledgment or changed sample count.
    #[test]
    fn capacity_one_queue_keeps_identity_and_publishes_result_without_samples() -> Result<(), String> {
        let mut raw = default_config();
        raw.widgets.truncate(1);
        let first = raw.widgets.first_mut().checked()?;
        first.warning.enabled = true;
        first.warning.trigger = 2.;
        first.warning.clear = 1.;
        first.warning.on_ms = 1;
        let mut simulation = Simulation::new(validate(raw).checked()?, 0);
        simulation.advance_to(0, Some([3., 90., 95., 80., 30., 700., 13.8, 1.]));
        simulation.advance_to(1, Some([3., 90., 95., 80., 30., 700., 13.8, 1.]));
        let before = simulation.snapshot();
        let cmd = simulation
            .requests
            .request_presented(PresentedWarning {
                rules: 1,
                event_serial: before.warning_event_serial(),
                run_id: before.warning_run_id().checked()?,
            })
            .checked()?;
        simulation.retry();
        simulation.retry();
        check_eq!(simulation.queue.try_receive().checked()?, cmd);
        check!(matches!(simulation.queue.try_receive(), Err(TryReceiveError::Empty)));
        simulation.retry();
        simulation.advance_to(2, None);
        let after = simulation.snapshot();
        check_eq!(after.sequence(), before.sequence());
        check!(
            after.publication_revision() != before.publication_revision(),
            "command publishes a new revision"
        );
        check_eq!(after.warning_command_result().request_id, cmd.request_id);
        check_eq!(after.warning_command_result().accepted, 1);
        check!(simulation.requests.pending().is_none());
        // Delayed transport duplicate cannot reapply snooze or create a result revision.
        simulation.queue.try_send(cmd).checked()?;
        simulation.advance_to(2, None);
        check_eq!(
            simulation.snapshot().publication_revision(),
            after.publication_revision()
        );

        Ok(())
    }
    /// Delayed acknowledgement accepts only the old still-current episode while a new warning episode remains
    /// unsnoozed.
    ///
    /// # Errors
    /// Returns an error if the stale page acknowledges the new episode or alters snooze eligibility.
    #[test]
    fn new_episode_command_and_snooze_deadline_publish_coherent_state() -> Result<(), String> {
        use dashboard_config::{Channel as Sensor, ControlAction, default_widget};
        use dashboard_core::alarms::RuleIndex;
        let mut raw = default_config();
        raw.widgets.truncate(2);
        let second = raw.widgets.get_mut(1).checked()?;
        *second = default_widget(Sensor::Oil, 2, 1, second.placement);
        raw.controls.screens[0].buttons[0].tap = ControlAction::AcknowledgeWarnings;
        for widget in &mut raw.widgets {
            widget.warning.enabled = true;
            widget.warning.on_ms = 1;
            widget.warning.off_ms = 1;
            widget.warning.advanced.snooze_s = 5;
        }
        let mut simulation = Simulation::new(validate(raw).checked()?, 0);
        let values = |oil| [3., oil, 95., 80., 30., 700., 13.8, 1.];
        simulation.advance_to(0, Some(values(150.)));
        simulation.advance_to(1, Some(values(150.)));
        let initial = simulation.snapshot();
        let page = PresentedWarning {
            rules: 3,
            event_serial: initial.warning_event_serial(),
            run_id: initial.warning_run_id().checked()?,
        };
        let first = simulation.requests.request_presented(page).checked()?;
        simulation.retry();
        simulation.advance_to(1, None);
        check_eq!(simulation.snapshot().warning_command_result().accepted, 3);
        for now in [100, 101] {
            simulation.advance_to(now, Some(values(90.)));
        }
        for now in (250..=4750).step_by(250) {
            simulation.advance_to(now, Some(values(90.)));
        }
        simulation.advance_to(5000, Some(values(150.)));
        let command = simulation.requests.request_presented(page).checked()?;
        check!(command.request_id > first.request_id);
        simulation.retry();
        simulation.advance_to(5001, Some(values(150.)));
        let after = simulation.snapshot();
        check_eq!(
            after.warning_command_result().request_id,
            command.request_id,
            "warning request identity"
        );
        check_eq!(
            (
                after.warning_command_result().accepted,
                after.warning_command_result().rejected
            ),
            (1, 2)
        );
        check!(after.warning_event_serial() > page.event_serial);
        check_eq!(
            after
                .warning_eligibility(RuleIndex::new(0).checked()?, 5001)
                .attention_gate,
            Attention::Snoozed
        );
        let newcomer = after.warning_eligibility(RuleIndex::new(1).checked()?, 5001);
        check!(newcomer.attention());
        check!(!newcomer.acknowledged);
        check_eq!(newcomer.attention_gate, Attention::Enabled);

        Ok(())
    }
}
