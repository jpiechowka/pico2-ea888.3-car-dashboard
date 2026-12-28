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
//! Default fixture, exhaustive bounds, catalogue qualification and fuel validation.
#[cfg(test)]
#[path = "support/rejected.rs"]
pub mod rejected;
#[cfg(test)]
pub mod support;

#[cfg(test)]
mod tests {
    //! Default fixture, exhaustive bounds, catalogue qualification and fuel validation.
    use core::cmp::Ordering;

    use dashboard_config::*;

    use super::rejected::Rejected as _;
    use super::support::{Checked as _, check, check_eq};

    #[test]
    /// Default IDs/channel placements match the approved table and the committed EAV fixture byte-for-byte.
    ///
    /// # Errors
    ///
    /// Returns an error for missing cells, incorrect channel placement or drift from the committed binary.
    fn reviewed_default_has_one_overview_and_eight_fixed_channel_cells() -> Result<(), String> {
        let config = default_config();
        check_eq!(config.views.len(), 1);
        let view = config.views.first().checked()?;
        check_eq!((view.id, view.name.as_str()), (1, "Overview"));
        check_eq!(config.widgets.len(), 8);
        let expected = [
            (1, Channel::Boost, 0, 0),
            (2, Channel::Lambda, 1, 0),
            (3, Channel::Battery, 2, 0),
            (4, Channel::Water, 3, 0),
            (5, Channel::Oil, 0, 1),
            (6, Channel::Dsg, 1, 1),
            (7, Channel::Iat, 2, 1),
            (8, Channel::Egt, 3, 1),
        ];
        for (widget, (id, channel, column, row)) in config.widgets.iter().zip(expected) {
            check_eq!((widget.id, widget.view, widget.channel), (id, 1, channel.into()));
            check_eq!(
                widget.placement,
                Placement {
                    column,
                    row,
                    span: Span::OneByOne
                }
            );
        }
        let mut output = vec![0_u8; MAX_FILE_BYTES];
        check_eq!(
            encode(&validate(config).checked()?, &mut output).checked()?,
            include_bytes!("../../../configs/default.eav")
        );
        Ok(())
    }

    /// Apply `edit` to candidate `config` and return success when rejection identifies `field`.
    ///
    /// # Errors
    ///
    /// Propagate setup failures, an unexpectedly admissible model or a different diagnostic.
    fn check(
        mut config: Config,
        field: Field,
        edit: impl FnOnce(&mut Config) -> Result<(), String>,
    ) -> Result<(), String> {
        edit(&mut config)?;
        check_eq!(validate(config).rejected()?.field, field);
        Ok(())
    }

    #[test]
    /// Exhaust landscape byte coordinates/spans and independently verify pixel rectangles and occupancy masks.
    ///
    /// # Errors
    ///
    /// Returns an error for incorrect occupancy, pixel extent or overlap for the tested geometry.
    fn exhaustive_geometry_uses_exact_nonoverlapping_pixel_cells() -> Result<(), String> {
        for span in [Span::OneByOne, Span::TwoByOne, Span::TwoByTwo] {
            for column in 0..=255_u8 {
                for row in 0..=255_u8 {
                    let placement = Placement { column, row, span };
                    let inside = usize::from(column) + usize::from(span.columns()) <= 4
                        && usize::from(row) + usize::from(span.rows()) <= 2;
                    check_eq!(placement.rect().is_some(), inside);
                    check_eq!(placement.occupied().is_some(), inside);
                    if let Some(rect) = placement.rect() {
                        check_eq!(rect.x + rect.width, u16::from(column + span.columns()) * 80);
                        check_eq!(rect.y + rect.height, 26 + u16::from(row + span.rows()) * 107);
                        check_eq!(
                            placement.occupied().checked()?.count_ones(),
                            u32::from(span.columns() * span.rows())
                        );
                    }
                }
            }
        }
        let default = default_config();
        check_eq!(default.widgets.len(), 8);
        for (left, first) in default.widgets.iter().enumerate() {
            for (right, second) in default.widgets.iter().enumerate() {
                check_eq!(
                    first.placement.occupied().checked()? & second.placement.occupied().checked()? != 0,
                    left == right
                );
            }
        }
        Ok(())
    }

    #[test]
    /// Zero/duplicate IDs and invalid text reject with precise context; maximum admitted IDs/text remain accepted.
    ///
    /// # Errors
    ///
    /// Returns an error for incorrect ID, text limit or error location, including disabled labels.
    fn ids_labels_messages_and_field_locations_are_explicit() -> Result<(), String> {
        check(default_config(), Field::ViewId, |candidate| {
            candidate.views.first_mut().checked()?.id = 0;
            Ok(())
        })?;
        check(default_config(), Field::ViewId, |candidate| {
            let view = candidate.views.first().checked()?.clone();
            candidate.views.push(view).checked()?;
            Ok(())
        })?;
        check(default_config(), Field::ViewName, |candidate| {
            candidate.views.first_mut().checked()?.name = "  ".try_into().checked()?;
            Ok(())
        })?;
        let mut invalid_precision = default_config();
        invalid_precision.widgets.get_mut(7).checked()?.display.decimals = 255;
        let error = validate(invalid_precision).rejected()?;
        check_eq!(
            (error.code, error.field, error.view, error.widget, error.channel),
            (ErrorCode::Bounds, Field::Decimals, Some(1), Some(8), Some(Channel::Egt))
        );
        for label in ["\0", "A\tB", "\r", "\u{7f}", "\u{20ac}", "\u{e9}", "   "] {
            check(default_config(), Field::Label, |candidate| {
                candidate.widgets.first_mut().checked()?.label = label.try_into().checked()?;
                Ok(())
            })?;
            check(default_config(), Field::WarningMessage, |candidate| {
                candidate.widgets.first_mut().checked()?.warning.message = label.try_into().checked()?;
                Ok(())
            })?;
        }
        let mut config = default_config();
        config.views.first_mut().checked()?.id = 255;
        config.boot_view = 255;
        config.views.first_mut().checked()?.name = "12345678901234".try_into().checked()?;
        config.widgets.truncate(1);
        let widget = config.widgets.first_mut().checked()?;
        widget.id = u16::MAX;
        widget.view = 255;
        widget.placement.span = Span::TwoByTwo;
        widget.label = "123456789012345678901234".try_into().checked()?;
        widget.warning.message = "12345678901234567890".try_into().checked()?;
        check!(validate(config.clone()).is_ok(), "admissible config rejected");
        check(config, Field::Label, |candidate| {
            candidate.widgets.first_mut().checked()?.placement.span = Span::OneByOne;
            Ok(())
        })?;
        Ok(())
    }

    #[test]
    /// Nonfinite thresholds, bad hysteresis and out-of-range timing reject even when warning rules are disabled.
    ///
    /// # Errors
    ///
    /// Returns an error for an incorrect range or timing decision on any channel, including dormant rules.
    fn thresholds_domains_and_timing_bounds_apply_even_to_disabled_rules() -> Result<(), String> {
        for channel in Channel::ALL {
            let mut config = default_config();
            config.widgets.truncate(1);
            let widget = config.widgets.first_mut().checked()?;
            *widget = default_widget(channel, 1, 1, widget.placement);
            config.widgets.first_mut().checked()?.warning.enabled = false;
            for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                check(config.clone(), Field::WarningTrigger, |candidate| {
                    candidate.widgets.first_mut().checked()?.warning.trigger = value;
                    Ok(())
                })?;
                check(config.clone(), Field::WarningClear, |candidate| {
                    candidate.widgets.first_mut().checked()?.warning.clear = value;
                    Ok(())
                })?;
                check(config.clone(), Field::WarningLoad, |candidate| {
                    candidate.widgets.first_mut().checked()?.warning.min_load_percent = value;
                    Ok(())
                })?;
                check(config.clone(), Field::GraphRange, |candidate| {
                    candidate.widgets.first_mut().checked()?.display.graph_range = GraphRange::Fixed {
                        min: value,
                        max: channel.domain().1,
                    };
                    Ok(())
                })?;
            }
            check(config.clone(), Field::WarningClear, |candidate| {
                let warning = &mut candidate.widgets.first_mut().checked()?.warning;
                warning.clear = warning.trigger;
                Ok(())
            })?;
            let mode = if channel == Channel::Lambda {
                LimitMode::High
            } else {
                LimitMode::LambdaDeviation
            };
            check(config.clone(), Field::WarningMode, |candidate| {
                candidate.widgets.first_mut().checked()?.warning.mode = mode;
                Ok(())
            })?;
            for invalid in [0, 30_001, u16::MAX] {
                check(config.clone(), Field::WarningOn, |candidate| {
                    candidate.widgets.first_mut().checked()?.warning.on_ms = invalid;
                    Ok(())
                })?;
                check(config.clone(), Field::WarningOff, |candidate| {
                    candidate.widgets.first_mut().checked()?.warning.off_ms = invalid;
                    Ok(())
                })?;
            }
            let (min, max) = channel.domain();
            check(config.clone(), Field::GraphRange, |candidate| {
                candidate.widgets.first_mut().checked()?.display.graph_range =
                    GraphRange::Fixed { min: min - 1.0, max };
                Ok(())
            })?;
            check(config.clone(), Field::GraphRange, |candidate| {
                candidate.widgets.first_mut().checked()?.display.graph_range =
                    GraphRange::Fixed { min, max: max + 1.0 };
                Ok(())
            })?;
            config.widgets.first_mut().checked()?.display.graph_range = GraphRange::Fixed { min, max };
            for value in [1, 30_000] {
                config.widgets.first_mut().checked()?.warning.on_ms = value;
                config.widgets.first_mut().checked()?.warning.off_ms = value;
                check!(validate(config.clone()).is_ok(), "admissible config rejected");
            }
            if channel == Channel::Lambda {
                config.widgets.first_mut().checked()?.warning.trigger = 2.0;
                config.widgets.first_mut().checked()?.warning.clear = 0.0;
            } else {
                config.widgets.first_mut().checked()?.warning.mode = LimitMode::High;
                config.widgets.first_mut().checked()?.warning.trigger = max;
                config.widgets.first_mut().checked()?.warning.clear = min;
                check!(validate(config.clone()).is_ok(), "admissible config rejected");
                config.widgets.first_mut().checked()?.warning.mode = LimitMode::Low;
                config.widgets.first_mut().checked()?.warning.trigger = min;
                config.widgets.first_mut().checked()?.warning.clear = max;
            }
            for load in [0.0, 100.0] {
                config.widgets.first_mut().checked()?.warning.min_load_percent = load;
                check!(validate(config.clone()).is_ok(), "admissible config rejected");
            }
        }
        for interval in [0, 499, 10_001, u16::MAX] {
            check(default_config(), Field::WarningPage, |candidate| {
                candidate.warnings.page_ms = interval;
                Ok(())
            })?;
        }
        for interval in [500, 10_000] {
            let mut config = default_config();
            config.warnings.page_ms = interval;
            check!(validate(config).is_ok(), "admissible config rejected");
        }
        Ok(())
    }

    #[test]
    /// Each catalogue definition binds to its channel and rejects forged evidence/access/decoder metadata.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid channel binding or incorrect rejection field for forged metadata.
    fn every_definition_is_channel_bound_and_metadata_cannot_be_forged() -> Result<(), String> {
        for id in DEFINITIONS {
            let def = definition(id);
            check_eq!(id, def.id);
            for channel in Channel::ALL {
                let mut config = default_config();
                *config.sources.get_mut(channel.index()).checked()? = def.source(channel);
                let result = validate(config.clone());
                check_eq!(
                    result.is_ok(),
                    def.channel.is_none_or(|expected| expected == channel),
                    "{id:?}/{channel:?}"
                );
                if let Ok(valid) = result {
                    let source = *valid.config().sources.get(channel.index()).checked()?;
                    check(config.clone(), Field::SourceEvidence, |candidate| {
                        candidate.sources.get_mut(channel.index()).checked()?.evidence =
                            if source.evidence == Evidence::Unresolved {
                                Evidence::GenericObd
                            } else {
                                Evidence::Unresolved
                            };
                        Ok(())
                    })?;
                    check(config.clone(), Field::SourceAccess, |candidate| {
                        candidate.sources.get_mut(channel.index()).checked()?.access = if source.access == Access::None
                        {
                            Access::Unresolved
                        } else {
                            Access::None
                        };
                        Ok(())
                    })?;
                    check(config, Field::SourceDecoder, |candidate| {
                        candidate.sources.get_mut(channel.index()).checked()?.decoder =
                            if source.decoder == Decoder::None {
                                Decoder::Unresolved
                            } else {
                                Decoder::None
                            };
                        Ok(())
                    })?;
                }
            }
        }
        Ok(())
    }

    #[test]
    /// Per-channel polling/freshness limits and physical addressing remain enforced, including disabled definitions.
    ///
    /// # Errors
    ///
    /// Returns an error for acceptance of a disallowed period or address, or rejection of an admitted boundary.
    fn polling_freshness_and_routes_cannot_relax_reviewed_limits() -> Result<(), String> {
        for channel in Channel::ALL {
            for period in [0, minimum_period(channel) - 1, 10_001, u16::MAX] {
                check(default_config(), Field::SourcePoll, |candidate| {
                    candidate.sources.get_mut(channel.index()).checked()?.poll = Poll::EveryMs(period);
                    Ok(())
                })?;
            }
            for freshness in [0, channel.freshness_cap() + 1, u16::MAX] {
                check(default_config(), Field::SourceFreshness, |candidate| {
                    candidate.sources.get_mut(channel.index()).checked()?.freshness_ms = freshness;
                    Ok(())
                })?;
            }
            for route in [
                Route::Physical11 {
                    request: 0x800,
                    response: 0x7E8,
                },
                Route::Physical11 {
                    request: 0x7E0,
                    response: 0x800,
                },
                Route::Physical11 {
                    request: 0x7E8,
                    response: 0x7E8,
                },
                Route::Physical11 {
                    request: 0x7DF,
                    response: 0x7E8,
                },
            ] {
                check(default_config(), Field::SourceRoute, |candidate| {
                    candidate.sources.get_mut(channel.index()).checked()?.route = route;
                    Ok(())
                })?;
            }
            for period in [minimum_period(channel), 10_000] {
                let mut config = default_config();
                config.sources.get_mut(channel.index()).checked()?.poll = Poll::EveryMs(period);
                config.sources.get_mut(channel.index()).checked()?.freshness_ms = 1;
                check!(validate(config).is_ok(), "admissible config rejected");
            }
            let mut config = default_config();
            *config.sources.get_mut(channel.index()).checked()? = definition(DefinitionId::Disabled).source(channel);
            check(config, Field::SourcePoll, |candidate| {
                candidate.sources.get_mut(channel.index()).checked()?.poll = Poll::EveryMs(10_000);
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Expected failing field and mutation applied to an otherwise valid illustrative blend.
    struct InvalidBlend(
        /// Expected field for an otherwise valid composition.
        Field,
        /// Mutation to apply before admission.
        fn(&mut Blend),
    );

    #[test]
    /// Invalid blend inputs reject; illustrative mass/volume curves decrease monotonically and reference endpoints
    /// admit.
    ///
    /// # Errors
    ///
    /// Returns an error for an incorrect rejection field or a nondecreasing or unordered fuel ratio.
    fn fuel_rejects_invalid_inputs_and_decreases_monotonically_by_either_basis() -> Result<(), String> {
        for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 4.99, 25.01] {
            check(default_config(), Field::FuelRatio, |candidate| {
                candidate.fuel = Fuel::Stoichiometric { ratio: value };
                Ok(())
            })?;
        }
        for basis in [BlendBasis::Mass, BlendBasis::Volume] {
            let mut previous = 25.0;
            for tenths in 0_u16..=1000 {
                let mut config = default_config();
                config.fuel = Fuel::ethanol_blend(Blend {
                    percent: f32::from(tenths) / 10.0,
                    basis,
                    ..Blend::illustrative()
                });
                let ratio = validate(config).checked()?.stoich();
                check_eq!(
                    ratio.partial_cmp(&previous),
                    Some(Ordering::Less),
                    "fuel ratio {ratio} must decrease from {previous}"
                );
                previous = ratio;
            }
        }
        let invalid: &[InvalidBlend] = &[
            InvalidBlend(Field::FuelPercent, |blend| blend.percent = -0.001),
            InvalidBlend(Field::FuelPercent, |blend| blend.percent = 100.001),
            InvalidBlend(Field::FuelPercent, |blend| blend.percent = f32::NAN),
            InvalidBlend(Field::FuelGasolineRatio, |blend| blend.gasoline_stoich = 0.0),
            InvalidBlend(Field::FuelEthanolRatio, |blend| blend.ethanol_stoich = f32::INFINITY),
            InvalidBlend(Field::FuelGasolineRatio, |blend| {
                blend.gasoline_stoich = blend.ethanol_stoich;
            }),
            InvalidBlend(Field::FuelGasolineDensity, |blend| blend.gasoline_density = 0.0),
            InvalidBlend(Field::FuelEthanolDensity, |blend| blend.ethanol_density = -1.0),
            InvalidBlend(Field::FuelGasolineDensity, |blend| blend.gasoline_density = 1.201),
            InvalidBlend(Field::FuelEthanolDensity, |blend| blend.ethanol_density = f32::NAN),
            InvalidBlend(Field::FuelReference, |blend| {
                blend.composition_origin = CompositionOrigin::Measured;
            }),
            InvalidBlend(Field::FuelReference, |blend| {
                blend.density_reference = DensityReference::CommonCelsius(f32::INFINITY);
            }),
            InvalidBlend(Field::FuelReference, |blend| {
                blend.density_reference = DensityReference::CommonCelsius(-30.01);
            }),
            InvalidBlend(Field::FuelReference, |blend| {
                blend.density_reference = DensityReference::CommonCelsius(60.01);
            }),
        ];
        for &InvalidBlend(field, mutate) in invalid {
            check(default_config(), field, |candidate| {
                let mut blend = Blend::illustrative();
                mutate(&mut blend);
                candidate.fuel = Fuel::ethanol_blend(blend);
                Ok(())
            })?;
        }
        for value in [-30.0, 60.0] {
            let mut config = default_config();
            config.fuel = Fuel::ethanol_blend(Blend {
                composition_origin: CompositionOrigin::Measured,
                density_reference: DensityReference::CommonCelsius(value),
                ..Blend::illustrative()
            });
            check!(validate(config).is_ok(), "admissible config rejected");
        }
        Ok(())
    }
}

#[cfg(test)]
mod source_resolution {
    //! A configured polling period never grants live diagnostic authority.
    use dashboard_config::{
        Access,
        Channel,
        ChannelSource,
        DEFINITIONS,
        DefinitionId,
        Poll,
        Route,
        SourceResolution,
        UnavailableReason,
        ValidationError,
        default_config,
        definition,
        minimum_period,
        resolve_source,
        validate,
    };

    /// Resolve `selection` in `channel` against the fixed physical pair 7E0 and 7E8.
    ///
    /// Returns `None` for a missing slot. Otherwise retains any model validation error.
    fn resolve(
        channel: Channel,
        selection: ChannelSource,
    ) -> Option<Result<SourceResolution, ValidationError>> {
        let mut candidate = default_config();
        *candidate.sources.get_mut(channel.index())? = selection;
        Some(validate(candidate).map(|model| resolve_source(&model, channel, 0x7E0, 0x7E8)))
    }

    /// Two blocked lambda definitions share a channel and reason but refer to different PIDs.
    ///
    /// # Panics
    ///
    /// Panics if the retained diagnostic cannot recover the selected PID after the model is dropped.
    #[test]
    fn unavailable_selection_retains_the_exact_lambda_candidate() {
        for (id, pid) in [(DefinitionId::ObdLambda24, 0x24), (DefinitionId::ObdLambda34, 0x34)] {
            let mut selected = definition(id).source(Channel::Lambda);
            selected.poll = Poll::EveryMs(500);
            let result = resolve(Channel::Lambda, selected);
            assert!(
                matches!(
                    result,
                    Some(Ok(SourceResolution::Unavailable {
                        definition: key,
                        reason: UnavailableReason::ScalingUnresolved,
                    })) if definition(key).access == (Access::Obd01 { pid })
                ),
                "a scaling diagnostic must identify its own lambda PID"
            );
        }
    }

    /// Check every definition against an independent list of the four eligible service 01 PIDs.
    ///
    /// # Panics
    ///
    /// Panics if disabled polling, route precedence, schedule timing or diagnostic identity changes.
    #[test]
    fn source_resolver_never_turns_catalogue_candidates_into_live_queries() {
        let approved = [
            (DefinitionId::ObdCoolant05, 0x05_u8),
            (DefinitionId::ObdIntake0f, 0x0F_u8),
            (DefinitionId::ObdOil5c, 0x5C_u8),
            (DefinitionId::ObdVoltage42, 0x42_u8),
        ];
        for id in DEFINITIONS {
            let entry = definition(id);
            let channel = entry.channel.unwrap_or(Channel::Boost);
            let mut selected = entry.source(channel);
            let pid = approved
                .into_iter()
                .find_map(|(key, value)| (key == id).then_some(value));
            let default = pid.map_or(SourceResolution::Disabled, |value| {
                SourceResolution::Obd {
                    pid: value,
                    period_ms: minimum_period(channel),
                    freshness_ms: channel.freshness_cap(),
                }
            });
            assert_eq!(
                resolve(channel, selected),
                Some(Ok(default)),
                "wrong default for {}",
                entry.name
            );
            selected.poll = Poll::Off;
            selected.route = Route::Unknown;
            assert_eq!(
                resolve(channel, selected),
                Some(Ok(SourceResolution::Disabled)),
                "disabled polling must precede missing route for {}",
                entry.name
            );
            if id == DefinitionId::Disabled {
                continue;
            }

            selected.poll = Poll::EveryMs(10_000);
            let blocked = |reason| SourceResolution::Unavailable { definition: id, reason };
            let expected = pid.map_or_else(
                || entry.unavailable.map(blocked),
                |value| {
                    assert_eq!(entry.access, Access::Obd01 { pid: value }, "incorrect catalogue PID");
                    assert_eq!(entry.unavailable, None, "approved source has a documentary blocker");
                    Some(SourceResolution::Obd {
                        pid: value,
                        period_ms: 10_000,
                        freshness_ms: channel.freshness_cap(),
                    })
                },
            );
            for route in [
                Route::DeploymentProfile,
                Route::Physical11 {
                    request: 0x7E0,
                    response: 0x7E8,
                },
            ] {
                selected.route = route;
                assert_eq!(
                    resolve(channel, selected),
                    expected.map(Ok),
                    "wrong eligibility for {}",
                    entry.name
                );
            }
            selected.route = Route::Unknown;
            assert_eq!(
                resolve(channel, selected),
                Some(Ok(blocked(UnavailableReason::MissingRoute))),
                "missing route must identify the blocked selection {}",
                entry.name
            );
            for (request, response) in [(0x700, 0x7E8), (0x7E0, 0x708), (0x700, 0x708)] {
                selected.route = Route::Physical11 { request, response };
                assert_eq!(
                    resolve(channel, selected),
                    Some(Ok(blocked(UnavailableReason::RouteNotAvailable))),
                    "a mismatch in either ID must block {}",
                    entry.name
                );
            }
        }
    }
}
