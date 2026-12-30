#![feature(
    marked_unchecked_type_aliases,
    multiple_supertrait_upcastable,
    must_not_suspend,
    non_exhaustive_omitted_patterns_lint,
    strict_provenance_lints,
    supertrait_item_shadowing,
    unqualified_local_imports
)]
#![cfg_attr(doc, feature(rustdoc_missing_doc_code_examples))]
#![cfg_attr(doc, deny(rustdoc::missing_doc_code_examples))]
#![doc(test(attr(deny(warnings))))]
#![deny(clippy::print_stderr, clippy::print_stdout, unsafe_code)]
//! Synthetic startup replay timing, completed-frame ownership and protected recovery contracts.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Synthetic startup replay timing, completed-frame ownership and protected recovery contracts.
    use dashboard_config_tools::project::Project;
    use dashboard_configurator::config::*;
    use dashboard_configurator::preview::Preview;
    use dashboard_configurator::simulator::ControlSimulator;
    use dashboard_core::backlight::Brightness;
    use dashboard_core::display::pipeline::{BufferId, FrameToken};
    use dashboard_core::startup::{Exit, Phase, StartupProfile, StartupStatus};

    use super::fixture_checks::{Checked as _, check, check_eq};
    /// Returns a default-dashboard project using `profile` with no artwork; invalid profile/admission returns an error.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn project(profile: StartupProfile) -> Result<Project, String> {
        Project::new(&validate(default_config()).checked()?, profile, None).checked()
    }
    /// Returns a frame identity on buffer A with caller-supplied `sequence`, without allocating pixels.
    fn token(sequence: u64) -> FrameToken {
        FrameToken {
            buffer: BufferId::First,
            sequence,
        }
    }
    /// Submits through `preview` to `sim` with `sequence`, then asserts matching simulator
    /// completion and preview release; fixture failure returns an error.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn present(
        sim: &mut ControlSimulator,
        preview: &mut Preview,
        sequence: u64,
    ) -> Result<(), String> {
        let frame_token = token(sequence);
        check_eq!(
            preview.render_simulation_submitted(sim, frame_token).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        check!(sim.complete_frame(frame_token));
        check!(preview.finish_pending(frame_token));

        Ok(())
    }
    #[test]
    /// Status/splash durations anchor to matching completion; wrong tokens leave phase and retained pixels unchanged.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn full_replay_uses_matching_completion_durations_and_preserves_pending_pixels() -> Result<(), String> {
        let project = project(StartupProfile {
            status_ms: 100,
            duration_ms: 200,
            ..Default::default()
        })?;
        let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
        let mut preview = Preview::new();
        sim.restart_project(&project).checked()?;
        let start = sim.now_ms();
        check_eq!(
            preview.render_simulation_submitted(&mut sim, token(1)).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        let pixels = preview.rgba().to_vec();
        sim.advance_to(start + 80, None);
        check!(!sim.complete_frame(token(2)));
        check_eq!(sim.startup_phase(), Phase::Status);
        check_eq!(preview.pending_pixels(&sim, token(1)).checked()?, pixels);
        check!(sim.complete_frame(token(1)));
        check!(preview.finish_pending(token(1)));
        sim.advance_to(start + 179, None);
        check_eq!(sim.startup_phase(), Phase::Status);
        sim.advance_to(start + 180, None);
        check_eq!(sim.startup_phase(), Phase::Splash);
        present(&mut sim, &mut preview, 2)?;
        sim.advance_to(start + 379, None);
        check_eq!(sim.startup_phase(), Phase::Splash);
        sim.advance_to(start + 380, None);
        check_eq!(sim.startup_phase(), Phase::Dashboard);
        check_eq!(sim.startup_exit(), Some(Exit::Finished));
        present(&mut sim, &mut preview, 3)?;

        Ok(())
    }
    #[test]
    /// The skip-causing button/rotation does not also trigger dashboard action; protected recovery returns Dashboard at
    /// Full.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn startup_skip_is_consumed_and_recovery_stays_protected() -> Result<(), String> {
        let project = project(StartupProfile {
            status: StartupStatus::Off,
            duration_ms: 10000,
            ..Default::default()
        })?;
        let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
        sim.restart_project(&project).checked()?;
        sim.tap(ButtonId::AGp12);
        check_eq!(sim.startup_exit(), Some(Exit::Skip));
        check!(!sim.session().boost_psi());
        sim.tap(ButtonId::AGp12);
        check!(sim.session().boost_psi());
        sim.restart_project(&project).checked()?;
        let view = sim.session().view_id();
        sim.rotate(1);
        check_eq!(sim.startup_exit(), Some(Exit::Skip));
        check_eq!(sim.session().view_id(), view);
        sim.restart_project(&project).checked()?;
        sim.recover();
        check_eq!(sim.startup_exit(), Some(Exit::Recovery));
        check_eq!(sim.session().page(), ControlPage::Dashboard);
        check_eq!(sim.session().backlight().brightness(), Brightness::Full);
        sim.tap(ButtonId::YGp15);
        check_eq!(sim.session().page(), ControlPage::Debug);
        sim.recover();
        check_eq!(sim.session().page(), ControlPage::Dashboard);

        Ok(())
    }
    #[test]
    /// Warnings acquire during splash without hidden-page acknowledgment; explicit attention-interrupt policy and
    /// faults exit startup.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn startup_warnings_keep_acquiring_without_hidden_acknowledgment() -> Result<(), String> {
        let mut raw = default_config();
        raw.widgets.truncate(1);
        raw.widgets.first_mut().checked()?.warning.enabled = true;
        raw.widgets.first_mut().checked()?.warning.trigger = 2.;
        raw.widgets.first_mut().checked()?.warning.clear = 1.;
        raw.widgets.first_mut().checked()?.warning.on_ms = 1;
        let config = validate(raw).checked()?;
        let profile = StartupProfile {
            status: StartupStatus::Off,
            duration_ms: 10000,
            ..Default::default()
        };
        let project = Project::new(&config, profile, None).checked()?;
        let mut sim = ControlSimulator::new(config.clone());
        let mut preview = Preview::new();
        sim.restart_project(&project).checked()?;
        let start = sim.now_ms();
        sim.advance_to(start, Some([3., 90., 95., 80., 30., 700., 13.8, 1.]));
        sim.advance_to(start + 1, Some([3., 90., 95., 80., 30., 700., 13.8, 1.]));
        check!(sim.snapshot().sequence() > 0);
        present(&mut sim, &mut preview, 1)?;
        check_eq!(sim.startup_phase(), Phase::Splash);
        check_eq!(sim.completed_warning().rules, 0);
        sim.acknowledge_warnings();
        check!(sim.pending_warning_command().is_none());
        let interrupt = Project::new(
            &config,
            StartupProfile {
                interrupt_on_attention: true,
                ..profile
            },
            None,
        )
        .checked()?;
        sim.restart_project(&interrupt).checked()?;
        let next_start = sim.now_ms();
        sim.advance_to(next_start, Some([3., 90., 95., 80., 30., 700., 13.8, 1.]));
        sim.advance_to(next_start + 1, Some([3., 90., 95., 80., 30., 700., 13.8, 1.]));
        check_eq!(sim.startup_exit(), Some(Exit::Attention));
        sim.restart_project(&project).checked()?;
        sim.startup_fault();
        check_eq!(sim.startup_exit(), Some(Exit::Fault));

        Ok(())
    }
    #[test]
    /// Stall deadline exits startup without completion evidence; replay retires pending identity and time reversal
    /// reports Clock.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn stalled_startup_frames_expire_without_forging_completion_and_old_replay_is_retired() -> Result<(), String> {
        let project = project(StartupProfile {
            status: StartupStatus::Off,
            duration_ms: 100,
            ..Default::default()
        })?;
        let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
        let mut preview = Preview::new();
        sim.restart_project(&project).checked()?;
        check_eq!(
            preview.render_simulation_submitted(&mut sim, token(1)).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        let start = sim.now_ms();
        sim.advance_to(start + 600, None);
        check_eq!(sim.startup_exit(), Some(Exit::Finished));
        check_eq!(sim.completed_frame(), None);
        check!(preview.pending_pixels(&sim, token(1)).is_some());
        sim.restart_project(&project).checked()?;
        check!(!sim.complete_frame(token(1)));
        check!(preview.pending_pixels(&sim, token(1)).is_none());
        present(&mut sim, &mut preview, 2)?;
        check_eq!(sim.startup_phase(), Phase::Splash);
        sim.advance_to(sim.now_ms() - 1, None);
        check_eq!(sim.startup_exit(), Some(Exit::Clock));

        Ok(())
    }

    #[test]
    /// A button held across natural startup completion cannot dispatch its release into Dashboard; a later fresh tap
    /// works.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn naturally_finished_startup_suppresses_a_held_buttons_release() -> Result<(), String> {
        use dashboard_core::input_model::EncoderBatch;
        let project = project(StartupProfile {
            status: StartupStatus::Off,
            duration_ms: 100,
            ..Default::default()
        })?;
        let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
        let mut preview = Preview::new();
        sim.restart_project(&project).checked()?;
        let start = sim.now_ms();
        present(&mut sim, &mut preview, 1)?;
        sim.physical_at([true, false, false, false], EncoderBatch::default(), start + 10);
        sim.physical_at([true, false, false, false], EncoderBatch::default(), start + 60);
        sim.advance_to(start + 100, None);
        check_eq!(sim.startup_exit(), Some(Exit::Finished));
        sim.physical_at([false; 4], EncoderBatch::default(), start + 101);
        sim.physical_at([false; 4], EncoderBatch::default(), start + 151);
        check!(!sim.session().boost_psi());
        sim.tap(ButtonId::AGp12);
        check!(sim.session().boost_psi());

        Ok(())
    }

    #[test]
    /// Restart advances delivery source identity while preserving acquisition snapshot, clock and previously completed
    /// warning scene.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn replay_retires_delivery_but_preserves_acquisition_history_and_clock() -> Result<(), String> {
        let project = project(StartupProfile::default())?;
        let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
        let mut preview = Preview::new();
        sim.advance_to(sim.now_ms() + 500, Some([2.5, 110., 95., 80., 30., 700., 13.8, 1.]));
        present(&mut sim, &mut preview, 1)?;
        let snapshot = sim.snapshot();
        let clock = sim.now_ms();
        let old_source = sim.source_key();
        let visible = sim.completed_warning();
        check_eq!(
            preview.render_simulation_submitted(&mut sim, token(2)).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        sim.restart_project(&project).checked()?;
        check_eq!(sim.snapshot(), snapshot);
        check_eq!(sim.now_ms(), clock);
        check!(sim.source_key() != old_source);
        check_eq!(sim.completed_warning(), visible);
        check!(!sim.complete_frame(token(2)));
        check!(preview.pending_pixels(&sim, token(2)).is_none());
        present(&mut sim, &mut preview, 3)?;
        check_eq!(sim.snapshot(), snapshot);
        check_eq!(sim.startup_phase(), Phase::Status);

        Ok(())
    }

    #[test]
    /// Cancelling replay restores Dashboard and retires pending pixels without resetting acquisition/history/clock.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn editing_a_captured_startup_cancels_only_presentation() -> Result<(), String> {
        let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
        let mut preview = Preview::new();
        sim.restart_project(&project(StartupProfile::default())?).checked()?;
        sim.advance_to(sim.now_ms() + 50, Some([2.5, 110., 95., 80., 30., 700., 13.8, 1.]));
        present(&mut sim, &mut preview, 1)?;
        let snapshot = sim.snapshot();
        let clock = sim.now_ms();
        let visible = sim.completed_warning();
        check_eq!(
            preview.render_simulation_submitted(&mut sim, token(2)).map(<[u8]>::len),
            Ok(320 * 240 * 4)
        );
        let source = sim.source_key();
        sim.cancel_startup_replay();
        check_eq!(sim.snapshot(), snapshot);
        check_eq!(sim.now_ms(), clock);
        check_eq!(sim.completed_warning(), visible);
        check!(sim.source_key() != source);
        check_eq!(sim.startup_phase(), Phase::Dashboard);
        check!(!sim.complete_frame(token(2)));
        check!(preview.pending_pixels(&sim, token(2)).is_none());

        Ok(())
    }

    #[test]
    /// Each replay uses elapsed time relative to its new playback anchor and reports Status/Splash/Dashboard
    /// transitions.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn replay_uses_a_fresh_relative_clock_and_reports_visible_startup_phase() -> Result<(), String> {
        use dashboard_configurator::timing::Playback;
        let project = project(StartupProfile::default())?;
        let mut sim = ControlSimulator::new(validate(default_config()).checked()?);
        let mut preview = Preview::new();
        sim.advance_to(sim.now_ms() + 555, None);
        let before = sim.now_ms();
        sim.restart_project(&project).checked()?;
        check!(sim.summary().starts_with("Startup status"));
        present(&mut sim, &mut preview, 1)?;
        let mut clock = Playback::new(sim.now_ms());
        clock.start(95191.);
        sim.scenario_step(clock.sample(95241.)).checked()?;
        check_eq!(sim.now_ms(), before + 50);
        check_eq!(sim.startup_phase(), Phase::Status);
        let old_source = sim.source_key();
        sim.restart_project(&project).checked()?;
        check!(sim.source_key() != old_source);
        present(&mut sim, &mut preview, 2)?;
        let mut resumed_clock = Playback::new(sim.now_ms());
        resumed_clock.start(100_000.);
        sim.scenario_step(resumed_clock.sample(100_600.)).checked()?;
        check!(sim.summary().starts_with("Startup splash"));
        present(&mut sim, &mut preview, 3)?;
        sim.scenario_step(resumed_clock.sample(103_100.)).checked()?;
        check!(sim.summary().starts_with("Dashboard"));

        Ok(())
    }
}
