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
//! Software LED policy: immutable presentation completion, channel duties and elapsed-time pattern boundaries.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Check the visible LED output or completion identity against the recorded scenarios.
    use dashboard_host_validation::acquisition::AcquisitionModel;
    use dashboard_host_validation::backlight::Brightness;
    use dashboard_host_validation::dashboard::Overlay;
    use dashboard_host_validation::display::pipeline::{BufferId, FrameToken};
    use dashboard_host_validation::pages::Page;
    use dashboard_host_validation::render::FpsMode;
    use dashboard_host_validation::samples::SensorId;
    use dashboard_host_validation::status_led::{PresentedLed, StatusLed};

    use super::checks::{Checked as _, check, check_eq};

    /// Default no-warning output remains green even when the backlight is off.
    ///
    /// # Panics
    /// Fails on a discontinuity in normal green duty, including while the screen is black.
    #[test]
    fn normal_indicator_is_continuous_green_including_black_screen() {
        let presenter = PresentedLed::new();
        for backlight_on in [false, true] {
            assert_eq!(presenter.output(backlight_on), StatusLed::Green);
        }
    }

    /// Busy, mismatched and stale completions cannot change the visible phase; matching frames do.
    ///
    /// # Panics
    /// Fails on early, stale or missing indicator publication.
    #[test]
    fn indicator_changes_only_on_matching_completed_or_unchanged_presentation() {
        let mut presenter = PresentedLed::new();
        let first = FrameToken {
            buffer: BufferId::First,
            sequence: 1,
        };
        let second = FrameToken {
            buffer: BufferId::Second,
            sequence: 2,
        };
        let warning = Some(Overlay::Critical(SensorId::Water, true));
        assert!(presenter.submit(first, warning));
        assert!(!presenter.submit(second, None));
        assert!(!presenter.complete(second));
        assert!(!presenter.unchanged(warning));
        assert_eq!(presenter.output(true), StatusLed::Green);
        assert!(presenter.complete(first));
        assert_eq!(presenter.output(true), StatusLed::Red);
        assert!(presenter.submit(second, Some(Overlay::Brightness(Brightness::Full))));
        assert!(!presenter.complete(first));
        assert_eq!(presenter.output(true), StatusLed::Red);
        assert!(presenter.complete(second));
        assert_eq!(presenter.output(true), StatusLed::Green);
        assert!(!presenter.unchanged(Some(Overlay::Critical(SensorId::Water, false))));
        let third = FrameToken {
            buffer: BufferId::First,
            sequence: 3,
        };
        assert!(presenter.submit(third, Some(Overlay::Critical(SensorId::Water, false))));
        assert!(presenter.complete(third));
        assert_eq!(presenter.output(true), StatusLed::Off);
    }

    /// Every channel's visible warning maps its committed blink phase to red/off without a green interval.
    ///
    /// # Panics
    /// Fails if a visible warning includes green or misses red and off phases.
    #[test]
    fn visible_warning_blinks_red_and_off_without_a_green_phase() {
        for sensor in SensorId::ALL {
            assert_eq!(
                StatusLed::for_overlay(Some(Overlay::Critical(sensor, true)), true),
                StatusLed::Red
            );
            assert_eq!(
                StatusLed::for_overlay(Some(Overlay::Critical(sensor, false)), true),
                StatusLed::Off
            );
        }
    }

    /// Default policy suppresses dashboard warning indication during button feedback, diagnostics and backlight-off.
    ///
    /// # Panics
    /// Fails if a hidden warning changes the normal output on a diagnostic or feedback frame.
    #[test]
    fn hidden_warnings_are_green_during_feedback_and_on_diagnostic_pages() {
        let mut model = AcquisitionModel::demo();
        for at in [0, 500, 1000] {
            assert!(model.ingest_batch([1.0, 140.0, 120.0, 130.0, 70.0, 1100.0, 11.0, 1.3], at));
        }
        let alerts = model.snapshot().alerts_at(1000);
        assert!(alerts.priority().is_some());
        for phase in [false, true] {
            for page in [Page::Debug, Page::Logs] {
                let visible = Overlay::for_page(page, None, alerts, phase);
                assert_eq!(StatusLed::for_overlay(visible, true), StatusLed::Green);
            }
            for feedback in [
                Overlay::Reset,
                Overlay::Fps(FpsMode::Average),
                Overlay::BoostUnit(true),
                Overlay::Brightness(Brightness::Full),
                Overlay::Brightness(Brightness::Dim),
                Overlay::Brightness(Brightness::Off),
            ] {
                let visible = Overlay::for_page(Page::Dashboard, Some(feedback), alerts, phase);
                assert_eq!(StatusLed::for_overlay(visible, true), StatusLed::Green);
            }
            let warning = Overlay::for_page(Page::Dashboard, None, alerts, phase);
            assert_eq!(StatusLed::for_overlay(warning, false), StatusLed::Green);
        }
    }

    /// Warning masks/run/event metadata change only with the matching newer completed frame token.
    ///
    /// # Panics
    /// Fails if queued warning metadata replaces the last completed state early.
    #[test]
    fn completed_warning_metadata_is_immutable_until_matching_transfer() {
        use dashboard_host_validation::status_led::{PresentedScene, PresentedWarning};
        let first = FrameToken {
            buffer: BufferId::First,
            sequence: 1,
        };
        let second = FrameToken {
            buffer: BufferId::Second,
            sequence: 2,
        };
        let mut old = PresentedScene::legacy(Some(Overlay::Critical(SensorId::Oil, true)));
        old.warning = PresentedWarning {
            rules: 1,
            event_serial: 4,
            run_id: 7,
        };
        let mut newer = old;
        newer.warning.event_serial = 5;
        let mut presented = PresentedLed::new();
        assert!(presented.submit(first, old));
        assert_eq!(presented.warning().rules, 0);
        assert!(!presented.complete(second));
        assert!(presented.complete(first));
        assert_eq!(presented.warning(), old.warning);
        assert!(!presented.unchanged(newer));
        assert!(presented.unchanged(old));
        assert!(presented.submit(second, newer));
        assert_eq!(presented.warning(), old.warning);
        assert!(!presented.complete(first));
        assert!(presented.complete(second));
        assert_eq!(presented.warning(), newer.warning);
        assert!(!presented.complete(second));
        assert!(!presented.submit(second, old));
        assert!(!presented.submit(first, old));
    }

    use dashboard_config::{Color, LedPatternKind, LedSettings};
    use dashboard_host_validation::status_led::{LedController, LedDuty, PresentedScene};

    /// Returns independent `red`, `green` and `blue` duties in hundredths of a percent; performs no validation.
    fn rgb(
        red: u16,
        green: u16,
        blue: u16,
    ) -> LedDuty {
        LedDuty { red, green, blue }
    }
    /// Returns normal-pattern duty from `settings` at `at` milliseconds after a fresh epoch at zero.
    ///
    /// # Panics
    /// Fails if the initial red, green or blue duty exceeds 100 percent.
    fn duty(
        settings: &LedSettings,
        at: u64,
    ) -> LedDuty {
        let mut controller = LedController::new();
        let initial = controller.update(settings, PresentedScene::EMPTY, true, 0, false);
        assert!(initial.red <= 10_000 && initial.green <= 10_000 && initial.blue <= 10_000);
        controller.update(settings, PresentedScene::EMPTY, true, at, false)
    }
    /// RGB565 scaling, percent brightness, blink edges and cubic breathe checkpoints have exact integer duties.
    ///
    /// # Errors
    /// Returns a rejected duty calculation, wrong primary channel, blink edge or breathe endpoint.
    #[test]
    fn configured_patterns_have_exact_endpoints_and_independent_channels() -> Result<(), String> {
        let mut settings = LedSettings::default();
        for (color, want) in [
            (0xF800, rgb(10000, 0, 0)),
            (0x07E0, rgb(0, 10000, 0)),
            (0x001F, rgb(0, 0, 10000)),
            (0xFFFF, rgb(10000, 10000, 10000)),
            (0, rgb(0, 0, 0)),
            (0x8410, rgb(5161, 5079, 5161)),
        ] {
            settings.normal.color = Color(color);
            check_eq!(duty(&settings, 0), want);
        }
        settings.normal.color = Color(0xFFFF);
        for (brightness, want) in [(0, 0), (1, 100), (50, 5000), (100, 10000)] {
            settings.normal.brightness_percent = brightness;
            check_eq!(duty(&settings, 0), rgb(want, want, want));
        }
        settings.normal.kind = LedPatternKind::Off;
        check_eq!(duty(&settings, 0), rgb(0, 0, 0));
        settings.normal.kind = LedPatternKind::Blink;
        for period in [200, 400, 10000] {
            for on in [10, 50, 90] {
                settings.normal.period_ms = period;
                settings.normal.on_percent = on;
                let edge = (u64::from(period) * u64::from(on)).checked_div(100).checked()?;
                check_eq!(duty(&settings, edge - 1), rgb(10000, 10000, 10000));
                check_eq!(duty(&settings, edge), rgb(0, 0, 0));
                check_eq!(duty(&settings, u64::from(period)), rgb(10000, 10000, 10000));
            }
        }
        settings.normal.kind = LedPatternKind::Breathe;
        settings.normal.period_ms = 400;
        for (at, want) in [
            (0, 0),
            (50, 1563),
            (100, 5000),
            (150, 8438),
            (200, 10000),
            (250, 8438),
            (300, 5000),
            (350, 1563),
            (400, 0),
        ] {
            check_eq!(duty(&settings, at), rgb(want, want, want));
        }
        Ok(())
    }
    /// Exhausts all policy flags/pages/feedback/backlight/eligibility combinations against an independent predicate.
    ///
    /// # Panics
    /// Fails if a background policy ignores a required switch.
    #[test]
    fn policy_matrix_requires_each_applicable_background_switch() {
        for bits in 0_i32..16_i32 {
            let settings = LedSettings {
                during_feedback: bits & 1_i32 != 0_i32,
                on_debug: (bits & 2_i32 != 0_i32).into(),
                on_logs: (bits & 4_i32 != 0_i32).into(),
                backlight_off: bits & 8_i32 != 0_i32,
                ..LedSettings::default()
            };
            for page in [Page::Dashboard, Page::Debug, Page::Logs] {
                for feedback in [false, true] {
                    for lit in [false, true] {
                        for eligible in [false, true] {
                            let scene = PresentedScene {
                                page,
                                eligible,
                                overlay: feedback.then_some(Overlay::Reset),
                                ..PresentedScene::EMPTY
                            };
                            let page_allowed = match page {
                                Page::Dashboard => !feedback || settings.during_feedback,
                                Page::Debug => settings.on_debug.enabled(),
                                Page::Logs => settings.on_logs.enabled(),
                            };
                            let warning = eligible && page_allowed && (lit || settings.backlight_off);
                            assert_eq!(
                                LedController::new().update(&settings, scene, lit, 0, false),
                                if warning { rgb(10000, 0, 0) } else { rgb(0, 10000, 0) },
                                "bits={bits} page={page:?} feedback={feedback} lit={lit} eligible={eligible}"
                            );
                        }
                    }
                }
            }
        }
    }
    /// A stray Dashboard popup cannot forge a warning or suppress a background blink on other pages.
    ///
    /// # Panics
    /// Fails if Debug or Logs adopts an unrelated popup phase or a missing qualification.
    #[test]
    fn background_pages_ignore_dashboard_phase_and_acknowledgment() {
        let settings = LedSettings {
            on_debug: true.into(),
            on_logs: true.into(),
            ..LedSettings::default()
        };
        for page in [Page::Debug, Page::Logs] {
            let mut scene = PresentedScene {
                page,
                overlay: Some(Overlay::Critical(SensorId::Oil, false)),
                ..PresentedScene::EMPTY
            };
            scene.warning.rules = 1;
            let mut controller = LedController::new();
            assert_eq!(controller.update(&settings, scene, true, 0, false), rgb(0, 10000, 0));
            scene.eligible = true;
            assert_eq!(controller.update(&settings, scene, true, 1, false), rgb(10000, 0, 0));
            scene.overlay = Some(Overlay::Critical(SensorId::Oil, true));
            assert_eq!(controller.update(&settings, scene, true, 201, false), rgb(0, 0, 0));
            let mut presented = PresentedLed::new();
            let token = FrameToken {
                sequence: 1,
                buffer: BufferId::First,
            };
            assert!(presented.submit(token, scene));
            assert!(presented.complete(token));
            assert_eq!(presented.warning().rules, 0);
            assert_eq!(presented.output(true), StatusLed::Green);
        }
    }

    /// Committed warning phases override elapsed blink; clock reversal retains output and explicit Off wins.
    ///
    /// # Panics
    /// Fails on a wrong committed phase, warning-off output or clock reversal response.
    #[test]
    fn committed_phase_warning_off_and_regressed_clock_preserve_policy() {
        let mut settings = LedSettings::default();
        let mut scene = PresentedScene {
            eligible: true,
            overlay: Some(Overlay::Critical(SensorId::Oil, false)),
            ..PresentedScene::EMPTY
        };
        let mut controller = LedController::new();
        assert_eq!(controller.update(&settings, scene, true, 100, false), rgb(0, 0, 0));
        assert_eq!(controller.update(&settings, scene, true, 600, false), rgb(0, 0, 0));
        scene.overlay = Some(Overlay::Critical(SensorId::Oil, true));
        assert_eq!(controller.update(&settings, scene, true, 600, false), rgb(10000, 0, 0));
        assert_eq!(
            controller.update(&settings, PresentedScene::EMPTY, true, 599, false),
            rgb(10000, 0, 0)
        );
        settings.warning.kind = LedPatternKind::Off;
        assert_eq!(controller.update(&settings, scene, true, 601, false), rgb(0, 0, 0));
        settings.warning.kind = LedPatternKind::Blink;
        settings.sync_warning_blink = false;
        assert_eq!(controller.update(&settings, scene, true, 700, false), rgb(0, 0, 0)); // epoch remained 100
        assert_eq!(controller.update(&settings, scene, true, 900, false), rgb(10000, 0, 0));
    }
    /// Dense/sparse updates agree near clock saturation; reduced motion holds breathing steady without disabling blink.
    ///
    /// # Panics
    /// Fails if cadence changes output or reduced motion suppresses explicit blinking.
    #[test]
    fn animation_is_cadence_independent_bounded_and_reduced_motion_only_stops_breathing() {
        let mut settings = LedSettings::default();
        settings.normal.kind = LedPatternKind::Breathe;
        let mut dense = LedController::new();
        let mut sparse = LedController::new();
        let start = u64::MAX - 10000;
        let initial = dense.update(&settings, PresentedScene::EMPTY, true, start, false);
        assert_eq!(
            sparse.update(&settings, PresentedScene::EMPTY, true, start, false),
            initial
        );
        for offset in 0..=10000 {
            let out = dense.update(&settings, PresentedScene::EMPTY, true, start + offset, false);
            assert!(out.green <= 10000);
            if offset.is_multiple_of(997) || offset == 10000 {
                assert_eq!(
                    out,
                    sparse.update(&settings, PresentedScene::EMPTY, true, start + offset, false)
                );
            }
        }
        assert_eq!(
            dense.update(&settings, PresentedScene::EMPTY, true, u64::MAX, true),
            rgb(0, 10000, 0)
        );
        settings.normal.kind = LedPatternKind::Blink;
        assert_eq!(
            dense.update(&settings, PresentedScene::EMPTY, true, u64::MAX, true),
            rgb(0, 10000, 0)
        );
        assert_eq!(duty(&settings, u64::MAX), rgb(0, 10000, 0));
    }

    /// Switching normal/warning selection restarts blink epochs; repeated identical selections retain them.
    ///
    /// # Panics
    /// Fails if repaint restarts blinking or a changed selection retains the prior phase.
    #[test]
    fn selection_changes_restart_blink_but_visible_phase_and_repaints_do_not() {
        let mut settings = LedSettings::default();
        settings.normal.kind = LedPatternKind::Blink;
        settings.sync_warning_blink = false;
        let warning = PresentedScene {
            eligible: true,
            ..PresentedScene::EMPTY
        };
        let mut controller = LedController::new();
        assert_eq!(
            controller.update(&settings, PresentedScene::EMPTY, true, 100, false),
            rgb(0, 10000, 0)
        );
        assert_eq!(
            controller.update(&settings, PresentedScene::EMPTY, true, 300, false),
            rgb(0, 0, 0)
        );
        assert_eq!(
            controller.update(&settings, warning, true, 350, false),
            rgb(10000, 0, 0)
        );
        assert_eq!(
            controller.update(&settings, warning, true, 549, false),
            rgb(10000, 0, 0)
        );
        assert_eq!(controller.update(&settings, warning, true, 550, false), rgb(0, 0, 0));
        assert_eq!(
            controller.update(&settings, PresentedScene::EMPTY, true, 600, false),
            rgb(0, 10000, 0)
        );
    }

    /// Odd and boundary breathe periods stay bounded, monotonic within each half and return to zero.
    ///
    /// # Panics
    /// Fails if duty reverses within a half-cycle, exceeds the ceiling or misses zero.
    #[test]
    fn breathe_extreme_and_odd_periods_are_bounded_and_monotonic_per_half() {
        let mut settings = LedSettings::default();
        settings.normal.kind = LedPatternKind::Breathe;
        for period in [200, 201, 9999, 10000] {
            settings.normal.period_ms = period;
            let mut previous = 0;
            for at in 0..=u64::from(period) >> 1_u8 {
                let out = duty(&settings, at).green;
                assert!(out >= previous && out <= 10000);
                previous = out;
            }
            assert_eq!(previous, if period == 201 { 9999 } else { 10000 });
            for at in (u64::from(period) >> 1_u8) + 1..=u64::from(period) {
                let out = duty(&settings, at).green;
                assert!(out <= previous);
                previous = out;
            }
            assert_eq!(previous, 0);
        }
    }

    /// Snoozed active rules still qualify LED status; stale data retains eligibility only through a latch.
    ///
    /// # Errors
    /// Returns invalid warning setup, acknowledgment failure or incorrect stale LED eligibility.
    #[test]
    fn completed_eligibility_retains_snoozed_active_but_expires_unlatched_stale_data() -> Result<(), String> {
        use dashboard_config::{ControlAction, WarningScope};
        use dashboard_host_validation::view_state::WarningPager;
        use dashboard_host_validation::warning_state::WarningCommand;
        for latch in [false, true] {
            let mut raw = dashboard_config::default_config();
            raw.widgets.truncate(1);
            raw.controls.screens[0].buttons[0].tap = ControlAction::AcknowledgeWarnings;
            raw.widgets.first_mut().checked()?.warning.enabled = true;
            raw.widgets.first_mut().checked()?.warning.trigger = 2.;
            raw.widgets.first_mut().checked()?.warning.clear = 1.;
            raw.widgets.first_mut().checked()?.warning.on_ms = 1;
            raw.widgets.first_mut().checked()?.warning.advanced.latch = latch;
            raw.widgets.first_mut().checked()?.warning.advanced.snooze_s = 5;
            raw.warnings.scope = WarningScope::CurrentView;
            let config = dashboard_config::validate(raw).checked()?;
            let mut model = AcquisitionModel::demo_configured(&config);
            for at in [0, 1] {
                check!(model.ingest_batch([3., 90., 95., 80., 30., 700., 13.8, 1.], at));
            }
            let snap = model.snapshot();
            let other = PresentedScene::capture(&config, &snap, Page::Dashboard, 2, None, 1);
            check!(!other.eligible);
            let mut pager = WarningPager::new();
            check_eq!(PresentedScene::paged(&config, &snap, 2, 1, true, &mut pager), other);
            let active = PresentedScene::paged(&config, &snap, 1, 1, true, &mut pager);
            check!(active.attention && active.eligible);
            check_eq!(active.warning.rules, 1);
            check_eq!(active.warning.event_serial, snap.warning_event_serial());
            check_eq!(active.warning.run_id, snap.warning_run_id().checked()?);
            check_eq!(active.overlay.checked()?.warning_phase(), Some(true));
            check_eq!(
                model
                    .apply_warning_command(
                        WarningCommand {
                            request_id: 1,
                            run_id: snap.warning_run_id().checked()?,
                            observed_event_serial: snap.warning_event_serial(),
                            rules: 1,
                        },
                        1,
                    )
                    .accepted,
                1
            );
            let snoozed = model.snapshot();
            let acknowledged = PresentedScene::capture(&config, &snoozed, Page::Dashboard, 1, None, 1);
            check_eq!(
                PresentedScene::paged(&config, &snoozed, 1, 1, false, &mut pager),
                acknowledged
            );
            check!(acknowledged.eligible);
            check!(!acknowledged.attention);
            check_eq!(
                LedController::new().update(&LedSettings::default(), acknowledged, true, 1, false),
                rgb(10000, 0, 0)
            );
            let stale = PresentedScene::capture(&config, &snoozed, Page::Dashboard, 1, None, 10000);
            let expired = PresentedScene::paged(&config, &snoozed, 1, 10000, true, &mut pager);
            check_eq!(expired.eligible, stale.eligible);
            check_eq!(expired.attention, stale.attention);
            check_eq!(expired.overlay.is_some(), stale.attention);
            let backwards = PresentedScene::paged(&config, &snap, 1, 1, true, &mut pager);
            check!(backwards.eligible && backwards.attention);
            check_eq!(backwards.warning.rules, 0);
            check!(backwards.overlay.is_none());
            // The shared contract retains a latch until cleared and acknowledged.
            check_eq!(stale.eligible, latch);
            check_eq!(
                LedController::new().update(&LedSettings::default(), stale, true, 10000, false),
                if latch { rgb(10000, 0, 0) } else { rgb(0, 10000, 0) }
            );
        }
        Ok(())
    }
    /// Reduced motion preserves an explicitly configured blink's off interval.
    ///
    /// # Panics
    /// Fails if reduced motion removes an explicitly configured dark interval.
    #[test]
    fn reduced_motion_keeps_explicit_blink_off_phase() {
        let mut settings = LedSettings::default();
        settings.normal.kind = LedPatternKind::Blink;
        let mut controller = LedController::new();
        assert_eq!(
            controller.update(&settings, PresentedScene::EMPTY, true, 0, true),
            rgb(0, 10_000, 0)
        );
        assert_eq!(
            controller.update(&settings, PresentedScene::EMPTY, true, 200, true),
            rgb(0, 0, 0)
        );
    }
}
