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
//! Independent EAV envelope vectors, malformed payloads and canonical cross-target admission.
#[cfg(test)]
pub mod support;
#[cfg(test)]
mod tests {
    //! Exercise complete admission and rejection paths without publishing partial state.
    use core::iter::repeat_with;
    use core::str::from_utf8;

    use dashboard_config::*;

    use super::support::{Checked as _, check, check_eq};

    // Construct the envelope independently. This non-reflected CRC uses bit-reversed
    // bytes and the normal polynomial instead of the production reflected routine.
    /// Return an independently CRC-sealed current envelope for `payload`.
    ///
    /// # Errors
    /// Returns the length conversion failure if the payload exceeds the wire limit.
    fn envelope(payload: &[u8]) -> Result<Vec<u8>, String> {
        let mut result = b"EAV1".to_vec();
        result.extend_from_slice(&VERSION.to_le_bytes());
        result.extend_from_slice(&u16::try_from(payload.len()).checked()?.to_le_bytes());
        let mut crc = u32::MAX;
        for &byte in result.iter().chain(payload) {
            crc ^= u32::from(byte.reverse_bits()) << 24_i32;
            for _ in 0_i32..8_i32 {
                crc = (crc << 1_i32) ^ if crc & 0x8000_0000 != 0 { 0x04C1_1DB7 } else { 0 };
            }
        }
        result.extend_from_slice(&(crc.reverse_bits() ^ u32::MAX).to_le_bytes());
        result.extend_from_slice(payload);
        Ok(result)
    }

    /// Return a sealed serialization of unvalidated `config` for negative admission tests.
    ///
    /// # Errors
    /// Propagates bounded encoding and envelope errors.
    fn raw_config(config: &Config) -> Result<Vec<u8>, String> {
        let mut out = [0; MAX_FILE_BYTES];
        envelope(postcard::to_slice(config, &mut out).checked()?)
    }

    /// Return a valid one-view, zero-widget candidate with all sources disabled for stable wire fixtures.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn minimal() -> Result<Config, String> {
        let mut config = default_config();
        config.views.first_mut().checked()?.name = "A".try_into().checked()?;
        config.widgets.clear();
        for channel in Channel::ALL {
            *config.sources.get_mut(channel.index()).checked()? = definition(DefinitionId::Disabled).source(channel);
        }
        Ok(config)
    }

    #[test]
    /// Independent CRC vectors and a manually generated v7 fixture match both decoder and encoder bytes.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn crc_known_answers_and_independently_built_golden_v7() -> Result<(), String> {
        check_eq!(crc32(b"123456789"), 0xCBF4_3926);
        check_eq!(crc32(b""), 0);
        // Constructed from schema field order with first_bytes standalone Python uvarint
        // encoder, struct.pack('<HH') and zlib.crc32, not the production serializer.
        let hex = "454156310700a100fe9f8cf1070101010101410000000000000200f403000000000200b817000000000200b817000000000200b817000000000200b817000000000200b817000000000200d00f000000000200f4030000d00f00ffff0380f003a00608070a06090b0100010b000e000d000c0100020c000f001000110100030078787878787878780001e00f649003320280f0036490033201000000000000000000000000000001904edc0b14";
        let golden: Vec<u8> = hex
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u8::from_str_radix(from_utf8(pair).checked()?, 16).checked())
            .collect::<Result<_, String>>()?;
        check_eq!(golden.len(), 173);
        let expected = validate(minimal()?).checked()?;
        check_eq!(decode(&golden).checked()?, expected);
        let mut out = [0; MAX_FILE_BYTES];
        check_eq!(encode(&expected, &mut out).checked()?, golden);
        check_eq!(envelope(golden.get(12..).checked()?)?, golden);
        Ok(())
    }

    #[test]
    /// Resealed malformed payloads, over-capacity collections and invalid settings still fail admission.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn valid_checksum_does_not_bypass_payload_or_semantic_checks() -> Result<(), String> {
        /// One deliberately malformed draft edit with checked fixture lookup.
        struct Mutation(
            /// Returns a setup failure when the target field is absent.
            fn(&mut Config) -> Result<(), String>,
        );
        let mutations: [Mutation; 7] = [
            Mutation(|draft| {
                draft.version = VERSION + 1;
                Ok(())
            }),
            Mutation(|draft| {
                draft.catalogue_version = 2;
                Ok(())
            }),
            Mutation(|draft| {
                draft.widgets.first_mut().checked()?.warning.enabled = false;
                Ok(())
            }), // followed by invalid NaN below
            Mutation(|draft| {
                draft.widgets.first_mut().checked()?.display.graph_range = GraphRange::Fixed {
                    min: f32::NAN,
                    max: 1.0,
                };
                Ok(())
            }),
            Mutation(|draft| {
                draft.widgets.first_mut().checked()?.view = 200;
                Ok(())
            }),
            Mutation(|draft| {
                draft.sources.get_mut(1).checked()?.access = Access::ReadDid22 { did: 0xFFFF };
                Ok(())
            }),
            Mutation(|draft| {
                draft.fuel = Fuel::Stoichiometric {
                    ratio: f32::NEG_INFINITY,
                };
                Ok(())
            }),
        ];
        for (i, mutate) in mutations.iter().enumerate() {
            let mut config = default_config();
            (mutate.0)(&mut config)?;
            if i == 2 {
                config.widgets.first_mut().checked()?.warning.trigger = f32::NAN;
            }
            check!(matches!(decode(&raw_config(&config)?), Err(ConfigError::Validation(_))));
        }
        let bytes = raw_config(&minimal()?)?;
        let body = bytes.get(12..).checked()?;
        let mut trailing = body.to_vec();
        trailing.push(0);
        check_eq!(decode(&envelope(&trailing)?), Err(ConfigError::Payload));
        for offset in [9, 10, 11, 12, 13, 14] {
            let mut invalid_enum = body.to_vec();
            *invalid_enum.get_mut(offset).checked()? = 127;
            check_eq!(
                decode(&envelope(&invalid_enum)?),
                Err(ConfigError::Payload),
                "enum at {offset}"
            );
        }
        for payload in [
            vec![],
            vec![0x80; 10],
            vec![1, 1, 1, 1, 1, 2, 0xC0, 0xAF],
            vec![1, 1, 1, 1, 1, 15],
        ] {
            check_eq!(decode(&envelope(&payload)?), Err(ConfigError::Payload));
        }
        let mut too_many_views = vec![1, 1, 1, 9];
        for id in 1..=9 {
            too_many_views.extend_from_slice(&[id, 1, b'A', 0]);
        }
        too_many_views.extend_from_slice(body.get(8..).checked()?);
        check_eq!(decode(&envelope(&too_many_views)?), Err(ConfigError::Payload));

        let config = default_config();
        let mut widgets: heapless::Vec<Widget, 65> = heapless::Vec::new();
        for _ in 0_i32..65_i32 {
            widgets.push(config.widgets.first().checked()?.clone()).checked()?;
        }
        let mut out = [0; MAX_FILE_BYTES];
        let payload = postcard::to_slice(
            &(
                1_u16,
                1_u16,
                1_u8,
                &config.views,
                widgets,
                config.sources,
                config.warnings,
                config.fuel,
            ),
            &mut out,
        )
        .checked()?;
        check_eq!(decode(&envelope(payload)?), Err(ConfigError::Payload));
        Ok(())
    }

    #[test]
    /// Signature, version, length, checksum and exact size limits retain distinct failure categories.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn envelope_fields_have_distinct_failure_paths_and_size_bound() -> Result<(), String> {
        let valid = raw_config(&minimal()?)?;
        let mut wrong_magic = valid.clone();
        *wrong_magic.first_mut().checked()? = b'X';
        check_eq!(decode(&wrong_magic), Err(ConfigError::Header));
        let mut wrong_schema = valid.clone();
        *wrong_schema.get_mut(4).checked()? = u8::try_from(VERSION + 1).checked()?;
        check_eq!(decode(&wrong_schema), Err(ConfigError::Version));
        let mut wrong_length = valid.clone();
        *wrong_length.get_mut(6).checked()? += 1;
        check_eq!(decode(&wrong_length), Err(ConfigError::Length));
        let mut wrong_crc = valid;
        *wrong_crc.get_mut(8).checked()? ^= 1;
        check_eq!(decode(&wrong_crc), Err(ConfigError::Checksum));
        check_eq!(
            decode(&envelope(&vec![0; MAX_FILE_BYTES - HEADER_BYTES + 1])?),
            Err(ConfigError::Length)
        );
        check_eq!(
            decode(&envelope(&vec![0; MAX_FILE_BYTES - HEADER_BYTES])?),
            Err(ConfigError::Payload)
        );
        Ok(())
    }

    #[test]
    /// Overlong collection varints reject consistently despite native versus 32-bit pointer-width differences.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn noncanonical_varints_cannot_pass_host_validation_then_fail_on_pico() -> Result<(), String> {
        let bytes = raw_config(&minimal()?)?;
        let payload = bytes.get(12..).checked()?;
        // A one-element view collection uses usize on the wire implementation.
        // Host usize accepts this 6-byte value, whereas Pico/Wasm usize is u32.
        // Reject even the shorter overlong form so every accepted payload has one
        // representation independent of the validating machine's pointer width.
        for length in [&[0x81, 0x00][..], &[0x81, 0x80, 0x80, 0x80, 0x80, 0x00][..]] {
            let mut malformed = payload.get(..3).checked()?.to_vec();
            malformed.extend_from_slice(length);
            malformed.extend_from_slice(payload.get(4..).checked()?);
            check_eq!(decode(&envelope(&malformed)?), Err(ConfigError::Payload));
        }
        Ok(())
    }

    #[test]
    /// Seeded malformed bytes never escape semantic admission; generated nonoverlapping layouts roundtrip.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn deterministic_random_inputs_and_generated_layouts_never_escape_validation() -> Result<(), String> {
        let mut seed = 0xBAA5_11E5_u32;
        let mut next = || {
            seed ^= seed << 13_i32;
            seed ^= seed >> 17_i32;
            seed ^= seed << 5_i32;
            seed
        };
        for _ in 0_i32..10_000_i32 {
            let len = usize::try_from(next() & 511).checked()?;
            let body: Vec<u8> = repeat_with(|| next().to_le_bytes()[0]).take(len).collect();
            for bytes in [body.as_slice(), envelope(&body)?.as_slice()] {
                if let Ok(parsed) = decode(bytes) {
                    check_eq!(validate(parsed.config().clone()), Ok(parsed));
                }
            }
        }
        let mut output = [0; MAX_FILE_BYTES];
        for _ in 0_i32..2_000_i32 {
            let mut config = default_config();
            config.widgets.clear();
            let mut occupied = 0;
            for id in 1..=8 {
                let placement = Placement {
                    column: next().to_le_bytes()[0] & 3,
                    row: next().to_le_bytes()[0] & 1,
                    span: [Span::OneByOne, Span::TwoByOne, Span::TwoByTwo]
                        .get(usize::try_from(next().checked_rem(3).checked()?).checked()?)
                        .copied()
                        .checked()?,
                };
                if let Some(cells) = placement.occupied()
                    && cells & occupied == 0
                {
                    occupied |= cells;
                    config
                        .widgets
                        .push(default_widget(
                            Channel::ALL
                                .get(usize::from(next().to_le_bytes()[0] & 7))
                                .copied()
                                .checked()?,
                            id,
                            1,
                            placement,
                        ))
                        .checked()?;
                }
            }
            let valid = validate(config).checked()?;
            check_eq!(decode(encode(&valid, &mut output).checked()?).checked()?, valid);
        }
        Ok(())
    }

    #[cfg(feature = "json")]
    #[test]
    /// Strict JSON rejects duplicate/unknown fields, bad enum/text/numeric values and oversized collections.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn json_nested_unknown_duplicate_enum_and_collection_overflow_are_rejected() -> Result<(), String> {
        let json = to_json(&validate(default_config()).checked()?).checked()?;
        for bad in [
            json.replacen("\"id\":1", "\"id\":1, \"id\":1", 1),
            json.replacen("\"row\":0", "\"row\":0, \"bogus\":true", 1),
            json.replacen("\"decimals\":2", "\"decimals\":2, \"decimals\":2", 1),
            json.replacen("\"High\"", "\"Critical\"", 1),
            json.replacen("\"OneByOne\"", "\"FourByTwo\"", 1),
            json.replacen("\"DemoOnly\"", "\"Qualified\"", 1),
            json.replacen("\"Overview\"", "\"123456789012345\"", 1),
            json.replacen("\"Overview\"", "\"\\u00e9\"", 1),
            json.replacen("\"trigger\":2.5", "\"trigger\":1e400", 1),
        ] {
            check!(from_json_bytes(bad.as_bytes()).is_err());
        }
        let mut excess_widgets: serde_json::Value = serde_json::from_str(&json).checked()?;
        let widget = excess_widgets.get("widgets").checked()?.get(0).checked()?.clone();
        *excess_widgets.get_mut("widgets").checked()? = serde_json::Value::Array(vec![widget; 65]);
        check!(matches!(
            from_json_bytes(serde_json::to_string(&excess_widgets).checked()?.as_bytes()),
            Err(ConfigError::Json { line: _, column: _ })
        ));
        let mut value: serde_json::Value = serde_json::from_str(&json).checked()?;
        let view = value.get("views").checked()?.get(0).checked()?.clone();
        *value.get_mut("views").checked()? = serde_json::Value::Array(vec![view; 9]);
        check!(matches!(
            from_json_bytes(serde_json::to_string(&value).checked()?.as_bytes()),
            Err(ConfigError::Json { line: _, column: _ })
        ));
        for text in ["null", "[]", "{}", "true", "1", "{\"version\":1}"] {
            check!(from_json_bytes(text.as_bytes()).is_err());
        }
        Ok(())
    }

    #[test]
    /// Distinct runtime cache identities are excluded from both binary and JSON wire representations.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn cache_publication_does_not_change_current_bytes() -> Result<(), String> {
        let first = validate(default_config()).checked()?;
        let second = validate(default_config()).checked()?;
        check!(
            first.cache_identity() != second.cache_identity(),
            "distinct cache identities"
        );
        let mut first_bytes = [0; MAX_FILE_BYTES];
        let mut second_bytes = [0; MAX_FILE_BYTES];
        check_eq!(
            encode(&first, &mut first_bytes).checked()?,
            encode(&second, &mut second_bytes).checked()?
        );
        #[cfg(feature = "json")]
        check_eq!(to_json(&first).checked()?, to_json(&second).checked()?);
        Ok(())
    }

    #[cfg(feature = "json")]
    #[test]
    /// The independent pre-group schema-six golden bytes remain accepted through host migration.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn frozen_independent_schema_six_golden_migrates() -> Result<(), String> {
        let hex = "454156310600a10081b77d40060101010101410000000000000200f403000000000200b817000000000200b817000000000200b817000000000200b817000000000200b817000000000200d00f000000000200f4030000d00f00ffff0380f003a00608070a06090b0100010b000e000d000c0100020c000f001000110100030078787878787878780001e00f649003320280f0036490033201000000000000000000000000000001904edc0b14";
        let bytes: Vec<u8> = hex
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u8::from_str_radix(from_utf8(pair).checked()?, 16).checked())
            .collect::<Result<_, String>>()?;
        check_eq!(decode(&bytes).checked()?, validate(minimal()?).checked()?);
        Ok(())
    }
}
