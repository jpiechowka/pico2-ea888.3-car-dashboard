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
#[cfg(test)]
#[path = "../../dashboard-config/tests/support/checks.rs"]
pub mod support;

#[cfg(test)]
mod tests {
    //! Exercise completed transfer ownership and the rendered startup sequence.
    use dashboard_core::controls::ControlBatch;
    use dashboard_core::display::pipeline::{BufferId, FrameToken};
    use dashboard_core::display::{FrameBuffer, St7789Renderer};
    use dashboard_core::startup::{
        Exit,
        Phase,
        Startup,
        StartupFacts,
        StartupProfile,
        StartupStatus,
        StartupTheme,
        draw,
    };
    use dashboard_core::vehicle_status::VehicleStatus;

    use super::support::{Checked as _, check, check_eq};
    /// First buffer-A identity used to simulate matching/nonmatching transfer completion.
    const TOKEN: FrameToken = FrameToken {
        buffer: BufferId::First,
        sequence: 1,
    };

    #[test]
    /// Verifies startup may complete warning LED eligibility without creating acknowledgeable hidden text.
    ///
    /// # Panics
    /// Panics if a hidden warning becomes acknowledgeable or a mismatched token completes.
    fn startup_led_metadata_completes_without_acknowledgeable_warning() {
        use dashboard_core::status_led::{PresentedLed, PresentedScene, PresentedWarning};
        use dashboard_core::warning_state::{RequestError, WarningRequests};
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
        assert_eq!(requests.request_presented(led.warning()), Err(RequestError::NoWarnings));
    }
    #[test]
    /// Checks first matching completion starts dwell, duplicate tokens are inert and stalled splash expires.
    ///
    /// # Panics
    /// Panics if the wrong token starts dwell or the stall deadline changes.
    fn completion_and_deadlines() {
        let profile = StartupProfile::DEFAULT;
        let mut state = Startup::new(profile, 100);
        state.submitted(TOKEN);
        state.completed(FrameToken { sequence: 2, ..TOKEN }, 200);
        assert_eq!(state.elapsed(300), 0);
        state.completed(TOKEN, 300);
        state.completed(TOKEN, 400);
        state.advance(profile, 899, false, false);
        assert_eq!(state.phase(), Phase::Status);
        state.advance(profile, 900, false, false);
        assert_eq!(state.phase(), Phase::Splash);
        state.completed(TOKEN, 901);
        assert_eq!(state.elapsed(1000), 0);
        state.advance(profile, 3900, false, false);
        assert_eq!(state.exit(), Some(Exit::Finished));
    }
    #[test]
    /// Checks disabled splash, backward clocks and maximum-clock deadline arithmetic.
    ///
    /// # Panics
    /// Panics if a disabled splash runs, a reversed clock is accepted or expiry wraps.
    fn duration_zero_and_time_faults() {
        let profile = StartupProfile {
            duration_ms: 0,
            ..StartupProfile::DEFAULT
        };
        let mut state = Startup::new(profile, 0);
        assert_eq!(state.phase(), Phase::Status);
        state.advance(profile, 1100, false, false);
        assert!(!state.active());
        let mut reversed = Startup::new(profile, u64::MAX - 10);
        reversed.advance(profile, 0, false, false);
        assert_eq!(reversed.exit(), Some(Exit::Clock));
        let mut stalled = Startup::new(profile, 0);
        stalled.advance(profile, u64::MAX, false, false);
        assert!(!stalled.active());
    }
    #[test]
    /// Checks default warning continuation, opt-in attention exit, explicit faults/recovery and state footprint.
    ///
    /// # Panics
    /// Panics if startup ignores an exit reason, changes warning policy or exceeds 96 bytes.
    fn warnings_faults_and_recovery() {
        let profile = StartupProfile::DEFAULT;
        let mut state = Startup::new(profile, 0);
        state.advance(profile, 1, false, true);
        assert!(state.active());
        state.advance(
            StartupProfile {
                interrupt_on_attention: true,
                ..profile
            },
            2,
            false,
            true,
        );
        assert_eq!(state.exit(), Some(Exit::Attention));
        for reason in [Exit::Skip, Exit::Recovery, Exit::Fault] {
            let mut interrupted = Startup::new(profile, 0);
            interrupted.finish(reason);
            assert!(!interrupted.active());
            assert_eq!(interrupted.exit(), Some(reason));
        }
        let mut faulted = Startup::new(profile, 0);
        faulted.advance(profile, 1, true, false);
        assert_eq!(faulted.exit(), Some(Exit::Fault));
        assert!(size_of::<Startup>() <= 96);
    }
    /// Require `batch` to contain no navigation, recovery or startup skip during debounce or release.
    ///
    /// # Panics
    /// Panics on any action before a gesture qualifies.
    fn assert_quiet(batch: &ControlBatch) {
        assert!(batch.actions.is_empty(), "navigation during debounce");
        assert!(batch.recovery.is_none(), "unexpected recovery");
        assert!(!batch.startup_skip, "unexpected startup skip");
    }

    #[test]
    /// Checks every procedural theme round-trip and rejection of short/reserved/out-of-range profile data.
    ///
    /// # Errors
    /// Returns the first encoding, prefix-length, reserved-byte or duration mismatch.
    fn profiles_are_exact_and_bounded() -> Result<(), String> {
        for theme in StartupTheme::ALL {
            let profile = StartupProfile {
                theme,
                ..StartupProfile::DEFAULT
            };
            let bytes = profile.encode().checked()?;
            check_eq!(StartupProfile::decode(&bytes), Some(profile));
            for length in 0..16 {
                check!(StartupProfile::decode(bytes.get(..length).checked()?).is_none());
            }
            let mut bad = bytes;
            bad[15] = 1;
            check!(StartupProfile::decode(&bad).is_none());
        }
        check!(
            StartupProfile {
                duration_ms: 10_001,
                ..StartupProfile::DEFAULT
            }
            .encode()
            .is_none()
        );
        Ok(())
    }
    /// Returns a landscape splash framebuffer rendered with profile `profile`, phase time
    /// `elapsed_ms` milliseconds and reduced-motion flag `reduced`, using fixed synthetic status facts.
    fn pixels(
        profile: StartupProfile,
        elapsed_ms: u64,
        reduced: bool,
    ) -> Box<FrameBuffer> {
        let mut frame = Box::new(FrameBuffer::new());
        draw(
            &mut St7789Renderer::new(&mut frame),
            Phase::Splash,
            profile,
            elapsed_ms,
            reduced,
            StartupFacts {
                vehicle: VehicleStatus::Demo,
                config_ok: true,
                settings_loaded: false,
                configured_sources: 0,
            },
        );
        frame
    }
    #[test]
    /// Verifies all procedural themes move with time, loop at two seconds and freeze for still/one-shot modes.
    ///
    /// # Errors
    /// Returns the first incorrect animated, looped or steady image.
    fn every_theme_is_time_based_and_holds_without_motion() -> Result<(), String> {
        for theme in StartupTheme::ALL {
            let profile = StartupProfile {
                theme,
                ..StartupProfile::DEFAULT
            };
            check!(
                pixels(profile, 0, false) != pixels(profile, 350, false),
                "{theme:?} must move"
            );
            check_eq!(
                pixels(profile, 0, false).as_slice(),
                pixels(profile, 2000, false).as_slice(),
                "loop {theme:?}"
            );
            check_eq!(
                pixels(profile, 1, true).as_slice(),
                pixels(profile, u64::MAX, true).as_slice(),
                "still {theme:?}"
            );
            let once = StartupProfile {
                loop_animation: false,
                ..profile
            };
            check_eq!(
                pixels(once, 1999, false).as_slice(),
                pixels(once, u64::MAX, false).as_slice(),
                "last frame {theme:?}"
            );
        }
        Ok(())
    }
    #[test]
    /// Confirms unmapped button taps can skip and suppression prevents a held release leaking into Dashboard.
    ///
    /// # Panics
    /// Panics if a tap fails to skip or the release escapes suppression.
    fn startup_taps_include_unmapped_buttons_and_cancel_held_release() {
        use dashboard_core::controls::ControlGestures;
        use dashboard_core::view_config::{ControlAction, ControlMap, ControlPage};
        let mut map = ControlMap::default();
        map.screens[0].buttons[0].tap = ControlAction::None;
        let mut gestures = ControlGestures::new();
        assert_quiet(&gestures.update_startup(&map, ControlPage::Dashboard, [false; 4], 0));
        assert_quiet(&gestures.update_startup(&map, ControlPage::Dashboard, [true, false, false, false], 10));
        assert_quiet(&gestures.update_startup(&map, ControlPage::Dashboard, [true, false, false, false], 60));
        assert_quiet(&gestures.update_startup(&map, ControlPage::Dashboard, [false; 4], 80));
        assert!(
            gestures
                .update_startup(&map, ControlPage::Dashboard, [false; 4], 130)
                .startup_skip
        );
        assert_quiet(&gestures.update_startup(&map, ControlPage::Dashboard, [true, false, false, false], 200));
        gestures.suppress_held();
        assert_quiet(&gestures.update(&map, ControlPage::Dashboard, [true, false, false, false], 250));
        assert_quiet(&gestures.update(&map, ControlPage::Dashboard, [false; 4], 280));
        assert!(
            gestures
                .update(&map, ControlPage::Dashboard, [false; 4], 330)
                .actions
                .is_empty()
        );
    }

    #[test]
    /// Requires stable release and a fresh two-second Y hold after boot-held input, with no duplicate recovery.
    ///
    /// # Panics
    /// Panics if recovery fires before a new hold, repeats, or leaks a Dashboard action.
    fn boot_held_y_never_recovers_until_a_fresh_press() {
        use dashboard_core::controls::ControlGestures;
        use dashboard_core::view_config::{ControlMap, ControlPage};
        let map = ControlMap::default();
        let mut gestures = ControlGestures::new();
        let held_y = [false, false, false, true];
        assert_quiet(&gestures.update_startup(&map, ControlPage::Dashboard, held_y, 0));
        let held = gestures.update_startup(&map, ControlPage::Dashboard, held_y, 5000);
        assert!(held.recovery.is_none() && !held.startup_skip);
        assert_quiet(&gestures.update_startup(&map, ControlPage::Dashboard, [false; 4], 5100));
        assert!(
            !gestures
                .update_startup(&map, ControlPage::Dashboard, [false; 4], 5150)
                .startup_skip
        );
        assert_quiet(&gestures.update_startup(&map, ControlPage::Dashboard, held_y, 5200));
        assert_quiet(&gestures.update_startup(&map, ControlPage::Dashboard, held_y, 5250));
        assert!(
            gestures
                .update_startup(&map, ControlPage::Dashboard, held_y, 7199)
                .recovery
                .is_none()
        );
        assert!(
            gestures
                .update_startup(&map, ControlPage::Dashboard, held_y, 7200)
                .recovery
                .is_some()
        );
        assert!(
            gestures
                .update_startup(&map, ControlPage::Dashboard, held_y, 7300)
                .recovery
                .is_none()
        );
        assert_quiet(&gestures.update(&map, ControlPage::Dashboard, [false; 4], 7400));
        assert!(
            gestures
                .update(&map, ControlPage::Dashboard, [false; 4], 7450)
                .actions
                .is_empty()
        );
    }

    #[test]
    /// Checks exact default preview phase boundaries and relative elapsed offsets.
    ///
    /// # Panics
    /// Panics if a default phase transition or relative time is off by one millisecond.
    fn exact_preview_boundaries() {
        let profile = StartupProfile::DEFAULT;
        assert_eq!(Startup::preview(profile, 599), (Phase::Status, 599));
        assert_eq!(Startup::preview(profile, 600), (Phase::Splash, 0));
        assert_eq!(Startup::preview(profile, 3099), (Phase::Splash, 2499));
        assert_eq!(Startup::preview(profile, 3100), (Phase::Dashboard, 0));
    }

    #[test]
    /// Confirms a matching completion advances the clock guard used by subsequent loop observations.
    ///
    /// # Panics
    /// Panics if time may regress behind the last completed transfer.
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
    ///
    /// # Errors
    /// Returns an incorrect fallback, missing default encoding or wrong initial phase.
    fn invalid_optional_profile_skips_startup_without_panicking() -> Result<(), String> {
        for bytes in [&b""[..], &b"EASP"[..], &[0xFF; 16][..]] {
            let (_, state) = Startup::from_encoded(bytes, 123);
            check!(!state.active());
            check_eq!(state.exit(), Some(Exit::Fault));
            check_eq!(state.ended_at(), Some(123));
        }
        let profile = StartupProfile::DEFAULT;
        let (decoded, state) = Startup::from_encoded(&profile.encode().checked()?, 123);
        check_eq!(decoded, profile);
        check_eq!(state.phase(), Phase::Status);
        check_eq!(state.exit(), None);
        Ok(())
    }

    #[test]
    /// Compares status images to ensure each changed fact affects only its advertised row and detail level.
    ///
    /// # Errors
    /// Reports a row outside the framebuffer or a change outside the expected status band.
    fn status_facts_change_only_their_visible_rows() -> Result<(), String> {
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
                    80_usize..101,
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
                let range = rows.start.strict_mul(640)..rows.end.strict_mul(640);
                check_eq!(
                    before.get(range.clone()).checked()? != after.get(range.clone()).checked()?,
                    visible
                );
                check!(
                    before.get(..range.start).checked()? == after.get(..range.start).checked()?,
                    "pixels before {rows:?} changed"
                );
                check!(
                    before.get(range.end..).checked()? == after.get(range.end..).checked()?,
                    "pixels after {rows:?} changed"
                );
            }
        }
        Ok(())
    }

    #[test]
    /// Verifies first-token ownership, duration-plus-500-ms fallback and terminal immunity to late completions.
    ///
    /// # Panics
    /// Panics if a replacement steals phase ownership or a late event changes terminal state.
    fn first_submission_owns_phase_start_and_stalls_use_hard_deadline() {
        let profile = StartupProfile::DEFAULT;
        let replacement = FrameToken {
            buffer: BufferId::Second,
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
}
