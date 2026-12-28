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
//! Startup timing, recovery, codec and shared-renderer regressions; no physical transfer is performed.
use dashboard_core::display::pipeline::{BufferId, FrameToken};
use dashboard_core::display::{FrameBuffer, St7789Renderer};
use dashboard_core::startup::*;
use dashboard_core::vehicle_status::VehicleStatus;
/// First buffer-A identity used to simulate matching/nonmatching transfer completion.
const TOKEN: FrameToken = FrameToken {
    buffer: BufferId::A,
    sequence: 1,
};

#[test]
/// Verifies startup may complete warning LED eligibility without creating acknowledgeable hidden text.
fn startup_led_metadata_completes_without_acknowledgeable_warning() {
    use dashboard_core::status_led::{PresentedLed, PresentedScene, PresentedWarning};
    use dashboard_core::warning_state::WarningRequests;
    let scene = PresentedScene {
        eligible: true,
        attention: true,
        warning: PresentedWarning {
            rules: 3,
            event_serial: 2,
            run_id: 1,
        },
        ..PresentedScene::EMPTY
    };
    assert_eq!(scene.startup(false), PresentedScene::EMPTY);
    let mut led = PresentedLed::new();
    assert!(led.submit(TOKEN, scene.startup(true)));
    assert!(!led.complete(FrameToken { sequence: 9, ..TOKEN }));
    assert!(led.complete(TOKEN));
    assert_eq!(led.warning(), PresentedWarning::default());
    let mut requests = WarningRequests::new();
    assert!(requests.request_presented(led.warning()).is_err());
}
#[test]
/// Checks first matching completion starts dwell, duplicate tokens are inert and stalled splash expires.
fn completion_and_deadlines() {
    let p = StartupProfile::DEFAULT;
    let mut s = Startup::new(p, 100);
    s.submitted(TOKEN);
    s.completed(FrameToken { sequence: 2, ..TOKEN }, 200);
    assert_eq!(s.elapsed(300), 0);
    s.completed(TOKEN, 300);
    s.completed(TOKEN, 400);
    s.advance(p, 899, false, false);
    assert_eq!(s.phase(), Phase::Status);
    s.advance(p, 900, false, false);
    assert_eq!(s.phase(), Phase::Splash);
    s.completed(TOKEN, 901);
    assert_eq!(s.elapsed(1000), 0);
    s.advance(p, 3900, false, false);
    assert_eq!(s.exit(), Some(Exit::Finished));
}
#[test]
/// Checks disabled splash, backward clocks and maximum-clock deadline arithmetic.
fn duration_zero_and_time_faults() {
    let p = StartupProfile {
        duration_ms: 0,
        ..StartupProfile::DEFAULT
    };
    let mut s = Startup::new(p, 0);
    assert_eq!(s.phase(), Phase::Status);
    s.advance(p, 1100, false, false);
    assert!(!s.active());
    let mut s = Startup::new(p, u64::MAX - 10);
    s.advance(p, 0, false, false);
    assert_eq!(s.exit(), Some(Exit::Clock));
    let mut s = Startup::new(p, 0);
    s.advance(p, u64::MAX, false, false);
    assert!(!s.active());
}
#[test]
/// Checks default warning continuation, opt-in attention exit, explicit faults/recovery and state footprint.
fn warnings_faults_and_recovery() {
    let p = StartupProfile::DEFAULT;
    let mut s = Startup::new(p, 0);
    s.advance(p, 1, false, true);
    assert!(s.active());
    s.advance(
        StartupProfile {
            interrupt_on_attention: true,
            ..p
        },
        2,
        false,
        true,
    );
    assert_eq!(s.exit(), Some(Exit::Attention));
    for reason in [Exit::Skip, Exit::Recovery, Exit::Fault] {
        let mut s = Startup::new(p, 0);
        s.finish(reason);
        assert!(!s.active());
        assert_eq!(s.exit(), Some(reason));
    }
    let mut s = Startup::new(p, 0);
    s.advance(p, 1, true, false);
    assert_eq!(s.exit(), Some(Exit::Fault));
    assert!(size_of::<Startup>() <= 96);
}
/// Require `batch` to contain no navigation, recovery or startup skip during debounce or release.
fn assert_quiet(batch: &dashboard_core::controls::ControlBatch) {
    assert!(batch.actions.is_empty());
    assert!(batch.recovery.is_none());
    assert!(!batch.startup_skip);
}

#[test]
/// Checks every procedural theme round-trip and rejection of short/reserved/out-of-range profile data.
fn profiles_are_exact_and_bounded() {
    for theme in StartupTheme::ALL {
        let p = StartupProfile {
            theme,
            ..StartupProfile::DEFAULT
        };
        let bytes = p.encode().unwrap();
        assert_eq!(StartupProfile::decode(&bytes), Some(p));
        for n in 0..16 {
            assert!(StartupProfile::decode(&bytes[..n]).is_none());
        }
        let mut bad = bytes;
        bad[15] = 1;
        assert!(StartupProfile::decode(&bad).is_none());
    }
    assert!(
        StartupProfile {
            duration_ms: 10001,
            ..StartupProfile::DEFAULT
        }
        .encode()
        .is_none()
    );
}
/// Returns a landscape splash framebuffer rendered with profile `p`, phase time
/// `t` milliseconds and reduced-motion flag `reduced`, using fixed synthetic status facts.
fn pixels(
    p: StartupProfile,
    t: u64,
    reduced: bool,
) -> Box<FrameBuffer> {
    let mut f = Box::new(FrameBuffer::new());
    draw(
        &mut St7789Renderer::new(&mut f),
        Phase::Splash,
        p,
        t,
        reduced,
        StartupFacts {
            vehicle: VehicleStatus::Demo,
            config_ok: true,
            settings_loaded: false,
            configured_sources: 0,
        },
    );
    f
}
#[test]
/// Verifies all procedural themes move with time, loop at two seconds and freeze for still/one-shot modes.
fn every_theme_is_time_based_and_holds_without_motion() {
    for theme in StartupTheme::ALL {
        let p = StartupProfile {
            theme,
            ..StartupProfile::DEFAULT
        };
        assert!(pixels(p, 0, false) != pixels(p, 350, false), "{theme:?} must move");
        assert!(pixels(p, 0, false) == pixels(p, 2000, false));
        assert!(pixels(p, 1, true) == pixels(p, u64::MAX, true));
        let once = StartupProfile {
            loop_animation: false,
            ..p
        };
        assert!(pixels(once, 1999, false) == pixels(once, u64::MAX, false));
    }
}
#[test]
/// Confirms unmapped button taps can skip and suppression prevents a held release leaking into Dashboard.
fn startup_taps_include_unmapped_buttons_and_cancel_held_release() {
    use dashboard_core::controls::ControlGestures;
    use dashboard_core::view_config::{ControlAction, ControlMap, ControlPage};
    let mut map = ControlMap::default();
    map.screens[0].buttons[0].tap = ControlAction::None;
    let mut g = ControlGestures::new();
    assert_quiet(&g.update_startup(&map, ControlPage::Dashboard, [false; 4], 0));
    assert_quiet(&g.update_startup(&map, ControlPage::Dashboard, [true, false, false, false], 10));
    assert_quiet(&g.update_startup(&map, ControlPage::Dashboard, [true, false, false, false], 60));
    assert_quiet(&g.update_startup(&map, ControlPage::Dashboard, [false; 4], 80));
    assert!(
        g.update_startup(&map, ControlPage::Dashboard, [false; 4], 130)
            .startup_skip
    );
    assert_quiet(&g.update_startup(&map, ControlPage::Dashboard, [true, false, false, false], 200));
    g.suppress_held();
    assert_quiet(&g.update(&map, ControlPage::Dashboard, [true, false, false, false], 250));
    assert_quiet(&g.update(&map, ControlPage::Dashboard, [false; 4], 280));
    assert!(
        g.update(&map, ControlPage::Dashboard, [false; 4], 330)
            .actions
            .is_empty()
    );
}

#[test]
/// Requires stable release and a fresh two-second Y hold after boot-held input, with no duplicate recovery.
fn boot_held_y_never_recovers_until_a_fresh_press() {
    use dashboard_core::controls::ControlGestures;
    use dashboard_core::view_config::{ControlMap, ControlPage};
    let map = ControlMap::default();
    let mut g = ControlGestures::new();
    let y = [false, false, false, true];
    assert_quiet(&g.update_startup(&map, ControlPage::Dashboard, y, 0));
    let held = g.update_startup(&map, ControlPage::Dashboard, y, 5000);
    assert!(held.recovery.is_none() && !held.startup_skip);
    assert_quiet(&g.update_startup(&map, ControlPage::Dashboard, [false; 4], 5100));
    assert!(
        !g.update_startup(&map, ControlPage::Dashboard, [false; 4], 5150)
            .startup_skip
    );
    assert_quiet(&g.update_startup(&map, ControlPage::Dashboard, y, 5200));
    assert_quiet(&g.update_startup(&map, ControlPage::Dashboard, y, 5250));
    assert!(
        g.update_startup(&map, ControlPage::Dashboard, y, 7199)
            .recovery
            .is_none()
    );
    assert!(
        g.update_startup(&map, ControlPage::Dashboard, y, 7200)
            .recovery
            .is_some()
    );
    assert!(
        g.update_startup(&map, ControlPage::Dashboard, y, 7300)
            .recovery
            .is_none()
    );
    assert_quiet(&g.update(&map, ControlPage::Dashboard, [false; 4], 7400));
    assert!(
        g.update(&map, ControlPage::Dashboard, [false; 4], 7450)
            .actions
            .is_empty()
    );
}

#[test]
/// Checks exact default preview phase boundaries and relative elapsed offsets.
fn exact_preview_boundaries() {
    let p = StartupProfile::DEFAULT;
    assert_eq!(Startup::preview(p, 599), (Phase::Status, 599));
    assert_eq!(Startup::preview(p, 600), (Phase::Splash, 0));
    assert_eq!(Startup::preview(p, 3099), (Phase::Splash, 2499));
    assert_eq!(Startup::preview(p, 3100), (Phase::Dashboard, 0));
}

#[test]
/// Confirms a matching completion advances the clock guard used by subsequent loop observations.
fn completion_is_a_monotonic_clock_observation() {
    let profile = StartupProfile::DEFAULT;
    let mut state = Startup::new(profile, 10);
    state.submitted(TOKEN);
    state.completed(TOKEN, 100);
    state.advance(profile, 99, false, false);
    assert_eq!(state.exit(), Some(Exit::Clock));
}

#[test]
/// Verifies malformed optional profiles recover directly to Dashboard with Fault while valid bytes retain Status.
fn invalid_optional_profile_skips_startup_without_panicking() {
    for bytes in [&b""[..], &b"EASP"[..], &[0xFF; 16][..]] {
        let (_, state) = Startup::from_encoded(bytes, 123);
        assert!(!state.active());
        assert_eq!(state.exit(), Some(Exit::Fault));
        assert_eq!(state.ended_at(), Some(123));
    }
    let profile = StartupProfile::DEFAULT;
    let (decoded, state) = Startup::from_encoded(&profile.encode().unwrap(), 123);
    assert_eq!(decoded, profile);
    assert_eq!(state.phase(), Phase::Status);
    assert_eq!(state.exit(), None);
}

#[test]
/// Compares status images to ensure each changed fact affects only its advertised row and detail level.
fn status_facts_change_only_their_visible_rows() {
    /// Returns a fresh landscape Status image with detail `status` and supplied `facts` at time zero.
    fn render(
        status: StartupStatus,
        facts: StartupFacts,
    ) -> Box<FrameBuffer> {
        let mut frame = Box::new(FrameBuffer::new());
        draw(
            &mut St7789Renderer::new(&mut frame),
            Phase::Status,
            StartupProfile {
                status,
                ..StartupProfile::DEFAULT
            },
            0,
            false,
            facts,
        );
        frame
    }
    let base = StartupFacts {
        vehicle: VehicleStatus::Demo,
        config_ok: true,
        settings_loaded: false,
        configured_sources: 0,
    };
    for status in [StartupStatus::Brief, StartupStatus::Detailed] {
        let before = render(status, base);
        let mut cases = vec![
            (
                StartupFacts {
                    config_ok: false,
                    ..base
                },
                80..101,
                true,
            ),
            (
                StartupFacts {
                    settings_loaded: true,
                    ..base
                },
                141..166,
                status == StartupStatus::Detailed,
            ),
            (
                StartupFacts {
                    configured_sources: 8,
                    ..base
                },
                167..194,
                status == StartupStatus::Detailed,
            ),
        ];
        for vehicle in [
            VehicleStatus::Disabled,
            VehicleStatus::Starting,
            VehicleStatus::Retrying,
            VehicleStatus::Raw,
            VehicleStatus::Waiting,
            VehicleStatus::Data,
            VehicleStatus::Stale,
            VehicleStatus::ResetRequired,
            VehicleStatus::Maintenance,
        ] {
            cases.push((StartupFacts { vehicle, ..base }, 102..141, true));
        }
        for (facts, rows, visible) in cases {
            let after = render(status, facts);
            let range = rows.start * 640..rows.end * 640;
            assert_eq!(before[range.clone()] != after[range.clone()], visible);
            assert!(
                before[..range.start] == after[..range.start],
                "pixels before {rows:?} changed"
            );
            assert!(
                before[range.end..] == after[range.end..],
                "pixels after {rows:?} changed"
            );
        }
    }
}

#[test]
/// Verifies first-token ownership, duration-plus-500-ms fallback and terminal immunity to late completions.
fn first_submission_owns_phase_start_and_stalls_use_hard_deadline() {
    let profile = StartupProfile::DEFAULT;
    let replacement = FrameToken {
        buffer: BufferId::B,
        sequence: 2,
    };
    let mut state = Startup::new(profile, 100);
    state.submitted(TOKEN);
    state.submitted(replacement);
    state.completed(replacement, 200);
    assert_eq!(state.elapsed(500), 0);
    state.completed(TOKEN, 300);
    assert_eq!(state.elapsed(500), 200);
    state.advance(profile, 900, false, false);
    assert_eq!(state.phase(), Phase::Splash);
    state.submitted(replacement);
    state.completed(TOKEN, 1000);
    assert_eq!(state.elapsed(1500), 0);
    state.advance(profile, 3899, false, false);
    assert_eq!(state.phase(), Phase::Splash);
    state.advance(profile, 3900, false, false);
    assert_eq!(state.exit(), Some(Exit::Finished));
    assert_eq!(state.ended_at(), Some(3900));
    state.completed(replacement, 4000);
    state.advance(profile, 0, true, true);
    assert_eq!(state.exit(), Some(Exit::Finished));
    assert_eq!(state.ended_at(), Some(3900));
}
