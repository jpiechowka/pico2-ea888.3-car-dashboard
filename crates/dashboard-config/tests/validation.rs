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
use dashboard_config::*;

#[test]
/// Default IDs/channel placements match the approved table and the committed EAV fixture byte-for-byte.
fn reviewed_default_has_one_overview_and_eight_fixed_channel_cells() {
    let config = default_config();
    assert_eq!(config.views.len(), 1);
    assert_eq!((config.views[0].id, config.views[0].name.as_str()), (1, "Overview"));
    assert_eq!(config.widgets.len(), 8);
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
        assert_eq!((widget.id, widget.view, widget.channel), (id, 1, channel.into()));
        assert_eq!(
            widget.placement,
            Placement {
                column,
                row,
                span: Span::OneByOne
            }
        );
    }
    let mut output = [0; 16384];
    assert_eq!(
        encode(&validate(config).unwrap(), &mut output).unwrap(),
        include_bytes!("../../../configs/default.eav")
    );
}

/// Apply `edit` to candidate `config` and assert rejection identifies `field`; panics on acceptance/mismatch.
fn check(
    mut config: Config,
    field: Field,
    edit: impl FnOnce(&mut Config),
) {
    edit(&mut config);
    assert_eq!(validate(config).unwrap_err().field, field);
}

#[test]
/// Exhaust landscape byte coordinates/spans and independently verify pixel rectangles and occupancy masks.
fn exhaustive_geometry_uses_exact_nonoverlapping_pixel_cells() {
    for span in [Span::OneByOne, Span::TwoByOne, Span::TwoByTwo] {
        for column in 0..=255_u8 {
            for row in 0..=255_u8 {
                let placement = Placement { column, row, span };
                let inside = usize::from(column) + usize::from(span.columns()) <= 4
                    && usize::from(row) + usize::from(span.rows()) <= 2;
                assert_eq!(placement.rect().is_some(), inside);
                assert_eq!(placement.occupied().is_some(), inside);
                if let Some(rect) = placement.rect() {
                    assert_eq!(rect.x + rect.width, u16::from(column + span.columns()) * 80);
                    assert_eq!(rect.y + rect.height, 26 + u16::from(row + span.rows()) * 107);
                    assert_eq!(
                        placement.occupied().unwrap().count_ones(),
                        u32::from(span.columns() * span.rows())
                    );
                }
            }
        }
    }
    let default = default_config();
    for left in 0..8 {
        for right in 0..8 {
            let a = default.widgets[left].placement;
            let b = default.widgets[right].placement;
            assert_eq!(a.occupied().unwrap() & b.occupied().unwrap() != 0, left == right);
        }
    }
}

#[test]
/// Zero/duplicate IDs and invalid text reject with precise context; maximum admitted IDs/text remain accepted.
fn ids_labels_messages_and_field_locations_are_explicit() {
    check(default_config(), Field::ViewId, |c| c.views[0].id = 0);
    check(default_config(), Field::ViewId, |c| {
        c.views.push(c.views[0].clone()).unwrap()
    });
    check(default_config(), Field::ViewName, |c| {
        c.views[0].name = "  ".try_into().unwrap()
    });
    let mut config = default_config();
    config.widgets[7].display.decimals = 255;
    let error = validate(config).unwrap_err();
    assert_eq!(
        (error.code, error.field, error.view, error.widget, error.channel),
        (ErrorCode::Bounds, Field::Decimals, Some(1), Some(8), Some(Channel::Egt))
    );
    for label in ["\0", "A\tB", "\r", "\u{7f}", "€", "é", "   "] {
        check(default_config(), Field::Label, |c| {
            c.widgets[0].label = label.try_into().unwrap()
        });
        check(default_config(), Field::WarningMessage, |c| {
            c.widgets[0].warning.message = label.try_into().unwrap()
        });
    }
    let mut config = default_config();
    config.views[0].id = 255;
    config.boot_view = 255;
    config.views[0].name = "12345678901234".try_into().unwrap();
    config.widgets.truncate(1);
    let widget = &mut config.widgets[0];
    widget.id = u16::MAX;
    widget.view = 255;
    widget.placement.span = Span::TwoByTwo;
    widget.label = "123456789012345678901234".try_into().unwrap();
    widget.warning.message = "12345678901234567890".try_into().unwrap();
    assert!(validate(config.clone()).is_ok(), "admissible config rejected");
    check(config, Field::Label, |c| c.widgets[0].placement.span = Span::OneByOne);
}

#[test]
/// Nonfinite thresholds, bad hysteresis and out-of-range timing reject even when warning rules are disabled.
fn thresholds_domains_and_timing_bounds_apply_even_to_disabled_rules() {
    for channel in Channel::ALL {
        let mut config = default_config();
        config.widgets.truncate(1);
        config.widgets[0] = default_widget(channel, 1, 1, config.widgets[0].placement);
        config.widgets[0].warning.enabled = false;
        for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            check(config.clone(), Field::WarningTrigger, |c| {
                c.widgets[0].warning.trigger = value
            });
            check(config.clone(), Field::WarningClear, |c| {
                c.widgets[0].warning.clear = value
            });
            check(config.clone(), Field::WarningLoad, |c| {
                c.widgets[0].warning.min_load_percent = value
            });
            check(config.clone(), Field::GraphRange, |c| {
                c.widgets[0].display.graph_range = GraphRange::Fixed {
                    min: value,
                    max: channel.domain().1,
                }
            });
        }
        check(config.clone(), Field::WarningClear, |c| {
            c.widgets[0].warning.clear = c.widgets[0].warning.trigger
        });
        let mode = if channel == Channel::Lambda {
            LimitMode::High
        } else {
            LimitMode::LambdaDeviation
        };
        check(config.clone(), Field::WarningMode, |c| c.widgets[0].warning.mode = mode);
        for invalid in [0, 30_001, u16::MAX] {
            check(config.clone(), Field::WarningOn, |c| {
                c.widgets[0].warning.on_ms = invalid
            });
            check(config.clone(), Field::WarningOff, |c| {
                c.widgets[0].warning.off_ms = invalid
            });
        }
        let (min, max) = channel.domain();
        check(config.clone(), Field::GraphRange, |c| {
            c.widgets[0].display.graph_range = GraphRange::Fixed { min: min - 1.0, max }
        });
        check(config.clone(), Field::GraphRange, |c| {
            c.widgets[0].display.graph_range = GraphRange::Fixed { min, max: max + 1.0 }
        });
        config.widgets[0].display.graph_range = GraphRange::Fixed { min, max };
        for value in [1, 30_000] {
            config.widgets[0].warning.on_ms = value;
            config.widgets[0].warning.off_ms = value;
            assert!(validate(config.clone()).is_ok(), "admissible config rejected");
        }
        if channel == Channel::Lambda {
            config.widgets[0].warning.trigger = 2.0;
            config.widgets[0].warning.clear = 0.0;
        } else {
            config.widgets[0].warning.mode = LimitMode::High;
            config.widgets[0].warning.trigger = max;
            config.widgets[0].warning.clear = min;
            assert!(validate(config.clone()).is_ok(), "admissible config rejected");
            config.widgets[0].warning.mode = LimitMode::Low;
            config.widgets[0].warning.trigger = min;
            config.widgets[0].warning.clear = max;
        }
        for load in [0.0, 100.0] {
            config.widgets[0].warning.min_load_percent = load;
            assert!(validate(config.clone()).is_ok(), "admissible config rejected");
        }
    }
    for interval in [0, 499, 10_001, u16::MAX] {
        check(default_config(), Field::WarningPage, |c| c.warnings.page_ms = interval);
    }
    for interval in [500, 10_000] {
        let mut config = default_config();
        config.warnings.page_ms = interval;
        assert!(validate(config).is_ok(), "admissible config rejected");
    }
}

#[test]
/// Each catalogue definition binds to its channel and rejects forged evidence/access/decoder metadata.
fn every_definition_is_channel_bound_and_metadata_cannot_be_forged() {
    for id in DEFINITIONS {
        let def = definition(id);
        assert_eq!(id, def.id);
        for channel in Channel::ALL {
            let mut config = default_config();
            config.sources[channel.index()] = def.source(channel);
            let result = validate(config.clone());
            assert_eq!(
                result.is_ok(),
                def.channel.is_none_or(|expected| expected == channel),
                "{id:?}/{channel:?}"
            );
            if let Ok(valid) = result {
                let source = valid.config().sources[channel.index()];
                check(config.clone(), Field::SourceEvidence, |c| {
                    c.sources[channel.index()].evidence = if source.evidence == Evidence::Unresolved {
                        Evidence::GenericObd
                    } else {
                        Evidence::Unresolved
                    }
                });
                check(config.clone(), Field::SourceAccess, |c| {
                    c.sources[channel.index()].access = if source.access == Access::None {
                        Access::Unresolved
                    } else {
                        Access::None
                    }
                });
                check(config, Field::SourceDecoder, |c| {
                    c.sources[channel.index()].decoder = if source.decoder == Decoder::None {
                        Decoder::Unresolved
                    } else {
                        Decoder::None
                    }
                });
            }
        }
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
            let expected = if let Some(value) = pid {
                assert_eq!(entry.access, Access::Obd01 { pid: value }, "incorrect catalogue PID");
                assert_eq!(entry.unavailable, None, "approved source has a documentary blocker");
                Some(SourceResolution::Obd {
                    pid: value,
                    period_ms: 10_000,
                    freshness_ms: channel.freshness_cap(),
                })
            } else {
                entry.unavailable.map(blocked)
            };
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

#[test]
/// Per-channel polling/freshness limits and physical addressing remain enforced, including disabled definitions.
fn polling_freshness_and_routes_cannot_relax_reviewed_limits() {
    for channel in Channel::ALL {
        for period in [0, minimum_period(channel) - 1, 10_001, u16::MAX] {
            check(default_config(), Field::SourcePoll, |c| {
                c.sources[channel.index()].poll = Poll::EveryMs(period)
            });
        }
        for freshness in [0, channel.freshness_cap() + 1, u16::MAX] {
            check(default_config(), Field::SourceFreshness, |c| {
                c.sources[channel.index()].freshness_ms = freshness
            });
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
            check(default_config(), Field::SourceRoute, |c| {
                c.sources[channel.index()].route = route
            });
        }
        for period in [minimum_period(channel), 10_000] {
            let mut config = default_config();
            config.sources[channel.index()].poll = Poll::EveryMs(period);
            config.sources[channel.index()].freshness_ms = 1;
            assert!(validate(config).is_ok(), "admissible config rejected");
        }
        let mut config = default_config();
        config.sources[channel.index()] = definition(DefinitionId::Disabled).source(channel);
        check(config, Field::SourcePoll, |c| {
            c.sources[channel.index()].poll = Poll::EveryMs(10_000)
        });
    }
}

#[test]
/// Invalid blend inputs reject; illustrative mass/volume curves decrease monotonically and reference endpoints admit.
fn fuel_rejects_invalid_inputs_and_decreases_monotonically_by_either_basis() {
    for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 4.99, 25.01] {
        check(default_config(), Field::FuelRatio, |c| {
            c.fuel = Fuel::Stoichiometric { ratio: value }
        });
    }
    for basis in [BlendBasis::Mass, BlendBasis::Volume] {
        let mut previous = 25.0;
        for tenths in 0..=1000 {
            let mut config = default_config();
            config.fuel = Fuel::ethanol_blend(Blend {
                percent: tenths as f32 / 10.0,
                basis,
                ..Blend::illustrative()
            });
            let ratio = validate(config).unwrap().stoich();
            assert!(ratio < previous);
            previous = ratio;
        }
    }
    /// Expected failing field and mutation applied to an otherwise valid illustrative blend.
    struct InvalidBlend(
        /// Expected field for an otherwise valid composition.
        Field,
        /// Mutation to apply before admission.
        fn(&mut Blend),
    );
    let invalid: &[InvalidBlend] = &[
        InvalidBlend(Field::FuelPercent, |b| b.percent = -0.001),
        InvalidBlend(Field::FuelPercent, |b| b.percent = 100.001),
        InvalidBlend(Field::FuelPercent, |b| b.percent = f32::NAN),
        InvalidBlend(Field::FuelGasolineRatio, |b| b.gasoline_stoich = 0.0),
        InvalidBlend(Field::FuelEthanolRatio, |b| b.ethanol_stoich = f32::INFINITY),
        InvalidBlend(Field::FuelGasolineRatio, |b| b.gasoline_stoich = b.ethanol_stoich),
        InvalidBlend(Field::FuelGasolineDensity, |b| b.gasoline_density = 0.0),
        InvalidBlend(Field::FuelEthanolDensity, |b| b.ethanol_density = -1.0),
        InvalidBlend(Field::FuelGasolineDensity, |b| b.gasoline_density = 1.201),
        InvalidBlend(Field::FuelEthanolDensity, |b| b.ethanol_density = f32::NAN),
        InvalidBlend(Field::FuelReference, |b| {
            b.composition_origin = CompositionOrigin::Measured
        }),
        InvalidBlend(Field::FuelReference, |b| {
            b.density_reference = DensityReference::CommonCelsius(f32::INFINITY)
        }),
        InvalidBlend(Field::FuelReference, |b| {
            b.density_reference = DensityReference::CommonCelsius(-30.01)
        }),
        InvalidBlend(Field::FuelReference, |b| {
            b.density_reference = DensityReference::CommonCelsius(60.01)
        }),
    ];
    for &InvalidBlend(field, mutate) in invalid {
        check(default_config(), field, |c| {
            let mut blend = Blend::illustrative();
            mutate(&mut blend);
            c.fuel = Fuel::ethanol_blend(blend);
        });
    }
    for value in [-30.0, 60.0] {
        let mut config = default_config();
        config.fuel = Fuel::ethanol_blend(Blend {
            composition_origin: CompositionOrigin::Measured,
            density_reference: DensityReference::CommonCelsius(value),
            ..Blend::illustrative()
        });
        assert!(validate(config).is_ok(), "admissible config rejected");
    }
}
