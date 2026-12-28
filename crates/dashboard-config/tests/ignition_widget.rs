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
//! Group-widget wire admission, precise repair and preserved scalar contracts.
#![cfg(feature = "json")]

/// Require a typed admission failure before inspecting the repair field.
#[cfg(test)]
#[path = "support/rejected.rs"]
pub mod rejected;
/// Checked fixture setup and failure diagnostics.
#[cfg(test)]
pub mod support;

/// Preserve admission and wire behavior for every case in this suite.
#[cfg(test)]
mod tests {
    use core::cmp::Ordering;
    use core::ops::ControlFlow;

    use dashboard_config::*;
    use serde_json::Value;

    use super::rejected::Rejected as _;
    use super::support::{Checked as _, check, check_eq};

    /// One stored edit, its expected field and exact candidate JSON repair suffix.
    struct WarningMutation(
        /// Change applied before validation.
        fn(&mut Widget),
        /// Expected validation cause or field.
        Field,
        /// Expected error code or repair location.
        &'static str,
    );

    /// Candidate mutation paired with its expected repair field.
    struct Mutation(
        /// Change applied before validation.
        fn(&mut Widget),
        /// Expected validation cause or field.
        Field,
    );

    /// Return a one-widget schema-seven JSON candidate with readout `mode`, without
    /// depending on the new factory.
    ///
    /// # Errors
    ///
    /// Returns serialization failures or the missing field in the current defaults.
    fn group_json(mode: &str) -> Result<Value, String> {
        let mut value: Value =
            serde_json::from_str(&to_json(&validate(default_config()).checked()?).checked()?).checked()?;
        *value.get_mut("version").checked()? = 7_u16.into();
        value
            .get_mut("widgets")
            .and_then(Value::as_array_mut)
            .checked()?
            .truncate(1);
        let widget = value.pointer_mut("/widgets/0").checked()?;
        *widget.get_mut("channel").checked()? = "IgnitionRetard".into();
        *widget.get_mut("label").checked()? = "IGN RETARD".into();
        *widget.pointer_mut("/display/decimals").checked()? = 1_u8.into();
        for flag in ["graph", "average", "extrema", "trend", "afr"] {
            *widget
                .pointer_mut("/display")
                .and_then(|display| display.get_mut(flag))
                .checked()? = false.into();
        }
        *widget.pointer_mut("/advanced/readout").checked()? = mode.into();
        *widget.pointer_mut("/warning/enabled").checked()? = false.into();
        *widget.pointer_mut("/warning/mode").checked()? = "Low".into();
        *widget.pointer_mut("/warning/trigger").checked()? = 0.0_f64.into();
        *widget.pointer_mut("/warning/clear").checked()? = 0.0_f64.into();
        *widget.pointer_mut("/warning/min_load_percent").checked()? = 0.0_f64.into();
        Ok(value)
    }

    #[test]
    /// Each explicit group mode survives JSON, binary and current-only boot decoding.
    ///
    /// # Errors
    ///
    /// Returns an error for the rejected mode, codec failure or disagreement between exported and boot layouts.
    fn three_group_modes_roundtrip() -> Result<(), String> {
        for mode in ["IgnitionNumeric", "IgnitionStatus", "IgnitionStatusAndNumber"] {
            let value = group_json(mode)?;
            let admitted = from_json_bytes(&serde_json::to_vec(&value).checked()?).checked()?;
            let mut storage = [0; MAX_FILE_BYTES];
            let bytes = encode(&admitted, &mut storage).checked()?;
            check_eq!(decode(bytes).checked()?, admitted);
            check_eq!(ConfigSlot::new().load_at_boot(bytes).config, admitted);
            let exported: Value = serde_json::from_str(&to_json(&admitted).checked()?).checked()?;
            check_eq!(
                exported
                    .pointer("/widgets/0/advanced/readout")
                    .and_then(Value::as_str)
                    .checked()?,
                mode
            );
        }
        Ok(())
    }

    #[test]
    /// Firmware storage rejects legacy schema six even when host migration admits it.
    ///
    /// # Errors
    ///
    /// Returns an error for rejection by the host, admission by firmware or a failed current-schema reload.
    fn schema_six_is_host_only_and_slot_recovers() -> Result<(), String> {
        let bytes = include_bytes!("fixtures/v6-default.eav");
        check!(decode(bytes).is_ok());
        let mut slot = ConfigSlot::new();
        check_eq!(slot.load_at_boot(bytes).fault, Some(ConfigError::Version));
        let current = validate(default_config()).checked()?;
        let mut storage = [0; MAX_FILE_BYTES];
        let encoded = encode(&current, &mut storage).checked()?;
        check_eq!(slot.load_at_boot(encoded).fault, None);
        Ok(())
    }

    #[test]
    /// Each unavailable scalar feature has an exact repair path, without assigning a scalar channel.
    ///
    /// # Errors
    ///
    /// Returns an error for a malformed candidate, interrupted traversal, missing repair location or invalid admission.
    fn unsupported_group_features_remain_repairable() -> Result<(), String> {
        for (path, bad) in [
            ("/display/graph", serde_json::json!(true)),
            ("/display/average", serde_json::json!(true)),
            ("/display/extrema", serde_json::json!(true)),
            ("/display/trend", serde_json::json!(true)),
            ("/display/afr", serde_json::json!(true)),
            ("/gauge/kind", serde_json::json!("Circular")),
            ("/advanced/smoothing_ms", serde_json::json!(50_u16)),
            ("/advanced/secondary", serde_json::json!("Psi")),
            ("/advanced/peak_mode", serde_json::json!("Maximum")),
            ("/advanced/reference_mode", serde_json::json!("Zero")),
            (
                "/advanced/bands",
                serde_json::json!([{"min":0.0_f64,"max":1.0_f64,"color":"#FFFFFF","label":""}]),
            ),
        ] {
            let mut value = group_json("IgnitionNumeric")?;
            *value.pointer_mut(&format!("/widgets/0{path}")).checked()? = bad;
            let bytes = serde_json::to_vec(&value).checked()?;
            let candidate = parse_current_json_candidate(&bytes).checked()?;
            let mut issues = Vec::new();
            let traversal = visit_validation(&candidate, |issue| {
                issues.push(issue);
                ControlFlow::Continue(())
            });
            check_eq!(traversal, ControlFlow::Continue(None), "all diagnostics for {path}");
            check!(
                issues.iter().any(|issue| {
                    issue.location.to_string() == format!("/widgets/0{path}") && issue.error.channel.is_none()
                }),
                "{path}: {issues:?}"
            );
            check!(from_json_bytes(&bytes).is_err(), "{path}");
        }
        Ok(())
    }

    /// Return a single group candidate with footprint `span` and mounting `orientation`.
    ///
    /// # Errors
    ///
    /// Returns a capacity failure if even one widget cannot be retained.
    fn group_config(
        span: Span,
        orientation: Orientation,
    ) -> Result<Config, String> {
        let mut config = default_config();
        config.widgets.clear();
        config.orientation = orientation;
        config
            .widgets
            .push(default_ignition_widget(
                1,
                1,
                Placement {
                    column: 0,
                    row: 0,
                    span,
                },
            ))
            .checked()?;
        Ok(config)
    }

    #[test]
    /// Every supported group presentation fits every span/mounting and leaves scalar features inactive.
    ///
    /// # Errors
    ///
    /// Returns an error for a layout increase, wire mismatch, incorrect capability or failed widget roundtrip.
    fn factory_geometry_modes_and_scalar_wire_identity() -> Result<(), String> {
        // Native ceilings observed on the pinned Windows compiler before migration.
        // These are host layouts and do not estimate linked firmware memory.
        let sizes = [
            size_of::<Widget>(),
            size_of::<AdvancedDisplay>(),
            size_of::<Config>(),
            size_of::<BootConfig>(),
        ];
        let limits = [232, 64, 15_440, 15_480];
        check!(
            sizes.into_iter().zip(limits).all(|(size, limit)| size <= limit),
            "Widget={} AdvancedDisplay={} Config={} BootConfig={}",
            sizes[0],
            sizes[1],
            sizes[2],
            sizes[3]
        );
        check_eq!(Channel::ALL.len(), 8);
        check_eq!(WidgetChannel::ALL.len(), 9);
        check_eq!(size_of::<WidgetChannel>(), size_of::<Channel>());
        check_eq!(size_of::<AdvancedDisplay>(), 64);
        for (index, channel) in Channel::ALL.into_iter().enumerate() {
            let selector = WidgetChannel::from(channel);
            check_eq!(selector.scalar(), Some(channel));
            check_eq!(selector.label(), channel.label());
            check_eq!(selector.domain(), channel.domain());
            let mut scalar = [0; 4];
            let mut selected = [0; 4];
            check_eq!(
                postcard::to_slice(&channel, &mut scalar).checked()?,
                postcard::to_slice(&selector, &mut selected).checked()?
            );
            check_eq!(selected[0], u8::try_from(index).checked()?);
            check_eq!(
                serde_json::to_string(&selector).checked()?,
                serde_json::to_string(&channel).checked()?
            );
        }
        for orientation in Orientation::ALL {
            for span in [Span::OneByOne, Span::TwoByOne, Span::TwoByTwo] {
                let config = group_config(span, orientation)?;
                let widget = config.widgets.first().checked()?;
                check_eq!(widget.channel.scalar(), None);
                check_eq!(widget.display.decimals, 1);
                check_eq!(widget.advanced.readout, Readout::IgnitionStatusAndNumber);
                let capabilities = widget.capabilities();
                check_eq!(
                    capabilities,
                    WidgetCapabilities {
                        secondary: false,
                        history: false,
                        gauge: GaugeDecoration::None,
                        statistics: false
                    }
                );
                check!(
                    !widget.shows_graph()
                        && !widget.shows_trend()
                        && !widget.shows_average()
                        && !widget.shows_extrema()
                );
                check_eq!(
                    default_widget_for_channel(widget.channel, widget.id, widget.view, widget.placement),
                    *widget
                );
                for mode in [
                    Readout::IgnitionNumeric,
                    Readout::IgnitionStatus,
                    Readout::IgnitionStatusAndNumber,
                ] {
                    for decimals in 0..=3 {
                        let mut candidate = config.clone();
                        candidate.widgets.first_mut().checked()?.advanced.readout = mode;
                        candidate.widgets.first_mut().checked()?.display.decimals = decimals;
                        let admitted = validate(candidate).checked()?;
                        let mut storage = [0; MAX_FILE_BYTES];
                        check_eq!(decode(encode(&admitted, &mut storage).checked()?).checked()?, admitted);
                    }
                    for channel in Channel::ALL {
                        check!(!mode.compatible(channel));
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    /// Dormant degree fields retain legal nondefaults while rejecting nonfinite/out-of-range/order violations.
    ///
    /// # Errors
    ///
    /// Returns an error for changed dormant settings or an incorrect validation field or channel after mutation.
    fn dormant_group_fields_are_preserved_and_bounded() -> Result<(), String> {
        let mut config = group_config(Span::OneByOne, Orientation::Landscape)?;
        let widget = config.widgets.first_mut().checked()?;
        widget.gauge.expand = true;
        widget.gauge.min = -300.0;
        widget.gauge.max = 250.0;
        widget.display.graph_range = GraphRange::Fixed {
            min: -327.68,
            max: 327.67,
        };
        widget.advanced.reference = -123.45;
        widget.advanced.peak_hold_ms = 60000;
        widget.warning.mode = LimitMode::Low;
        widget.warning.trigger = -327.68;
        widget.warning.clear = 0.0;
        let admitted = validate(config.clone()).checked()?;
        check_eq!(
            from_json_bytes(to_json(&admitted).checked()?.as_bytes()).checked()?,
            admitted
        );
        let mutations: &[Mutation] = &[
            Mutation(|edited| edited.display.decimals = 4, Field::Decimals),
            Mutation(|edited| edited.gauge.min = -327.69, Field::GaugeRange),
            Mutation(|edited| edited.gauge.max = 327.68, Field::GaugeRange),
            Mutation(|edited| edited.gauge.max = edited.gauge.min, Field::GaugeRange),
            Mutation(|edited| edited.advanced.reference = f32::NAN, Field::Reference),
            Mutation(|edited| edited.advanced.reference = 327.68, Field::Reference),
            Mutation(|edited| edited.advanced.reference = -327.69, Field::Reference),
            Mutation(|edited| edited.advanced.peak_hold_ms = 99, Field::PeakHold),
            Mutation(
                |edited| edited.display.graph_range = GraphRange::Fixed { min: 1.0, max: 1.0 },
                Field::GraphRange,
            ),
            Mutation(
                |edited| {
                    edited.display.graph_range = GraphRange::Fixed {
                        min: f32::NEG_INFINITY,
                        max: 1.0,
                    }
                },
                Field::GraphRange,
            ),
            Mutation(|edited| edited.warning.trigger = f32::INFINITY, Field::WarningTrigger),
            Mutation(
                |edited| {
                    edited.warning.trigger = -10.0;
                    edited.warning.clear = -20.0;
                },
                Field::WarningClear,
            ),
            Mutation(|edited| edited.warning.on_ms = 0, Field::WarningOn),
            Mutation(|edited| edited.warning.off_ms = 0, Field::WarningOff),
            Mutation(|edited| edited.warning.min_load_percent = 101.0, Field::WarningLoad),
        ];
        for &Mutation(mutate, field) in mutations {
            let mut candidate = config.clone();
            mutate(candidate.widgets.first_mut().checked()?);
            let error = validate(candidate).rejected()?;
            check_eq!(error.field, field);
            check_eq!(error.channel, None);
        }
        Ok(())
    }

    #[test]
    /// All current group tags and new properties reject in each historical advanced-widget JSON shape.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid historical setup or a new tag accepted by an older reader.
    fn frozen_schemas_reject_new_widget_vocabulary() -> Result<(), String> {
        for fixture in [
            include_bytes!("fixtures/v4-default.json").as_slice(),
            include_bytes!("fixtures/v5-default.json"),
            include_bytes!("fixtures/v6-default.json"),
        ] {
            let original: Value = serde_json::from_slice(fixture).checked()?;
            for (path, value) in [
                ("/channel", "IgnitionRetard"),
                ("/advanced/readout", "IgnitionNumeric"),
                ("/advanced/readout", "IgnitionStatus"),
                ("/advanced/readout", "IgnitionStatusAndNumber"),
            ] {
                let mut candidate = original.clone();
                *candidate.pointer_mut(&format!("/widgets/0{path}")).checked()? = value.into();
                check!(matches!(
                    from_json_bytes(&serde_json::to_vec(&candidate).checked()?),
                    Err(ConfigError::Json { line: _, column: _ })
                ));
            }
            let mut candidate = original;
            let advanced = candidate
                .pointer_mut("/widgets/0/advanced")
                .and_then(Value::as_object_mut)
                .checked()?;
            check_eq!(
                advanced.insert("unknown".into(), true.into()),
                None,
                "new advanced field"
            );
            check!(matches!(
                from_json_bytes(&serde_json::to_vec(&candidate).checked()?),
                Err(ConfigError::Json { line: _, column: _ })
            ));
        }
        Ok(())
    }

    #[test]
    /// Full mixed scalar/group documents preserve all sixty-four instances within unchanged byte limits.
    ///
    /// # Errors
    ///
    /// Returns an error for failed placement, capacity exhaustion or changed data after binary or JSON decoding.
    fn maximum_mixed_document_stays_bounded() -> Result<(), String> {
        for orientation in Orientation::ALL {
            let mut config = default_config();
            config.orientation = orientation;
            config.views.clear();
            config.widgets.clear();
            for view in 1..=8 {
                config
                    .views
                    .push(View {
                        id: view,
                        name: "Mixed".try_into().checked()?,
                        orientation: None,
                    })
                    .checked()?;
                for (cell, channel) in (0_u8..8).zip(Channel::ALL) {
                    let selector = if cell.is_multiple_of(2) {
                        WidgetChannel::IgnitionRetard
                    } else {
                        channel.into()
                    };
                    let columns = orientation.geometry().columns();
                    config
                        .widgets
                        .push(default_widget_for_channel(
                            selector,
                            u16::from(view) * 8 + u16::from(cell),
                            view,
                            Placement {
                                column: cell.checked_rem(columns).checked()?,
                                row: cell.checked_div(columns).checked()?,
                                span: Span::OneByOne,
                            },
                        ))
                        .checked()?;
                }
            }
            check_eq!(config.widgets.len(), 64);
            let admitted = validate(config).checked()?;
            let mut storage = [0; MAX_FILE_BYTES];
            let binary = encode(&admitted, &mut storage).checked()?;
            check!(binary.len() <= 0x4000);
            check_eq!(ConfigSlot::new().load_at_boot(binary).config, admitted);
            let json = to_json(&admitted).checked()?;
            check!(json.len() <= 0x0002_0000);
            check_eq!(from_json_bytes(json.as_bytes()).checked()?, admitted);
        }
        Ok(())
    }

    /// Return a checksummed envelope for arbitrary `payload` and `version`, allowing negative wire tests.
    ///
    /// # Errors
    ///
    /// Reports a payload length exceeding the 16-bit envelope field.
    fn envelope(
        version: u16,
        payload: &[u8],
    ) -> Result<Vec<u8>, String> {
        let mut bytes = b"EAV1".to_vec();
        bytes.extend_from_slice(&version.to_le_bytes());
        bytes.extend_from_slice(&u16::try_from(payload.len()).checked()?.to_le_bytes());
        let mut checked = bytes.clone();
        checked.extend_from_slice(payload);
        bytes.extend_from_slice(&crc32(&checked).to_le_bytes());
        bytes.extend_from_slice(payload);
        Ok(bytes)
    }

    #[test]
    /// Resealed legacy/new tags, unknown fields and trailing bytes cannot publish a partial group configuration.
    ///
    /// # Errors
    ///
    /// Returns an error for incorrect handling of resealed tags, trailing bytes, unknown fields or slot recovery.
    fn group_shape_and_binary_consumption_fail_closed() -> Result<(), String> {
        let config = validate(group_config(Span::OneByOne, Orientation::Landscape)?).checked()?;
        let mut storage = [0; MAX_FILE_BYTES];
        let original = encode(&config, &mut storage).checked()?.to_vec();
        let mut slot = ConfigSlot::new();
        check_eq!(slot.load_at_boot(&original).fault, None);
        let mut payload = original.get(HEADER_BYTES..).checked()?.to_vec();
        payload.push(0);
        let trailing = envelope(VERSION, &payload)?;
        check_eq!(decode(&trailing), Err(ConfigError::Payload));
        check_eq!(slot.load_at_boot(&trailing).fault, Some(ConfigError::Payload));
        check_eq!(
            slot.load_at_boot(&trailing).config,
            validate(default_config()).checked()?
        );
        check_eq!(payload.pop(), Some(0), "undo exactly the trailing byte");
        *payload.first_mut().checked()? = 6;
        check_eq!(decode(&envelope(6, &payload)?), Err(ConfigError::Payload));
        check_eq!(slot.load_at_boot(&original).config, config);
        for path in ["/channel", "/advanced/readout"] {
            let mut candidate = group_json("IgnitionNumeric")?;
            *candidate.pointer_mut(&format!("/widgets/0{path}")).checked()? = "Unknown".into();
            check!(matches!(
                from_json_bytes(&serde_json::to_vec(&candidate).checked()?),
                Err(ConfigError::Json { line: _, column: _ })
            ));
        }
        let mut candidate = group_json("IgnitionNumeric")?;
        let widget = candidate
            .pointer_mut("/widgets/0")
            .and_then(Value::as_object_mut)
            .checked()?;
        check_eq!(widget.insert("unknown".into(), true.into()), None, "new widget field");
        check!(matches!(
            from_json_bytes(&serde_json::to_vec(&candidate).checked()?),
            Err(ConfigError::Json { line: _, column: _ })
        ));
        let mut json = serde_json::to_vec(&group_json("IgnitionNumeric")?).checked()?;
        json.extend_from_slice(b" {}");
        check!(matches!(
            from_json_bytes(&json),
            Err(ConfigError::Json { line: _, column: _ })
        ));
        Ok(())
    }

    #[test]
    /// Shared group warnings admit both popup presentations without allocating separate cylinder settings.
    ///
    /// # Errors
    ///
    /// Returns an error for a mismatched presentation or altered numeric threshold, message or applicability.
    fn shared_group_warnings_accept_zero_hysteresis_and_both_presentations() -> Result<(), String> {
        for presentation in ["Global", "CylinderLines"] {
            let mut value = group_json("IgnitionNumeric")?;
            let widget = value.pointer_mut("/widgets/0").checked()?;
            *widget.pointer_mut("/advanced/ignition_warning").checked()? = presentation.into();
            *widget.pointer_mut("/warning/enabled").checked()? = true.into();
            *widget.pointer_mut("/warning/mode").checked()? = "Low".into();
            *widget.pointer_mut("/warning/trigger").checked()? = 0.0_f64.into();
            *widget.pointer_mut("/warning/clear").checked()? = 0.0_f64.into();
            *widget.pointer_mut("/warning/min_load_percent").checked()? = 0.0_f64.into();
            *widget.pointer_mut("/warning/message").checked()? = "Ignition retarded".into();
            let admitted = from_json_bytes(&serde_json::to_vec(&value).checked()?).checked()?;
            let exported: Value = serde_json::from_str(&to_json(&admitted).checked()?).checked()?;
            check_eq!(
                exported
                    .pointer("/widgets/0/advanced/ignition_warning")
                    .and_then(Value::as_str)
                    .checked()?,
                presentation
            );
        }
        let config = group_config(Span::OneByOne, Orientation::Landscape)?;
        let warning = &config.widgets.first().checked()?.warning;
        check!(warning.enabled);
        check_eq!(warning.message.as_str(), "Ignition retarded");
        check_eq!(warning.mode, LimitMode::Low);
        // These are numeric thresholds. Either zero sign compares equal, and NaN never does.
        for (field, value) in [
            ("trigger", warning.trigger),
            ("clear", warning.clear),
            ("minimum load", warning.min_load_percent),
        ] {
            check_eq!(
                value.partial_cmp(&0.0),
                Some(Ordering::Equal),
                "{field}: expected zero, got {value:?}"
            );
        }
        check_eq!(warning.applicability, Applicability::DemoOnly);
        Ok(())
    }

    #[test]
    /// Group-only threshold/applicability invariants reject even disabled candidates, without weakening scalar
    /// hysteresis.
    ///
    /// # Errors
    ///
    /// Returns an error for any wrong repair location, accepted invalid field or rejected admissible warning pair.
    fn shared_warning_bounds_and_repair_locations_are_explicit() -> Result<(), String> {
        let baseline = group_config(Span::OneByOne, Orientation::Landscape)?;
        let mutations: &[WarningMutation] = &[
            WarningMutation(
                |edited| edited.warning.mode = LimitMode::High,
                Field::WarningMode,
                "/warning/mode",
            ),
            WarningMutation(
                |edited| edited.warning.applicability = Applicability::VehicleAndDemo,
                Field::WarningApplicability,
                "/warning/applicability",
            ),
            WarningMutation(
                |edited| edited.warning.min_load_percent = 1.0,
                Field::WarningLoad,
                "/warning/min_load_percent",
            ),
            WarningMutation(
                |edited| edited.warning.trigger = 0.01,
                Field::WarningTrigger,
                "/warning/trigger",
            ),
            WarningMutation(
                |edited| edited.warning.trigger = -327.69,
                Field::WarningTrigger,
                "/warning/trigger",
            ),
            WarningMutation(
                |edited| edited.warning.clear = 0.01,
                Field::WarningClear,
                "/warning/clear",
            ),
            WarningMutation(
                |edited| edited.warning.clear = -1.0,
                Field::WarningClear,
                "/warning/clear",
            ),
        ];
        for enabled in [false, true] {
            for &WarningMutation(mutate, field, path) in mutations {
                let mut config = baseline.clone();
                let widget = config.widgets.first_mut().checked()?;
                widget.warning.enabled = enabled;
                mutate(widget);
                check_eq!(validate(config.clone()).rejected()?.field, field);
                let mut locations = Vec::new();
                let traversal = visit_validation(&config, |issue| {
                    if issue.error.field == field {
                        locations.push(issue.location.to_string());
                    }
                    ControlFlow::Continue(())
                });
                check_eq!(traversal, ControlFlow::Continue(None), "full invalid traversal");
                check!(!locations.is_empty(), "missing repair location for {field:?}");
                for location in locations {
                    check_eq!(location, format!("/widgets/0{path}"));
                }
            }
        }
        for (trigger, clear) in [(-327.68, -327.68), (-327.68, 0.0), (-2.5, -1.0), (0.0, 0.0)] {
            let mut config = baseline.clone();
            let warning = &mut config.widgets.first_mut().checked()?.warning;
            warning.trigger = trigger;
            warning.clear = clear;
            check!(validate(config).is_ok(), "admissible config rejected");
        }
        let mut scalar = default_config();
        scalar.widgets.truncate(1);
        let scalar_warning = &mut scalar.widgets.first_mut().checked()?.warning;
        scalar_warning.mode = LimitMode::Low;
        scalar_warning.trigger = 0.0;
        scalar_warning.clear = 0.0;
        check_eq!(validate(scalar).rejected()?.field, Field::WarningClear);
        let mut invalid_selector = default_config();
        invalid_selector
            .widgets
            .first_mut()
            .checked()?
            .advanced
            .ignition_warning = IgnitionWarningPresentation::CylinderLines;
        check_eq!(
            validate(invalid_selector).rejected()?.field,
            Field::IgnitionWarningPresentation
        );
        Ok(())
    }

    #[test]
    /// The new required bounded selector rejects unknown/missing tags and never enters historical widget schemas.
    ///
    /// # Errors
    ///
    /// Returns an error for a selector that cannot roundtrip or a malformed or historical tag that was accepted.
    fn ignition_warning_selector_has_a_closed_current_wire_contract() -> Result<(), String> {
        for presentation in [
            IgnitionWarningPresentation::Global,
            IgnitionWarningPresentation::CylinderLines,
        ] {
            let mut config = group_config(Span::OneByOne, Orientation::Landscape)?;
            config.widgets.first_mut().checked()?.advanced.ignition_warning = presentation;
            let admitted = validate(config).checked()?;
            let mut storage = [0; MAX_FILE_BYTES];
            let bytes = encode(&admitted, &mut storage).checked()?;
            check_eq!(decode(bytes).checked()?, admitted);
            check_eq!(ConfigSlot::new().load_at_boot(bytes).config, admitted);
        }
        for fixture in [
            include_bytes!("fixtures/v4-default.json").as_slice(),
            include_bytes!("fixtures/v5-default.json"),
            include_bytes!("fixtures/v6-default.json"),
        ] {
            let mut value: Value = serde_json::from_slice(fixture).checked()?;
            let advanced = value
                .pointer_mut("/widgets/0/advanced")
                .and_then(Value::as_object_mut)
                .checked()?;
            check_eq!(
                advanced.insert("ignition_warning".into(), "Global".into()),
                None,
                "historical selector absent"
            );
            check!(matches!(
                from_json_bytes(&serde_json::to_vec(&value).checked()?),
                Err(ConfigError::Json { line: _, column: _ })
            ));
        }
        let original = group_json("IgnitionNumeric")?;
        let mut unknown = original.clone();
        *unknown.pointer_mut("/widgets/0/advanced/ignition_warning").checked()? = "Unknown".into();
        check!(matches!(
            from_json_bytes(&serde_json::to_vec(&unknown).checked()?),
            Err(ConfigError::Json { line: _, column: _ })
        ));
        let mut missing = original;
        check!(
            missing
                .pointer_mut("/widgets/0/advanced")
                .checked()?
                .as_object_mut()
                .and_then(|object| object.remove("ignition_warning"))
                .is_some(),
            "missing ignition warning fixture"
        );
        check!(matches!(
            from_json_bytes(&serde_json::to_vec(&missing).checked()?),
            Err(ConfigError::Json { line: _, column: _ })
        ));
        Ok(())
    }

    #[test]
    /// Malformed popup tags cannot bypass canonical admission or leave a partially decoded group in a reused slot.
    ///
    /// # Errors
    ///
    /// Returns an error for the failing malformed selector, fallback, reload or derived fuel check.
    fn binary_popup_selector_failures_restore_defaults_and_allow_reload() -> Result<(), String> {
        let mut config = group_config(Span::OneByOne, Orientation::PortraitInverted)?;
        config.views.first_mut().checked()?.name = "Retard test".try_into().checked()?;
        config.controls.hold_ms = 1234;
        config.history_seconds = [900; 8];
        config.fuel = Fuel::Stoichiometric { ratio: 12.5 };
        let global = validate(config.clone()).checked()?;
        config.widgets.first_mut().checked()?.advanced.ignition_warning = IgnitionWarningPresentation::CylinderLines;
        let lines = validate(config).checked()?;
        let mut storage = [0; MAX_FILE_BYTES];
        let global_bytes = encode(&global, &mut storage).checked()?.to_vec();
        let lines_bytes = encode(&lines, &mut storage).checked()?.to_vec();
        let payload = lines_bytes.get(HEADER_BYTES..).checked()?;
        // Locate the one changed logical field without hard-coding offsets of earlier variable-length fields.
        let differences: Vec<_> = global_bytes
            .get(HEADER_BYTES..)
            .checked()?
            .iter()
            .zip(payload)
            .enumerate()
            .filter_map(|(index, (original, changed))| (original != changed).then_some(index))
            .collect();
        check_eq!(global_bytes.len(), lines_bytes.len());
        check_eq!(differences.len(), 1);
        let selector = *differences.first().checked()?;
        check_eq!(*global_bytes.get(HEADER_BYTES + selector).checked()?, 0);
        check_eq!(*payload.get(selector).checked()?, 1);

        let mut unknown = payload.to_vec();
        *unknown.get_mut(selector).checked()? = 2;
        let mut overlong = payload.get(..selector).checked()?.to_vec();
        overlong.extend_from_slice(&[0x81, 0]);
        overlong.extend_from_slice(payload.get(selector + 1..).checked()?);
        let missing = payload.get(..selector).checked()?.to_vec();
        let mut truncated = missing.clone();
        truncated.push(0x81);
        let defaults = validate(default_config()).checked()?;
        let mut slot = ConfigSlot::new();
        for (name, bad_payload) in [
            ("unknown", unknown),
            ("overlong", overlong),
            ("missing", missing),
            ("truncated varint", truncated),
        ] {
            let preload = slot.load_at_boot(&lines_bytes);
            check_eq!(preload.fault, None, "{name}: preload");
            check_eq!(preload.config, lines, "{name}: preload");
            let bad = envelope(VERSION, &bad_payload)?;
            check_eq!(decode(&bad), Err(ConfigError::Payload), "{name}: owned decoder");
            let loaded = slot.load_at_boot(&bad);
            check_eq!(loaded.fault, Some(ConfigError::Payload), "{name}: boot fault");
            check_eq!(loaded.config, defaults, "{name}: complete fallback");
            check_eq!(
                loaded.config.stoich().to_bits(),
                defaults.stoich().to_bits(),
                "{name}: derived fuel fallback"
            );
            let reload = slot.load_at_boot(&lines_bytes);
            check_eq!(reload.fault, None, "{name}: reload");
            check_eq!(reload.config, lines, "{name}: reload");
            check_eq!(
                reload.config.stoich().to_bits(),
                12.5_f32.to_bits(),
                "{name}: derived fuel reload"
            );
        }
        Ok(())
    }

    #[test]
    /// Enabled group latch/snooze needs an onboard Dashboard acknowledgment; an encoder alone is insufficient.
    ///
    /// # Errors
    ///
    /// Returns an error for incorrect warning admission, widget attribution or acknowledgment reachability.
    fn group_warning_acknowledgment_requires_reachable_onboard_binding() -> Result<(), String> {
        for presentation in [
            IgnitionWarningPresentation::Global,
            IgnitionWarningPresentation::CylinderLines,
        ] {
            for (enabled, latch, snooze_s, needs_ack) in [
                (true, false, 0, false),
                (true, true, 0, true),
                (true, false, 5, true),
                (true, false, 900, true),
                (true, true, 900, true),
                (false, true, 0, false),
                (false, false, 5, false),
                (false, true, 900, false),
            ] {
                let mut config = group_config(Span::OneByOne, Orientation::Landscape)?;
                let widget = config.widgets.first_mut().checked()?;
                widget.advanced.ignition_warning = presentation;
                widget.warning.enabled = enabled;
                widget.warning.advanced.latch = latch;
                widget.warning.advanced.snooze_s = snooze_s;
                for encoder_only in [false, true] {
                    let mut candidate = config.clone();
                    if encoder_only {
                        candidate
                            .controls
                            .screens
                            .get_mut(ControlPage::Dashboard.index())
                            .checked()?
                            .encoder_click = ControlAction::AcknowledgeWarnings;
                    }
                    if needs_ack {
                        let error = validate(candidate).rejected()?;
                        check_eq!(error.field, Field::WarningAcknowledge);
                        check_eq!(error.code, ErrorCode::Reference);
                        check_eq!(error.widget, Some(1));
                        check_eq!(error.channel, None);
                    } else {
                        check!(validate(candidate).is_ok(), "admissible candidate rejected");
                    }
                }
                for hold in [false, true] {
                    let mut candidate = config.clone();
                    let button = &mut candidate
                        .controls
                        .screens
                        .get_mut(ControlPage::Dashboard.index())
                        .checked()?
                        .buttons[2];
                    if hold {
                        button.hold = ControlAction::AcknowledgeWarnings;
                    } else {
                        button.tap = ControlAction::AcknowledgeWarnings;
                    }
                    check!(validate(candidate).is_ok(), "admissible candidate rejected");
                }
            }
        }
        Ok(())
    }
}
