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
//! Multi-error traversal, causal suppression and stable JSON-location contracts.
#[cfg(test)]
#[path = "support/rejected.rs"]
pub mod rejected;
#[cfg(test)]
pub mod support;
#[cfg(test)]
mod tests {
    //! Exercise complete admission and rejection paths without publishing partial state.
    use core::ops::ControlFlow;

    use dashboard_config::*;

    use super::rejected::Rejected as _;
    use super::support::{Checked as _, check, check_eq};

    /// Visit every issue in `config`, returning deterministic ordered errors.
    ///
    /// # Errors
    /// Reports a candidate that unexpectedly validates or terminates early.
    fn issues(config: &Config) -> Result<Vec<ValidationIssue>, String> {
        let mut issues = Vec::new();
        check_eq!(
            visit_validation(config, |issue| {
                issues.push(issue);
                ControlFlow::Continue(())
            }),
            ControlFlow::Continue(None)
        );
        Ok(issues)
    }

    #[test]
    /// Bad references/IDs do not suppress independent errors or invent overlap coordinates for invalid placements.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn independent_errors_survive_bad_geometry_references_and_duplicate_ids() -> Result<(), String> {
        let mut config = default_config();
        config
            .views
            .push(View {
                id: 2,
                name: "SECOND".try_into().checked()?,
                orientation: None,
            })
            .checked()?;
        config.views.push(config.views.get(1).checked()?.clone()).checked()?;
        config.views.get_mut(2).checked()?.name = " ".try_into().checked()?;
        config.widgets.first_mut().checked()?.view = 255;
        config.widgets.first_mut().checked()?.placement.column = 255;
        config.widgets.first_mut().checked()?.label = " ".try_into().checked()?;
        config.widgets.get_mut(1).checked()?.id = config.widgets.first().checked()?.id;
        config.widgets.get_mut(2).checked()?.placement = config.widgets.get(1).checked()?.placement;
        config.sources.get_mut(Channel::Oil.index()).checked()?.freshness_ms = 0;
        let found = issues(&config)?;
        check_eq!(found.first().checked()?.error, validate(config.clone()).rejected()?);
        check_eq!(found.first().checked()?.error.field, Field::ViewId);
        check_eq!(found.first().checked()?.location.view_index(), Some(2));
        check!(
            found
                .iter()
                .any(|i| i.error.field == Field::ViewName && i.location.view_index() == Some(2))
        );
        for field in [Field::WidgetView, Field::Placement, Field::Label] {
            check!(
                found
                    .iter()
                    .any(|i| i.error.field == field && i.location.widget_index() == Some(0))
            );
        }
        check!(
            found
                .iter()
                .any(|i| i.error.code == ErrorCode::Duplicate && i.location.widget_index() == Some(1))
        );
        check!(
            found
                .iter()
                .any(|i| i.error.code == ErrorCode::Overlap && i.location.widget_index() == Some(2))
        );
        check!(
            found
                .iter()
                .any(|i| i.error.field == Field::SourceFreshness && i.location.channel_index() == Some(1))
        );
        check!(
            !found
                .iter()
                .any(|i| i.error.code == ErrorCode::Overlap && i.location.widget_index() == Some(0))
        );
        check_eq!(
            found
                .iter()
                .find(|i| i.error.field == Field::Label)
                .checked()?
                .location
                .to_string(),
            "/widgets/0/label"
        );
        Ok(())
    }

    #[test]
    /// A visitor break emits only the same first issue returned by single-error validation.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn break_stops_at_the_existing_first_error() -> Result<(), String> {
        let mut config = default_config();
        config.version = 999;
        config.catalogue_version = 999;
        let mut calls = 0_i32;
        let mut observed = None;
        check_eq!(
            visit_validation(&config, |issue| {
                calls += 1_i32;
                observed = Some(issue.error.field);
                ControlFlow::Break(())
            }),
            ControlFlow::Break(())
        );
        check_eq!(calls, 1_i32);
        check_eq!(observed, Some(Field::Version));
        Ok(())
    }

    #[test]
    /// Control/color/fuel errors accumulate, while invalid fuel inputs prevent misleading derived-math errors.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn nested_helpers_collect_independent_fields_and_skip_derived_fuel_math() -> Result<(), String> {
        let mut config = default_config();
        config.controls.hold_ms = 0;
        config.controls.screens[0].buttons[3].hold = ControlAction::NextScreen;
        config.widgets.first_mut().checked()?.colors.label = config.widgets.first().checked()?.colors.background;
        config.widgets.first_mut().checked()?.colors.value = config.widgets.first().checked()?.colors.background;
        config.fuel = Fuel::ethanol_blend(Blend {
            percent: f32::NAN,
            gasoline_stoich: 0.0,
            ethanol_stoich: 0.0,
            gasoline_density: 0.0,
            ethanol_density: 0.0,
            ..Blend::illustrative()
        });
        let found = issues(&config)?;
        for field in [
            Field::Controls(ControlError::HoldDuration),
            Field::Controls(ControlError::ReservedRecovery {
                page: ControlPage::Dashboard,
            }),
            Field::Color(ColorRole::Label),
            Field::Color(ColorRole::Value),
            Field::FuelPercent,
            Field::FuelGasolineRatio,
            Field::FuelEthanolRatio,
            Field::FuelGasolineDensity,
            Field::FuelEthanolDensity,
        ] {
            check!(found.iter().any(|i| i.error.field == field), "{field:?}");
        }
        check!(
            !found
                .iter()
                .any(|i| i.error.code == ErrorCode::FuelBasis || i.error.field == Field::FuelRatio)
        );
        Ok(())
    }

    #[test]
    /// Default and 64-widget candidates emit no issues and return the same derived stoichiometry as admission.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn accepted_default_and_maximum_fixture_produce_no_issues() -> Result<(), String> {
        let mut maximum = default_config();
        maximum.views.clear();
        maximum.widgets.clear();
        for view in 1..=8 {
            maximum
                .views
                .push(View {
                    id: view,
                    name: "MAX".try_into().checked()?,
                    orientation: None,
                })
                .checked()?;
            for cell in 0..8 {
                maximum
                    .widgets
                    .push(default_widget(
                        Channel::Oil,
                        u16::try_from(maximum.widgets.len())
                            .checked()?
                            .checked_add(1)
                            .checked()?,
                        view,
                        Placement {
                            column: cell & 3,
                            row: cell >> 2_u8,
                            span: Span::OneByOne,
                        },
                    ))
                    .checked()?;
            }
        }
        for config in [&default_config(), &maximum] {
            let mut calls = 0_i32;
            let result = visit_validation(config, |_| {
                calls += 1_i32;
                ControlFlow::Continue(())
            });
            check_eq!(
                result,
                ControlFlow::Continue(Some(validate(config.clone()).checked()?.stoich()))
            );
            check_eq!(calls, 0_i32);
        }
        Ok(())
    }

    #[test]
    /// Envelope, payload, JSON and semantic errors remain distinguishable through all import entry points.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn codecs_preserve_distinct_envelope_payload_and_semantic_categories() -> Result<(), String> {
        let mut config = default_config();
        config.widgets.first_mut().checked()?.display.decimals = 255;
        let first = validate(config.clone()).rejected()?;
        let mut storage = [0; MAX_FILE_BYTES];
        let encoded = postcard::to_slice(&config, &mut storage).checked()?;
        let envelope = |payload: &[u8], version: u16| -> Result<Vec<u8>, String> {
            let mut bytes = b"EAV1".to_vec();
            bytes.extend_from_slice(&version.to_le_bytes());
            bytes.extend_from_slice(&u16::try_from(payload.len()).checked()?.to_le_bytes());
            let mut checked = bytes.clone();
            checked.extend_from_slice(payload);
            bytes.extend_from_slice(&crc32(&checked).to_le_bytes());
            bytes.extend_from_slice(payload);
            Ok(bytes)
        };
        check_eq!(
            decode(&envelope(encoded, VERSION)?).rejected()?,
            ConfigError::Validation(first)
        );
        check_eq!(decode(&envelope(encoded, 999)?).rejected()?, ConfigError::Version);
        check_eq!(decode(&envelope(&[255], VERSION)?).rejected()?, ConfigError::Payload);
        check_eq!(decode(&[]).rejected()?, ConfigError::Length);
        #[cfg(feature = "json")]
        {
            check!(matches!(
                from_json_bytes(b"{"),
                Err(ConfigError::Json { line: _, column: _ })
            ));
            check_eq!(from_json_bytes(br#"{"version":999}"#).rejected()?, ConfigError::Version);
            check_eq!(
                from_json_bytes(&vec![b' '; MAX_JSON_BYTES + 1]).rejected()?,
                ConfigError::Length
            );
        }
        Ok(())
    }

    #[test]
    /// A wrong-channel definition suppresses dependent metadata blame but preserves route/freshness findings.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn incompatible_source_skips_dependent_metadata_but_collects_route_and_freshness() -> Result<(), String> {
        let mut config = default_config();
        *config.sources.first_mut().checked()? = definition(DefinitionId::Disabled).source(Channel::Boost);
        // A real channel-specific definition belongs to a different channel.
        config.sources.first_mut().checked()?.definition =
            default_config().sources.get(Channel::Oil.index()).checked()?.definition;
        config.sources.first_mut().checked()?.route = Route::Physical11 {
            request: 0xFFFF,
            response: 0xFFFF,
        };
        config.sources.first_mut().checked()?.freshness_ms = 0;
        let found = issues(&config)?;
        check_eq!(found.first().checked()?.error.field, Field::SourceDefinition);
        check!(found.iter().any(|i| i.error.field == Field::SourceRoute));
        check!(found.iter().any(|i| i.error.field == Field::SourceFreshness));
        check!(!found.iter().any(|i| {
            matches!(
                i.error.field,
                Field::SourceAccess | Field::SourceDecoder | Field::SourceEvidence
            )
        }));
        Ok(())
    }

    #[test]
    /// Nested errors retain exact JSON pointers, including button gesture and band coordinates.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn nested_locations_keep_led_control_and_band_coordinates() -> Result<(), String> {
        let mut config = default_config();
        config.led.normal.period_ms = 0;
        config.led.warning.period_ms = 0;
        config.controls.screens[1].buttons[2].tap = ControlAction::NextView;
        config.widgets.first_mut().checked()?.warning.advanced.snooze_s = 1;
        config
            .widgets
            .first_mut()
            .checked()?
            .advanced
            .set_bands(&[
                Band::new(-1.0, 1.0, Color(0xFFFF), "A").checked()?,
                Band::new(0.5, 2.0, Color(0xFFFF), "B").checked()?,
            ])
            .checked()?;
        let found = issues(&config)?;
        for path in [
            "/controls/screens/1/buttons/2/tap",
            "/led/normal/period_ms",
            "/led/warning/period_ms",
            "/widgets/0/advanced/bands/1/min",
            "/widgets/0/warning/snooze_s",
        ] {
            check!(found.iter().any(|i| i.location.to_string() == path), "{path}");
        }
        check_eq!(
            found.first().checked()?.location.field(),
            Field::Controls(ControlError::IncompatibleButton {
                page: ControlPage::Debug,
                button: ButtonId::XGp14,
                hold: false
            })
        );
        #[cfg(feature = "json")]
        {
            let value = serde_json::to_value(&config).checked()?;
            for issue in found {
                check!(
                    value.pointer(&issue.location.to_string()).is_some(),
                    "{}",
                    issue.location
                );
            }
        }
        Ok(())
    }

    #[test]
    /// Duplicate view identity cannot manufacture a chosen view index or overlap claim for a widget.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn ambiguous_view_ids_never_supply_an_arbitrary_view_coordinate_or_overlap() -> Result<(), String> {
        let mut config = default_config();
        config.views.push(config.views.first().checked()?.clone()).checked()?;
        config.widgets.get_mut(1).checked()?.placement = config.widgets.first().checked()?.placement;
        config.widgets.get_mut(1).checked()?.display.decimals = 255;
        let found = issues(&config)?;
        let decimal = found.iter().find(|i| i.error.field == Field::Decimals).checked()?;
        check_eq!(decimal.location.widget_index(), Some(1));
        check_eq!(decimal.location.view_index(), None);
        check!(!found.iter().any(|i| i.error.code == ErrorCode::Overlap));
        Ok(())
    }

    #[test]
    /// A bad minimum identifies only that endpoint, while later independent warning errors remain visible.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn invalid_band_minimum_never_blames_a_valid_maximum_and_keeps_later_errors() -> Result<(), String> {
        // Boost's domain is [-1, 10]; 2 is an independently valid maximum.
        for min in [11.0, -2.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut config = default_config();
            config
                .widgets
                .first_mut()
                .checked()?
                .advanced
                .set_bands(&[Band::new(min, 2.0, Color(0xFFFF), "A").checked()?])
                .checked()?;
            config.widgets.first_mut().checked()?.warning.on_ms = 0;
            let found = issues(&config)?;
            check_eq!(found.first().checked()?.error, validate(config.clone()).rejected()?);
            check_eq!(found.first().checked()?.error.field, Field::BandMinimum(0));
            check_eq!(
                found.first().checked()?.location.to_string(),
                "/widgets/0/advanced/bands/0/min"
            );
            check_eq!(
                found.iter().map(|i| i.error.field).collect::<Vec<_>>(),
                [Field::BandMinimum(0), Field::WarningOn],
                "minimum {min:?}"
            );
        }
        Ok(())
    }

    #[test]
    /// Both independently invalid endpoints report; ordering is checked only after an admitted minimum.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn band_maximum_keeps_independent_bounds_and_valid_minimum_ordering_checks() -> Result<(), String> {
        for (min, max, expected) in [
            (11.0, 12.0, vec![Field::BandMinimum(0), Field::BandMaximum(0)]),
            (2.0, 1.0, vec![Field::BandMaximum(0)]),
        ] {
            let mut config = default_config();
            config
                .widgets
                .first_mut()
                .checked()?
                .advanced
                .set_bands(&[Band::new(min, max, Color(0xFFFF), "A").checked()?])
                .checked()?;
            let found = issues(&config)?;
            check_eq!(found.first().checked()?.error, validate(config.clone()).rejected()?);
            check_eq!(found.iter().map(|i| i.error.field).collect::<Vec<_>>(), expected);
        }
        Ok(())
    }
}
