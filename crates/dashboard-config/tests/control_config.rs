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
//! Configuration-level control admission and frozen historical migration.
use dashboard_config::*;
#[test]
/// Removing both onboard view-navigation actions rejects the current configuration.
fn current_configuration_requires_recovery_safe_controls() {
    let mut config = default_config();
    config.controls.screens[0].buttons[0].hold = ControlAction::None;
    config.controls.screens[0].buttons[1].hold = ControlAction::None;
    assert_eq!(
        validate(config).unwrap_err().field,
        Field::Controls(ControlError::MissingViewNavigation)
    );
}
#[cfg(feature = "json")]
#[test]
/// Frozen v1/v2 JSON and binary fixtures independently migrate to the reviewed current defaults.
fn both_historical_versions_upgrade() {
    for (json, binary) in [
        (
            include_bytes!("fixtures/v1-default.json").as_slice(),
            include_bytes!("fixtures/v1-default.eav").as_slice(),
        ),
        (
            include_bytes!("fixtures/v2-default.json").as_slice(),
            include_bytes!("fixtures/v2-default.eav").as_slice(),
        ),
    ] {
        assert_eq!(from_json_bytes(json).unwrap().config(), &default_config());
        assert_eq!(decode(binary).unwrap().config(), &default_config());
    }
}
#[cfg(not(feature = "json"))]
#[test]
/// Device-only v1/v2 imports return Version and publish complete defaults with that fault.
fn firmware_rejects_both_historical_versions() {
    for bytes in [
        include_bytes!("fixtures/v1-default.eav").as_slice(),
        include_bytes!("fixtures/v2-default.eav").as_slice(),
    ] {
        assert_eq!(decode(bytes), Err(ConfigError::Version));
        let fallback = load_at_boot(bytes);
        assert_eq!(fallback.fault, Some(ConfigError::Version));
        assert_eq!(fallback.config.config(), &default_config());
    }
}

#[test]
/// Control failures retain their original gesture/reachability cause and shared error category.
fn shared_validation_preserves_control_cause_and_category() {
    /// Mutator, precise control failure and shared validation category for one independent scenario.
    struct Case(
        /// Change applied before validation.
        fn(&mut ControlMap),
        /// Expected validation cause or field.
        ControlError,
        /// Expected error code or repair location.
        ErrorCode,
    );
    let cases: &[Case] = &[
        Case(|m| m.hold_ms = 399, ControlError::HoldDuration, ErrorCode::Bounds),
        Case(
            |m| m.screens[1].buttons[3].hold = ControlAction::Dashboard,
            ControlError::ReservedRecovery {
                page: ControlPage::Debug,
            },
            ErrorCode::Incompatible,
        ),
        Case(
            |m| m.screens[2].buttons[0].tap = ControlAction::CycleFps,
            ControlError::IncompatibleButton {
                page: ControlPage::Logs,
                button: ButtonId::A,
                hold: false,
            },
            ErrorCode::Incompatible,
        ),
        Case(
            |m| m.screens[0].buttons[3].tap = ControlAction::None,
            ControlError::UnreachableScreen {
                page: ControlPage::Debug,
            },
            ErrorCode::Reference,
        ),
    ];
    for Case(mutate, cause, code) in cases {
        let mut c = default_config();
        mutate(&mut c.controls);
        let e = validate(c).unwrap_err();
        assert_eq!(e.field, Field::Controls(*cause));
        assert_eq!(e.code, *code);
    }
}

#[cfg(feature = "json")]
#[test]
/// Custom valid bindings roundtrip; missing fields, invalid gestures and unreachable maps reject.
fn custom_current_controls_roundtrip_and_strict_import() {
    let mut c = default_config();
    c.controls.hold_ms = 1234;
    c.controls.screens[0].buttons[0].tap = ControlAction::PreviousView;
    let c = validate(c).unwrap();
    let json = to_json(&c).unwrap();
    assert_eq!(from_json_bytes(json.as_bytes()).unwrap(), c);
    let mut out = [0; MAX_FILE_BYTES];
    assert_eq!(decode(encode(&c, &mut out).unwrap()).unwrap(), c);
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    for mutate in [
        |v: &mut serde_json::Value| {
            assert!(
                v.as_object_mut().unwrap().remove("controls").is_some(),
                "missing fixture property"
            );
        },
        |v: &mut serde_json::Value| {
            v["controls"]["extra"] = true.into();
        },
        |v: &mut serde_json::Value| {
            v["controls"]["screens"][0]["buttons"][0]["tap"] = "Unknown".into();
        },
        |v: &mut serde_json::Value| {
            v["controls"]["screens"][1]["buttons"][0]["tap"] = "CycleFps".into();
        },
        |v: &mut serde_json::Value| {
            v["controls"]["screens"][0]["buttons"][3]["tap"] = "None".into();
        },
        |v: &mut serde_json::Value| {
            v["controls"]["screens"][0]["buttons"][3]["hold"] = "Dashboard".into();
        },
    ] {
        let mut v = value.clone();
        mutate(&mut v);
        assert!(from_json_bytes(&serde_json::to_vec(&v).unwrap()).is_err());
    }
}

#[cfg(feature = "json")]
#[test]
/// Resealed legacy version/varint/trailing-byte defects and unknown nested JSON fields remain rejected.
fn legacy_payload_version_canonicality_and_nested_shapes_are_checked() {
    /// Recompute the envelope CRC of complete `bytes` after mutation; panics if the twelve-byte header is absent.
    fn reseal(bytes: &mut [u8]) {
        let mut checked = bytes[..8].to_vec();
        checked.extend_from_slice(&bytes[12..]);
        bytes[8..12].copy_from_slice(&crc32(&checked).to_le_bytes());
    }
    for fixture in [
        include_bytes!("fixtures/v1-default.eav").as_slice(),
        include_bytes!("fixtures/v2-default.eav").as_slice(),
    ] {
        let mut bad = fixture.to_vec();
        bad[12] = 3;
        reseal(&mut bad);
        assert_eq!(decode(&bad), Err(ConfigError::Version));
        let mut bad = fixture.to_vec();
        bad[14] = 0; // valid wire shape, nonexistent boot view
        reseal(&mut bad);
        assert!(matches!(
            decode(&bad),
            Err(ConfigError::Validation(ValidationError {
                field: Field::BootView,
                ..
            }))
        ));
        let mut bad = fixture.to_vec();
        bad[12] |= 128;
        bad.insert(13, 0);
        let len = (bad.len() - 12) as u16;
        bad[6..8].copy_from_slice(&len.to_le_bytes());
        reseal(&mut bad);
        assert_eq!(decode(&bad), Err(ConfigError::Payload));
        let mut bad = fixture.to_vec();
        bad.push(0);
        let len = (bad.len() - 12) as u16;
        bad[6..8].copy_from_slice(&len.to_le_bytes());
        reseal(&mut bad);
        assert_eq!(decode(&bad), Err(ConfigError::Payload));
    }
    for fixture in [
        include_bytes!("fixtures/v1-default.json").as_slice(),
        include_bytes!("fixtures/v2-default.json").as_slice(),
    ] {
        let value: serde_json::Value = serde_json::from_slice(fixture).unwrap();
        for path in ["display", "warning", "warnings", "gauge"] {
            if path == "gauge" && value["version"] == 1 {
                continue;
            }
            let mut v = value.clone();
            if path == "warnings" {
                v[path]["future"] = true.into();
            } else {
                v["widgets"][0][path]["future"] = true.into();
            }
            assert!(from_json_bytes(&serde_json::to_vec(&v).unwrap()).is_err());
        }
    }
}

#[cfg(feature = "json")]
#[test]
/// Migration preserves historical custom values exactly after removing explicitly added current fields.
fn v2_import_preserves_custom_widget_values_and_colours() {
    let mut v: serde_json::Value = serde_json::from_slice(include_bytes!("fixtures/v2-default.json")).unwrap();
    v["views"][0]["name"] = "Historical".into();
    v["widgets"][0]["label"] = "CUSTOM".into();
    v["widgets"][0]["gauge"]["max"] = 4.0.into();
    v["widgets"][0]["colors"]["value"] = "#FFFF00".into();
    let c = from_json_bytes(&serde_json::to_vec(&v).unwrap()).unwrap();
    assert_eq!(c.config().controls, ControlMap::default());
    let mut upgraded: serde_json::Value = serde_json::from_str(&to_json(&c).unwrap()).unwrap();
    for key in [
        "controls",
        "history_seconds",
        "reduced_motion",
        "led",
        "orientation",
        "ble",
    ] {
        assert!(
            upgraded.as_object_mut().unwrap().remove(key).is_some(),
            "missing fixture property"
        );
    }
    for view in upgraded["views"].as_array_mut().unwrap() {
        assert!(view["orientation"].is_null());
        assert!(
            view.as_object_mut().unwrap().remove("orientation").is_some(),
            "missing fixture property"
        );
    }
    for widget in upgraded["widgets"].as_array_mut().unwrap() {
        assert!(
            widget.as_object_mut().unwrap().remove("advanced").is_some(),
            "missing fixture property"
        );
        for key in ["trigger_high", "clear_high", "snooze_s", "priority", "latch"] {
            assert!(
                widget["warning"].as_object_mut().unwrap().remove(key).is_some(),
                "missing fixture property"
            );
        }
    }
    upgraded["version"] = 2.into();
    assert_eq!(upgraded, v);
    // Historical binary is checked against frozen schemas in legacy_v3 tests;
    // never manufacture it by stripping fields from an evolving current Widget.
}
