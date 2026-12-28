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
//! Shared binary/JSON, geometry and fuel admission contracts.
#[cfg(test)]
#[path = "support/fixtures.rs"]
mod fixtures;
#[cfg(test)]
pub mod support;
#[cfg(test)]
mod tests {
    //! Exercise complete admission and rejection paths without publishing partial state.
    use dashboard_config::*;

    use super::support::{Checked as _, check, check_eq};

    #[test]
    /// Every truncated prefix, single-byte corruption and short output buffer rejects around a valid roundtrip.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn default_roundtrip_and_all_truncations_are_checked() -> Result<(), String> {
        let valid = validate(default_config()).checked()?;
        let mut output = [0; MAX_FILE_BYTES];
        let bytes = encode(&valid, &mut output).checked()?;
        check_eq!(decode(bytes).checked()?.config(), valid.config());
        check_eq!(bytes.get(..4).checked()?, b"EAV1");
        check_eq!(
            usize::from(u16::from_le_bytes(bytes.get(6..8).checked()?.try_into().checked()?))
                .checked_add(12)
                .checked()?,
            bytes.len()
        );
        for cut in 0..bytes.len() {
            check!(
                decode(bytes.get(..cut).checked()?).is_err(),
                "accepted truncation at {cut}"
            );
        }
        let mut trailing = bytes.to_vec();
        trailing.push(0);
        check!(decode(&trailing).is_err());
        for index in 0..bytes.len() {
            let mut corrupt = bytes.to_vec();
            *corrupt.get_mut(index).checked()? ^= 0x80;
            check!(decode(&corrupt).is_err(), "accepted corrupt byte {index}");
        }
        for capacity in [0, 1, 11, bytes.len().checked_sub(1).checked()?] {
            let mut small = vec![0; capacity];
            check!(encode(&valid, &mut small).is_err());
        }
        Ok(())
    }

    /// One deliberately malformed draft edit with checked fixture lookup.
    struct Mutation(
        /// Returns a setup failure when the target field is absent.
        fn(&mut Config) -> Result<(), String>,
    );
    /// Returns schema, identity, geometry and text mutations in fixture order.
    ///
    /// The invalid drafts must fail as whole documents in
    /// [`geometry_identity_text_and_numeric_errors_reject_the_whole_document`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-config/tests/contracts.rs).
    fn structural_mutations() -> [Mutation; 14] {
        [
            Mutation(|draft| {
                draft.version = VERSION + 1;
                Ok(())
            }),
            Mutation(|draft| {
                draft.catalogue_version = 2;
                Ok(())
            }),
            Mutation(|draft| {
                draft.boot_view = 0;
                Ok(())
            }),
            Mutation(|draft| {
                draft.views.clear();
                Ok(())
            }),
            Mutation(|draft| {
                draft.views.first_mut().checked()?.name.clear();
                Ok(())
            }),
            Mutation(|draft| {
                draft.views.first_mut().checked()?.name = "\n".try_into().checked()?;
                Ok(())
            }),
            Mutation(|draft| {
                draft.widgets.get_mut(1).checked()?.id = draft.widgets.first().checked()?.id;
                Ok(())
            }),
            Mutation(|draft| {
                draft.widgets.first_mut().checked()?.id = 0;
                Ok(())
            }),
            Mutation(|draft| {
                draft.widgets.first_mut().checked()?.view = 255;
                Ok(())
            }),
            Mutation(|draft| {
                draft.widgets.get_mut(1).checked()?.placement = draft.widgets.first().checked()?.placement;
                Ok(())
            }),
            Mutation(|draft| {
                draft.widgets.first_mut().checked()?.placement.column = 255;
                Ok(())
            }),
            Mutation(|draft| {
                draft.widgets.first_mut().checked()?.placement.row = 2;
                Ok(())
            }),
            Mutation(|draft| {
                draft.widgets.first_mut().checked()?.label = "THIRTEENCHARS".try_into().checked()?;
                Ok(())
            }),
            Mutation(|draft| {
                draft.widgets.first_mut().checked()?.label = "\u{e9}".try_into().checked()?;
                Ok(())
            }),
        ]
    }
    /// Returns invalid display, warning, fuel and freshness edits in fixture order.
    ///
    /// The invalid drafts must fail as whole documents in
    /// [`geometry_identity_text_and_numeric_errors_reject_the_whole_document`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-config/tests/contracts.rs).
    fn numeric_mutations() -> [Mutation; 11] {
        [
            Mutation(|draft| {
                draft.widgets.first_mut().checked()?.display.decimals = 4;
                Ok(())
            }),
            Mutation(|draft| {
                draft.widgets.first_mut().checked()?.display.afr = true.into();
                Ok(())
            }),
            Mutation(|draft| {
                draft.widgets.first_mut().checked()?.display.graph_range = GraphRange::Fixed { min: 2.0, max: 1.0 };
                Ok(())
            }),
            Mutation(|draft| {
                draft.widgets.first_mut().checked()?.warning.trigger = f32::NAN;
                Ok(())
            }),
            Mutation(|draft| {
                draft.widgets.first_mut().checked()?.warning.on_ms = 0;
                Ok(())
            }),
            Mutation(|draft| {
                draft.widgets.first_mut().checked()?.warning.off_ms = 30001;
                Ok(())
            }),
            Mutation(|draft| {
                draft.widgets.first_mut().checked()?.warning.min_load_percent = 101.0;
                Ok(())
            }),
            Mutation(|draft| {
                draft.widgets.first_mut().checked()?.warning.message = "   ".try_into().checked()?;
                Ok(())
            }),
            Mutation(|draft| {
                draft.warnings.page_ms = 0;
                Ok(())
            }),
            Mutation(|draft| {
                draft.fuel = Fuel::Stoichiometric { ratio: f32::INFINITY };
                Ok(())
            }),
            Mutation(|draft| {
                draft.sources.first_mut().checked()?.freshness_ms = 501;
                Ok(())
            }),
        ]
    }
    #[test]
    /// Invalid IDs, layout, text, timing and nonfinite values reject whole-document admission.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn geometry_identity_text_and_numeric_errors_reject_the_whole_document() -> Result<(), String> {
        for (index, mutate) in structural_mutations()
            .into_iter()
            .chain(numeric_mutations())
            .enumerate()
        {
            let mut config = default_config();
            (mutate.0)(&mut config)?;
            check!(validate(config).is_err(), "accepted invalid mutation {index}");
        }
        Ok(())
    }

    #[test]
    /// All three spans, an empty view and eight fully populated views remain supported and roundtrip.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn all_spans_empty_view_and_maximum_document_are_valid() -> Result<(), String> {
        for (span, width, height) in [
            (Span::OneByOne, 80, 107),
            (Span::TwoByOne, 160, 107),
            (Span::TwoByTwo, 160, 214),
        ] {
            let mut config = default_config();
            config.widgets.truncate(1);
            config.widgets.first_mut().checked()?.placement.span = span;
            check_eq!(
                config.widgets.first().checked()?.placement.rect().checked()?,
                PixelRect {
                    x: 0,
                    y: 26,
                    width,
                    height
                }
            );
            check!(validate(config).is_ok(), "admissible config rejected");
        }
        let mut empty = default_config();
        empty.widgets.clear();
        check!(validate(empty).is_ok(), "admissible empty rejected");
        let mut maximum = default_config();
        let template = maximum.widgets.clone();
        for view in 2..=8 {
            maximum
                .views
                .push(View {
                    id: view,
                    name: "View".try_into().checked()?,
                    orientation: None,
                })
                .checked()?;
            for (slot, original) in template.iter().enumerate() {
                let mut widget = original.clone();
                widget.view = view;
                widget.id = u16::from(view)
                    .checked_sub(1)
                    .checked()?
                    .checked_mul(8)
                    .checked()?
                    .checked_add(u16::try_from(slot).checked()?)
                    .checked()?
                    .checked_add(1)
                    .checked()?;
                maximum.widgets.push(widget).checked()?;
            }
        }
        check_eq!(maximum.widgets.len(), MAX_WIDGETS);
        let valid = validate(maximum).checked()?;
        let mut output = [0; MAX_FILE_BYTES];
        let bytes = encode(&valid, &mut output).checked()?;
        check_eq!(decode(bytes).checked()?.config(), valid.config());
        Ok(())
    }

    #[test]
    /// Mass and volume blend assumptions match independent endpoint/intermediate stoichiometric values.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn fuel_mass_volume_and_endpoints_match_independent_values() -> Result<(), String> {
        for (percent, expected) in [(0.0, 14.7), (5.0, 14.395_964), (10.0, 14.094_058), (100.0, 9.0)] {
            let mut config = default_config();
            config.fuel = Fuel::ethanol_blend(Blend {
                percent,
                ..Blend::illustrative()
            });
            check!((validate(config).checked()?.stoich() - expected).abs() < 0.00001);
        }
        let mut config = default_config();
        config.fuel = Fuel::ethanol_blend(Blend {
            percent: 5.0,
            basis: BlendBasis::Mass,
            ..Blend::illustrative()
        });
        check!((validate(config).checked()?.stoich() - 14.415).abs() < 0.00001);
        Ok(())
    }

    #[cfg(feature = "json")]
    #[test]
    /// Duplicate/unknown fields, trailing input, invalid UTF-8 and oversized JSON reject without field loss.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn strict_json_is_shared_and_never_discards_fields() -> Result<(), String> {
        let valid = validate(default_config()).checked()?;
        let json = to_json(&valid).checked()?;
        check_eq!(from_json_bytes(json.as_bytes()).checked()?.config(), valid.config());
        for bad in [
            json.replacen('{', "{\"unknown\":1,", 1),
            json.replacen('{', "{\"version\":1,", 1),
            format!("{json}{{}}"),
            json.replace("\"Overview\"", "\"\\u0000\""),
            json.replace("\"decimals\":2", "\"decimals\":1.5"),
        ] {
            check!(from_json_bytes(bad.as_bytes()).is_err(), "accepted invalid JSON");
        }
        check!(from_json_bytes(&[0xFF]).is_err());
        check!(from_json_bytes(&vec![b' '; MAX_JSON_BYTES + 1]).is_err());
        Ok(())
    }

    #[cfg(feature = "json")]
    #[test]
    /// Decimal midpoint cases round directly to stored f32 bits, preserving signed zero through binary export.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn json_decimal_fields_round_directly_to_the_stored_f32() -> Result<(), String> {
        let mut config = default_config();
        config.fuel = Fuel::ethanol_blend(Blend {
            percent: 0.0,
            ..Blend::illustrative()
        });
        let template = to_json(&validate(config).checked()?).checked()?;
        check!(template.contains("\"percent\":0.0"));
        // The first three decimals straddle the exact midpoint between 1.0 and
        // its next f32. The fourth lies below the next midpoint, which ties up.
        for (text, expected_bits) in [
            ("1.0000000596046448", 0x3F80_0001),
            ("1.0000000596046447", 0x3F80_0000),
            ("1.000000059604644775390625", 0x3F80_0000),
            ("1.0000001788139343", 0x3F80_0001),
            ("0.0", 0x0000_0000),
            ("-0.0", 0x8000_0000),
            ("12.75", 0x414C_0000),
        ] {
            let json = template.replacen("\"percent\":0.0", &format!("\"percent\":{text}"), 1);
            let accepted = from_json_bytes(json.as_bytes()).checked()?;
            let Fuel::VolumeBlend {
                inputs: blend,
                origin: _,
            } = accepted.config().fuel
            else {
                return Err(format!("expected volume blend for {text}"));
            };
            check_eq!(blend.percent.to_bits(), expected_bits, "JSON decimal {text}");
            let mut output = [0; MAX_FILE_BYTES];
            let decoded = decode(encode(&accepted, &mut output).checked()?).checked()?;
            let Fuel::VolumeBlend {
                inputs: stored,
                origin: _,
            } = decoded.config().fuel
            else {
                return Err(format!("expected volume blend for {text}"));
            };
            check_eq!(stored.percent.to_bits(), expected_bits, "device payload for {text}");
        }
        Ok(())
    }

    #[cfg(feature = "json")]
    #[test]
    /// Decimal rounding that collapses range endpoints is rejected after conversion to stored precision.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn json_decimal_rounding_cannot_turn_an_equal_graph_range_into_a_valid_one() -> Result<(), String> {
        let mut config = default_config();
        config.widgets.first_mut().checked()?.display.graph_range = GraphRange::Fixed {
            min: 0.0,
            max: f32::from_bits(0x3F80_0001),
        };
        let template = to_json(&validate(config).checked()?).checked()?;
        check!(template.contains("\"min\":0.0"));
        let json = template.replacen("\"min\":0.0", "\"min\":1.0000000596046448", 1);
        check!(matches!(
            from_json_bytes(json.as_bytes()),
            Err(ConfigError::Validation(ValidationError {
                code: ErrorCode::Bounds,
                field: Field::GraphRange,
                view: _,
                widget: _,
                channel: _
            }))
        ));
        Ok(())
    }

    /// Original scalar tags and both blend bases must round-trip with the old
    /// Postcard field order, including negative zero and optional temperature.
    ///
    /// # Errors
    ///
    /// Returns the encoder error if a reference record cannot be serialized.
    ///
    /// Also returns a failure for lost modes, changed bytes, accepted truncation or diagnostic drift.
    #[test]
    fn fuel_wire_contract() -> Result<(), String> {
        let mass = Blend {
            percent: -0.0,
            basis: BlendBasis::Mass,
            ..Blend::illustrative()
        };
        let volume = Blend {
            percent: 5.0,
            composition_origin: CompositionOrigin::Measured,
            density_reference: DensityReference::CommonCelsius(20.0),
            ..Blend::illustrative()
        };
        let cases: [(Fuel, &[u8]); 4] = [
            (Fuel::EquivalentGasoline, &[0]),
            (Fuel::Stoichiometric { ratio: 12.5 }, &[1, 0, 0, 0x48, 0x41]),
            (
                Fuel::ethanol_blend(mass),
                &[
                    2, 0, 0, 0, 0x80, 0, 0, 0, 0x33, 0x33, 0x6B, 0x41, 0, 0, 0x10, 0x41, 8, 0xAC, 0x3C, 0x3F, 0xE7,
                    0xFB, 0x49, 0x3F,
                ],
            ),
            (
                Fuel::ethanol_blend(volume),
                &[
                    2, 0, 0, 0xA0, 0x40, 1, 1, 1, 0, 0, 0xA0, 0x41, 0x33, 0x33, 0x6B, 0x41, 0, 0, 0x10, 0x41, 8, 0xAC,
                    0x3C, 0x3F, 0xE7, 0xFB, 0x49, 0x3F,
                ],
            ),
        ];
        for (fuel, bytes) in cases {
            let (roundtrip, remaining) = postcard::take_from_bytes::<Fuel>(bytes).checked()?;
            check_eq!(roundtrip, fuel, "decoded fuel mode or inputs changed");
            check!(remaining.is_empty(), "decoder missed a field");
            let mut storage = [0; 32];
            check_eq!(
                postcard::to_slice(&roundtrip, &mut storage).checked()?,
                bytes,
                "wire drift"
            );
            for end in 0..bytes.len() {
                if let Some(prefix) = bytes.get(..end) {
                    check!(
                        postcard::from_bytes::<Fuel>(prefix).is_err(),
                        "accepted {end} bytes for {fuel:?}"
                    );
                }
            }
            if let Some(blend) = fuel.blend() {
                check_eq!(
                    format!("{fuel:?}"),
                    format!("EthanolBlend({blend:?})"),
                    "diagnostic drift"
                );
            }
        }
        check!(postcard::from_bytes::<Fuel>(&[3]).is_err(), "internal ordinal leaked");
        Ok(())
    }

    /// Both percentage formulas are stored with the same JSON tag and explicit basis.
    ///
    /// # Errors
    ///
    /// Returns unexpected JSON errors while checking valid records.
    ///
    /// Also returns a failure when the historical tags or strict rejection behavior change.
    #[cfg(feature = "json")]
    #[test]
    fn fuel_json_contract() -> Result<(), String> {
        for basis in [BlendBasis::Mass, BlendBasis::Volume] {
            let source = Blend {
                basis,
                percent: -0.0,
                ..Blend::illustrative()
            };
            let expected = format!("{{\"EthanolBlend\":{}}}", serde_json::to_string(&source).checked()?);
            let fuel = serde_json::from_str::<Fuel>(&expected).checked()?;
            check_eq!(fuel.blend(), Some(source), "lost basis or fields");
            check_eq!(
                serde_json::to_string(&fuel).checked()?,
                expected,
                "changed signed zero or field order"
            );
            check!(serde_json::from_str::<Fuel>(&expected.replace("EthanolBlend", "MassBlend")).is_err());
        }
        for text in [r#""EquivalentGasoline""#, r#"{"Stoichiometric":{"ratio":12.5}}"#] {
            check_eq!(
                serde_json::to_string(&serde_json::from_str::<Fuel>(text).checked()?).checked()?,
                text
            );
        }
        for text in [
            r#"{"Stoichiometric":{"ratio":12.5,"ratio":14.7}}"#,
            r#"{"Stoichiometric":{"ratio":12.5,"extra":false}}"#,
            r#"{"Stoichiometric":{}}"#,
            r#"{"EthanolBlend":{"basis":"Mass"}}"#,
            r#"{"VolumeBlend":{}}"#,
            r#"{"EquivalentGasoline":1}"#,
        ] {
            check!(serde_json::from_str::<Fuel>(text).is_err(), "accepted {text}");
        }
        Ok(())
    }
}
