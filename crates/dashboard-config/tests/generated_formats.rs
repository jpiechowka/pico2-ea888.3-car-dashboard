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
//! Deterministic mutation corpus for format/boot equivalence; seeds are retained in failure diagnostics.
#[path = "../../../test-support/generated.rs"]
/// Shared panic-time corpus identity reporting; does not alter generated cases.
pub mod generated;
#[cfg(test)]
pub mod support;
#[cfg(test)]
mod tests {
    //! Exercise complete admission and rejection paths without publishing partial state.
    use dashboard_config::*;

    use super::generated;
    use super::support::{Checked as _, check, check_eq};

    /// Fixed nonzero xorshift seed for reproducible generated regressions.
    const SEED: u32 = 0x17EA_5005;
    /// Advance deterministic xorshift `state` and return the next u32; zero would remain zero.
    ///
    /// The fixed seed selects mutations for both publication paths in
    /// [`seeded_resealed_eav_mutations_agree_with_boot_publication`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-config/tests/generated_formats.rs).
    fn next(state: &mut u32) -> u32 {
        *state ^= *state << 13_i32;
        *state ^= *state >> 17_i32;
        *state ^= *state << 5_i32;
        *state
    }
    /// Return 512 cases by default or an environment override clamped to 16 through 8192; malformed overrides fail the
    /// test.
    ///
    /// The case budget bounds each resealed payload sweep in
    /// [`seeded_resealed_eav_mutations_agree_with_boot_publication`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-config/tests/generated_formats.rs).
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn budget() -> Result<usize, String> {
        use std::env::var;
        var("DASHBOARD_FORMAT_CASES").map_or(Ok(512), |setting| {
            setting.parse::<usize>().checked().map(|limit| limit.clamp(16, 8192))
        })
    }
    /// Refresh CRC in complete current envelope `bytes` without validating the payload.
    ///
    /// A mutated payload with a repaired checksum reaches both decoders in
    /// [`seeded_resealed_eav_mutations_agree_with_boot_publication`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-config/tests/generated_formats.rs).
    ///
    /// # Errors
    /// Returns a setup error for an incomplete header.
    fn seal(bytes: &mut [u8]) -> Result<(), String> {
        let mut checked = bytes.get(..8).checked()?.to_vec();
        checked.extend_from_slice(bytes.get(12..).checked()?);
        bytes
            .get_mut(8..12)
            .checked()?
            .copy_from_slice(&crc32(&checked).to_le_bytes());
        Ok(())
    }

    // A lost canonicality/semantic guard must not let the owned host parser and
    // firmware's in-place publication disagree, including after a prior success.
    #[test]
    /// Seeded resealed payload mutations give identical owned/in-place outcomes after a prior successful load.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn seeded_resealed_eav_mutations_agree_with_boot_publication() -> Result<(), String> {
        let mut rng = SEED;
        let mut slot = ConfigSlot::new();
        let defaults = validate(default_config()).checked()?;
        let mut buffer = [0; MAX_FILE_BYTES];
        let mut custom = default_config();
        custom.views.first_mut().checked()?.name = "Previous".try_into().checked()?;
        custom.reduced_motion = true;
        let previous = validate(custom).checked()?;
        let original = encode(&previous, &mut buffer).checked()?.to_vec();
        let mut accepted = 0_i32;
        let mut rejected = 0_i32;
        for case in 0..budget()? {
            let _case = generated::Case::new("format", u64::from(SEED), case);
            let mut exercise = || -> Result<(), String> {
                let mut input = original.clone();
                if case & 7 != 0 {
                    let at = usize::try_from(next(&mut rng))
                        .checked()?
                        .checked_rem(input.len().checked_sub(12).checked()?)
                        .checked()?
                        .checked_add(12)
                        .checked()?;
                    *input.get_mut(at).checked()? ^= 1 << (next(&mut rng) & 7);
                    seal(&mut input)?;
                }
                check_eq!(slot.load_at_boot(&original).fault, None, "control load case={case}");
                let owned = decode(&input);
                let published = slot.load_at_boot(&input);
                match owned {
                    Ok(valid) => {
                        accepted += 1_i32;
                        check_eq!(published.fault, None, "seed={SEED:x} case={case}");
                        check_eq!(published.config, valid, "seed={SEED:x} case={case}");
                        check_eq!(encode(&valid, &mut buffer).checked()?, input);
                        check_eq!(validate(valid.config().clone()), Ok(valid));
                    }
                    Err(error) => {
                        rejected += 1_i32;
                        check_eq!(published.fault, Some(error), "seed={SEED:x} case={case}");
                        check_eq!(published.config, defaults, "partial publication case={case}");
                    }
                }
                Ok(())
            };
            let result = exercise();
            result.map_err(|error| format!("generated case: format seed={SEED:#x} index={case}: {error}"))?;
        }
        check!(accepted > 0_i32 && rejected > 0_i32);
        Ok(())
    }

    #[test]
    /// Seeded EASP mutations agree with an independent byte-level admission predicate and canonical re-encoding.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn seeded_profile_bytes_match_independent_wire_predicate() -> Result<(), String> {
        use dashboard_config::startup::StartupProfile;
        let mut rng = SEED;
        for case in 0..budget()? {
            let _case = generated::Case::new("format", u64::from(SEED), case);
            let mut exercise = || -> Result<(), String> {
                let mut bytes = *b"EASP\x02\x00\x01\x03\x58\x02\xc4\x09\x00\x00\x00\x00";
                let at = usize::try_from(next(&mut rng))
                    .checked()?
                    .checked_rem(bytes.len())
                    .checked()?;
                *bytes.get_mut(at).checked()? = next(&mut rng).to_le_bytes()[0];
                let allowed = &bytes[..4] == b"EASP"
                    && matches!(bytes[4], 1 | 2)
                    && bytes[5] <= if bytes[4] == 1 { 5 } else { 10 }
                    && bytes[6] <= 2
                    && bytes[7] <= 7
                    && u16::from_le_bytes([bytes[8], bytes[9]]) <= 2000
                    && u16::from_le_bytes([bytes[10], bytes[11]]) <= 10000
                    && bytes[12] <= if bytes[4] == 1 { 0 } else { 4 }
                    && bytes[13] <= if bytes[4] == 1 { 0 } else { 4 }
                    && bytes[14..] == [0, 0];
                let decoded = StartupProfile::decode(&bytes);
                check_eq!(decoded.is_some(), allowed, "seed={SEED:x} case={case}");
                if let Some(profile) = decoded {
                    check!(profile.valid());
                    check_eq!(StartupProfile::decode(&profile.encode().checked()?), Some(profile));
                }
                Ok(())
            };
            let result = exercise();
            result.map_err(|error| format!("generated case: format seed={SEED:#x} index={case}: {error}"))?;
        }
        Ok(())
    }

    #[cfg(feature = "json")]
    #[test]
    /// Historical JSON and seeded current candidates converge to the same current in-place boot publication.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn seeded_json_and_frozen_migrations_converge_to_current_slot() -> Result<(), String> {
        let mut rng = SEED;
        let mut slot = ConfigSlot::new();
        let mut buffer = [0; MAX_FILE_BYTES];
        for fixture in [
            include_bytes!("fixtures/v1-default.json").as_slice(),
            include_bytes!("fixtures/v2-default.json"),
            include_bytes!("fixtures/v3-default.json"),
            include_bytes!("fixtures/v4-default.json"),
            include_bytes!("fixtures/v5-default.json"),
            include_bytes!("fixtures/v6-default.json"),
            include_bytes!("fixtures/v6-mixed.json"),
        ] {
            let migrated = from_json_bytes(fixture).checked()?;
            let canonical = encode(&migrated, &mut buffer).checked()?;
            check_eq!(slot.load_at_boot(canonical).config, migrated);
        }
        for case in 0..budget()? {
            let _case = generated::Case::new("format", u64::from(SEED), case);
            let mut exercise = || -> Result<(), String> {
                let mut config = default_config();
                config.widgets.clear();
                config.orientation = *Orientation::ALL
                    .get(usize::from(next(&mut rng).to_le_bytes()[0] & 3))
                    .checked()?;
                config.reduced_motion = next(&mut rng) & 1 != 0;
                config.history_seconds = [10_u16
                    .checked_add(u16::try_from(next(&mut rng).checked_rem(891).checked()?).checked()?)
                    .checked()?; 8];
                config.controls.hold_ms = 500_u16
                    .checked_add(u16::try_from(next(&mut rng).checked_rem(1001).checked()?).checked()?)
                    .checked()?;
                let valid = validate(config).checked()?;
                let json = to_json(&valid).checked()?;
                check_eq!(from_json_bytes(json.as_bytes()).checked()?, valid);
                let canonical = encode(&valid, &mut buffer).checked()?.to_vec();
                check_eq!(slot.load_at_boot(&canonical).config, valid);
                let mut mutated = json.into_bytes();
                let at = usize::try_from(next(&mut rng))
                    .checked()?
                    .checked_rem(mutated.len())
                    .checked()?;
                *mutated.get_mut(at).checked()? ^= 1 << (next(&mut rng) & 7);
                if let Ok(parsed) = from_json_bytes(&mutated) {
                    let reencoded = encode(&parsed, &mut buffer).checked()?;
                    check_eq!(slot.load_at_boot(reencoded).config, parsed, "seed={SEED:x} case={case}");
                    check_eq!(
                        from_json_bytes(to_json(&parsed).checked()?.as_bytes()).checked()?,
                        parsed
                    );
                }
                Ok(())
            };
            let result = exercise();
            result.map_err(|error| format!("generated case: format seed={SEED:#x} index={case}: {error}"))?;
        }
        Ok(())
    }

    #[test]
    /// NaN, infinities, extremes, subnormal and negative-zero fuel ratios reject even with a repaired checksum.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn float_bit_boundaries_cannot_escape_resealed_validation() -> Result<(), String> {
        let mut storage = [0; MAX_FILE_BYTES];
        for bits in [
            0x7FC0_0000,
            0x7F80_0000,
            0xFF80_0000,
            0x7F7F_FFFF,
            0xFF7F_FFFF,
            0x0000_0001,
            0x8000_0000,
        ] {
            let value = f32::from_bits(bits);
            let mut config = default_config();
            config.fuel = Fuel::Stoichiometric { ratio: value };
            check!(validate(config.clone()).is_err(), "bits={bits:x}");
            let payload = postcard::to_slice(&config, &mut storage).checked()?;
            let mut bytes = b"EAV1".to_vec();
            bytes.extend_from_slice(&VERSION.to_le_bytes());
            bytes.extend_from_slice(&u16::try_from(payload.len()).checked()?.to_le_bytes());
            bytes.extend_from_slice(&[0; 4]);
            bytes.extend_from_slice(payload);
            seal(&mut bytes)?;
            check!(matches!(decode(&bytes), Err(ConfigError::Validation(_))));
            let mut slot = ConfigSlot::new();
            check_eq!(slot.load_at_boot(&bytes).config.config(), &default_config());
        }
        Ok(())
    }
}
