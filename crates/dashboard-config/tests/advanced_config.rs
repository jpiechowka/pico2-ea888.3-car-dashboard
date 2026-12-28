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
//! Advanced-option migration, bounds, dormant-state and canonical-wire regressions.
#![cfg(feature = "json")]
#[cfg(test)]
#[path = "support/rejected.rs"]
pub mod rejected;
#[cfg(test)]
pub mod support;
#[cfg(test)]
mod tests {
    //! Exercise complete admission and rejection paths without publishing partial state.
    use core::str::from_utf8;

    use dashboard_config::*;

    use super::rejected::Rejected as _;
    use super::support::{Checked as _, check, check_eq};

    #[test]
    /// Current defaults serialize compactly with explicit advanced, history and LED fields.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn complete_defaults_and_compact_output() -> Result<(), String> {
        let config = validate(default_config()).checked()?;
        check_eq!(VERSION, 7, "group widgets extend the scalar presentation contract");
        let json = to_json(&config).checked()?;
        check!(!json.contains('\n'));
        let value: serde_json::Value = serde_json::from_str(&json).checked()?;
        check_eq!(
            *value.get("history_seconds").checked()?,
            serde_json::json!(vec![120_i32; 8])
        );
        check_eq!(*value.get("reduced_motion").checked()?, false);
        check_eq!(
            *value
                .get("widgets")
                .checked()?
                .get(0)
                .checked()?
                .get("advanced")
                .checked()?
                .get("smoothing_ms")
                .checked()?,
            0_i32
        );
        check_eq!(
            *value
                .get("widgets")
                .checked()?
                .get(0)
                .checked()?
                .get("warning")
                .checked()?
                .get("priority")
                .checked()?,
            "Normal"
        );
        check_eq!(
            *value
                .get("led")
                .checked()?
                .get("warning")
                .checked()?
                .get("period_ms")
                .checked()?,
            400_i32
        );
        Ok(())
    }

    #[test]
    /// Frozen v3 JSON/binary converge to current defaults; the 64-widget fixture loses no instances.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn legacy_v3_migrates_to_current_defaults() -> Result<(), String> {
        check_eq!(
            decode(include_bytes!("fixtures/v3-default.eav")).checked()?,
            validate(default_config()).checked()?
        );
        check_eq!(
            from_json_bytes(include_bytes!("fixtures/v3-default.json")).checked()?,
            validate(default_config()).checked()?
        );
        check_eq!(
            decode(include_bytes!("fixtures/v3-maximum.eav"))
                .checked()?
                .config()
                .widgets
                .len(),
            64
        );
        Ok(())
    }

    /// Return a v4 JSON candidate derived from the frozen v3 fixture with explicit new settings.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn advanced_json() -> Result<serde_json::Value, String> {
        let mut candidate: serde_json::Value =
            serde_json::from_slice(include_bytes!("fixtures/v3-default.json")).checked()?;
        *candidate.get_mut("version").checked()? = serde_json::json!(4_i32);
        check_eq!(
            candidate
                .as_object_mut()
                .checked()?
                .insert("history_seconds".into(), serde_json::json!(vec![120_i32; 8])),
            None
        );
        check_eq!(
            candidate
                .as_object_mut()
                .checked()?
                .insert("reduced_motion".into(), false.into()),
            None
        );
        check_eq!(candidate.as_object_mut().checked()?.insert("led".into(),serde_json::json!({
        "normal":{"kind":"Solid","color":"#00FF00","brightness_percent":100_i32,"period_ms":400_i32,"on_percent":50_i32},
        "warning":{"kind":"Blink","color":"#FF0000","brightness_percent":100_i32,"period_ms":400_i32,"on_percent":50_i32},
        "sync_warning_blink":true,"during_feedback":false,"on_debug":false,"on_logs":false,"backlight_off":false
    })),None);
        for w in candidate.get_mut("widgets").checked()?.as_array_mut().checked()? {
            let readout = match w.get("channel").checked()?.as_str().checked()? {
                "Boost" => "FollowBoost",
                "Battery" => "Volts",
                "Lambda" => "LambdaAndAfr",
                _ => "Celsius",
            };
            check_eq!(w.as_object_mut().checked()?.insert("advanced".into(),serde_json::json!({"bands":[],"reference":0.0_f64,"smoothing_ms":0_i32,"peak_hold_ms":750_i32,"readout":readout,"secondary":"None","peak_mode":"Off","reference_mode":"Off"})),None);
            for (key, value) in [
                ("trigger_high", serde_json::json!(0.0_f64)),
                ("clear_high", serde_json::json!(0.0_f64)),
                ("snooze_s", serde_json::json!(0_i32)),
                ("priority", serde_json::json!("Normal")),
                ("latch", serde_json::json!(false)),
            ] {
                check_eq!(
                    w.get_mut("warning")
                        .checked()?
                        .as_object_mut()
                        .checked()?
                        .insert(key.into(), value),
                    None
                );
            }
        }
        Ok(candidate)
    }

    /// Returns one invalid setting per path, with its expected repair field and cause.
    fn invalid_settings() -> [(&'static str, serde_json::Value, &'static str, ErrorCode); 15] {
        [
            (
                "/widgets/0/advanced/smoothing_ms",
                serde_json::json!(49_i32),
                "Smoothing",
                ErrorCode::Bounds,
            ),
            (
                "/widgets/0/advanced/smoothing_ms",
                serde_json::json!(5_001_i32),
                "Smoothing",
                ErrorCode::Bounds,
            ),
            (
                "/widgets/0/advanced/peak_hold_ms",
                serde_json::json!(99_i32),
                "PeakHold",
                ErrorCode::Bounds,
            ),
            (
                "/widgets/0/advanced/peak_hold_ms",
                serde_json::json!(60_001_i32),
                "PeakHold",
                ErrorCode::Bounds,
            ),
            (
                "/widgets/0/advanced/readout",
                serde_json::json!("Celsius"),
                "Readout",
                ErrorCode::Incompatible,
            ),
            (
                "/widgets/1/display/afr",
                serde_json::json!(false),
                "Afr",
                ErrorCode::Incompatible,
            ),
            (
                "/widgets/2/advanced/secondary",
                serde_json::json!("Bar"),
                "Secondary",
                ErrorCode::Incompatible,
            ),
            (
                "/history_seconds/0",
                serde_json::json!(9_i32),
                "HistorySeconds(Boost)",
                ErrorCode::Bounds,
            ),
            (
                "/history_seconds/7",
                serde_json::json!(901_i32),
                "HistorySeconds(Lambda)",
                ErrorCode::Bounds,
            ),
            (
                "/widgets/0/warning/snooze_s",
                serde_json::json!(4_i32),
                "WarningSnooze",
                ErrorCode::Bounds,
            ),
            (
                "/widgets/0/warning/snooze_s",
                serde_json::json!(901_i32),
                "WarningSnooze",
                ErrorCode::Bounds,
            ),
            (
                "/widgets/0/warning/trigger_high",
                serde_json::json!(1.0_f64),
                "WarningTriggerHigh",
                ErrorCode::Bounds,
            ),
            (
                "/led/normal/brightness_percent",
                serde_json::json!(101_i32),
                "LedBrightness(false)",
                ErrorCode::Bounds,
            ),
            (
                "/led/warning/period_ms",
                serde_json::json!(199_i32),
                "LedPeriod(true)",
                ErrorCode::Bounds,
            ),
            (
                "/led/warning/on_percent",
                serde_json::json!(91_i32),
                "LedOnPercent(true)",
                ErrorCode::Bounds,
            ),
        ]
    }

    #[test]
    /// Out-of-range timing, incompatible units and LED values identify the exact field and error class.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn advanced_bounds_reject_precise_fields() -> Result<(), String> {
        for (path, value, field, code) in invalid_settings() {
            let mut candidate = advanced_json()?;
            *candidate.pointer_mut(path).checked()? = value;
            let err = from_json_bytes(&serde_json::to_vec(&candidate).checked()?).rejected()?;
            let ConfigError::Validation(diagnostic) = err else {
                return Err(format!("expected {field}, got {err:?}"));
            };
            check_eq!(format!("{:?}", diagnostic.field), field);
            check_eq!(diagnostic.code, code);
        }
        Ok(())
    }

    #[test]
    /// Bounded band text roundtrips escapes; overflow/unknown fields reject and clearing restores defaults.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn band_wire_is_bounded_strict_and_preserves_escaped_printable_text() -> Result<(), String> {
        let mut candidate = advanced_json()?;
        let example = serde_json::json!({"min":-1.0_f64,"max":0.0_f64,"color":"#FFFFFF","label":"\"\\abc"});
        *candidate
            .get_mut("widgets")
            .checked()?
            .get_mut(0)
            .checked()?
            .get_mut("advanced")
            .checked()?
            .get_mut("bands")
            .checked()? = serde_json::json!([example]);
        let accepted = from_json_bytes(&serde_json::to_vec(&candidate).checked()?).checked()?;
        check_eq!(
            accepted
                .config()
                .widgets
                .first()
                .checked()?
                .advanced
                .bands()
                .first()
                .checked()?
                .label(),
            "\"\\abc"
        );
        let json = to_json(&accepted).checked()?;
        check!(!json.contains("label_len") && !json.contains("label_bytes") && !json.contains("band_count"));
        for label in ["123456", "     ", "\n", "\u{e9}"] {
            let mut bad = candidate.clone();
            *bad.get_mut("widgets")
                .checked()?
                .get_mut(0)
                .checked()?
                .get_mut("advanced")
                .checked()?
                .get_mut("bands")
                .checked()?
                .get_mut(0)
                .checked()?
                .get_mut("label")
                .checked()? = label.into();
            check!(matches!(
                from_json_bytes(&serde_json::to_vec(&bad).checked()?),
                Err(ConfigError::Json { line: _, column: _ })
            ));
        }
        let mut overflow = candidate.clone();
        *overflow
            .get_mut("widgets")
            .checked()?
            .get_mut(0)
            .checked()?
            .get_mut("advanced")
            .checked()?
            .get_mut("bands")
            .checked()? = serde_json::json!([example, example, example, example]);
        check!(matches!(
            from_json_bytes(&serde_json::to_vec(&overflow).checked()?),
            Err(ConfigError::Json { line: _, column: _ })
        ));
        for key in ["band_count", "padding", "unknown"] {
            let mut bad = candidate.clone();
            check_eq!(
                bad.get_mut("widgets")
                    .checked()?
                    .get_mut(0)
                    .checked()?
                    .get_mut("advanced")
                    .checked()?
                    .as_object_mut()
                    .checked()?
                    .insert(key.into(), 0_i32.into()),
                None
            );
            check!(matches!(
                from_json_bytes(&serde_json::to_vec(&bad).checked()?),
                Err(ConfigError::Json { line: _, column: _ })
            ));
        }
        let mut display_copy = accepted.config().widgets.first().checked()?.advanced;
        let err = display_copy.set_bands(&[Band::EMPTY; 4]).rejected()?;
        check_eq!(err.field, Field::BandCount);
        check_eq!(err.code, ErrorCode::Bounds);
        display_copy.set_bands(&[]).checked()?;
        check_eq!(display_copy, AdvancedDisplay::for_channel(Channel::Boost, false));
        Ok(())
    }

    /// Assert candidate `candidate` is rejected with exactly `field` and `code`.
    ///
    /// # Errors
    /// Returns the unexpected acceptance or mismatch in the rejected candidate.
    fn error(
        candidate: Config,
        field: Field,
        code: ErrorCode,
    ) -> Result<(), String> {
        let failure = validate(candidate).rejected()?;
        check_eq!(failure.field, field);
        check_eq!(failure.code, code);
        Ok(())
    }
    #[test]
    /// Hidden reference/window values remain finite; band bounds, overlap and contrast are independently checked.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn hidden_active_nonfinite_and_band_domains_never_escape_validation() -> Result<(), String> {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            for mode in [ReferenceMode::Off, ReferenceMode::Zero, ReferenceMode::Manual] {
                let mut candidate = default_config();
                candidate.widgets.first_mut().checked()?.advanced.reference = bad;
                candidate.widgets.first_mut().checked()?.advanced.reference_mode = mode;
                error(candidate, Field::Reference, ErrorCode::Bounds)?;
            }
            for (field, high) in [(Field::WarningTriggerHigh, true), (Field::WarningClearHigh, false)] {
                let mut candidate = default_config();
                if high {
                    candidate.widgets.first_mut().checked()?.warning.advanced.trigger_high = bad;
                } else {
                    candidate.widgets.first_mut().checked()?.warning.advanced.clear_high = bad;
                }
                error(candidate, field, ErrorCode::Bounds)?;
            }
            for index in 0..3 {
                let mut candidate = default_config();
                let mut bands = [
                    Band::new(-1.0, 0.0, Color(0xFFFF), "").checked()?,
                    Band::new(0.0, 1.0, Color(0xFFFF), "").checked()?,
                    Band::new(1.0, 2.0, Color(0xFFFF), "").checked()?,
                ];
                bands.get_mut(index).checked()?.min = bad;
                candidate
                    .widgets
                    .first_mut()
                    .checked()?
                    .advanced
                    .set_bands(&bands)
                    .checked()?;
                error(
                    candidate,
                    Field::BandMinimum(u8::try_from(index).checked()?),
                    ErrorCode::Bounds,
                )?;
            }
        }
        let mut candidate = default_config();
        candidate
            .widgets
            .first_mut()
            .checked()?
            .advanced
            .set_bands(&[
                Band::new(0.0, 1.0, Color(0xFFFF), "").checked()?,
                Band::new(0.5, 2.0, Color(0xFFFF), "").checked()?,
            ])
            .checked()?;
        error(candidate, Field::BandOrder(1), ErrorCode::Overlap)?;
        let mut invisible = default_config();
        let track = invisible.widgets.first().checked()?.colors.track;
        invisible
            .widgets
            .first_mut()
            .checked()?
            .advanced
            .set_bands(&[Band::new(0.0, 1.0, track, "").checked()?])
            .checked()?;
        error(invisible, Field::BandColor(0), ErrorCode::Contrast)?;
        Ok(())
    }

    #[test]
    /// Disabled window rules still require hysteresis, and latched/snoozed rules need onboard acknowledgment.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn window_hysteresis_and_acknowledgment_are_independent_of_enabled() -> Result<(), String> {
        for (mode, trigger, clear, th, ch) in [
            (LimitMode::OutsideWindow, 0.0, 1.0, 3.0, 2.0),
            (LimitMode::InsideWindow, 1.0, 0.0, 2.0, 3.0),
        ] {
            let mut candidate = default_config();
            let w = &mut candidate.widgets.first_mut().checked()?.warning;
            w.mode = mode;
            w.trigger = trigger;
            w.clear = clear;
            w.advanced.trigger_high = th;
            w.advanced.clear_high = ch;
            check!(validate(candidate.clone()).is_ok(), "admissible c rejected");
            for enabled in [false, true] {
                let mut bad = candidate.clone();
                bad.widgets.first_mut().checked()?.warning.enabled = enabled;
                bad.widgets.first_mut().checked()?.warning.advanced.clear_high = th;
                error(bad, Field::WarningClear, ErrorCode::Hysteresis)?;
            }
        }
        let mut lambda = default_config();
        lambda.widgets.get_mut(1).checked()?.warning.mode = LimitMode::OutsideWindow;
        lambda.widgets.get_mut(1).checked()?.warning.advanced.trigger_high = 2.0;
        lambda.widgets.get_mut(1).checked()?.warning.advanced.clear_high = 1.0;
        error(lambda, Field::WarningMode, ErrorCode::Incompatible)?;
        for snooze in [0, 5, 900] {
            let mut candidate = default_config();
            candidate.widgets.get_mut(3).checked()?.warning.advanced.latch = true;
            candidate.widgets.get_mut(3).checked()?.warning.advanced.snooze_s = snooze;
            error(candidate.clone(), Field::WarningAcknowledge, ErrorCode::Reference)?;
            candidate.controls.screens[0].encoder_click = ControlAction::AcknowledgeWarnings;
            error(candidate.clone(), Field::WarningAcknowledge, ErrorCode::Reference)?;
            candidate.controls.screens[0].buttons[0].tap = ControlAction::AcknowledgeWarnings;
            check!(validate(candidate).is_ok(), "admissible c rejected");
        }
        Ok(())
    }

    #[test]
    /// Timing endpoints roundtrip through owned/in-place decoders; gauge/span capabilities match their table.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn all_inclusive_boundaries_capabilities_and_slot_equivalence() -> Result<(), String> {
        for smoothing in [0, 50, 250, 750, 5000] {
            for hold in [100, 750, 60000] {
                let mut candidate = default_config();
                candidate.widgets.first_mut().checked()?.advanced.smoothing_ms = smoothing;
                candidate.widgets.first_mut().checked()?.advanced.peak_hold_ms = hold;
                candidate.history_seconds = [10, 30, 120, 300, 900, 10, 900, 120];
                let value = validate(candidate).checked()?;
                let mut buf = [0; MAX_FILE_BYTES];
                let bytes = encode(&value, &mut buf).checked()?;
                check_eq!(decode(bytes).checked()?, value);
                check_eq!(ConfigSlot::new().load_at_boot(bytes).config, value);
            }
        }
        for kind in GaugeKind::ALL {
            for span in [Span::OneByOne, Span::TwoByOne, Span::TwoByTwo] {
                let mut widget = default_config().widgets.first().checked()?.clone();
                widget.gauge.kind = kind;
                widget.placement.span = span;
                let candidate = widget.capabilities();
                check_eq!(candidate.history, kind == GaugeKind::Numeric);
                check_eq!(candidate.markers(), kind != GaugeKind::Numeric);
                check_eq!(
                    candidate.secondary,
                    kind == GaugeKind::Numeric || span != Span::OneByOne
                );
                check_eq!(
                    candidate.band_labels(),
                    kind != GaugeKind::Numeric && span == Span::TwoByTwo
                );
                check_eq!(
                    candidate.statistics,
                    kind == GaugeKind::Numeric || span == Span::TwoByTwo
                );
            }
        }
        Ok(())
    }

    #[test]
    /// A v3 envelope cannot smuggle later control, window or display fields through nested deserialization.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn frozen_v3_rejects_v4_only_nested_vocabulary() -> Result<(), String> {
        let original = from_utf8(include_bytes!("fixtures/v3-default.json")).checked()?;
        for bad in [
            original.replacen("ToggleBoostUnits", "AcknowledgeWarnings", 1),
            original.replacen("\"High\"", "\"OutsideWindow\"", 1),
            original.replacen("\"High\"", "\"InsideWindow\"", 1),
            original.replacen("\"decimals\": 2", "\"readout\":\"FollowBoost\",\"decimals\": 2", 1),
        ] {
            check!(bad != original, "mutation must change the original JSON");
            check!(matches!(
                from_json_bytes(bad.as_bytes()),
                Err(ConfigError::Json { line: _, column: _ })
            ));
        }
        Ok(())
    }

    #[test]
    /// Dormant finite reference values survive; activating an out-of-channel-domain manual reference rejects.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn inactive_reference_is_retained_but_manual_activation_is_validated() -> Result<(), String> {
        for mode in [ReferenceMode::Off, ReferenceMode::Zero] {
            let mut candidate = default_config();
            candidate.widgets.get_mut(1).checked()?.advanced.reference = -5.0;
            candidate.widgets.get_mut(1).checked()?.advanced.reference_mode = mode;
            check!(validate(candidate.clone()).is_ok(), "admissible c rejected");
            candidate.widgets.get_mut(1).checked()?.advanced.reference_mode = ReferenceMode::Manual;
            error(candidate, Field::Reference, ErrorCode::Bounds)?;
        }
        Ok(())
    }

    #[test]
    /// Non-window high endpoints reject negative zero, preserving one canonical representation.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn inactive_high_endpoints_require_canonical_positive_zero() -> Result<(), String> {
        let mut candidate = default_config();
        candidate.widgets.first_mut().checked()?.warning.advanced.trigger_high = -0.0;
        error(candidate, Field::WarningTriggerHigh, ErrorCode::Bounds)?;
        let mut negative_clear = default_config();
        negative_clear
            .widgets
            .first_mut()
            .checked()?
            .warning
            .advanced
            .clear_high = -0.0;
        error(negative_clear, Field::WarningClearHigh, ErrorCode::Bounds)?;
        Ok(())
    }

    #[test]
    /// Rejected band count/index/text edits leave prior state byte-equivalent; valid edits replace only the label.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn band_edit_errors_target_fields_without_mutating_stored_state() -> Result<(), String> {
        let mut display = AdvancedDisplay::for_channel(Channel::Boost, false);
        let initial = display;
        let error = display.set_bands(&[Band::EMPTY; 4]).rejected()?;
        check_eq!(
            format!("{error:?}"),
            "ValidationError { code: Bounds, field: BandCount, view: None, widget: None, channel: None }"
        );
        check_eq!(display, initial);
        display
            .set_bands(&[
                Band::new(-1.0, 0.0, Color(0xFFFF), "LOW").checked()?,
                Band::new(0.0, 1.0, Color(0xFFFF), "MID").checked()?,
            ])
            .checked()?;
        let before = display;
        for label in ["123456", "     ", "\u{e9}", "\n"] {
            let failure = display.set_band_label(1, label).rejected()?;
            check_eq!(failure.field, Field::BandLabel(1));
            check_eq!(failure.code, ErrorCode::Text);
            check_eq!(display, before);
        }
        for index in [2, 3, usize::MAX] {
            let failure = display.set_band_label(index, "OK").rejected()?;
            check_eq!(failure.field, Field::BandCount);
            check_eq!(failure.code, ErrorCode::Bounds);
            check_eq!(display, before);
        }
        display.set_band_label(1, "NEW").checked()?;
        check_eq!(display.bands().get(1).checked()?.label(), "NEW");
        Ok(())
    }

    #[test]
    /// Current choice names fit bounded controls; unknown choices return the precise JSON error location.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn new_enum_spellings_are_bounded_and_unknown_values_report_json_location() -> Result<(), String> {
        let groups = [
            serde_json::to_value([
                Readout::Celsius,
                Readout::Fahrenheit,
                Readout::FollowBoost,
                Readout::Bar,
                Readout::Psi,
                Readout::Kpa,
                Readout::Volts,
                Readout::Lambda,
                Readout::Afr,
                Readout::LambdaAndAfr,
            ])
            .checked()?,
            serde_json::to_value([Secondary::None, Secondary::Bar, Secondary::Psi, Secondary::Kpa]).checked()?,
            serde_json::to_value([PeakSelection::Off, PeakSelection::Maximum, PeakSelection::Minimum]).checked()?,
            serde_json::to_value([ReferenceMode::Off, ReferenceMode::Zero, ReferenceMode::Manual]).checked()?,
            serde_json::to_value([Priority::Low, Priority::Normal, Priority::High, Priority::Critical]).checked()?,
            serde_json::to_value([
                LedPatternKind::Off,
                LedPatternKind::Solid,
                LedPatternKind::Blink,
                LedPatternKind::Breathe,
            ])
            .checked()?,
            serde_json::to_value([LimitMode::OutsideWindow, LimitMode::InsideWindow]).checked()?,
            serde_json::to_value([ControlAction::AcknowledgeWarnings]).checked()?,
        ];
        for values in groups {
            for value in values.as_array().checked()? {
                let text = value.as_str().checked()?;
                check!(text.is_ascii() && text.len() <= 20);
            }
        }
        for path in [
            "/widgets/0/advanced/readout",
            "/widgets/0/advanced/secondary",
            "/widgets/0/advanced/peak_mode",
            "/widgets/0/advanced/reference_mode",
            "/widgets/0/warning/priority",
            "/led/normal/kind",
        ] {
            let mut candidate = advanced_json()?;
            *candidate.pointer_mut(path).checked()? = "NotAChoice".into();
            let text = serde_json::to_string(&candidate).checked()?;
            check_eq!(
                from_json_bytes(text.as_bytes()),
                Err(ConfigError::Json {
                    line: 1,
                    column: text.find("\"NotAChoice\"").checked()? + 12
                })
            );
        }
        Ok(())
    }

    #[test]
    /// Reordered pretty JSON converges to identical compact JSON and binary, including boot-slot publication.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn pretty_reordered_advanced_json_normalizes_to_exact_compact_wire() -> Result<(), String> {
        let original = validate(default_config()).checked()?;
        let compact = to_json(&original).checked()?;
        // serde_json's sorted Value maps reorder Config and all nested custom fields.
        let reordered: serde_json::Value = serde_json::from_str(&compact).checked()?;
        let pretty = serde_json::to_string_pretty(&reordered).checked()?;
        check!(pretty.contains('\n'));
        check!(pretty.find("\"bands\"").checked()? < pretty.find("\"smoothing_ms\"").checked()?);
        let imported = from_json_bytes(pretty.as_bytes()).checked()?;
        check_eq!(to_json(&imported).checked()?, compact);
        let mut display_copy = [0; MAX_FILE_BYTES];
        let mut imported_bytes = [0; MAX_FILE_BYTES];
        let bytes = encode(&original, &mut display_copy).checked()?;
        check_eq!(bytes, encode(&imported, &mut imported_bytes).checked()?);
        check_eq!(ConfigSlot::new().load_at_boot(bytes).config, original);
        Ok(())
    }
}
