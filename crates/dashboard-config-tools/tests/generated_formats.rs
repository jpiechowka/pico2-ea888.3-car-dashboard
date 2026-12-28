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
//! Seeded project mutation and maximum-capacity codec regressions; no hardware or source-image decoding.
#[cfg(test)]
#[path = "../../../test-support/generated.rs"]
pub mod generated;
#[cfg(test)]
#[path = "../../dashboard-config/tests/support/mod.rs"]
pub mod support;
#[cfg(test)]
mod tests {
    //! Exercise every seeded mutation with caller diagnostics.
    use std::env;

    use dashboard_config::startup::StartupProfile;
    use dashboard_config::{default_config, validate};
    use dashboard_config_tools::project::{ExportMode, MAX_REDUCED_BYTES, Project, digest};

    use super::generated;
    use super::support::{Checked as _, check, check_eq};

    #[test]
    /// Mutate headers and resealed nested inputs; accepted values must be canonical and every prefix must fail.
    ///
    /// `DASHBOARD_FORMAT_CASES` defaults to 512 and clamps to 1..=8192; a nonnumeric value fails the test.
    ///
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn seeded_project_descriptor_and_nested_profile_mutations() -> Result<(), String> {
        /// Fixed xorshift seed recorded in failure diagnostics for exact replay.
        const SEED: u32 = 0x17EA_7002;
        let mut rng = SEED;
        let count = env::var("DASHBOARD_FORMAT_CASES")
            .map_or(Ok(512), |value| value.parse::<usize>().checked())?
            .clamp(1, 8192);
        let original = Project::new(&validate(default_config()).checked()?, StartupProfile::DEFAULT, None)
            .checked()?
            .encode(ExportMode::Complete)
            .checked()?;
        let legacy = include_bytes!("fixtures/v1-landscape.eavp");
        let migrated = Project::decode(legacy)
            .checked()?
            .encode(ExportMode::Complete)
            .checked()?;
        check_eq!(
            Project::decode(&migrated)
                .checked()?
                .encode(ExportMode::Complete)
                .checked()?,
            migrated
        );
        let mut rejected = 0_usize;
        for case in 0..count {
            let _case = generated::Case::new("format", u64::from(SEED), case);
            rng ^= rng << 13_u32;
            rng ^= rng >> 17_u32;
            rng ^= rng << 5_u32;
            let mut exercise = || -> Result<(), String> {
                let mut bytes = original.clone();
                let at = usize::try_from(rng).checked()?.checked_rem(bytes.len()).checked()?;
                *bytes.get_mut(at).checked()? ^= 1_u8 << (rng & 7);
                // Every third input repairs outer integrity, reaching nested admission.
                if case.is_multiple_of(3) {
                    let checksum = dashboard_config::crc32(bytes.get(..28).checked()?);
                    bytes
                        .get_mut(28..32)
                        .checked()?
                        .copy_from_slice(&checksum.to_le_bytes());
                    for (offset, length, crc, hash) in
                        [(36..40, 40..44, 44..48, 48..80), (84..88, 88..92, 92..96, 96..128)]
                    {
                        let start = usize::try_from(u32::from_le_bytes(
                            original.get(offset).checked()?.try_into().checked()?,
                        ))
                        .checked()?;
                        let len = usize::try_from(u32::from_le_bytes(
                            original.get(length).checked()?.try_into().checked()?,
                        ))
                        .checked()?;
                        let part = bytes.get(start..start.checked_add(len).checked()?).checked()?;
                        let section_crc = dashboard_config::crc32(part);
                        let fingerprint = digest(part);
                        bytes
                            .get_mut(crc)
                            .checked()?
                            .copy_from_slice(&section_crc.to_le_bytes());
                        bytes.get_mut(hash).checked()?.copy_from_slice(&fingerprint);
                    }
                }
                match Project::decode(&bytes) {
                    Ok(project) => {
                        check_eq!(
                            project.encode(ExportMode::Complete).checked()?,
                            bytes,
                            "seed={SEED:x} case={case}"
                        );
                        check!(project.profile().valid());
                        let dashboard = dashboard_config::decode(project.dashboard_bytes()).checked()?;
                        let revalidated = validate(dashboard.config().clone()).checked()?;
                        check_eq!(
                            revalidated.config(),
                            dashboard.config(),
                            "revalidation changed a decoded configuration for seed={SEED:x} case={case}"
                        );
                    }
                    Err(_) => rejected = rejected.checked_add(1).checked()?,
                }
                Ok(())
            };
            exercise().map_err(|error| format!("generated case: format seed={SEED:#x} index={case}: {error}"))?;
        }
        check!(rejected > count.checked_div(2).checked()?);
        // Contiguous section rules must reject every truncated prefix even when
        // the prefix still contains a complete dashboard section.
        for len in 0..original.len() {
            check!(Project::decode(original.get(..len).checked()?).is_err(), "prefix={len}");
        }
        Ok(())
    }

    #[test]
    /// All mountings admit eight views/64 widgets within the reduced limit and round-trip byte-for-byte.
    ///
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn full_capacity_projects_roundtrip_in_every_orientation() -> Result<(), String> {
        use dashboard_config::*;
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
                        name: "Capacity".try_into().checked()?,
                        orientation: None,
                    })
                    .checked()?;
                for cell in 0_u8..8 {
                    let columns = orientation.geometry().columns();
                    config
                        .widgets
                        .push(default_widget(
                            *Channel::ALL.get(usize::from(cell)).checked()?,
                            u16::from(view)
                                .checked_mul(8)
                                .checked()?
                                .checked_add(u16::from(cell))
                                .checked()?,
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
            check_eq!((config.views.len(), config.widgets.len()), (8, 64));
            let valid = validate(config).checked()?;
            let project = Project::new(&valid, StartupProfile::DEFAULT, None).checked()?;
            let bytes = project.encode(ExportMode::Complete).checked()?;
            check!(bytes.len() <= MAX_REDUCED_BYTES);
            let restored = Project::decode(&bytes).checked()?;
            check_eq!(decode(restored.dashboard_bytes()).checked()?, valid);
            check_eq!(restored.encode(ExportMode::Complete).checked()?, bytes);
        }
        Ok(())
    }
}
