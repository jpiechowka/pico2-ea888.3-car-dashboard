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
//! Control-session action matrices, observation conservation and completed-frame shutdown/recovery fences.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Control-session action matrices, observation conservation and completed-frame shutdown/recovery fences.
    use dashboard_config::{ButtonId, ControlAction, ControlMap, ValidatedConfig};
    use dashboard_core::backlight::Brightness;
    use dashboard_core::control_session::{ControlEffects, ControlSession};
    use dashboard_core::controls::{ControlBatch, ControlEvent};
    use dashboard_core::display::pipeline::{BufferId, FrameToken};
    use dashboard_core::input_model::EncoderBatch;
    use dashboard_core::input_trace::Observation;
    use dashboard_core::logging::{Level, LogStore};
    use dashboard_core::pages::Page;
    use dashboard_core::popup::Popup;
    use dashboard_core::render::FpsMode;
    use embassy_sync::blocking_mutex::raw::NoopRawMutex;

    use super::checks::{Checked as _, check, check_eq};

    /// Returns validated stock settings; fails if the shared default becomes invalid.
    ///
    /// # Errors
    /// Returns an error for rejection of the shared default configuration.
    fn config() -> Result<ValidatedConfig, String> {
        dashboard_config::validate(dashboard_config::default_config()).checked()
    }

    /// Every acknowledgment feedback renders its exact label; pending/busy feedback persists while final results
    /// expire.
    ///
    /// # Errors
    /// Returns an error for a missing feedback label or incorrect pending or expiry state.
    #[test]
    fn every_warning_feedback_constructs_draws_and_expires_without_losing_its_meaning() -> Result<(), String> {
        use dashboard_core::dashboard::Overlay;
        use dashboard_core::display::St7789Renderer;
        use dashboard_core::warning_state::WarningFeedback;
        use dashboard_host_validation::AlignedFrame;
        for (feedback, expected, remains_pending) in [
            (WarningFeedback::Pending, "ACK PENDING", true),
            (WarningFeedback::Busy, "ACK BUSY / PENDING", true),
            (WarningFeedback::Accepted, "WARNINGS ACKED", false),
            (WarningFeedback::Partial, "PARTIAL ACK", false),
            (WarningFeedback::Rejected, "ACK REJECTED", false),
            (WarningFeedback::Unavailable, "NO SHOWN WARNINGS", false),
        ] {
            let settings = config()?;
            let mut controls = ControlSession::new(&settings, FpsMode::Off, false);
            controls.warning_feedback(feedback, 100);
            let overlay = controls.overlay(&settings).ok_or("feedback must be renderable")?;
            let Overlay::View(text) = overlay else {
                return Err("wrong feedback overlay".into());
            };
            check_eq!(text.as_str(), expected);
            let mut frame = AlignedFrame::boxed();
            overlay.draw(&mut St7789Renderer::new(&mut frame.0));
            check!(frame.0.iter().any(|byte| *byte != 0));
            controls.expire_feedback(3400);
            check_eq!(controls.overlay(&settings).is_some(), remains_pending);
        }
        Ok(())
    }
    /// Applies one button-A `action` to `session` under `settings` at `now` milliseconds with an empty log history.
    ///
    /// Returns resulting control effects; fails if fixture time cannot convert to microseconds or admission fails.
    ///
    /// # Errors
    /// Returns an error for a timestamp overflow or rejected button event.
    fn apply_action(
        session: &mut ControlSession,
        settings: &ValidatedConfig,
        action: ControlAction,
        now: u64,
    ) -> Result<ControlEffects, String> {
        let mut batch = ControlBatch::default();
        batch
            .actions
            .push(ControlEvent {
                button: ButtonId::AGp12,
                action,
                observation: Observation::new(now.checked_mul(1000).checked()?, now.checked_mul(1000).checked()?)
                    .checked()?,
            })
            .checked()?;
        Ok(session.apply(
            settings,
            &ControlMap::default(),
            batch,
            EncoderBatch::default(),
            &LogStore::<NoopRawMutex>::new(),
            now,
        ))
    }
    /// Protected recovery returns Debug to Dashboard/Full and clears feedback after a dimming action.
    ///
    /// # Errors
    /// Returns an error for an incorrect brightness step, recovery state or page round trip.
    #[test]
    fn brightness_recovery_and_round_trip() -> Result<(), String> {
        let settings = config()?;
        let mut session = ControlSession::new(&settings, FpsMode::Off, false);
        check!(
            apply_action(&mut session, &settings, ControlAction::CycleBrightness, 100)?
                .observations
                .is_some()
        );
        check_eq!(session.backlight().compare(), 5000);
        check!(
            apply_action(&mut session, &settings, ControlAction::NextScreen, 200)?
                .navigation
                .page
        );
        check_eq!(session.page(), Page::Debug);
        let batch = ControlBatch {
            recovery: Observation::new(300_000, 300_000),
            ..Default::default()
        };
        check!(
            session
                .apply(
                    &settings,
                    &ControlMap::default(),
                    batch,
                    EncoderBatch::default(),
                    &LogStore::<NoopRawMutex>::new(),
                    300
                )
                .recovered
        );
        check_eq!(session.page(), Page::Dashboard);
        check_eq!(session.backlight().compare(), 10000);
        check!(session.popup().is_none());
        Ok(())
    }
    /// Statistics-reset intent keeps its observation separate and displays feedback only after producer acknowledgment.
    ///
    /// # Errors
    /// Returns an error for a reset applied before acknowledgment or lost afterward.
    #[test]
    fn reset_waits_for_acknowledgment() -> Result<(), String> {
        let settings = config()?;
        let mut session = ControlSession::new(&settings, FpsMode::Off, false);
        let effect = apply_action(&mut session, &settings, ControlAction::ResetStatistics, 1)?;
        check!(effect.reset_requested);
        check!(effect.reset_observation.is_some());
        check!(effect.observations.is_none());
        check!(session.popup().is_none());
        session.statistics_acknowledged(2);
        check_eq!(session.popup(), Some(Popup::Reset(2)));
        Ok(())
    }

    /// Returns equal observed/accepted timestamps of `now` microseconds with `events` represented inputs; no
    /// validation.
    fn observation(
        now: u64,
        events: u32,
    ) -> Observation {
        Observation {
            observed_us: now,
            accepted_us: now,
            events,
        }
    }
    /// Returns validated stock settings plus empty view 9; fixture capacity/admission failure returns an error.
    ///
    /// # Errors
    /// Returns an error for a rejected name, view addition or two-view configuration.
    fn multi_config() -> Result<ValidatedConfig, String> {
        let mut settings = dashboard_config::default_config();
        settings
            .views
            .push(dashboard_config::View {
                id: 9,
                name: "Second".try_into().checked()?,
                orientation: None,
            })
            .checked()?;
        dashboard_config::validate(settings).checked()
    }

    /// Independently expected visible state, captured before applying one matrix action.
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct ExpectedState {
        /// Selected Dashboard/Debug/Logs screen.
        page: Page,
        /// Stable configured view ID, preserved across screen navigation.
        view: u8,
        /// Logical brightness including pending Off.
        brightness: Brightness,
        /// Actual PWM compare in 0..=10000, which can lag logical Off.
        compare: u16,
        /// Selected FPS text mode.
        fps: FpsMode,
        /// Physical boost-unit toggle, true for PSI.
        boost_psi: bool,
        /// Current timed feedback, or none.
        popup: Option<Popup>,
        /// Frozen log sequence anchor; none follows newest records.
        anchor: Option<u64>,
    }
    /// Returns validated views 1/9/12 for forward/backward wrapping; fixture admission failure returns an error.
    ///
    /// # Errors
    /// Returns an error for a rejected third view or invalid three-view configuration.
    fn matrix_config() -> Result<ValidatedConfig, String> {
        let mut settings = multi_config()?.config().clone();
        settings
            .views
            .push(dashboard_config::View {
                id: 12,
                name: "Third".try_into().checked()?,
                orientation: None,
            })
            .checked()?;
        dashboard_config::validate(settings).checked()
    }
    impl ExpectedState {
        /// Returns a nonmutating copy of all action-relevant visible state from `session`.
        fn capture(session: &ControlSession) -> Self {
            Self {
                page: session.page(),
                view: session.view_id(),
                brightness: session.backlight().brightness(),
                compare: session.backlight().compare(),
                fps: session.fps(),
                boost_psi: session.boost_psi(),
                popup: session.popup(),
                anchor: session.log_anchor(),
            }
        }
    }

    /// Seeds `session` under `settings` on `page`, with Debug at 95% or Logs anchored at 28.
    /// Returns the 30-entry log history used by actions; fails if baseline state differs.
    ///
    /// # Errors
    /// Returns an error for an incorrect Debug setting or Logs anchor before the action.
    fn matrix_setup(
        session: &mut ControlSession,
        settings: &ValidatedConfig,
        page: Page,
    ) -> Result<LogStore<NoopRawMutex>, String> {
        let logs = LogStore::<NoopRawMutex>::new();
        for i in 0..30 {
            logs.push(Level::Info, i, format_args!("entry"));
        }
        if page != Page::Dashboard {
            check!(
                apply_action(
                    session,
                    settings,
                    if page == Page::Debug {
                        ControlAction::Debug
                    } else {
                        ControlAction::Logs
                    },
                    0,
                )?
                .navigation
                .page
            );
        }
        if page == Page::Debug {
            check!(session.backlight_mut().encoder(Page::Debug, -1, 0, 0).motion_applied);
            check_eq!(session.backlight().compare(), 9725);
        }
        if page == Page::Logs {
            let effects = EncoderBatch {
                delta: -2,
                motion: Some(observation(0, 1)),
                ..Default::default()
            };
            check!(
                session
                    .apply(
                        settings,
                        &ControlMap::default(),
                        ControlBatch::default(),
                        effects,
                        &logs,
                        0
                    )
                    .observations
                    .is_some()
            );
            check_eq!(session.log_anchor(), Some(28));
        }
        check!(session.popup().is_none());
        Ok(logs)
    }

    /// Independent expected outcomes, including deliberate no-ops. Both matrices
    /// compare the entire state and every effect field against this action table.
    ///
    /// Checks resulting `session` and `effect` against `before` plus `action`; fails on any state/count/observation
    /// mismatch.
    ///
    /// # Errors
    /// Returns an error for a page, state, counter or observation differing from the action oracle.
    fn assert_action_result(
        session: &ControlSession,
        effect: &ControlEffects,
        before: ExpectedState,
        action: ControlAction,
    ) -> Result<(), String> {
        use ControlAction::*;

        let page = before.page;
        let compatible = match action {
            None | NextScreen | PreviousScreen | Dashboard | Debug | Logs => true,
            NextView | PreviousView | ToggleBoostUnits | CycleFps | ResetStatistics | CycleBrightness
            | AcknowledgeWarnings => page == Page::Dashboard,
            ToggleBacklight | BrightnessUp | BrightnessDown => page == Page::Debug,
            ScrollOlder | ScrollNewer | LogsLive => page == Page::Logs,
        };
        let mut expected = before;
        let mut flags = (false, false, false, false, false, false);
        let mut accepted = compatible;
        if compatible {
            match action {
                None => accepted = false,
                AcknowledgeWarnings => {}
                NextScreen | PreviousScreen | Dashboard | Debug | Logs => {
                    expected.page = navigation_target(page, action)?;
                    accepted = expected.page != page;
                    if accepted {
                        flags.0 = true;
                        expected.popup = Option::None;
                        expected.anchor = Option::None;
                    }
                }
                NextView | PreviousView => {
                    expected.view = if action == NextView { 9 } else { 12 };
                    expected.popup = Some(Popup::View(2000));
                    flags.1 = true;
                }
                ToggleBoostUnits => {
                    expected.boost_psi = true;
                    expected.popup = Some(Popup::BoostUnit(2000));
                    flags.2 = true;
                }
                CycleFps => {
                    expected.fps = FpsMode::Instant;
                    expected.popup = Some(Popup::Fps(2000));
                    flags.3 = true;
                }
                ResetStatistics => {
                    flags.5 = true;
                }
                CycleBrightness => {
                    expected.brightness = Brightness::Dim;
                    expected.compare = 5000;
                    expected.popup = Some(Popup::Brightness(2000, Brightness::Dim));
                }
                ToggleBacklight => {
                    expected.brightness = Brightness::Percent(0);
                    expected.popup = Some(Popup::Brightness(2000, Brightness::Percent(0)));
                }
                BrightnessUp => {
                    expected.brightness = Brightness::Percent(100);
                    expected.compare = 10000;
                    expected.popup = Some(Popup::Brightness(2000, Brightness::Percent(100)));
                }
                BrightnessDown => {
                    expected.brightness = Brightness::Percent(90);
                    expected.compare = 9450;
                    expected.popup = Some(Popup::Brightness(2000, Brightness::Percent(90)));
                }
                ScrollOlder => expected.anchor = Some(27),
                ScrollNewer => expected.anchor = Some(29),
                LogsLive => expected.anchor = Option::None,
            }
        }
        check_eq!(ExpectedState::capture(session), expected, "{page:?}/{action:?}");
        check_eq!(
            (
                effect.navigation.page,
                effect.navigation.view,
                effect.preferences.units,
                effect.preferences.fps,
                effect.recovered,
                effect.reset_requested
            ),
            flags,
            "flags {page:?}/{action:?}"
        );
        check_eq!(
            effect.acknowledge_requested,
            compatible && action == AcknowledgeWarnings
        );
        check_eq!(effect.ignored, u32::from(!accepted), "ignored {page:?}/{action:?}");
        let reset = accepted && action == ResetStatistics;
        check_eq!(
            effect.observations,
            (accepted && !reset).then_some(observation(2_000_000, 1)),
            "observations {page:?}/{action:?}"
        );
        check_eq!(
            effect.reset_observation,
            reset.then_some(observation(2_000_000, 1)),
            "reset {page:?}/{action:?}"
        );
        Ok(())
    }
    /// Exhausts every button action against all three pages, checking full state and independent effects/ignored
    /// counts.
    ///
    /// # Errors
    /// Returns an error for a compatible action rejected or an incompatible action applied.
    #[test]
    fn all_compatible_actions_and_invalid_page_pairs() -> Result<(), String> {
        use ControlAction::*;
        let actions = [
            None,
            NextScreen,
            PreviousScreen,
            Dashboard,
            Debug,
            Logs,
            NextView,
            PreviousView,
            ToggleBoostUnits,
            CycleFps,
            ResetStatistics,
            CycleBrightness,
            ToggleBacklight,
            BrightnessUp,
            BrightnessDown,
            ScrollOlder,
            ScrollNewer,
            LogsLive,
            AcknowledgeWarnings,
        ];
        for page in Page::ALL {
            for action in actions {
                let settings = matrix_config()?;
                let mut session = ControlSession::new(&settings, FpsMode::Off, false);
                let logs = matrix_setup(&mut session, &settings, page)?;
                let before = ExpectedState::capture(&session);
                let mut batch = ControlBatch::default();
                batch
                    .actions
                    .push(ControlEvent {
                        button: ButtonId::AGp12,
                        action,
                        observation: observation(2_000_000, 1),
                    })
                    .checked()?;
                let effect = session.apply(
                    &settings,
                    &ControlMap::default(),
                    batch,
                    EncoderBatch::default(),
                    &logs,
                    2000,
                );
                assert_action_result(&session, &effect, before, action)?;
            }
        }
        Ok(())
    }
    /// Unit/FPS changes and wrapped view selection survive a full screen round trip; view feedback expires at 1500ms.
    ///
    /// # Errors
    /// Returns an error for a default action or retained view differing from expectations.
    #[test]
    fn default_dashboard_actions_and_view_preservation() -> Result<(), String> {
        let settings = multi_config()?;
        let mut session = ControlSession::new(&settings, FpsMode::Off, false);
        check!(
            apply_action(&mut session, &settings, ControlAction::ToggleBoostUnits, 1)?
                .preferences
                .units
        );
        check!(session.boost_psi());
        check!(
            apply_action(&mut session, &settings, ControlAction::CycleFps, 2)?
                .preferences
                .fps
        );
        check_eq!(session.fps(), FpsMode::Instant);
        check!(
            apply_action(&mut session, &settings, ControlAction::PreviousView, 3)?
                .navigation
                .view
        );
        check_eq!(session.view_id(), 9);
        for time in 4..7 {
            check!(
                apply_action(&mut session, &settings, ControlAction::NextScreen, time)?
                    .navigation
                    .page
            );
        }
        check_eq!(session.page(), Page::Dashboard);
        check_eq!(session.view_id(), 9);
        check!(
            apply_action(&mut session, &settings, ControlAction::NextView, 7)?
                .navigation
                .view
        );
        check_eq!(session.view_id(), 1);
        session.expire_feedback(1507);
        check!(session.popup().is_none());
        Ok(())
    }
    /// Debug brightness saturates at 100%, decrements by 5% and toggles off/on after feedback expiry.
    ///
    /// # Errors
    /// Returns an error for an incorrect Debug toggle or saturation boundary.
    #[test]
    fn debug_defaults_saturate_and_toggle() -> Result<(), String> {
        let settings = config()?;
        let mut session = ControlSession::new(&settings, FpsMode::Off, false);
        check!(
            apply_action(&mut session, &settings, ControlAction::Debug, 1)?
                .navigation
                .page
        );
        check_eq!(
            apply_action(&mut session, &settings, ControlAction::BrightnessUp, 2)?.ignored,
            1
        );
        check_eq!(
            apply_action(&mut session, &settings, ControlAction::BrightnessDown, 3)?.ignored,
            0
        );
        check_eq!(session.backlight().brightness(), Brightness::Percent(95));
        check!(
            apply_action(&mut session, &settings, ControlAction::ToggleBacklight, 4)?
                .observations
                .is_some()
        );
        session.expire_feedback(1504);
        check_eq!(session.backlight().compare(), 0);
        check!(
            apply_action(&mut session, &settings, ControlAction::ToggleBacklight, 1505)?
                .observations
                .is_some()
        );
        check!(session.backlight().compare() != 0);
        Ok(())
    }
    /// Log actions ignore empty/no-op requests and move through actual sequence IDs before restoring live mode.
    ///
    /// # Errors
    /// Returns an error for a Logs action inconsistent with the actual retained entries.
    #[test]
    fn logs_actions_use_actual_history() -> Result<(), String> {
        let settings = config()?;
        let mut session = ControlSession::new(&settings, FpsMode::Off, false);
        let logs = LogStore::<NoopRawMutex>::new();
        check!(
            apply_action(&mut session, &settings, ControlAction::Logs, 0)?
                .navigation
                .page
        );
        let action = |target: &mut ControlSession, assigned, time| -> Result<ControlEffects, String> {
            let mut batch = ControlBatch::default();
            batch
                .actions
                .push(ControlEvent {
                    button: ButtonId::AGp12,
                    action: assigned,
                    observation: observation(time, 1),
                })
                .checked()?;
            Ok(target.apply(
                &settings,
                &ControlMap::default(),
                batch,
                EncoderBatch::default(),
                &logs,
                time,
            ))
        };
        check_eq!(action(&mut session, ControlAction::ScrollOlder, 1)?.ignored, 1);
        check_eq!(session.log_anchor(), None);
        for i in 0..30 {
            logs.push(Level::Info, i, format_args!("entry"));
        }
        check_eq!(action(&mut session, ControlAction::ScrollOlder, 2)?.ignored, 0);
        let anchor = session.log_anchor().checked()?;
        check!(
            action(&mut session, ControlAction::ScrollOlder, 3)?
                .observations
                .is_some()
        );
        check_eq!(session.log_anchor(), Some(anchor - 1));
        check!(
            action(&mut session, ControlAction::ScrollNewer, 4)?
                .observations
                .is_some()
        );
        check_eq!(session.log_anchor(), Some(anchor));
        check!(action(&mut session, ControlAction::LogsLive, 5)?.observations.is_some());
        check!(session.log_anchor().is_none());
        check_eq!(action(&mut session, ControlAction::LogsLive, 6)?.ignored, 1);
        Ok(())
    }
    /// A custom encoder page transition consumes one click and counts lower-priority button/motion/remaining clicks as
    /// ignored.
    ///
    /// # Errors
    /// Returns an error for motion or button input overriding the configured click transition.
    #[test]
    fn custom_click_transition_wins_over_motion_and_buttons() -> Result<(), String> {
        let settings = multi_config()?;
        let mut session = ControlSession::new(&settings, FpsMode::Off, false);
        let mut map = ControlMap::default();
        map.screens[0].encoder_click = ControlAction::Logs;
        let mut batch = ControlBatch::default();
        batch
            .actions
            .push(ControlEvent {
                button: ButtonId::AGp12,
                action: ControlAction::ToggleBoostUnits,
                observation: observation(1, 1),
            })
            .checked()?;
        let effects = EncoderBatch {
            delta: 1,
            presses: 8,
            motion: Some(observation(2, 1)),
            button: Some(observation(3, 8)),
        };
        let result = session.apply(&settings, &map, batch, effects, &LogStore::<NoopRawMutex>::new(), 1);
        check_eq!(session.page(), Page::Logs);
        check!(!session.boost_psi());
        check_eq!(session.view_id(), 1);
        check_eq!(result.observations.checked()?.events, 1);
        check_eq!(result.ignored, 9);
        Ok(())
    }
    /// Stable button identity order chooses navigation; navigating to the current page does not suppress a later
    /// brightness action.
    ///
    /// # Errors
    /// Returns an error for a button ordering mismatch or unexpected self-navigation effect.
    #[test]
    fn raw_button_order_and_self_navigation() -> Result<(), String> {
        let settings = config()?;
        let mut session = ControlSession::new(&settings, FpsMode::Off, false);
        let mut batch = ControlBatch::default();
        for (button, action) in [
            (ButtonId::YGp15, ControlAction::Logs),
            (ButtonId::AGp12, ControlAction::Debug),
        ] {
            batch
                .actions
                .push(ControlEvent {
                    button,
                    action,
                    observation: observation(1, 1),
                })
                .checked()?;
        }
        let result = session.apply(
            &settings,
            &ControlMap::default(),
            batch,
            EncoderBatch::default(),
            &LogStore::<NoopRawMutex>::new(),
            1,
        );
        check_eq!(session.page(), Page::Debug);
        check_eq!(result.ignored, 1);
        let mut second_press = ControlBatch::default();
        for (button, action) in [
            (ButtonId::AGp12, ControlAction::Debug),
            (ButtonId::BGp13, ControlAction::BrightnessDown),
        ] {
            second_press
                .actions
                .push(ControlEvent {
                    button,
                    action,
                    observation: observation(2, 1),
                })
                .checked()?;
        }
        let second_result = session.apply(
            &settings,
            &ControlMap::default(),
            second_press,
            EncoderBatch::default(),
            &LogStore::<NoopRawMutex>::new(),
            2,
        );
        check_eq!(second_result.ignored, 1);
        check_eq!(session.backlight().brightness(), Brightness::Percent(95));
        Ok(())
    }
    /// Reverse input arrival timestamps preserve the aggregate time span/count, with bounded maximum rotation/click
    /// work.
    ///
    /// # Errors
    /// Returns an error for a lost reverse-order observation or incorrect batch bound.
    #[test]
    fn reverse_timestamps_aggregate_without_loss_and_maximum_batch_is_bounded() -> Result<(), String> {
        let settings = multi_config()?;
        let mut session = ControlSession::new(&settings, FpsMode::Off, false);
        let effects = EncoderBatch {
            delta: 127,
            presses: 8,
            motion: Some(observation(50, 4)),
            button: Some(observation(10, 8)),
        };
        let result = session.apply(
            &settings,
            &ControlMap::default(),
            ControlBatch::default(),
            effects,
            &LogStore::<NoopRawMutex>::new(),
            1,
        );
        check_eq!(
            result.observations,
            Some(Observation {
                observed_us: 10,
                accepted_us: 50,
                events: 12
            })
        );
        check_eq!(session.view_id(), 9);
        check_eq!(session.backlight().brightness(), Brightness::Off);
        Ok(())
    }
    /// Invalid counts/timestamp intervals, regressed clocks and overflowing observation aggregation cannot execute
    /// actions.
    ///
    /// # Errors
    /// Returns an error for a state change after malformed, overflowing or regressed input.
    #[test]
    fn malformed_observations_overflow_and_time_regression_have_no_effect() -> Result<(), String> {
        let settings = multi_config()?;
        let mut session = ControlSession::new(&settings, FpsMode::Off, false);
        let effects = EncoderBatch {
            delta: i32::MAX,
            presses: u8::MAX,
            motion: Some(observation(1, 1)),
            button: Some(observation(1, 1)),
        };
        check_eq!(
            session
                .apply(
                    &settings,
                    &ControlMap::default(),
                    ControlBatch::default(),
                    effects,
                    &LogStore::<NoopRawMutex>::new(),
                    10
                )
                .ignored,
            256
        );
        check_eq!(
            apply_action(&mut session, &settings, ControlAction::ToggleBoostUnits, 9)?.ignored,
            1
        );
        check!(!session.boost_psi());
        let mut batch = ControlBatch::default();
        batch
            .actions
            .push(ControlEvent {
                button: ButtonId::AGp12,
                action: ControlAction::CycleFps,
                observation: Observation {
                    observed_us: 2,
                    accepted_us: 1,
                    events: 1,
                },
            })
            .checked()?;
        check_eq!(
            session
                .apply(
                    &settings,
                    &ControlMap::default(),
                    batch,
                    EncoderBatch::default(),
                    &LogStore::<NoopRawMutex>::new(),
                    11
                )
                .ignored,
            1
        );
        check_eq!(session.fps(), FpsMode::Off);
        let mut overflow_batch = ControlBatch::default();
        overflow_batch
            .actions
            .push(ControlEvent {
                button: ButtonId::AGp12,
                action: ControlAction::CycleFps,
                observation: observation(1, u32::MAX),
            })
            .checked()?;
        let rotation = EncoderBatch {
            delta: 1,
            motion: Some(observation(1, 1)),
            ..Default::default()
        };
        let applied_rotation = session.apply(
            &settings,
            &ControlMap::default(),
            overflow_batch,
            rotation,
            &LogStore::<NoopRawMutex>::new(),
            12,
        );
        check_eq!(applied_rotation.ignored, 1);
        check_eq!(session.view_id(), 1);
        Ok(())
    }
    /// Replacement feedback cancels pending Off; a late statistics acknowledgment on Debug produces no popup.
    ///
    /// # Errors
    /// Returns an error for incorrect interruption of pending shutdown or off-screen feedback.
    #[test]
    fn ordinary_feedback_interrupts_pending_off_and_ack_off_dashboard_is_quiet() -> Result<(), String> {
        let settings = config()?;
        let mut session = ControlSession::new(&settings, FpsMode::Off, false);
        check!(
            apply_action(&mut session, &settings, ControlAction::CycleBrightness, 1)?
                .observations
                .is_some()
        );
        check!(
            apply_action(&mut session, &settings, ControlAction::CycleBrightness, 2)?
                .observations
                .is_some()
        );
        check_eq!(session.backlight().brightness(), Brightness::Off);
        check!(
            apply_action(&mut session, &settings, ControlAction::CycleFps, 3)?
                .preferences
                .fps
        );
        check_eq!(session.backlight().compare(), 5000);
        check!(apply_action(&mut session, &settings, ControlAction::ResetStatistics, 4)?.reset_requested);
        check!(
            apply_action(&mut session, &settings, ControlAction::Debug, 5)?
                .navigation
                .page
        );
        session.statistics_acknowledged(6);
        check!(session.popup().is_none());
        Ok(())
    }

    /// Returns a buffer-A token with caller-selected `sequence`; does not enforce monotonicity or reserve a buffer.
    fn frame(sequence: u64) -> FrameToken {
        FrameToken {
            buffer: BufferId::First,
            sequence,
        }
    }
    /// Protected recovery cancels every shutdown phase on each screen, retains view/FPS/units and ignores late
    /// completions.
    ///
    /// # Errors
    /// Returns an error for a retained shutdown or lost preference after recovery.
    #[test]
    fn recovery_cancels_all_shutdown_phases_on_every_screen_and_retains_preferences() -> Result<(), String> {
        for page in Page::ALL {
            for phase in 0_i32..7_i32 {
                let settings = multi_config()?;
                let mut session = ControlSession::new(&settings, FpsMode::Combined, true);
                check!(
                    apply_action(&mut session, &settings, ControlAction::NextView, 0)?
                        .navigation
                        .view
                );
                if page != Page::Dashboard {
                    check!(
                        apply_action(
                            &mut session,
                            &settings,
                            if page == Page::Debug {
                                ControlAction::Debug
                            } else {
                                ControlAction::Logs
                            },
                            0,
                        )?
                        .navigation
                        .page
                    );
                }
                // Existing frame owner may complete a shutdown independently of the UI page.
                if phase > 0_i32 {
                    check!(
                        session
                            .backlight_mut()
                            .encoder(Page::Dashboard, 0, 1, 100)
                            .press_applied
                    );
                }
                if phase > 1_i32 {
                    check!(
                        session
                            .backlight_mut()
                            .encoder(Page::Dashboard, 0, 1, 100)
                            .press_applied
                    );
                }
                if phase > 2_i32 {
                    session.backlight_mut().frame_submitted(frame(1));
                }
                if phase > 3_i32 {
                    session.backlight_mut().frame_completed(frame(1), 100);
                    let popup = Popup::Brightness(100, Brightness::Off);
                    check!(session.backlight_mut().expire_popup(popup, 2100));
                }
                if phase > 4_i32 {
                    session.backlight_mut().frame_submitted(frame(2));
                }
                if phase > 5_i32 {
                    session.backlight_mut().frame_completed(frame(2), 2150);
                }
                let batch = ControlBatch {
                    recovery: Some(observation(2_200_000, 1)),
                    ..Default::default()
                };
                let effect = session.apply(
                    &settings,
                    &ControlMap::default(),
                    batch,
                    EncoderBatch {
                        delta: 1,
                        presses: 1,
                        motion: Some(observation(1, 1)),
                        button: Some(observation(1, 1)),
                    },
                    &LogStore::<NoopRawMutex>::new(),
                    2200,
                );
                check!(effect.recovered);
                check_eq!(effect.ignored, 2);
                check_eq!(session.page(), Page::Dashboard);
                check_eq!(session.view_id(), 9);
                check_eq!(session.fps(), FpsMode::Combined);
                check!(session.boost_psi());
                check!(session.popup().is_none());
                check!(session.log_anchor().is_none());
                session.backlight_mut().frame_completed(frame(1), 2300);
                session.backlight_mut().frame_completed(frame(2), 2300);
                session.backlight_mut().frame_unchanged(2300);
                check_eq!(session.backlight().compare(), 10000);
            }
        }
        Ok(())
    }
    /// Off waits two seconds from feedback completion and then the exact clear-frame completion before zero duty.
    ///
    /// # Errors
    /// Returns an error for shutdown before both feedback and clear frame acknowledgments.
    #[test]
    fn off_requires_completed_feedback_then_completed_clear() -> Result<(), String> {
        let settings = config()?;
        let mut session = ControlSession::new(&settings, FpsMode::Off, false);
        check!(
            apply_action(&mut session, &settings, ControlAction::CycleBrightness, 100)?
                .observations
                .is_some()
        );
        check!(
            apply_action(&mut session, &settings, ControlAction::CycleBrightness, 100)?
                .observations
                .is_some()
        );
        session.expire_feedback(4000);
        check!(session.popup().is_some());
        check_eq!(session.backlight().compare(), 5000);
        session.backlight_mut().frame_submitted(frame(1));
        session.backlight_mut().frame_completed(frame(1), 4500);
        session.expire_feedback(6499);
        check!(session.popup().is_some());
        session.expire_feedback(6500);
        check!(session.popup().is_none());
        check_eq!(session.backlight().compare(), 5000);
        session.backlight_mut().frame_submitted(frame(2));
        session.backlight_mut().frame_completed(frame(1), 6501);
        check_eq!(session.backlight().compare(), 5000);
        session.backlight_mut().frame_completed(frame(2), 6502);
        check_eq!(session.backlight().compare(), 0);
        Ok(())
    }
    /// One-view navigation and disabled bindings consume no actions and account for every ignored input event.
    ///
    /// # Errors
    /// Returns an error for an action caused by a single-view rotation or disabled binding.
    #[test]
    fn single_view_and_none_bindings_are_ignored() -> Result<(), String> {
        let settings = config()?;
        let mut session = ControlSession::new(&settings, FpsMode::Off, false);
        check_eq!(
            apply_action(&mut session, &settings, ControlAction::NextView, 1)?.ignored,
            1
        );
        check_eq!(
            apply_action(&mut session, &settings, ControlAction::None, 2)?.ignored,
            1
        );
        let mut map = ControlMap::default();
        map.screens[0].encoder_rotation = dashboard_config::RotationAction::None;
        map.screens[0].encoder_click = ControlAction::None;
        let effects = EncoderBatch {
            delta: 128,
            presses: 8,
            motion: Some(observation(1, 4)),
            button: Some(observation(1, 8)),
        };
        check_eq!(
            session
                .apply(
                    &settings,
                    &map,
                    ControlBatch::default(),
                    effects,
                    &LogStore::<NoopRawMutex>::new(),
                    3
                )
                .ignored,
            12
        );
        Ok(())
    }

    /// Encoder mappings obey the full page/action oracle; brightness saturation accepts only the first effective click.
    ///
    /// # Errors
    /// Returns an error for an incorrect encoder action, page restriction or click count.
    #[test]
    fn encoder_custom_actions_respect_every_page_pair_and_count_saturated_clicks() -> Result<(), String> {
        use ControlAction::*;
        let actions = [
            None,
            NextScreen,
            PreviousScreen,
            Dashboard,
            Debug,
            Logs,
            NextView,
            PreviousView,
            ToggleBoostUnits,
            CycleFps,
            ResetStatistics,
            CycleBrightness,
            ToggleBacklight,
            BrightnessUp,
            BrightnessDown,
            ScrollOlder,
            ScrollNewer,
            LogsLive,
            AcknowledgeWarnings,
        ];
        for page in Page::ALL {
            for action in actions {
                let settings = matrix_config()?;
                let mut session = ControlSession::new(&settings, FpsMode::Off, false);
                let logs = matrix_setup(&mut session, &settings, page)?;
                let before = ExpectedState::capture(&session);
                let mut map = ControlMap::default();
                map.screens.get_mut(page.index()).checked()?.encoder_click = action;
                let effect = session.apply(
                    &settings,
                    &map,
                    ControlBatch::default(),
                    EncoderBatch {
                        presses: 1,
                        button: Some(observation(2_000_000, 1)),
                        ..Default::default()
                    },
                    &logs,
                    2000,
                );
                assert_action_result(&session, &effect, before, action)?;
            }
        }
        let settings = config()?;
        let mut session = ControlSession::new(&settings, FpsMode::Off, false);
        check!(apply_action(&mut session, &settings, Debug, 0)?.navigation.page);
        check!(
            apply_action(&mut session, &settings, BrightnessDown, 0)?
                .observations
                .is_some()
        );
        let mut map = ControlMap::default();
        map.screens[1].encoder_click = BrightnessUp;
        let effects = EncoderBatch {
            presses: 8,
            button: Some(observation(1, 8)),
            ..Default::default()
        };
        let effect = session.apply(
            &settings,
            &map,
            ControlBatch::default(),
            effects,
            &LogStore::<NoopRawMutex>::new(),
            1,
        );
        check_eq!(effect.ignored, 7);
        check_eq!(effect.observations.checked()?.events, 1);
        check_eq!(session.backlight().compare(), 10000);
        Ok(())
    }
    /// Missing or count-mismatched encoder observations preserve state and account for all supplied events as ignored.
    ///
    /// # Errors
    /// Returns an error for invalid encoder metadata triggering an action or escaping the count.
    #[test]
    fn missing_and_mismatched_encoder_metadata_are_counted_without_execution() -> Result<(), String> {
        let settings = multi_config()?;
        let mut session = ControlSession::new(&settings, FpsMode::Off, false);
        for effects in [
            EncoderBatch {
                delta: 1,
                presses: 2,
                ..Default::default()
            },
            EncoderBatch {
                presses: 2,
                button: Some(observation(1, 1)),
                ..Default::default()
            },
        ] {
            let effect = session.apply(
                &settings,
                &ControlMap::default(),
                ControlBatch::default(),
                effects,
                &LogStore::<NoopRawMutex>::new(),
                1,
            );
            check_eq!(effect.ignored, if effects.delta == 0_i32 { 2 } else { 3 });
            check!(effect.observations.is_none());
            check_eq!(session.view_id(), 1);
            check_eq!(session.backlight().compare(), 10000);
        }
        Ok(())
    }

    /// Future input timestamps and millisecond-to-microsecond overflow reject even protected recovery without mutation.
    ///
    /// # Errors
    /// Returns an error for a future or overflowing observation admitted as valid.
    #[test]
    fn future_observations_and_consumption_overflow_fail_closed() -> Result<(), String> {
        let settings = multi_config()?;
        let mut session = ControlSession::new(&settings, FpsMode::Off, false);
        let mut batch = ControlBatch {
            recovery: Some(observation(2000, 1)),
            ..Default::default()
        };
        batch
            .actions
            .push(ControlEvent {
                button: ButtonId::YGp15,
                action: ControlAction::Debug,
                observation: observation(2000, 1),
            })
            .checked()?;
        let effects = EncoderBatch {
            delta: 1,
            presses: 1,
            motion: Some(observation(2000, 1)),
            button: Some(observation(2000, 1)),
        };
        let result = session.apply(
            &settings,
            &ControlMap::default(),
            batch,
            effects,
            &LogStore::<NoopRawMutex>::new(),
            1,
        );
        check_eq!(result.ignored, 4);
        check!(!result.recovered);
        check_eq!(session.page(), Page::Dashboard);
        check_eq!(session.view_id(), 1);
        check_eq!(session.backlight().compare(), 10000);
        let overflow_batch = ControlBatch {
            recovery: Some(observation(1, 1)),
            ..Default::default()
        };
        let overflow_result = session.apply(
            &settings,
            &ControlMap::default(),
            overflow_batch,
            EncoderBatch::default(),
            &LogStore::<NoopRawMutex>::new(),
            u64::MAX,
        );
        check_eq!(overflow_result.ignored, 1);
        check!(!overflow_result.recovered);
        Ok(())
    }

    /// Recovery with maximum event count still counts independently discarded motion without saturated-total
    /// subtraction.
    ///
    /// # Errors
    /// Returns an error for a discarded event incorrectly reducing a saturated count.
    #[test]
    fn priority_discard_counts_do_not_subtract_from_a_saturated_total() -> Result<(), String> {
        let settings = config()?;
        let mut session = ControlSession::new(&settings, FpsMode::Off, false);
        let batch = ControlBatch {
            recovery: Some(observation(1, u32::MAX)),
            ..Default::default()
        };
        let effects = EncoderBatch {
            delta: 1,
            motion: Some(observation(1, 1)),
            ..Default::default()
        };
        let effect = session.apply(
            &settings,
            &ControlMap::default(),
            batch,
            effects,
            &LogStore::<NoopRawMutex>::new(),
            1,
        );
        check_eq!(effect.ignored, 1);
        check_eq!(effect.observations.checked()?.events, u32::MAX);
        Ok(())
    }

    /// Submillisecond timestamps inside the current clock bucket remain valid for ordinary inputs and recovery.
    ///
    /// # Errors
    /// Returns an error for a current-bucket observation or recovery incorrectly rejected.
    #[test]
    fn observations_in_current_millisecond_bucket_are_accepted_including_recovery() -> Result<(), String> {
        let settings = multi_config()?;
        let mut session = ControlSession::new(&settings, FpsMode::Off, false);
        let mut batch = ControlBatch::default();
        batch
            .actions
            .push(ControlEvent {
                button: ButtonId::AGp12,
                action: ControlAction::ToggleBoostUnits,
                observation: observation(1_200_999, 1),
            })
            .checked()?;
        let effects = EncoderBatch {
            delta: 1,
            presses: 1,
            motion: Some(observation(1_200_999, 1)),
            button: Some(observation(1_200_999, 1)),
        };
        let effect = session.apply(
            &settings,
            &ControlMap::default(),
            batch,
            effects,
            &LogStore::<NoopRawMutex>::new(),
            1200,
        );
        check_eq!(effect.ignored, 0);
        check_eq!(effect.observations.checked()?.events, 3);
        check!(session.boost_psi());
        check_eq!(session.view_id(), 9);
        check_eq!(session.backlight().compare(), 5000);
        let recovery = ControlBatch {
            recovery: Some(observation(1_200_999, 1)),
            ..Default::default()
        };
        let recovery_result = session.apply(
            &settings,
            &ControlMap::default(),
            recovery,
            EncoderBatch::default(),
            &LogStore::<NoopRawMutex>::new(),
            1200,
        );
        check!(recovery_result.recovered);
        check_eq!(recovery_result.ignored, 0);
        check_eq!(session.backlight().compare(), 10000);
        check_eq!(session.view_id(), 9);
        Ok(())
    }

    /// Acknowledge emits intent/observation without implying producer success or creating a pending statistics reset.
    ///
    /// # Errors
    /// Returns an error for acknowledgment claiming success or resetting statistics before a reply.
    #[test]
    fn acknowledge_emits_intent_without_success_or_statistics_reset() -> Result<(), String> {
        let settings = config()?;
        let mut session = ControlSession::new(&settings, FpsMode::Off, false);
        let effect = apply_action(&mut session, &settings, ControlAction::AcknowledgeWarnings, 1)?;
        check_eq!(effect.ignored, 0);
        check!(effect.acknowledge_requested);
        check!(!effect.reset_requested);
        check!(effect.observations.is_some());
        session.statistics_acknowledged(2);
        check!(session.popup().is_none());
        Ok(())
    }

    /// Pending/busy warning feedback has no timer expiry; a final result expires and cannot confirm statistics reset.
    ///
    /// # Errors
    /// Returns an error for premature warning confirmation or a spurious reset acknowledgment.
    #[test]
    fn warning_feedback_remains_pending_until_result_and_never_confirms_reset() -> Result<(), String> {
        use dashboard_host_validation::popup::Popup;
        use dashboard_host_validation::warning_state::WarningFeedback;
        let settings = config()?;
        let mut session = ControlSession::new(&settings, FpsMode::Off, false);
        session.warning_feedback(WarningFeedback::Pending, 1);
        session.expire_feedback(10000);
        check!(matches!(
            session.popup(),
            Some(Popup::Warnings(_, WarningFeedback::Pending))
        ));
        session.warning_feedback(WarningFeedback::Busy, 10001);
        session.expire_feedback(20000);
        check!(matches!(
            session.popup(),
            Some(Popup::Warnings(_, WarningFeedback::Busy))
        ));
        session.warning_feedback(WarningFeedback::Accepted, 20001);
        check!(matches!(
            session.popup(),
            Some(Popup::Warnings(_, WarningFeedback::Accepted))
        ));
        session.expire_feedback(23001);
        check!(session.popup().is_none());
        session.statistics_acknowledged(23002);
        check!(session.popup().is_none());
        Ok(())
    }

    /// Replacing two views with the stock one cannot render the absent view's stale label.
    ///
    /// # Errors
    /// Returns an invalid fixture, unexpected selection or incorrect feedback.
    #[test]
    fn view_feedback_does_not_panic_or_relabel_an_absent_view() -> Result<(), String> {
        let two = multi_config()?;
        let mut session = ControlSession::new(&two, FpsMode::Off, false);
        check!(
            apply_action(&mut session, &two, ControlAction::NextView, 1)?
                .navigation
                .view,
            "select second"
        );
        check_eq!(session.view_id(), 9, "retain selected view identity");
        check_eq!(session.overlay(&config()?), None, "no label for the missing view");
        check!(
            session.overlay(&two).is_some(),
            "original configuration still resolves the view"
        );
        Ok(())
    }

    /// Return the expected destination of navigation `action` from `page`.
    ///
    /// # Errors
    /// Returns an error when the action matrix incorrectly classifies a non-navigation action.
    fn navigation_target(
        page: Page,
        action: ControlAction,
    ) -> Result<Page, String> {
        use ControlAction::*;
        match action {
            NextScreen => {
                Ok(match page {
                    Page::Dashboard => Page::Debug,
                    Page::Debug => Page::Logs,
                    Page::Logs => Page::Dashboard,
                })
            }
            PreviousScreen => {
                Ok(match page {
                    Page::Dashboard => Page::Logs,
                    Page::Debug => Page::Dashboard,
                    Page::Logs => Page::Debug,
                })
            }
            Dashboard => Ok(Page::Dashboard),
            Debug => Ok(Page::Debug),
            Logs => Ok(Page::Logs),
            None | NextView | PreviousView | ToggleBoostUnits | CycleFps | ResetStatistics | CycleBrightness
            | ToggleBacklight | BrightnessUp | BrightnessDown | ScrollOlder | ScrollNewer | LogsLive
            | AcknowledgeWarnings => Err(format!("non-navigation action {action:?}")),
        }
    }
}
