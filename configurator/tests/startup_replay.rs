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

use dashboard_config_tools::project::Project;
use dashboard_configurator::config::*;
use dashboard_configurator::preview::Preview;
use dashboard_configurator::simulator::ControlSimulator;
use dashboard_core::display::pipeline::{BufferId, FrameToken};
use dashboard_core::startup::{Exit, Phase, StartupProfile, StartupStatus};
/// Returns a default-dashboard project using `profile` with no artwork; invalid profile/admission panics.
fn project(profile: StartupProfile) -> Project {
    Project::new(&validate(default_config()).unwrap(), profile, None).unwrap()
}
/// Returns a frame identity on buffer A with caller-supplied `sequence`, without allocating pixels.
fn token(sequence: u64) -> FrameToken {
    FrameToken {
        buffer: BufferId::First,
        sequence,
    }
}
/// Submits through `preview` to `sim` with `sequence`, then asserts matching simulator
/// completion and preview release; fixture failure panics instead of forging completion.
fn present(
    sim: &mut ControlSimulator,
    preview: &mut Preview,
    sequence: u64,
) {
    let t = token(sequence);
    assert_eq!(
        preview.render_simulation_submitted(sim, t).map(<[u8]>::len),
        Ok(320 * 240 * 4)
    );
    assert!(sim.complete_frame(t));
    assert!(preview.finish_pending(t));
}
#[test]
/// Status/splash durations anchor to matching completion; wrong tokens leave phase and retained pixels unchanged.
fn full_replay_uses_matching_completion_durations_and_preserves_pending_pixels() {
    let project = project(StartupProfile {
        status_ms: 100,
        duration_ms: 200,
        ..Default::default()
    });
    let mut sim = ControlSimulator::new(validate(default_config()).unwrap());
    let mut preview = Preview::new();
    sim.restart_project(&project).unwrap();
    let start = sim.now_ms();
    assert_eq!(
        preview.render_simulation_submitted(&mut sim, token(1)).map(<[u8]>::len),
        Ok(320 * 240 * 4)
    );
    let pixels = preview.rgba().to_vec();
    sim.advance_to(start + 80, None);
    assert!(!sim.complete_frame(token(2)));
    assert_eq!(sim.startup_phase(), Phase::Status);
    assert_eq!(preview.pending_pixels(&sim, token(1)).unwrap(), pixels);
    assert!(sim.complete_frame(token(1)));
    assert!(preview.finish_pending(token(1)));
    sim.advance_to(start + 179, None);
    assert_eq!(sim.startup_phase(), Phase::Status);
    sim.advance_to(start + 180, None);
    assert_eq!(sim.startup_phase(), Phase::Splash);
    present(&mut sim, &mut preview, 2);
    sim.advance_to(start + 379, None);
    assert_eq!(sim.startup_phase(), Phase::Splash);
    sim.advance_to(start + 380, None);
    assert_eq!(sim.startup_phase(), Phase::Dashboard);
    assert_eq!(sim.startup_exit(), Some(Exit::Finished));
    present(&mut sim, &mut preview, 3);
}
#[test]
/// The skip-causing button/rotation does not also trigger dashboard action; protected recovery returns Dashboard at
/// Full.
fn startup_skip_is_consumed_and_recovery_stays_protected() {
    let project = project(StartupProfile {
        status: StartupStatus::Off,
        duration_ms: 10000,
        ..Default::default()
    });
    let mut sim = ControlSimulator::new(validate(default_config()).unwrap());
    sim.restart_project(&project).unwrap();
    sim.tap(ButtonId::AGp12);
    assert_eq!(sim.startup_exit(), Some(Exit::Skip));
    assert!(!sim.session().boost_psi());
    sim.tap(ButtonId::AGp12);
    assert!(sim.session().boost_psi());
    sim.restart_project(&project).unwrap();
    let view = sim.session().view_id();
    sim.rotate(1);
    assert_eq!(sim.startup_exit(), Some(Exit::Skip));
    assert_eq!(sim.session().view_id(), view);
    sim.restart_project(&project).unwrap();
    sim.recover();
    assert_eq!(sim.startup_exit(), Some(Exit::Recovery));
    assert_eq!(sim.session().page(), ControlPage::Dashboard);
    assert_eq!(
        sim.session().backlight().brightness(),
        dashboard_core::backlight::Brightness::Full
    );
    sim.tap(ButtonId::YGp15);
    assert_eq!(sim.session().page(), ControlPage::Debug);
    sim.recover();
    assert_eq!(sim.session().page(), ControlPage::Dashboard);
}
#[test]
/// Warnings acquire during splash without hidden-page acknowledgment; explicit attention-interrupt policy and faults
/// exit startup.
fn startup_warnings_keep_acquiring_without_hidden_acknowledgment() {
    let mut raw = default_config();
    raw.widgets.truncate(1);
    raw.widgets[0].warning.enabled = true;
    raw.widgets[0].warning.trigger = 2.;
    raw.widgets[0].warning.clear = 1.;
    raw.widgets[0].warning.on_ms = 1;
    let config = validate(raw).unwrap();
    let profile = StartupProfile {
        status: StartupStatus::Off,
        duration_ms: 10000,
        ..Default::default()
    };
    let project = Project::new(&config, profile, None).unwrap();
    let mut sim = ControlSimulator::new(config.clone());
    let mut preview = Preview::new();
    sim.restart_project(&project).unwrap();
    let start = sim.now_ms();
    sim.advance_to(start, Some([3., 90., 95., 80., 30., 700., 13.8, 1.]));
    sim.advance_to(start + 1, Some([3., 90., 95., 80., 30., 700., 13.8, 1.]));
    assert!(sim.snapshot().sequence() > 0);
    present(&mut sim, &mut preview, 1);
    assert_eq!(sim.startup_phase(), Phase::Splash);
    assert_eq!(sim.completed_warning().rules, 0);
    sim.acknowledge_warnings();
    assert!(sim.pending_warning_command().is_none());
    let interrupt = Project::new(
        &config,
        StartupProfile {
            interrupt_on_attention: true,
            ..profile
        },
        None,
    )
    .unwrap();
    sim.restart_project(&interrupt).unwrap();
    let start = sim.now_ms();
    sim.advance_to(start, Some([3., 90., 95., 80., 30., 700., 13.8, 1.]));
    sim.advance_to(start + 1, Some([3., 90., 95., 80., 30., 700., 13.8, 1.]));
    assert_eq!(sim.startup_exit(), Some(Exit::Attention));
    sim.restart_project(&project).unwrap();
    sim.startup_fault();
    assert_eq!(sim.startup_exit(), Some(Exit::Fault));
}
#[test]
/// Stall deadline exits startup without completion evidence; replay retires pending identity and time reversal reports
/// Clock.
fn stalled_startup_frames_expire_without_forging_completion_and_old_replay_is_retired() {
    let project = project(StartupProfile {
        status: StartupStatus::Off,
        duration_ms: 100,
        ..Default::default()
    });
    let mut sim = ControlSimulator::new(validate(default_config()).unwrap());
    let mut preview = Preview::new();
    sim.restart_project(&project).unwrap();
    assert_eq!(
        preview.render_simulation_submitted(&mut sim, token(1)).map(<[u8]>::len),
        Ok(320 * 240 * 4)
    );
    let start = sim.now_ms();
    sim.advance_to(start + 600, None);
    assert_eq!(sim.startup_exit(), Some(Exit::Finished));
    assert_eq!(sim.completed_frame(), None);
    assert!(preview.pending_pixels(&sim, token(1)).is_some());
    sim.restart_project(&project).unwrap();
    assert!(!sim.complete_frame(token(1)));
    assert!(preview.pending_pixels(&sim, token(1)).is_none());
    present(&mut sim, &mut preview, 2);
    assert_eq!(sim.startup_phase(), Phase::Splash);
    sim.advance_to(sim.now_ms() - 1, None);
    assert_eq!(sim.startup_exit(), Some(Exit::Clock));
}

#[test]
/// A button held across natural startup completion cannot dispatch its release into Dashboard; a later fresh tap works.
fn naturally_finished_startup_suppresses_a_held_buttons_release() {
    use dashboard_core::input_model::EncoderBatch;
    let project = project(StartupProfile {
        status: StartupStatus::Off,
        duration_ms: 100,
        ..Default::default()
    });
    let mut sim = ControlSimulator::new(validate(default_config()).unwrap());
    let mut preview = Preview::new();
    sim.restart_project(&project).unwrap();
    let start = sim.now_ms();
    present(&mut sim, &mut preview, 1);
    sim.physical_at([true, false, false, false], EncoderBatch::default(), start + 10);
    sim.physical_at([true, false, false, false], EncoderBatch::default(), start + 60);
    sim.advance_to(start + 100, None);
    assert_eq!(sim.startup_exit(), Some(Exit::Finished));
    sim.physical_at([false; 4], EncoderBatch::default(), start + 101);
    sim.physical_at([false; 4], EncoderBatch::default(), start + 151);
    assert!(!sim.session().boost_psi());
    sim.tap(ButtonId::AGp12);
    assert!(sim.session().boost_psi());
}

#[test]
/// Restart advances delivery source identity while preserving acquisition snapshot, clock and previously completed
/// warning scene.
fn replay_retires_delivery_but_preserves_acquisition_history_and_clock() {
    let project = project(StartupProfile::default());
    let mut sim = ControlSimulator::new(validate(default_config()).unwrap());
    let mut preview = Preview::new();
    sim.advance_to(sim.now_ms() + 500, Some([2.5, 110., 95., 80., 30., 700., 13.8, 1.]));
    present(&mut sim, &mut preview, 1);
    let snapshot = sim.snapshot();
    let clock = sim.now_ms();
    let old_source = sim.source_key();
    let visible = sim.completed_warning();
    assert_eq!(
        preview.render_simulation_submitted(&mut sim, token(2)).map(<[u8]>::len),
        Ok(320 * 240 * 4)
    );
    sim.restart_project(&project).unwrap();
    assert_eq!(sim.snapshot(), snapshot);
    assert_eq!(sim.now_ms(), clock);
    assert_ne!(sim.source_key(), old_source);
    assert_eq!(sim.completed_warning(), visible);
    assert!(!sim.complete_frame(token(2)));
    assert!(preview.pending_pixels(&sim, token(2)).is_none());
    present(&mut sim, &mut preview, 3);
    assert_eq!(sim.snapshot(), snapshot);
    assert_eq!(sim.startup_phase(), Phase::Status);
}

#[test]
/// Cancelling replay restores Dashboard and retires pending pixels without resetting acquisition/history/clock.
fn editing_a_captured_startup_cancels_only_presentation() {
    let mut sim = ControlSimulator::new(validate(default_config()).unwrap());
    let mut preview = Preview::new();
    sim.restart_project(&project(StartupProfile::default())).unwrap();
    sim.advance_to(sim.now_ms() + 50, Some([2.5, 110., 95., 80., 30., 700., 13.8, 1.]));
    present(&mut sim, &mut preview, 1);
    let snapshot = sim.snapshot();
    let clock = sim.now_ms();
    let visible = sim.completed_warning();
    assert_eq!(
        preview.render_simulation_submitted(&mut sim, token(2)).map(<[u8]>::len),
        Ok(320 * 240 * 4)
    );
    let source = sim.source_key();
    sim.cancel_startup_replay();
    assert_eq!(sim.snapshot(), snapshot);
    assert_eq!(sim.now_ms(), clock);
    assert_eq!(sim.completed_warning(), visible);
    assert_ne!(sim.source_key(), source);
    assert_eq!(sim.startup_phase(), Phase::Dashboard);
    assert!(!sim.complete_frame(token(2)));
    assert!(preview.pending_pixels(&sim, token(2)).is_none());
}

#[test]
/// Each replay uses elapsed time relative to its new playback anchor and reports Status/Splash/Dashboard transitions.
fn replay_uses_a_fresh_relative_clock_and_reports_visible_startup_phase() {
    use dashboard_configurator::timing::Playback;
    let project = project(StartupProfile::default());
    let mut sim = ControlSimulator::new(validate(default_config()).unwrap());
    let mut preview = Preview::new();
    sim.advance_to(sim.now_ms() + 555, None);
    let before = sim.now_ms();
    sim.restart_project(&project).unwrap();
    assert!(sim.summary().starts_with("Startup status"));
    present(&mut sim, &mut preview, 1);
    let mut clock = Playback::new(sim.now_ms());
    clock.start(95191.);
    sim.scenario_step(clock.sample(95241.)).unwrap();
    assert_eq!(sim.now_ms(), before + 50);
    assert_eq!(sim.startup_phase(), Phase::Status);
    let old_source = sim.source_key();
    sim.restart_project(&project).unwrap();
    assert_ne!(sim.source_key(), old_source);
    present(&mut sim, &mut preview, 2);
    let mut clock = Playback::new(sim.now_ms());
    clock.start(100000.);
    sim.scenario_step(clock.sample(100600.)).unwrap();
    assert!(sim.summary().starts_with("Startup splash"));
    present(&mut sim, &mut preview, 3);
    sim.scenario_step(clock.sample(103100.)).unwrap();
    assert!(sim.summary().starts_with("Dashboard"));
}
