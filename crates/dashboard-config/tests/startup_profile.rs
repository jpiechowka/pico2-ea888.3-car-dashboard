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
//! Independent EASP bytes, stable theme tags and exhaustive mounting/flag admission.
#[cfg(test)]
pub mod support;

#[cfg(test)]
mod tests {
    //! Independent EASP bytes, stable theme tags and exhaustive mounting/flag admission.
    use dashboard_config::startup::{StartupProfile, StartupStatus, StartupTheme};

    use super::support::{Checked as _, check, check_eq};

    #[test]
    /// An independent v2 byte sequence admits portrait status and inverted-portrait splash overrides.
    ///
    /// # Errors
    ///
    /// Returns an error for rejection of the independent version-two profile.
    fn version_two_profile_with_portrait_overrides_is_accepted() -> Result<(), String> {
        check!(StartupProfile::decode(b"EASP\x02\x00\x01\x03\x58\x02\xc4\x09\x02\x04\x00\x00").is_some());
        Ok(())
    }

    #[test]
    /// All 25 override pairs roundtrip and inherit independently; every reserved/orientation byte is checked.
    ///
    /// # Errors
    ///
    /// Returns an error for incorrect override codes, inheritance or reserved-byte admission.
    fn every_override_pair_roundtrips_and_inheritance_resolves_independently() -> Result<(), String> {
        use dashboard_config::Orientation;
        let modes = [
            None,
            Some(Orientation::Landscape),
            Some(Orientation::Portrait),
            Some(Orientation::LandscapeInverted),
            Some(Orientation::PortraitInverted),
        ];
        for (status_code, status_orientation) in (0_u8..).zip(modes) {
            for (splash_code, splash_orientation) in (0_u8..).zip(modes) {
                let profile = StartupProfile {
                    status_orientation,
                    splash_orientation,
                    ..StartupProfile::DEFAULT
                };
                let bytes = profile.encode().checked()?;
                check_eq!(bytes[12], status_code);
                check_eq!(bytes[13], splash_code);
                check_eq!(StartupProfile::decode(&bytes), Some(profile));
                for default in Orientation::ALL {
                    check_eq!(
                        profile.effective_status_orientation(default),
                        status_orientation.unwrap_or(default)
                    );
                    check_eq!(
                        profile.effective_splash_orientation(default),
                        splash_orientation.unwrap_or(default)
                    );
                }
                let mut legacy = bytes;
                legacy[4] = 1;
                check_eq!(
                    StartupProfile::decode(&legacy).is_some(),
                    status_code == 0 && splash_code == 0
                );
            }
        }
        for at in 12..16 {
            for value in 0..=255 {
                let mut bytes = StartupProfile::DEFAULT.encode().checked()?;
                *bytes.get_mut(at).checked()? = value;
                check_eq!(
                    StartupProfile::decode(&bytes).is_some(),
                    value <= if at < 14 { 4 } else { 0 }
                );
            }
        }
        Ok(())
    }

    #[test]
    /// All theme/status/flag combinations match independent bytes and nominal duration arithmetic.
    ///
    /// # Errors
    ///
    /// Returns an error for mismatched bytes, decoding or duration for any theme, status or flag combination.
    fn profile_wire_values_and_flags_match_independent_bytes() -> Result<(), String> {
        check_eq!(
            StartupProfile::decode(b"EASP\x01\x00\x01\x03\x58\x02\xc4\x09\x00\x00\x00\x00"),
            Some(StartupProfile::DEFAULT)
        );
        check_eq!(
            StartupProfile::DEFAULT.encode().checked()?,
            *b"EASP\x02\x00\x01\x03\x58\x02\xc4\x09\x00\x00\x00\x00"
        );
        for (theme_byte, theme) in (0_u8..).zip([
            StartupTheme::Aezakmi,
            StartupTheme::Turbo,
            StartupTheme::Sanic,
            StartupTheme::BoostBro,
            StartupTheme::Retired4,
            StartupTheme::Custom,
            StartupTheme::Retired6,
            StartupTheme::Retired7,
            StartupTheme::Retired8,
            StartupTheme::Retired9,
            StartupTheme::TurboBrainlet,
        ]) {
            for (status_byte, status) in
                (0_u8..).zip([StartupStatus::Off, StartupStatus::Brief, StartupStatus::Detailed])
            {
                for flags in 0..8_u8 {
                    let profile = StartupProfile {
                        theme,
                        status,
                        status_ms: 2000,
                        duration_ms: 10000,
                        loop_animation: flags & 1 != 0,
                        warning_led: flags & 2 != 0,
                        interrupt_on_attention: flags & 4 != 0,
                        status_orientation: None,
                        splash_orientation: None,
                    };
                    let bytes = [
                        b'E',
                        b'A',
                        b'S',
                        b'P',
                        2,
                        theme_byte,
                        status_byte,
                        flags,
                        0xD0,
                        0x07,
                        0x10,
                        0x27,
                        0,
                        0,
                        0,
                        0,
                    ];
                    check_eq!(profile.encode(), Some(bytes));
                    check_eq!(StartupProfile::decode(&bytes), Some(profile));
                    check_eq!(
                        profile.total_duration(),
                        if status == StartupStatus::Off { 10000 } else { 12000 }
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    /// Unknown tags/flags/reservations, wrong lengths and timing values beyond inclusive endpoints reject.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid field or length accepted by the decoder or a wrong timing boundary.
    fn profile_rejects_unknown_fields_lengths_and_out_of_range_durations() -> Result<(), String> {
        let valid = StartupProfile::DEFAULT.encode().checked()?;
        for length in 0..16 {
            check_eq!(StartupProfile::decode(valid.get(..length).checked()?), None);
        }
        let mut trailing = valid.to_vec();
        trailing.push(0);
        check_eq!(StartupProfile::decode(&trailing), None);
        for (index, value) in [
            (0, b'X'),
            (4, 0),
            (4, 3),
            (5, 11),
            (5, 255),
            (6, 3),
            (6, 255),
            (7, 8),
            (7, 128),
            (12, 5),
            (13, 5),
            (14, 1),
            (15, 1),
        ] {
            let mut bytes = valid;
            *bytes.get_mut(index).checked()? = value;
            check_eq!(StartupProfile::decode(&bytes), None, "byte {index} value {value}");
        }
        for (status_ms, duration_ms, accepted) in [
            (0, 0, true),
            (2000, 10000, true),
            (2001, 10000, false),
            (2000, 10001, false),
            (u16::MAX, 0, false),
            (0, u16::MAX, false),
        ] {
            let profile = StartupProfile {
                status_ms,
                duration_ms,
                ..StartupProfile::DEFAULT
            };
            let mut bytes = valid;
            bytes[8..10].copy_from_slice(&status_ms.to_le_bytes());
            bytes[10..12].copy_from_slice(&duration_ms.to_le_bytes());
            check_eq!(profile.encode().is_some(), accepted);
            check_eq!(StartupProfile::decode(&bytes), accepted.then_some(profile));
        }
        Ok(())
    }

    #[test]
    /// Custom retains tag five; added tags six through ten are accepted only in v2.
    ///
    /// # Errors
    ///
    /// Returns an error for a changed custom tag or a tag admitted by the wrong profile version.
    fn additive_themes_preserve_custom_and_reject_new_tags_in_legacy_v1() -> Result<(), String> {
        let custom_v1 = *b"EASP\x01\x05\x01\x03\x58\x02\xc4\x09\x00\x00\x00\x00";
        let custom = StartupProfile::decode(&custom_v1).checked()?;
        check_eq!(custom.theme, StartupTheme::Custom);
        check_eq!(custom.encode().checked()?[5], 5);
        for tag in 6..=10 {
            let mut bytes = custom_v1;
            bytes[4] = 2;
            bytes[5] = tag;
            let profile = StartupProfile::decode(&bytes).ok_or("new v2 theme")?;
            check!(
                profile.theme != StartupTheme::Custom,
                "new v2 theme tag {tag} aliases Custom"
            );
            check_eq!(profile.encode(), Some(bytes));
            bytes[4] = 1;
            check_eq!(StartupProfile::decode(&bytes), None, "v1 vocabulary is frozen");
        }
        Ok(())
    }

    #[test]
    /// All 256 tag bytes match the frozen version vocabularies; picker order excludes Custom without renumbering.
    ///
    /// # Errors
    ///
    /// Returns an error for any tag collision, picker-order change or incorrect version vocabulary.
    fn every_wire_tag_is_explicit_and_picker_order_never_aliases_custom() -> Result<(), String> {
        let expected = [
            StartupTheme::Aezakmi,
            StartupTheme::Turbo,
            StartupTheme::Sanic,
            StartupTheme::BoostBro,
            StartupTheme::Retired4,
            StartupTheme::Custom,
            StartupTheme::Retired6,
            StartupTheme::Retired7,
            StartupTheme::Retired8,
            StartupTheme::Retired9,
            StartupTheme::TurboBrainlet,
        ];
        for tag in 0..=u8::MAX {
            check_eq!(
                StartupTheme::from_wire_tag(tag),
                expected.get(usize::from(tag)).copied()
            );
            for version in [1, 2] {
                let mut bytes = *b"EASP\x02\x00\x01\x03\x58\x02\xc4\x09\x00\x00\x00\x00";
                bytes[4] = version;
                bytes[5] = tag;
                check_eq!(
                    StartupProfile::decode(&bytes).is_some(),
                    tag <= if version == 1 { 5 } else { 10 }
                );
            }
        }
        let tags: Vec<_> = StartupTheme::ALL.into_iter().map(StartupTheme::wire_tag).collect();
        check_eq!(tags, [0, 1, 2, 3, 10]);
        for theme in expected {
            let retired = matches!(theme.wire_tag(), 4 | 6..=9);
            check_eq!(theme.is_retired(), retired);
            check_eq!(theme.gallery_name().is_some(), StartupTheme::ALL.contains(&theme));
            check_eq!(
                StartupTheme::ALL.contains(&theme),
                !retired && theme != StartupTheme::Custom
            );
        }
        Ok(())
    }

    #[test]
    /// Preserve original Serde ordinals and legacy names even when the artwork has been removed.
    ///
    /// # Errors
    /// Return the first tag, Postcard or optional JSON mismatch.
    fn archived_theme_identities_stay_serializable() -> Result<(), String> {
        for tag in 0_u8..=10 {
            let theme = StartupTheme::from_wire_tag(tag).checked()?;
            check_eq!(postcard::from_bytes::<StartupTheme>(&[tag]).checked()?, theme);
            check_eq!(postcard::to_slice(&theme, &mut [0_u8; 1]).checked()?, &[tag]);
        }
        #[cfg(feature = "json")]
        for (tag, name) in [
            (4_u8, "WhereLambo"),
            (6, "MachineSpirit"),
            (7, "RitualDiagnostics"),
            (8, "RedGoesFasta"),
            (9, "BoostPadawan"),
        ] {
            let string = serde_json::to_string(name).checked()?;
            let theme = serde_json::from_str::<StartupTheme>(&string).checked()?;
            check_eq!(theme.wire_tag(), tag);
            check_eq!(serde_json::to_string(&theme).checked()?, string);
        }
        Ok(())
    }

    #[test]
    /// Tag nine roundtrips in v2 and cannot extend the frozen v1 vocabulary.
    ///
    /// # Errors
    ///
    /// Returns an error for a failed round trip for tag nine or unexpected version-one admission.
    fn retired_tag_nine_is_additive_and_legacy_rejects_it() -> Result<(), String> {
        let mut bytes = *b"EASP\x02\x09\x01\x03\x58\x02\xc4\x09\x00\x00\x00\x00";
        let profile = StartupProfile::decode(&bytes).ok_or("v2 tag9")?;
        check_eq!(profile.encode(), Some(bytes));
        bytes[4] = 1;
        check_eq!(StartupProfile::decode(&bytes), None);
        Ok(())
    }

    #[test]
    /// Tag ten roundtrips in v2 and cannot extend the frozen v1 vocabulary.
    ///
    /// # Errors
    ///
    /// Returns an error for a failed round trip for tag ten or unexpected version-one admission.
    fn brainlet_tag_ten_is_additive_and_legacy_rejects_it() -> Result<(), String> {
        let mut bytes = *b"EASP\x02\x0a\x01\x03\x58\x02\xc4\x09\x00\x00\x00\x00";
        let profile = StartupProfile::decode(&bytes).ok_or("v2 tag10")?;
        check_eq!(profile.encode(), Some(bytes));
        bytes[4] = 1;
        check_eq!(StartupProfile::decode(&bytes), None);
        Ok(())
    }
}
