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
#[cfg(test)]
#[path = "support/rejected.rs"]
pub mod rejected;
#[cfg(test)]
pub mod support;
#[cfg(test)]
mod tests {
    //! Exercise complete admission and rejection paths without publishing partial state.
    use dashboard_config::*;

    use super::rejected::Rejected as _;
    use super::support::{Checked as _, check, check_eq};
    #[test]
    /// Removing both onboard view-navigation actions rejects the current configuration.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn current_configuration_requires_recovery_safe_controls() -> Result<(), String> {
        let mut config = default_config();
        let dashboard = config.controls.screens.first_mut().checked()?;
        check!(
            dashboard.buttons[0].hold == ControlAction::PreviousView
                && dashboard.buttons[1].hold == ControlAction::NextView,
            "both view-navigation holds must exist before removal"
        );
        dashboard.buttons[0].hold = ControlAction::None;
        dashboard.buttons[1].hold = ControlAction::None;
        check_eq!(
            validate(config).rejected()?.field,
            Field::Controls(ControlError::MissingViewNavigation)
        );
        Ok(())
    }
    #[cfg(feature = "json")]
    #[test]
    /// Frozen v1/v2 JSON and binary fixtures independently migrate to the reviewed current defaults.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn both_historical_versions_upgrade() -> Result<(), String> {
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
            check_eq!(from_json_bytes(json).checked()?.config(), &default_config());
            check_eq!(decode(binary).checked()?.config(), &default_config());
        }
        Ok(())
    }
    #[cfg(not(feature = "json"))]
    #[test]
    /// Device-only v1/v2 imports return Version and publish complete defaults with that fault.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn firmware_rejects_both_historical_versions() -> Result<(), String> {
        for bytes in [
            include_bytes!("fixtures/v1-default.eav").as_slice(),
            include_bytes!("fixtures/v2-default.eav").as_slice(),
        ] {
            check_eq!(decode(bytes), Err(ConfigError::Version));
            let fallback = load_at_boot(bytes);
            check_eq!(fallback.fault, Some(ConfigError::Version));
            check_eq!(fallback.config.config(), &default_config());
        }
        Ok(())
    }

    #[test]
    /// Control failures retain their original gesture/reachability cause and shared error category.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn shared_validation_preserves_control_cause_and_category() -> Result<(), String> {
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
            Case(
                |bindings| bindings.hold_ms = 399,
                ControlError::HoldDuration,
                ErrorCode::Bounds,
            ),
            Case(
                |bindings| bindings.screens[1].buttons[3].hold = ControlAction::Dashboard,
                ControlError::ReservedRecovery {
                    page: ControlPage::Debug,
                },
                ErrorCode::Incompatible,
            ),
            Case(
                |bindings| bindings.screens[2].buttons[0].tap = ControlAction::CycleFps,
                ControlError::IncompatibleButton {
                    page: ControlPage::Logs,
                    button: ButtonId::AGp12,
                    hold: false,
                },
                ErrorCode::Incompatible,
            ),
            Case(
                |bindings| bindings.screens[0].buttons[3].tap = ControlAction::None,
                ControlError::UnreachableScreen {
                    page: ControlPage::Debug,
                },
                ErrorCode::Reference,
            ),
        ];
        for &Case(mutate, cause, code) in cases {
            let mut draft = default_config();
            mutate(&mut draft.controls);
            let failure = validate(draft).rejected()?;
            check_eq!(failure.field, Field::Controls(cause));
            check_eq!(failure.code, code);
        }
        Ok(())
    }

    #[cfg(feature = "json")]
    #[test]
    /// Custom valid bindings roundtrip; missing fields, invalid gestures and unreachable maps reject.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn custom_current_controls_roundtrip_and_strict_import() -> Result<(), String> {
        let mut draft = default_config();
        draft.controls.hold_ms = 1234;
        draft.controls.screens[0].buttons[0].tap = ControlAction::PreviousView;
        let admitted = validate(draft).checked()?;
        let json = to_json(&admitted).checked()?;
        check_eq!(from_json_bytes(json.as_bytes()).checked()?, admitted);
        let mut out = [0; MAX_FILE_BYTES];
        check_eq!(decode(encode(&admitted, &mut out).checked()?).checked()?, admitted);
        let value: serde_json::Value = serde_json::from_str(&json).checked()?;
        for mutate in [
            |document: &mut serde_json::Value| -> Result<(), String> {
                check!(
                    document.as_object_mut().checked()?.remove("controls").is_some(),
                    "missing fixture property"
                );
                Ok(())
            },
            |document: &mut serde_json::Value| -> Result<(), String> {
                check_eq!(
                    document
                        .get_mut("controls")
                        .checked()?
                        .as_object_mut()
                        .checked()?
                        .insert("extra".into(), true.into()),
                    None
                );
                Ok(())
            },
            |document: &mut serde_json::Value| -> Result<(), String> {
                *document
                    .get_mut("controls")
                    .checked()?
                    .get_mut("screens")
                    .checked()?
                    .get_mut(0)
                    .checked()?
                    .get_mut("buttons")
                    .checked()?
                    .get_mut(0)
                    .checked()?
                    .get_mut("tap")
                    .checked()? = "Unknown".into();
                Ok(())
            },
            |document: &mut serde_json::Value| -> Result<(), String> {
                *document
                    .get_mut("controls")
                    .checked()?
                    .get_mut("screens")
                    .checked()?
                    .get_mut(1)
                    .checked()?
                    .get_mut("buttons")
                    .checked()?
                    .get_mut(0)
                    .checked()?
                    .get_mut("tap")
                    .checked()? = "CycleFps".into();
                Ok(())
            },
            |document: &mut serde_json::Value| -> Result<(), String> {
                *document
                    .get_mut("controls")
                    .checked()?
                    .get_mut("screens")
                    .checked()?
                    .get_mut(0)
                    .checked()?
                    .get_mut("buttons")
                    .checked()?
                    .get_mut(3)
                    .checked()?
                    .get_mut("tap")
                    .checked()? = "None".into();
                Ok(())
            },
            |document: &mut serde_json::Value| -> Result<(), String> {
                *document
                    .get_mut("controls")
                    .checked()?
                    .get_mut("screens")
                    .checked()?
                    .get_mut(0)
                    .checked()?
                    .get_mut("buttons")
                    .checked()?
                    .get_mut(3)
                    .checked()?
                    .get_mut("hold")
                    .checked()? = "Dashboard".into();
                Ok(())
            },
        ] {
            let mut document = value.clone();
            mutate(&mut document)?;
            check!(from_json_bytes(&serde_json::to_vec(&document).checked()?).is_err());
        }
        Ok(())
    }

    #[cfg(feature = "json")]
    #[test]
    /// Resealed legacy version/varint/trailing-byte defects and unknown nested JSON fields remain rejected.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn legacy_payload_version_canonicality_and_nested_shapes_are_checked() -> Result<(), String> {
        /// Recompute the envelope CRC of complete `bytes` after mutation.
        ///
        /// # Errors
        /// Returns an error when the fixed envelope fields are missing.
        fn reseal(bytes: &mut [u8]) -> Result<(), String> {
            let mut checked = bytes.get(..8).checked()?.to_vec();
            checked.extend_from_slice(bytes.get(12..).checked()?);
            bytes
                .get_mut(8..12)
                .checked()?
                .copy_from_slice(&crc32(&checked).to_le_bytes());
            Ok(())
        }
        for fixture in [
            include_bytes!("fixtures/v1-default.eav").as_slice(),
            include_bytes!("fixtures/v2-default.eav").as_slice(),
        ] {
            let mut version_mismatch = fixture.to_vec();
            *version_mismatch.get_mut(12).checked()? = 3;
            reseal(&mut version_mismatch)?;
            check_eq!(decode(&version_mismatch), Err(ConfigError::Version));
            let mut missing_view = fixture.to_vec();
            *missing_view.get_mut(14).checked()? = 0; // valid wire shape, nonexistent boot view
            reseal(&mut missing_view)?;
            check!(matches!(
                decode(&missing_view),
                Err(ConfigError::Validation(ValidationError {
                    field: Field::BootView,
                    code: _,
                    view: _,
                    widget: _,
                    channel: _
                }))
            ));
            let mut overlong_version = fixture.to_vec();
            *overlong_version.get_mut(12).checked()? |= 128;
            overlong_version.insert(13, 0);
            let len = u16::try_from(overlong_version.len().checked_sub(12).checked()?).checked()?;
            overlong_version
                .get_mut(6..8)
                .checked()?
                .copy_from_slice(&len.to_le_bytes());
            reseal(&mut overlong_version)?;
            check_eq!(decode(&overlong_version), Err(ConfigError::Payload));
            let mut trailing_byte = fixture.to_vec();
            trailing_byte.push(0);
            let trailing_len = u16::try_from(trailing_byte.len().checked_sub(12).checked()?).checked()?;
            trailing_byte
                .get_mut(6..8)
                .checked()?
                .copy_from_slice(&trailing_len.to_le_bytes());
            reseal(&mut trailing_byte)?;
            check_eq!(decode(&trailing_byte), Err(ConfigError::Payload));
        }
        for fixture in [
            include_bytes!("fixtures/v1-default.json").as_slice(),
            include_bytes!("fixtures/v2-default.json").as_slice(),
        ] {
            let value: serde_json::Value = serde_json::from_slice(fixture).checked()?;
            for path in ["display", "warning", "warnings", "gauge"] {
                if path == "gauge" && *value.get("version").checked()? == 1_i32 {
                    continue;
                }
                let mut document = value.clone();
                if path == "warnings" {
                    check_eq!(
                        document
                            .get_mut(path)
                            .checked()?
                            .as_object_mut()
                            .checked()?
                            .insert("future".into(), true.into()),
                        None
                    );
                } else {
                    check_eq!(
                        document
                            .get_mut("widgets")
                            .checked()?
                            .get_mut(0)
                            .checked()?
                            .get_mut(path)
                            .checked()?
                            .as_object_mut()
                            .checked()?
                            .insert("future".into(), true.into()),
                        None
                    );
                }
                check!(from_json_bytes(&serde_json::to_vec(&document).checked()?).is_err());
            }
        }
        Ok(())
    }

    #[cfg(feature = "json")]
    #[test]
    /// Migration preserves historical custom values exactly after removing explicitly added current fields.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn v2_import_preserves_custom_widget_values_and_colours() -> Result<(), String> {
        let mut document: serde_json::Value =
            serde_json::from_slice(include_bytes!("fixtures/v2-default.json")).checked()?;
        *document
            .get_mut("views")
            .checked()?
            .get_mut(0)
            .checked()?
            .get_mut("name")
            .checked()? = "Historical".into();
        *document
            .get_mut("widgets")
            .checked()?
            .get_mut(0)
            .checked()?
            .get_mut("label")
            .checked()? = "CUSTOM".into();
        *document
            .get_mut("widgets")
            .checked()?
            .get_mut(0)
            .checked()?
            .get_mut("gauge")
            .checked()?
            .get_mut("max")
            .checked()? = 4.0_f64.into();
        *document
            .get_mut("widgets")
            .checked()?
            .get_mut(0)
            .checked()?
            .get_mut("colors")
            .checked()?
            .get_mut("value")
            .checked()? = "#FFFF00".into();
        let draft = from_json_bytes(&serde_json::to_vec(&document).checked()?).checked()?;
        check_eq!(draft.config().controls, ControlMap::default());
        let mut upgraded: serde_json::Value = serde_json::from_str(&to_json(&draft).checked()?).checked()?;
        for key in [
            "controls",
            "history_seconds",
            "reduced_motion",
            "led",
            "orientation",
            "ble",
        ] {
            check!(
                upgraded.as_object_mut().checked()?.remove(key).is_some(),
                "missing fixture property"
            );
        }
        for view in upgraded.get_mut("views").checked()?.as_array_mut().checked()? {
            check!(view.get("orientation").checked()?.is_null());
            check!(
                view.as_object_mut().checked()?.remove("orientation").is_some(),
                "missing fixture property"
            );
        }
        for widget in upgraded.get_mut("widgets").checked()?.as_array_mut().checked()? {
            check!(
                widget.as_object_mut().checked()?.remove("advanced").is_some(),
                "missing fixture property"
            );
            for key in ["trigger_high", "clear_high", "snooze_s", "priority", "latch"] {
                check!(
                    widget
                        .get_mut("warning")
                        .checked()?
                        .as_object_mut()
                        .checked()?
                        .remove(key)
                        .is_some(),
                    "missing fixture property"
                );
            }
        }
        *upgraded.get_mut("version").checked()? = 2_i32.into();
        check_eq!(upgraded, document);
        // Historical binary is checked against frozen schemas in legacy_v3 tests;
        // never manufacture it by stripping fields from an evolving current Widget.
        Ok(())
    }
}
