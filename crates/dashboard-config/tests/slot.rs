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
//! In-place boot decoding parity, atomic publication and complete default restoration.
#[cfg(test)]
pub mod support;

#[cfg(test)]
mod tests {
    //! In-place boot decoding parity, atomic publication and complete default restoration.
    use dashboard_config::*;

    use super::support::{Checked as _, check, check_eq};

    #[test]
    /// The checked current fixture publishes identical borrowed and owned configuration after complete admission.
    ///
    /// # Errors
    ///
    /// Returns an error for a missing or invalid current fixture, a boot fault or a different published configuration.
    fn current_file_is_published_only_after_validation() -> Result<(), String> {
        let bytes = include_bytes!("../../../configs/default.eav");
        let expected = decode(bytes).checked()?;
        let mut slot = ConfigSlot::new();
        let loaded = slot.load_at_boot(bytes);
        check_eq!(loaded.fault, None);
        check_eq!(loaded.config, expected);
        Ok(())
    }

    #[test]
    /// A malformed file publishes complete defaults and preserves the precise fault.
    ///
    /// # Errors
    ///
    /// Returns an error for a lost length fault or an incomplete restoration of the validated defaults.
    fn failure_replaces_every_field_with_the_reviewed_default() -> Result<(), String> {
        let expected = validate(default_config()).checked()?;
        let mut slot = ConfigSlot::new();
        let loaded = slot.load_at_boot(b"not a file");
        check_eq!(loaded.fault, Some(ConfigError::Length));
        check_eq!(loaded.config, expected);
        Ok(())
    }

    // Independent envelope CRC matches the codec contract fixtures.
    /// Return an independently CRC-sealed current envelope for `payload`; rejects lengths above `u16::MAX`.
    ///
    /// # Errors
    ///
    /// Reject a payload whose byte length does not fit the two-byte envelope field.
    fn envelope(payload: &[u8]) -> Result<Vec<u8>, String> {
        let mut bytes = b"EAV1".to_vec();
        bytes.extend_from_slice(&VERSION.to_le_bytes());
        bytes.extend_from_slice(&u16::try_from(payload.len()).checked()?.to_le_bytes());
        let mut crc = u32::MAX;
        for &byte in bytes.iter().chain(payload) {
            crc ^= u32::from(byte.reverse_bits()) << 24_u32;
            for _ in 0_u8..8 {
                crc = (crc << 1_u32) ^ if crc & 0x8000_0000 != 0 { 0x04C1_1DB7 } else { 0 };
            }
        }
        bytes.extend_from_slice(&(crc.reverse_bits() ^ u32::MAX).to_le_bytes());
        bytes.extend_from_slice(payload);
        Ok(bytes)
    }

    /// Return independently sealed bytes of unvalidated `config`; rejects payloads exceeding the test buffer.
    ///
    /// # Errors
    ///
    /// Propagate Postcard serialization failure or an unrepresentable envelope length.
    fn raw(config: &Config) -> Result<Vec<u8>, String> {
        let mut out = vec![0_u8; MAX_FILE_BYTES];
        envelope(postcard::to_slice(config, &mut out).checked()?)
    }

    /// Return a valid candidate with nondefault text, controls, colors, fuel and route to detect partial fallback.
    ///
    /// # Errors
    ///
    /// Reject a missing default view or widget, or text exceeding its destination capacity.
    fn customized() -> Result<Config, String> {
        let mut candidate = default_config();
        candidate.catalogue_version = CATALOGUE_VERSION;
        candidate.views.first_mut().checked()?.name = "Track".try_into().checked()?;
        candidate.controls.hold_ms = 1234;
        candidate.controls.screens[0].buttons[0].tap = ControlAction::PreviousView;
        candidate.widgets.first_mut().checked()?.label = "REL PRESS".try_into().checked()?;
        candidate.widgets.first_mut().checked()?.colors.label = Color::rgb(128, 255, 255);
        candidate.warnings.page_ms = 3210;
        candidate.warnings.scope = WarningScope::CurrentView;
        candidate.warning_colors.foreground = Color::rgb(255, 255, 128);
        candidate.fuel = Fuel::Stoichiometric { ratio: 12.5 };
        candidate.sources[0].route = Route::Physical11 {
            request: 0x700,
            response: 0x708,
        };
        Ok(candidate)
    }

    /// Return eight fully populated customized views with late advanced/LED fields for partial-publication tests.
    ///
    /// # Errors
    ///
    /// Reject an unavailable view ID, overflowing widget ID, full collection or invalid band.
    fn maximum() -> Result<Config, String> {
        let mut candidate = customized()?;
        candidate.views.clear();
        candidate.widgets.clear();
        for view in 1..=u8::try_from(MAX_VIEWS).checked()? {
            candidate
                .views
                .push(View {
                    id: view,
                    name: "Max view".try_into().checked()?,
                    orientation: None,
                })
                .checked()?;
            for (cell, channel) in (0_u8..).zip(Channel::ALL) {
                candidate
                    .widgets
                    .push(default_widget(
                        channel,
                        u16::from(view)
                            .checked_mul(8)
                            .checked()?
                            .checked_add(u16::from(cell))
                            .checked()?,
                        view,
                        Placement {
                            column: cell & 3,
                            row: cell >> 2,
                            span: Span::OneByOne,
                        },
                    ))
                    .checked()?;
            }
        }
        candidate.history_seconds = [900; 8];
        candidate.reduced_motion = true;
        candidate.led.normal.kind = LedPatternKind::Breathe;
        candidate.led.backlight_off = true;
        candidate.widgets.first_mut().checked()?.advanced.smoothing_ms = 5000;
        candidate.widgets.first_mut().checked()?.advanced.peak_hold_ms = 60_000;
        candidate
            .widgets
            .first_mut()
            .checked()?
            .advanced
            .set_bands(&[Band::new(-1.0, 0.0, Color(u16::MAX), "LOW").checked()?])
            .checked()?;
        candidate.widgets.first_mut().checked()?.warning.advanced.priority = Priority::Critical;
        candidate.boot_view = 8;
        Ok(candidate)
    }

    /// Load `bytes` into reused `slot` and assert owned-decoder parity, including derived fuel and full fallback.
    ///
    /// # Errors
    ///
    /// Returns an error for a mismatched fault, published model, fuel ratio or fallback after decoding `bytes`.
    fn assert_same(
        slot: &mut ConfigSlot,
        bytes: &[u8],
    ) -> Result<(), String> {
        let decoded = decode(bytes);
        let loaded = slot.load_at_boot(bytes);
        match decoded {
            Ok(expected) => {
                check_eq!(loaded.fault, None);
                check_eq!(loaded.config, expected);
                check!(loaded.config.stoich().is_finite(), "nonfinite stoichiometric ratio");
                check_eq!(loaded.config.stoich().to_bits(), expected.stoich().to_bits());
            }
            Err(fault) => {
                check_eq!(loaded.fault, Some(fault));
                check_eq!(loaded.config, validate(default_config()).checked()?);
            }
        }
        Ok(())
    }

    #[test]
    /// Current candidates and every resealed truncated prefix agree between owned and in-place decoders.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid fixture input or a mismatch at any original or resealed truncation boundary.
    fn current_corpus_matches_owned_decode_and_every_truncated_prefix() -> Result<(), String> {
        let mut slot = ConfigSlot::new();
        for case in 0_u8..4 {
            let candidate = match case {
                0 => default_config(),
                1 => customized()?,
                2 => {
                    let mut blend = customized()?;
                    blend.fuel = Fuel::ethanol_blend(Blend {
                        percent: 35.0,
                        ..Blend::illustrative()
                    });
                    blend
                }
                _ => maximum()?,
            };
            let bytes = raw(&candidate)?;
            check!(validate(candidate).is_ok(), "admissible c rejected");
            assert_same(&mut slot, &bytes)?;
            for cut in 0..bytes.len() {
                assert_same(&mut slot, bytes.get(..cut).checked()?)?;
                // Resealing reaches each partial Postcard field instead of the
                // envelope's length/checksum failure.
                if cut >= HEADER_BYTES {
                    assert_same(&mut slot, &envelope(bytes.get(HEADER_BYTES..cut).checked()?)?)?;
                }
            }
        }
        Ok(())
    }

    #[test]
    /// Semantic failures after a maximum prior load replace all fields, then allow a later successful reload.
    ///
    /// # Errors
    ///
    /// Returns an error for an admitted mutation or incorrect fallback before or after a valid maximum load.
    fn resealed_semantic_failures_reset_all_previously_loaded_fields() -> Result<(), String> {
        let mut slot = ConfigSlot::new();
        let success = raw(&maximum()?)?;
        for case in 0_u8..9 {
            assert_same(&mut slot, &success)?;
            assert_same(&mut slot, b"bad")?;
            let mut invalid = maximum()?;
            match case {
                0 => invalid.version = VERSION + 1,
                1 => invalid.catalogue_version = CATALOGUE_VERSION + 1,
                2 => invalid.views.first_mut().checked()?.name = "\n".try_into().checked()?,
                3 => {
                    invalid.widgets.first_mut().checked()?.display.graph_range = GraphRange::Fixed {
                        min: f32::NAN,
                        max: 1.0,
                    }
                }
                4 => invalid.widgets.get_mut(63).checked()?.warning.trigger = f32::INFINITY,
                5 => invalid.sources[7].freshness_ms = 0,
                6 => invalid.fuel = Fuel::Stoichiometric { ratio: f32::NAN },
                7 => invalid.fuel = Fuel::Stoichiometric { ratio: f32::INFINITY },
                _ => invalid.controls.screens[2].encoder_click = ControlAction::CycleFps,
            }
            let bytes = raw(&invalid)?;
            check!(matches!(decode(&bytes), Err(ConfigError::Validation(_))));
            assert_same(&mut slot, &bytes)?;
            assert_same(&mut slot, &success)?;
        }
        Ok(())
    }

    #[test]
    /// Bad enums, UTF-8, oversized collections and overlong varints reject identically through both decoders.
    ///
    /// # Errors
    ///
    /// Returns an error for malformed fixture construction or failure to reject a payload in both decoders.
    fn resealed_payload_errors_and_noncanonical_encodings_match_owned_decoder() -> Result<(), String> {
        let mut slot = ConfigSlot::new();
        let mut candidate = default_config();
        candidate.views.first_mut().checked()?.name = "A".try_into().checked()?;
        candidate.widgets.clear();
        let bytes = raw(&candidate)?;
        let payload = bytes.get(HEADER_BYTES..).checked()?;
        let mut failures = vec![vec![], vec![0x80; 10]];
        let mut trailing = payload.to_vec();
        trailing.push(0);
        failures.push(trailing);
        for (offset, encoding) in [
            (0_usize, vec![0x83, 0]), // overlong version integer
            (3, vec![0x81, 0]),       // overlong sequence length
            (3, vec![0x81, 0x80, 0x80, 0x80, 0x80, 0]),
            (3, vec![0xFF; 10]),      // overflowing sequence length
            (5, vec![2, 0xC0, 0xAF]), // invalid UTF-8 view name
        ] {
            let mut bad = payload.get(..offset).checked()?.to_vec();
            bad.extend_from_slice(&encoding);
            let skip = if offset == 5 { 2_usize } else { 1 };
            bad.extend_from_slice(payload.get(offset.checked_add(skip).checked()?..).checked()?);
            failures.push(bad);
        }
        // First source's definition enum follows the empty widgets sequence.
        let mut invalid_enum = payload.to_vec();
        *invalid_enum.get_mut(9).checked()? = 127;
        failures.push(invalid_enum);
        let mut views = vec![u8::try_from(VERSION).checked()?, 1, 1, 9];
        for id in 1..=9 {
            views.extend_from_slice(&[id, 1, b'A', 0]);
        }
        views.extend_from_slice(payload.get(8..).checked()?);
        failures.push(views);
        let widget = default_config().widgets.into_iter().next().checked()?;
        let widgets: Vec<Widget> = vec![widget; 65];
        let mut out = vec![0_u8; MAX_FILE_BYTES];
        failures.push(
            postcard::to_slice(
                &(
                    candidate.version,
                    candidate.catalogue_version,
                    candidate.boot_view,
                    &candidate.views,
                    widgets.as_slice(),
                    candidate.sources,
                    candidate.warnings,
                    candidate.fuel,
                    candidate.warning_colors,
                    candidate.controls,
                ),
                &mut out,
            )
            .checked()?
            .to_vec(),
        );
        for bad in failures {
            let malformed = envelope(&bad)?;
            check_eq!(decode(&malformed), Err(ConfigError::Payload));
            assert_same(&mut slot, &malformed)?;
        }
        Ok(())
    }

    #[test]
    /// Envelope corruption and oversized files return the same boot and owned-decode error category.
    ///
    /// # Errors
    ///
    /// Report any change in rejection category for a corrupted envelope or oversized file.
    fn envelope_failure_classes_remain_identical() -> Result<(), String> {
        let mut slot = ConfigSlot::new();
        let bytes = raw(&customized()?)?;
        for offset in [0, 4, 6, 8] {
            let mut bad = bytes.clone();
            *bad.get_mut(offset).checked()? ^= 0x40;
            assert_same(&mut slot, &bad)?;
        }
        assert_same(&mut slot, &vec![0; MAX_FILE_BYTES + 1])?;
        Ok(())
    }

    #[test]
    /// Boot slots refuse legacy schema bytes even when wrapped in a current envelope.
    ///
    /// # Errors
    ///
    /// Returns an error for a legacy publication, incorrect boot fault or default, or an admitted wrapped payload.
    fn slot_always_rejects_legacy_envelopes_and_current_envelope_legacy_payloads() -> Result<(), String> {
        let mut slot = ConfigSlot::new();
        for bytes in [
            include_bytes!("fixtures/v1-default.eav").as_slice(),
            include_bytes!("fixtures/v2-default.eav").as_slice(),
            include_bytes!("fixtures/v3-default.eav").as_slice(),
            include_bytes!("fixtures/v4-default.eav").as_slice(),
            include_bytes!("fixtures/v5-default.eav").as_slice(),
            include_bytes!("fixtures/v6-default.eav").as_slice(),
        ] {
            let loaded = slot.load_at_boot(bytes);
            check_eq!(loaded.fault, Some(ConfigError::Version));
            check_eq!(loaded.config, validate(default_config()).checked()?);
            let current = envelope(bytes.get(HEADER_BYTES..).checked()?)?;
            check!(decode(&current).is_err());
            assert_same(&mut slot, &current)?;
        }
        Ok(())
    }
    #[test]
    /// Republication allocates a new cache identity; clones preserve identity and serialized bytes remain equal.
    ///
    /// # Errors
    ///
    /// Returns an error for reused publication keys, a changed clone identity, or different wire bytes.
    fn publications_have_distinct_runtime_identity_but_equal_wire_content() -> Result<(), String> {
        let mut slot = ConfigSlot::new();
        let first = slot.load_at_boot(b"").config.clone();
        let second = &slot.load_at_boot(b"").config;
        check_eq!(first, *second);
        check_eq!(first.cache_identity_status(), CacheIdentityStatus::Tracked);
        check!(
            first.cache_identity() != second.cache_identity(),
            "republication must issue a distinct cache identity"
        );
        let cloned = first.clone();
        check_eq!(first.cache_identity(), cloned.cache_identity());
        check_eq!(cloned, first);
        let mut left = vec![0_u8; MAX_FILE_BYTES];
        let mut right = vec![0_u8; MAX_FILE_BYTES];
        check_eq!(
            encode(&first, &mut left).checked()?,
            encode(second, &mut right).checked()?
        );
        Ok(())
    }

    #[test]
    /// Late advanced/history/LED failures cannot retain earlier custom fields in a fallback publication.
    ///
    /// # Errors
    ///
    /// Returns an error for a late-field admission, partial fallback or failure to reject the malformed payload.
    fn late_advanced_decode_and_validation_failures_replace_all_slot_fields() -> Result<(), String> {
        let mut slot = ConfigSlot::new();
        let mut custom = customized()?;
        custom.history_seconds = [900; 8];
        custom.reduced_motion = true;
        custom.led.normal.period_ms = 9999;
        custom.led.backlight_off = true;
        let good = raw(&custom)?;
        for mutation in 0_u8..4 {
            check_eq!(slot.load_at_boot(&good).fault, None);
            let mut bad = custom.clone();
            match mutation {
                0 => bad.widgets.get_mut(7).checked()?.advanced.smoothing_ms = 49,
                1 => bad.widgets.get_mut(7).checked()?.warning.advanced.snooze_s = 4,
                2 => bad.history_seconds[7] = 901,
                _ => bad.led.warning.on_percent = 99,
            }
            let bytes = raw(&bad)?;
            check!(matches!(decode(&bytes), Err(ConfigError::Validation(_))));
            assert_same(&mut slot, &bytes)?;
        }
        let mut payload = good.get(HEADER_BYTES..).checked()?.to_vec();
        *payload.last_mut().checked()? = 255;
        let malformed = envelope(&payload)?;
        check_eq!(decode(&malformed), Err(ConfigError::Payload));
        assert_same(&mut slot, &malformed)?;
        Ok(())
    }
}
