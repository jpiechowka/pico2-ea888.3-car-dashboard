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
//! Independent onboard/encoder compatibility, reachability and reserved recovery contracts.
#[cfg(test)]
pub mod support;
#[cfg(test)]
mod tests {
    //! Exercise complete admission and rejection paths without publishing partial state.
    use dashboard_config::*;

    use super::support::{Checked as _, check, check_eq};

    #[test]
    /// The independent approved button/encoder map and 800 ms threshold match the bounded default representation.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn defaults_match_reviewed_onboard_and_encoder_table() -> Result<(), String> {
        use ControlAction::*;
        let map = ControlMap::default();
        check_eq!(map.hold_ms, 800);
        let expected = [
            (
                [
                    (ToggleBoostUnits, PreviousView),
                    (ResetStatistics, NextView),
                    (CycleFps, CycleBrightness),
                    (NextScreen, None),
                ],
                RotationAction::Views,
                CycleBrightness,
            ),
            (
                [
                    (None, BrightnessDown),
                    (None, BrightnessUp),
                    (None, ToggleBacklight),
                    (NextScreen, None),
                ],
                RotationAction::Brightness,
                ToggleBacklight,
            ),
            (
                [
                    (None, ScrollOlder),
                    (None, ScrollNewer),
                    (None, LogsLive),
                    (NextScreen, None),
                ],
                RotationAction::Logs,
                None,
            ),
        ];
        for (screen, (buttons, rotation, click)) in map.screens.iter().zip(expected) {
            for (actual, (tap, hold)) in screen.buttons.iter().zip(buttons) {
                check_eq!(*actual, ButtonBinding { tap, hold });
            }
            check_eq!(screen.encoder_rotation, rotation);
            check_eq!(screen.encoder_click, click);
        }
        check_eq!(validate_controls(&map), Ok(()));
        check!(size_of::<ControlMap>() <= 64);
        Ok(())
    }

    #[test]
    /// Every action/rotation choice matches its independently listed screen compatibility.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn compatibility_is_the_independent_approved_table() -> Result<(), String> {
        use ControlAction::*;
        let cases = [
            (None, [true, true, true]),
            (NextScreen, [true, true, true]),
            (PreviousScreen, [true, true, true]),
            (Dashboard, [true, true, true]),
            (Debug, [true, true, true]),
            (Logs, [true, true, true]),
            (NextView, [true, false, false]),
            (PreviousView, [true, false, false]),
            (ToggleBoostUnits, [true, false, false]),
            (CycleFps, [true, false, false]),
            (ResetStatistics, [true, false, false]),
            (AcknowledgeWarnings, [true, false, false]),
            (CycleBrightness, [true, false, false]),
            (ToggleBacklight, [false, true, false]),
            (BrightnessUp, [false, true, false]),
            (BrightnessDown, [false, true, false]),
            (ScrollOlder, [false, false, true]),
            (ScrollNewer, [false, false, true]),
            (LogsLive, [false, false, true]),
        ];
        for (action, expected) in cases {
            for (page, allowed) in ControlPage::ALL.into_iter().zip(expected) {
                check_eq!(action.allowed_on(page), allowed, "{action:?} on {page:?}");
            }
        }
        for (action, expected) in [
            (RotationAction::None, [true, true, true]),
            (RotationAction::Views, [true, false, false]),
            (RotationAction::Brightness, [false, true, false]),
            (RotationAction::Logs, [false, false, true]),
        ] {
            for (page, allowed) in ControlPage::ALL.into_iter().zip(expected) {
                check_eq!(action.allowed_on(page), allowed);
            }
        }
        Ok(())
    }

    #[test]
    /// Only 400 through 1500 ms remappable holds admit, and every screen reserves the Y hold.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn hold_boundaries_and_reserved_recovery_are_enforced() -> Result<(), String> {
        for (hold_ms, expected) in [
            (399, Err(ControlError::HoldDuration)),
            (400, Ok(())),
            (800, Ok(())),
            (1500, Ok(())),
            (1501, Err(ControlError::HoldDuration)),
        ] {
            let map = ControlMap {
                hold_ms,
                ..ControlMap::default()
            };
            check_eq!(validate_controls(&map), expected);
        }
        for page in ControlPage::ALL {
            let mut map = ControlMap::default();
            map.screens
                .get_mut(page.index())
                .checked()?
                .buttons
                .get_mut(ButtonId::YGp15.index())
                .checked()?
                .hold = ControlAction::Dashboard;
            check_eq!(validate_controls(&map), Err(ControlError::ReservedRecovery { page }));
        }
        Ok(())
    }

    #[test]
    /// Invalid tap/hold/click/rotation reports the exact screen, button and gesture.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn invalid_bindings_identify_the_actual_gesture() -> Result<(), String> {
        for page in ControlPage::ALL {
            let invalid = if page == ControlPage::Dashboard {
                ControlAction::ScrollOlder
            } else {
                ControlAction::NextView
            };
            for button in ButtonId::ALL {
                for hold in [false, true] {
                    if button == ButtonId::YGp15 && hold {
                        continue;
                    }
                    let mut map = ControlMap::default();
                    let binding = map
                        .screens
                        .get_mut(page.index())
                        .checked()?
                        .buttons
                        .get_mut(button.index())
                        .checked()?;
                    if hold {
                        binding.hold = invalid;
                    } else {
                        binding.tap = invalid;
                    }
                    check_eq!(
                        validate_controls(&map),
                        Err(ControlError::IncompatibleButton { page, button, hold })
                    );
                }
            }
            let mut map = ControlMap::default();
            map.screens.get_mut(page.index()).checked()?.encoder_click = invalid;
            check_eq!(
                validate_controls(&map),
                Err(ControlError::IncompatibleEncoderClick { page })
            );
            map = ControlMap::default();
            map.screens.get_mut(page.index()).checked()?.encoder_rotation = if page == ControlPage::Dashboard {
                RotationAction::Logs
            } else {
                RotationAction::Views
            };
            check_eq!(
                validate_controls(&map),
                Err(ControlError::IncompatibleEncoderRotation { page })
            );
        }
        Ok(())
    }

    #[test]
    /// Encoder-only routes cannot satisfy onboard reachability; reserved recovery permits one-way screen routes.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn onboard_routes_and_wrapped_view_fallback_are_required() -> Result<(), String> {
        let mut map = ControlMap::default();
        for screen in &mut map.screens {
            screen.buttons[3].tap = ControlAction::None;
        }
        check_eq!(
            validate_controls(&map),
            Err(ControlError::UnreachableScreen {
                page: ControlPage::Debug
            })
        );
        map.screens[0].encoder_click = ControlAction::Debug;
        check_eq!(
            validate_controls(&map),
            Err(ControlError::UnreachableScreen {
                page: ControlPage::Debug
            })
        );
        map.screens[0].buttons[3].tap = ControlAction::Debug;
        check_eq!(
            validate_controls(&map),
            Err(ControlError::UnreachableScreen {
                page: ControlPage::Logs
            })
        );
        map.screens[1].buttons[0].tap = ControlAction::Logs;
        check_eq!(validate_controls(&map), Ok(())); // Recovery makes one-way outbound routes usable.
        map.screens[0].buttons[0].hold = ControlAction::None;
        check_eq!(validate_controls(&map), Ok(()));
        map.screens[0].buttons[1].hold = ControlAction::None;
        check_eq!(validate_controls(&map), Err(ControlError::MissingViewNavigation));
        map.screens[0].buttons[0].tap = ControlAction::PreviousView;
        check_eq!(validate_controls(&map), Ok(()));
        map.screens[0].buttons[3].tap = ControlAction::PreviousScreen;
        map.screens[2].buttons[0].tap = ControlAction::PreviousScreen;
        check_eq!(validate_controls(&map), Ok(()));
        Ok(())
    }

    #[test]
    /// Screen/button indices and forward/reverse cycles retain their stable ordering.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn page_and_button_indices_and_navigation_are_stable() -> Result<(), String> {
        check_eq!(ControlPage::default(), ControlPage::Dashboard);
        for (index, page) in ControlPage::ALL.into_iter().enumerate() {
            check_eq!(page.index(), index);
            check_eq!(
                page.next(),
                *ControlPage::ALL
                    .get(index.checked_add(1).checked()?.checked_rem(3).checked()?)
                    .checked()?
            );
            check_eq!(
                page.previous(),
                *ControlPage::ALL
                    .get(index.checked_add(2).checked()?.checked_rem(3).checked()?)
                    .checked()?
            );
        }
        check_eq!(ControlPage::Dashboard.toggle(), ControlPage::Debug);
        check_eq!(ControlPage::Debug.toggle(), ControlPage::Logs);
        check_eq!(ControlPage::Logs.toggle(), ControlPage::Dashboard);
        for (index, button) in ButtonId::ALL.into_iter().enumerate() {
            check_eq!(button.index(), index);
        }
        Ok(())
    }

    #[cfg(feature = "json")]
    #[test]
    /// Unknown control actions and unexpected fields reject at every nested map level.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn serde_rejects_unknown_actions_and_struct_fields() -> Result<(), String> {
        let map = ControlMap::default();
        let value = serde_json::to_value(map).checked()?;
        check_eq!(serde_json::from_value::<ControlMap>(value.clone()).checked()?, map);
        for path in [0_i32, 1_i32, 2_i32] {
            let mut bad = value.clone();
            match path {
                0_i32 => {
                    check_eq!(
                        bad.as_object_mut().checked()?.insert("unexpected".into(), true.into()),
                        None
                    );
                }
                1_i32 => {
                    check_eq!(
                        bad.get_mut("screens")
                            .checked()?
                            .get_mut(0)
                            .checked()?
                            .as_object_mut()
                            .checked()?
                            .insert("unexpected".into(), true.into()),
                        None
                    );
                }
                _ => {
                    check_eq!(
                        bad.get_mut("screens")
                            .checked()?
                            .get_mut(0)
                            .checked()?
                            .get_mut("buttons")
                            .checked()?
                            .get_mut(0)
                            .checked()?
                            .as_object_mut()
                            .checked()?
                            .insert("unexpected".into(), true.into()),
                        None
                    );
                }
            }
            check!(serde_json::from_value::<ControlMap>(bad).is_err());
        }
        let mut bad = value;
        *bad.get_mut("screens")
            .checked()?
            .get_mut(0)
            .checked()?
            .get_mut("buttons")
            .checked()?
            .get_mut(0)
            .checked()?
            .get_mut("tap")
            .checked()? = "ExecuteCommand".into();
        check!(serde_json::from_value::<ControlMap>(bad).is_err());
        Ok(())
    }
}
