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
use dashboard_config::*;

#[test]
/// The independent approved button/encoder map and 800 ms threshold match the bounded default representation.
fn defaults_match_reviewed_onboard_and_encoder_table() {
    use ControlAction::*;
    let map = ControlMap::default();
    assert_eq!(map.hold_ms, 800);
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
            assert_eq!(*actual, ButtonBinding { tap, hold });
        }
        assert_eq!(screen.encoder_rotation, rotation);
        assert_eq!(screen.encoder_click, click);
    }
    assert_eq!(validate_controls(&map), Ok(()));
    assert!(size_of::<ControlMap>() <= 64);
}

#[test]
/// Every action/rotation choice matches its independently listed screen compatibility.
fn compatibility_is_the_independent_approved_table() {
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
            assert_eq!(action.allowed_on(page), allowed, "{action:?} on {page:?}");
        }
    }
    for (action, expected) in [
        (RotationAction::None, [true, true, true]),
        (RotationAction::Views, [true, false, false]),
        (RotationAction::Brightness, [false, true, false]),
        (RotationAction::Logs, [false, false, true]),
    ] {
        for (page, allowed) in ControlPage::ALL.into_iter().zip(expected) {
            assert_eq!(action.allowed_on(page), allowed);
        }
    }
}

#[test]
/// Only 400 through 1500 ms remappable holds admit, and every screen reserves the Y hold.
fn hold_boundaries_and_reserved_recovery_are_enforced() {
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
        assert_eq!(validate_controls(&map), expected);
    }
    for page in ControlPage::ALL {
        let mut map = ControlMap::default();
        map.screens[page.index()].buttons[ButtonId::Y.index()].hold = ControlAction::Dashboard;
        assert_eq!(validate_controls(&map), Err(ControlError::ReservedRecovery { page }));
    }
}

#[test]
/// Invalid tap/hold/click/rotation reports the exact screen, button and gesture.
fn invalid_bindings_identify_the_actual_gesture() {
    for page in ControlPage::ALL {
        let invalid = if page == ControlPage::Dashboard {
            ControlAction::ScrollOlder
        } else {
            ControlAction::NextView
        };
        for button in ButtonId::ALL {
            for hold in [false, true] {
                if button == ButtonId::Y && hold {
                    continue;
                }
                let mut map = ControlMap::default();
                let binding = &mut map.screens[page.index()].buttons[button.index()];
                if hold {
                    binding.hold = invalid;
                } else {
                    binding.tap = invalid;
                }
                assert_eq!(
                    validate_controls(&map),
                    Err(ControlError::IncompatibleButton { page, button, hold })
                );
            }
        }
        let mut map = ControlMap::default();
        map.screens[page.index()].encoder_click = invalid;
        assert_eq!(
            validate_controls(&map),
            Err(ControlError::IncompatibleEncoderClick { page })
        );
        map = ControlMap::default();
        map.screens[page.index()].encoder_rotation = if page == ControlPage::Dashboard {
            RotationAction::Logs
        } else {
            RotationAction::Views
        };
        assert_eq!(
            validate_controls(&map),
            Err(ControlError::IncompatibleEncoderRotation { page })
        );
    }
}

#[test]
/// Encoder-only routes cannot satisfy onboard reachability; reserved recovery permits one-way screen routes.
fn onboard_routes_and_wrapped_view_fallback_are_required() {
    let mut map = ControlMap::default();
    for screen in &mut map.screens {
        screen.buttons[3].tap = ControlAction::None;
    }
    assert_eq!(
        validate_controls(&map),
        Err(ControlError::UnreachableScreen {
            page: ControlPage::Debug
        })
    );
    map.screens[0].encoder_click = ControlAction::Debug;
    assert_eq!(
        validate_controls(&map),
        Err(ControlError::UnreachableScreen {
            page: ControlPage::Debug
        })
    );
    map.screens[0].buttons[3].tap = ControlAction::Debug;
    assert_eq!(
        validate_controls(&map),
        Err(ControlError::UnreachableScreen {
            page: ControlPage::Logs
        })
    );
    map.screens[1].buttons[0].tap = ControlAction::Logs;
    assert_eq!(validate_controls(&map), Ok(())); // Recovery makes one-way outbound routes usable.
    map.screens[0].buttons[0].hold = ControlAction::None;
    assert_eq!(validate_controls(&map), Ok(()));
    map.screens[0].buttons[1].hold = ControlAction::None;
    assert_eq!(validate_controls(&map), Err(ControlError::MissingViewNavigation));
    map.screens[0].buttons[0].tap = ControlAction::PreviousView;
    assert_eq!(validate_controls(&map), Ok(()));
    map.screens[0].buttons[3].tap = ControlAction::PreviousScreen;
    map.screens[2].buttons[0].tap = ControlAction::PreviousScreen;
    assert_eq!(validate_controls(&map), Ok(()));
}

#[test]
/// Screen/button indices and forward/reverse cycles retain their stable ordering.
fn page_and_button_indices_and_navigation_are_stable() {
    assert_eq!(ControlPage::default(), ControlPage::Dashboard);
    for (index, page) in ControlPage::ALL.into_iter().enumerate() {
        assert_eq!(page.index(), index);
        assert_eq!(page.next(), ControlPage::ALL[(index + 1) % 3]);
        assert_eq!(page.previous(), ControlPage::ALL[(index + 2) % 3]);
    }
    assert_eq!(ControlPage::Dashboard.toggle(), ControlPage::Debug);
    assert_eq!(ControlPage::Debug.toggle(), ControlPage::Logs);
    assert_eq!(ControlPage::Logs.toggle(), ControlPage::Dashboard);
    for (index, button) in ButtonId::ALL.into_iter().enumerate() {
        assert_eq!(button.index(), index);
    }
}

#[cfg(feature = "json")]
#[test]
/// Unknown control actions and unexpected fields reject at every nested map level.
fn serde_rejects_unknown_actions_and_struct_fields() {
    let map = ControlMap::default();
    let value = serde_json::to_value(map).unwrap();
    assert_eq!(serde_json::from_value::<ControlMap>(value.clone()).unwrap(), map);
    for path in [0, 1, 2] {
        let mut bad = value.clone();
        match path {
            0 => {
                bad["unexpected"] = true.into();
            }
            1 => {
                bad["screens"][0]["unexpected"] = true.into();
            }
            _ => {
                bad["screens"][0]["buttons"][0]["unexpected"] = true.into();
            }
        }
        assert!(serde_json::from_value::<ControlMap>(bad).is_err());
    }
    let mut bad = value;
    bad["screens"][0]["buttons"][0]["tap"] = "ExecuteCommand".into();
    assert!(serde_json::from_value::<ControlMap>(bad).is_err());
}
