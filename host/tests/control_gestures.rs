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
//! Debounced tap/hold qualification, page-transition fencing and protected recovery priority.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Debounced tap/hold qualification, page-transition fencing and protected recovery priority.
    use dashboard_host_validation::controls::{ControlBatch, ControlGestures};
    use dashboard_host_validation::view_config::{ControlAction as Action, ControlMap, ControlPage as Page};

    use super::checks::{Checked as _, check, check_eq};

    /// A/B/X/Y sampled released levels.
    const RELEASED: [bool; 4] = [false; 4];
    /// Only A is physically held.
    const HELD_A: [bool; 4] = [true, false, false, false];
    /// Only the protected recovery button Y is held.
    const HELD_Y: [bool; 4] = [false, false, false, true];

    /// A short release bounce across navigation cannot rearm Y held since boot.
    ///
    /// # Errors
    /// Returns an error for boot-held recovery rearmed by a bouncing release.
    #[test]
    fn page_change_release_bounce_cannot_rearm_boot_held_y() -> Result<(), String> {
        page_change_bounce_trace(HELD_Y, true)?;
        Ok(())
    }

    /// A short release bounce cannot turn an old page's held A into a new page action.
    ///
    /// # Errors
    /// Returns an error for an old-page key rearmed by a bouncing release.
    #[test]
    fn page_change_release_bounce_cannot_rearm_old_screen_ordinary_key() -> Result<(), String> {
        page_change_bounce_trace(HELD_A, false)?;
        Ok(())
    }

    /// Navigation preserves pending release qualification so a later stable press can arm normally.
    ///
    /// # Errors
    /// Returns an error for a page change that loses pending release qualification.
    #[test]
    fn page_change_preserves_pending_release_qualification_before_a_debounced_press() -> Result<(), String> {
        let map = ControlMap::default();
        let mut gestures = ControlGestures::new();
        assert_quiet_trace(&mut gestures, &map, Page::Dashboard, &[(0, RELEASED), (100, HELD_A)])?;
        assert_quiet_trace(
            &mut gestures,
            &map,
            Page::Debug,
            &[(110, RELEASED), (160, RELEASED), (200, HELD_A), (250, HELD_A)],
        )?;
        check_eq!(
            gestures
                .update(&map, Page::Debug, HELD_A, 1000)
                .actions
                .first()
                .checked()?
                .action,
            Action::BrightnessDown
        );
        Ok(())
    }

    /// Exercises `levels` across navigation, requiring stable release before rearming.
    ///
    /// `boot_held` selects boot-held Y recovery versus an already qualified ordinary key.
    /// Fails if bounce produces an action or the subsequent legitimate hold fails.
    ///
    /// # Errors
    /// Returns an error for a spurious bounce action or lost subsequent hold.
    fn page_change_bounce_trace(
        levels: [bool; 4],
        boot_held: bool,
    ) -> Result<(), String> {
        let map = ControlMap::default();
        let mut gestures = ControlGestures::new();
        if boot_held {
            check!(gestures.update(&map, Page::Dashboard, levels, 0).actions.is_empty());
        } else {
            assert_quiet_trace(
                &mut gestures,
                &map,
                Page::Dashboard,
                &[(0, RELEASED), (10, levels), (60, levels)],
            )?;
        }
        let samples = [
            (100, RELEASED),
            (110, levels),
            (160, levels),
            (2110, levels),
            (2200, RELEASED),
            (2250, RELEASED),
        ];
        for observed in trace(&mut gestures, &map, Page::Debug, &samples) {
            check!(
                observed.actions.is_empty(),
                "a 10 ms released bounce must not arm a new-screen action"
            );
            check!(
                observed.recovery.is_none(),
                "a 10 ms released bounce must not arm recovery"
            );
        }
        assert_quiet_trace(&mut gestures, &map, Page::Debug, &[(2300, levels), (2350, levels)])?;
        let threshold = if boot_held { 4300 } else { 3100 };
        let batch = gestures.update(&map, Page::Debug, levels, threshold);
        if boot_held {
            check!(batch.recovery.is_some());
        } else {
            check_eq!(batch.actions.first().checked()?.action, Action::BrightnessDown);
        }
        Ok(())
    }

    /// Feed timestamped `samples` in milliseconds to `gestures` with the fixed
    /// `map` and `page`. Debounce and arming may advance without dispatch.
    ///
    /// # Errors
    /// Returns an error for a sampled action or recovery.
    fn assert_quiet_trace(
        gestures: &mut ControlGestures,
        map: &ControlMap,
        page: Page,
        samples: &[(u64, [bool; 4])],
    ) -> Result<(), String> {
        for &(now, levels) in samples {
            let batch = gestures.update(map, page, levels, now);
            check!(
                batch.actions.is_empty() && batch.recovery.is_none(),
                "unexpected dispatch at {now} ms: {batch:?}"
            );
        }
        Ok(())
    }

    /// Applies timestamped `samples` (milliseconds, A/B/X/Y pressed levels) to mutable `gestures`.
    /// Returns every batch in input order using fixed `map` and `page`, retaining gesture state between samples.
    fn trace(
        gestures: &mut ControlGestures,
        map: &ControlMap,
        page: Page,
        samples: &[(u64, [bool; 4])],
    ) -> Vec<ControlBatch> {
        samples
            .iter()
            .map(|&(time, levels)| gestures.update(map, page, levels, time))
            .collect()
    }

    /// Default A hold and protected Y recovery fire at exact deadlines measured from first observation.
    ///
    /// # Errors
    /// Returns an error for a default hold or recovery firing at the wrong instant.
    #[test]
    fn exact_default_hold_and_y_recovery_deadlines() -> Result<(), String> {
        for (levels, threshold) in [(HELD_A, 900), (HELD_Y, 2100)] {
            let map = ControlMap::default();
            let mut gestures = ControlGestures::new();
            for observed in trace(
                &mut gestures,
                &map,
                Page::Dashboard,
                &[(0, RELEASED), (100, levels), (150, levels), (threshold - 1, levels)],
            ) {
                check!(observed.actions.is_empty() && observed.recovery.is_none());
            }
            let batch = gestures.update(&map, Page::Dashboard, levels, threshold);
            let observation = if levels == HELD_Y {
                batch.recovery.checked()?
            } else {
                check_eq!(batch.actions.first().checked()?.action, Action::PreviousView);
                batch.actions.first().checked()?.observation
            };
            check_eq!(observation.observed_us, 100_000);
            check_eq!(observation.accepted_us, threshold * 1000);
            check_eq!(observation.events, 1);
        }
        Ok(())
    }

    /// All action/page/tap/hold combinations dispatch allowed actions and count incompatible ones as discarded.
    ///
    /// # Errors
    /// Returns an error for an incorrect tap or hold action for the configured binding.
    #[test]
    fn every_compatible_action_is_dispatched_for_tap_and_hold() -> Result<(), String> {
        let actions = [
            Action::None,
            Action::NextScreen,
            Action::PreviousScreen,
            Action::Dashboard,
            Action::Debug,
            Action::Logs,
            Action::NextView,
            Action::PreviousView,
            Action::ToggleBoostUnits,
            Action::CycleFps,
            Action::ResetStatistics,
            Action::CycleBrightness,
            Action::ToggleBacklight,
            Action::BrightnessUp,
            Action::BrightnessDown,
            Action::ScrollOlder,
            Action::ScrollNewer,
            Action::LogsLive,
            Action::AcknowledgeWarnings,
        ];
        for page in Page::ALL {
            for action in actions {
                for hold in [false, true] {
                    let mut map = ControlMap::default();
                    map.screens.get_mut(page.index()).checked()?.buttons[0].tap =
                        if hold { Action::None } else { action };
                    map.screens.get_mut(page.index()).checked()?.buttons[0].hold =
                        if hold { action } else { Action::None };
                    let mut gestures = ControlGestures::new();
                    assert_quiet_trace(
                        &mut gestures,
                        &map,
                        page,
                        &[(0, RELEASED), (100, HELD_A), (150, HELD_A)],
                    )?;
                    let batch = if hold {
                        gestures.update(&map, page, HELD_A, 900)
                    } else {
                        check!(gestures.update(&map, page, RELEASED, 200).actions.is_empty());
                        gestures.update(&map, page, RELEASED, 250)
                    };
                    if action == Action::None {
                        check!(batch.actions.is_empty());
                        check_eq!(batch.discarded, 0);
                    } else if action.allowed_on(page) {
                        check_eq!(batch.actions.first().checked()?.action, action);
                        check_eq!(batch.discarded, 0);
                    } else {
                        check!(batch.actions.is_empty());
                        check_eq!(batch.discarded, 1);
                    }
                }
            }
        }
        Ok(())
    }

    /// Bounce, duplicate timestamps and clock reversal cannot advance a gesture or duplicate its action.
    ///
    /// # Errors
    /// Returns an error for a gesture advanced by bounce, repeated time or clock reversal.
    #[test]
    fn candidate_bounce_same_timestamp_and_regression_do_not_advance_gestures() -> Result<(), String> {
        let map = ControlMap::default();
        let mut gestures = ControlGestures::new();
        let batches = trace(
            &mut gestures,
            &map,
            Page::Dashboard,
            &[
                (0, RELEASED),
                (100, HELD_A),
                (100, HELD_A),
                (120, RELEASED),
                (130, HELD_A),
                (179, HELD_A),
                (180, HELD_A),
                (200, RELEASED),
                (220, HELD_A),
                (100, RELEASED),
                (250, HELD_A),
                (929, HELD_A),
            ],
        );
        check!(batches.iter().all(|batch| batch.actions.is_empty()));
        let batch = gestures.update(&map, Page::Dashboard, HELD_A, 930);
        check_eq!(batch.actions.first().checked()?.observation.observed_us, 130_000);
        check_eq!(batch.actions.first().checked()?.action, Action::PreviousView);
        check!(gestures.update(&map, Page::Dashboard, HELD_A, 930).actions.is_empty());
        Ok(())
    }

    /// Release observed before hold threshold remains a tap even when release debounce finishes afterward.
    ///
    /// # Errors
    /// Returns an error for a tap converted to a hold during release debounce.
    #[test]
    fn release_before_threshold_debounced_after_threshold_remains_a_tap() -> Result<(), String> {
        let map = ControlMap::default();
        let mut gestures = ControlGestures::new();
        assert_quiet_trace(
            &mut gestures,
            &map,
            Page::Dashboard,
            &[(0, RELEASED), (100, HELD_A), (150, HELD_A), (899, RELEASED)],
        )?;
        let batch = gestures.update(&map, Page::Dashboard, RELEASED, 949);
        check_eq!(batch.actions.first().checked()?.action, Action::ToggleBoostUnits);
        Ok(())
    }

    /// Protected recovery overrides simultaneous ordinary actions and requires their release before rearming.
    ///
    /// # Errors
    /// Returns an error for recovery losing priority or leaving another held key armed.
    #[test]
    fn recovery_overrides_simultaneous_units_reset_and_disarms_other_held_keys() -> Result<(), String> {
        let mut map = ControlMap::default();
        map.screens[0].buttons[0].hold = Action::ToggleBoostUnits;
        map.screens[0].buttons[1].hold = Action::ResetStatistics;
        map.screens[0].buttons[3].hold = Action::Logs; // raw corruption cannot replace recovery
        let levels = [true, true, false, true];
        let mut gestures = ControlGestures::new();
        assert_quiet_trace(
            &mut gestures,
            &map,
            Page::Dashboard,
            &[(0, RELEASED), (100, levels), (150, levels)],
        )?;
        let batch = gestures.update(&map, Page::Dashboard, levels, 2100);
        check!(batch.recovery.is_some());
        check!(batch.actions.is_empty());
        check_eq!(batch.discarded, 2);
        check_eq!(batch.transition(Page::Dashboard), None);
        check_eq!(batch.transition(Page::Logs), Some(Page::Dashboard));
        for observed in trace(
            &mut gestures,
            &map,
            Page::Dashboard,
            &[(2200, levels), (2300, RELEASED), (2350, RELEASED)],
        ) {
            check!(observed.actions.is_empty() && observed.recovery.is_none());
        }
        check!(gestures.update(&map, Page::Dashboard, HELD_A, 2400).actions.is_empty());
        check!(gestures.update(&map, Page::Dashboard, HELD_A, 2450).actions.is_empty());
        check_eq!(
            gestures
                .update(&map, Page::Dashboard, HELD_A, 3200)
                .actions
                .first()
                .checked()?
                .action,
            Action::ToggleBoostUnits
        );
        Ok(())
    }

    /// First real navigation wins in button order; self-navigation retains other compatible actions.
    ///
    /// # Errors
    /// Returns an error for incorrect button priority or self-navigation suppressing another action.
    #[test]
    fn transition_wins_in_button_order_and_self_navigation_keeps_other_actions() -> Result<(), String> {
        for self_navigation in [false, true] {
            let mut map = ControlMap::default();
            map.screens[0].buttons[0].tap = if self_navigation {
                Action::Dashboard
            } else {
                Action::Logs
            };
            map.screens[0].buttons[1].tap = if self_navigation {
                Action::ResetStatistics
            } else {
                Action::Debug
            };
            let levels = [true, true, true, false];
            let mut gestures = ControlGestures::new();
            assert_quiet_trace(
                &mut gestures,
                &map,
                Page::Dashboard,
                &[(0, RELEASED), (100, levels), (150, levels), (200, RELEASED)],
            )?;
            let batch = gestures.update(&map, Page::Dashboard, RELEASED, 250);
            if self_navigation {
                check_eq!(batch.actions.len(), 3);
                check_eq!(batch.transition(Page::Dashboard), None);
                check_eq!(batch.discarded, 0);
            } else {
                check_eq!(batch.actions.len(), 1);
                check_eq!(batch.actions.first().checked()?.action, Action::Logs);
                check_eq!(batch.transition(Page::Dashboard), Some(Page::Logs));
                check_eq!(batch.discarded, 2);
            }
        }
        Ok(())
    }

    /// Page changes suppress old held keys and releases until a stable release permits a new press.
    ///
    /// # Errors
    /// Returns an error for an old-page gesture surviving a screen transition.
    #[test]
    fn page_changes_cancel_old_releases_and_held_keys_until_release() -> Result<(), String> {
        let map = ControlMap::default();
        let mut gestures = ControlGestures::new();
        assert_quiet_trace(
            &mut gestures,
            &map,
            Page::Dashboard,
            &[(0, RELEASED), (100, HELD_A), (150, HELD_A)],
        )?;
        for observed in trace(
            &mut gestures,
            &map,
            Page::Debug,
            &[(200, HELD_A), (5000, HELD_A), (5100, RELEASED), (5150, RELEASED)],
        ) {
            check!(observed.actions.is_empty());
        }
        assert_quiet_trace(&mut gestures, &map, Page::Debug, &[(5200, HELD_A), (5250, HELD_A)])?;
        check_eq!(
            gestures
                .update(&map, Page::Debug, HELD_A, 6000)
                .actions
                .first()
                .checked()?
                .action,
            Action::BrightnessDown
        );
        Ok(())
    }

    /// Hold duration clamps to 400..=1500 ms; unrepresentable microsecond observations discard recovery.
    ///
    /// # Errors
    /// Returns an error for an incorrect hold bound or unsafe timestamp conversion.
    #[test]
    fn invalid_hold_bounds_saturate_and_microsecond_overflow_fails_closed() -> Result<(), String> {
        for (duration, threshold) in [(0, 400), (u16::MAX, 1500)] {
            let map = ControlMap {
                hold_ms: duration,
                ..ControlMap::default()
            };
            let mut gestures = ControlGestures::new();
            assert_quiet_trace(
                &mut gestures,
                &map,
                Page::Dashboard,
                &[(0, RELEASED), (100, HELD_A), (150, HELD_A)],
            )?;
            check!(
                gestures
                    .update(&map, Page::Dashboard, HELD_A, 100 + threshold - 1)
                    .actions
                    .is_empty()
            );
            check_eq!(
                gestures
                    .update(&map, Page::Dashboard, HELD_A, 100 + threshold)
                    .actions
                    .first()
                    .checked()?
                    .action,
                Action::PreviousView
            );
        }
        let map = ControlMap::default();
        let mut gestures = ControlGestures::new();
        let start = u64::MAX - 3000;
        assert_quiet_trace(
            &mut gestures,
            &map,
            Page::Dashboard,
            &[(start, RELEASED), (start + 100, HELD_Y), (start + 150, HELD_Y)],
        )?;
        let batch = gestures.update(&map, Page::Dashboard, HELD_Y, u64::MAX);
        check!(batch.actions.is_empty() && batch.recovery.is_none());
        check_eq!(batch.discarded, 1);
        Ok(())
    }

    /// Dashboard recovery beats navigation and suppresses the later release of an unfired tap.
    ///
    /// # Errors
    /// Returns an error for navigation or a pending tap overriding recovery.
    #[test]
    fn recovery_wins_over_navigation_and_cancels_an_unfired_held_tap_on_dashboard() -> Result<(), String> {
        let mut map = ControlMap::default();
        map.screens[0].buttons[0].hold = Action::NextScreen;
        map.screens[0].buttons[1].hold = Action::None;
        let levels = [true, true, false, true];
        let mut gestures = ControlGestures::new();
        assert_quiet_trace(
            &mut gestures,
            &map,
            Page::Dashboard,
            &[(0, RELEASED), (100, levels), (150, levels)],
        )?;
        let batch = gestures.update(&map, Page::Dashboard, levels, 2100);
        check!(batch.recovery.is_some());
        check_eq!(batch.discarded, 1);
        check_eq!(batch.transition(Page::Dashboard), None);
        for observed in trace(
            &mut gestures,
            &map,
            Page::Dashboard,
            &[(2200, RELEASED), (2250, RELEASED)],
        ) {
            check!(observed.actions.is_empty() && observed.recovery.is_none());
        }
        Ok(())
    }

    /// Returning navigation immediately disarms old-page releases even before the caller installs the page.
    ///
    /// # Errors
    /// Returns an error for another old-page release emitted after a transition.
    #[test]
    fn a_returned_transition_immediately_cancels_other_old_page_releases() -> Result<(), String> {
        let mut map = ControlMap::default();
        map.screens[0].buttons[0].hold = Action::NextScreen;
        map.screens[0].buttons[1].hold = Action::None;
        let levels = [true, true, false, false];
        let mut gestures = ControlGestures::new();
        assert_quiet_trace(
            &mut gestures,
            &map,
            Page::Dashboard,
            &[(0, RELEASED), (100, levels), (150, levels)],
        )?;
        check_eq!(
            gestures
                .update(&map, Page::Dashboard, levels, 900)
                .transition(Page::Dashboard),
            Some(Page::Debug)
        );
        // The caller can postpone installing the new page; old releases still cannot act.
        for observed in trace(
            &mut gestures,
            &map,
            Page::Dashboard,
            &[(1000, RELEASED), (1050, RELEASED)],
        ) {
            check!(observed.actions.is_empty());
        }
        Ok(())
    }

    /// Tap and hold observations retain the first press time and require stable debounce without repeat firing.
    ///
    /// # Errors
    /// Returns an error for a tap or hold measured from the wrong debounce edge.
    #[test]
    fn tap_and_hold_use_first_observation_and_stable_debounce() -> Result<(), String> {
        let map = ControlMap::default();
        let mut gestures = ControlGestures::new();
        for (time, levels) in [(0, RELEASED), (100, HELD_A), (150, HELD_A), (200, RELEASED)] {
            check!(gestures.update(&map, Page::Dashboard, levels, time).actions.is_empty());
        }
        let tap = gestures.update(&map, Page::Dashboard, RELEASED, 250);
        check_eq!(tap.actions.len(), 1);
        check_eq!(tap.actions.first().checked()?.action, Action::ToggleBoostUnits);
        check_eq!(tap.actions.first().checked()?.observation.observed_us, 100_000);
        check_eq!(tap.actions.first().checked()?.observation.accepted_us, 250_000);
        check!(gestures.update(&map, Page::Dashboard, HELD_A, 300).actions.is_empty());
        check!(gestures.update(&map, Page::Dashboard, HELD_A, 350).actions.is_empty());
        check!(gestures.update(&map, Page::Dashboard, HELD_A, 1099).actions.is_empty());
        let hold = gestures.update(&map, Page::Dashboard, HELD_A, 1100);
        check_eq!(hold.actions.first().checked()?.action, Action::PreviousView);
        check_eq!(hold.actions.first().checked()?.observation.observed_us, 300_000);
        for (time, levels) in [(1200, HELD_A), (1300, RELEASED), (1350, RELEASED)] {
            check!(gestures.update(&map, Page::Dashboard, levels, time).actions.is_empty());
        }
        Ok(())
    }

    /// Y held during boot/reset cannot recover until a full stable release followed by a new two-second hold.
    ///
    /// # Errors
    /// Returns an error for boot or reset recovery armed before stable release.
    #[test]
    fn held_boot_and_reset_require_stable_release_before_recovery() -> Result<(), String> {
        let map = ControlMap::default();
        let mut gestures = ControlGestures::new();
        for (time, levels) in [
            (0, HELD_Y),
            (3000, HELD_Y),
            (3100, RELEASED),
            (3149, RELEASED),
            (3150, HELD_Y),
            (6000, HELD_Y),
        ] {
            check!(gestures.update(&map, Page::Dashboard, levels, time).recovery.is_none());
        }
        check!(
            gestures
                .update(&map, Page::Dashboard, RELEASED, 6100)
                .actions
                .is_empty()
        );
        check!(
            gestures
                .update(&map, Page::Dashboard, RELEASED, 6150)
                .actions
                .is_empty()
        );
        check!(gestures.update(&map, Page::Dashboard, HELD_Y, 6200).actions.is_empty());
        check!(gestures.update(&map, Page::Dashboard, HELD_Y, 6250).actions.is_empty());
        check!(gestures.update(&map, Page::Dashboard, HELD_Y, 8199).recovery.is_none());
        check!(gestures.update(&map, Page::Dashboard, HELD_Y, 8200).recovery.is_some());
        gestures.reset();
        check!(gestures.update(&map, Page::Dashboard, HELD_Y, 12000).recovery.is_none());
        check!(gestures.update(&map, Page::Dashboard, HELD_Y, 15000).recovery.is_none());
        Ok(())
    }

    /// A late sampled release never invents a missed hold; disabled holds retain tap behavior.
    ///
    /// # Errors
    /// Returns an error for an invented hold or missed long tap when hold is disabled.
    #[test]
    fn sampled_release_never_invents_hold_and_none_hold_keeps_long_tap() -> Result<(), String> {
        for no_hold in [false, true] {
            let mut map = ControlMap::default();
            if no_hold {
                map.screens[0].buttons[0].hold = Action::None;
            }
            let mut gestures = ControlGestures::new();
            for (time, levels) in [(0, RELEASED), (100, HELD_A), (150, HELD_A), (5000, RELEASED)] {
                check!(gestures.update(&map, Page::Dashboard, levels, time).actions.is_empty());
            }
            check_eq!(
                gestures
                    .update(&map, Page::Dashboard, RELEASED, 5050)
                    .actions
                    .first()
                    .checked()?
                    .action,
                Action::ToggleBoostUnits
            );
        }
        let map = ControlMap::default();
        let mut gestures = ControlGestures::new();
        for (time, levels) in [
            (0, RELEASED),
            (100, HELD_Y),
            (150, HELD_Y),
            (8000, RELEASED),
            (8050, RELEASED),
        ] {
            check!(gestures.update(&map, Page::Dashboard, levels, time).recovery.is_none());
        }
        Ok(())
    }
}
