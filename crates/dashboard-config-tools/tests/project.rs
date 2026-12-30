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
//! Project container admission, legacy migration, artwork identity and build-script regressions.
#[cfg(test)]
#[path = "../../dashboard-config/tests/support/rejected.rs"]
pub mod rejected;
#[cfg(test)]
#[path = "../../dashboard-config/tests/support/mod.rs"]
pub mod support;
extern crate alloc;
#[cfg(test)]
pub mod projects {
    //! Compare frozen releases and independently resealed projects.
    use core::{array, iter};

    use dashboard_config::startup::{StartupProfile, StartupTheme};
    use dashboard_config::{default_config, validate};
    use dashboard_config_tools::project::*;

    use super::rejected::Rejected as _;
    use super::support::{Checked as _, check, check_eq};
    #[test]
    /// Frozen EAVP1 input migrates once; subsequent current-format encode/decode is byte-stable.
    ///
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn frozen_legacy_project_migrates_to_current_dashboard_and_profile() -> Result<(), String> {
        let project = Project::decode(include_bytes!("fixtures/v1-landscape.eavp")).checked()?;
        let dashboard = dashboard_config::decode(project.dashboard_bytes()).checked()?;
        check_eq!(dashboard.config().orientation, dashboard_config::Orientation::Landscape);
        check!(dashboard.config().views.iter().all(|view| view.orientation.is_none()));
        check!(project.profile().status_orientation.is_none());
        check!(project.profile().splash_orientation.is_none());
        let bytes = project.encode(ExportMode::Complete).checked()?;
        check_eq!(u16::from_le_bytes(bytes.get(8..10).checked()?.try_into().checked()?), 2);
        check_eq!(
            Project::decode(&bytes)
                .checked()?
                .encode(ExportMode::Complete)
                .checked()?,
            bytes
        );
        Ok(())
    }
    #[test]
    /// Retired splash IDs survive complete project import and export without replacing other settings.
    ///
    /// # Errors
    /// Return the first profile admission, changed ID or changed project byte failure.
    fn retired_profiles_remain_byte_stable_in_projects() -> Result<(), String> {
        let config = validate(default_config()).checked()?;
        for tag in [4_u8, 6, 7, 8, 9] {
            let mut profile = *b"EASP\x02\x00\x01\x03\x58\x02\xc4\x09\x02\x04\x00\x00";
            *profile.get_mut(5).checked()? = tag;
            let project = Project::new(&config, StartupProfile::decode(&profile).checked()?, None).checked()?;
            let saved = project.encode(ExportMode::Complete).checked()?;
            let imported = Project::decode(&saved).checked()?;
            check!(imported.profile().theme.is_retired());
            check_eq!(imported.profile().encode(), Some(profile));
            check_eq!(imported.encode(ExportMode::Complete).checked()?, saved);
        }
        Ok(())
    }

    #[test]
    /// Round-trip a complete project and reject short headers, trailing data, versions and checksum damage.
    ///
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn complete_project_round_trip_and_header_bounds() -> Result<(), String> {
        let config = validate(default_config()).checked()?;
        let profile = StartupProfile {
            theme: StartupTheme::Turbo,
            duration_ms: 7134,
            ..StartupProfile::default()
        };
        let project = Project::new(&config, profile, None).checked()?;
        let bytes = project.encode(ExportMode::Complete).checked()?;
        check!(bytes.starts_with(b"EAVPROJ\0"));
        let restored = Project::decode(&bytes).checked()?;
        check_eq!(restored.profile(), profile);
        check_eq!(restored.dashboard_bytes(), project.dashboard_bytes());
        check_eq!(restored.encode(ExportMode::Complete).checked()?, bytes);
        for len in 0..272 {
            check!(Project::decode(bytes.get(..len).checked()?).is_err());
        }
        let mut trailing = bytes.clone();
        trailing.push(0);
        check!(Project::decode(&trailing).is_err());
        let mut unknown = bytes.clone();
        *unknown.get_mut(8).checked()? = 3;
        check!(Project::decode(&unknown).is_err());
        let mut corrupt = bytes;
        *corrupt.last_mut().checked()? ^= 1;
        check!(Project::decode(&corrupt).is_err());
        Ok(())
    }

    use alloc::sync::Arc;
    /// Return a landscape fixture with one red RGB565 frame and a hash-bound synthetic PNG header.
    ///
    /// # Errors
    ///
    /// Return fixture encoding or artwork admission failure.
    fn artwork() -> Result<Arc<Artwork>, String> { artwork_in(dashboard_config::Geometry::Landscape) }

    /// Return the nondefault startup profile frozen with the schema-six complete project.
    fn schema_six_profile() -> StartupProfile {
        StartupProfile {
            theme: StartupTheme::Custom,
            duration_ms: 7134,
            status_ms: 913,
            loop_animation: false,
            interrupt_on_attention: true,
            warning_led: false,
            status_orientation: Some(dashboard_config::Orientation::PortraitInverted),
            splash_orientation: Some(dashboard_config::Orientation::Landscape),
            ..StartupProfile::default()
        }
    }

    #[test]
    /// Frozen EAVP2/schema-six imports preserve every dashboard field and exact startup/artwork/original sections.
    ///
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn frozen_schema_six_project_preserves_complete_content() -> Result<(), String> {
        let bytes = include_bytes!("fixtures/v2-schema6-artwork.eavp");
        check_eq!(
            dashboard_config_tools::sha256_hex(bytes),
            "5e79ce126ff0a9cd4b9b1cb00ec6b1056ee3a6feb3034ea7d5468c02c9e1fb2e"
        );
        check_eq!(u16::from_le_bytes(bytes.get(8..10).checked()?.try_into().checked()?), 2);
        let original = sections(bytes)?;
        check_eq!(
            original[0],
            include_bytes!("../../dashboard-config/tests/fixtures/v6-mixed.eav")
        );
        let config =
            dashboard_config::from_json_bytes(include_bytes!("../../dashboard-config/tests/fixtures/v6-mixed.json"))
                .checked()?;
        let restored = Project::decode(bytes).checked()?;
        check_eq!(dashboard_config::decode(restored.dashboard_bytes()).checked()?, config);
        check_eq!(restored.profile(), schema_six_profile());
        let art = artwork()?;
        let retained = restored.artwork().checked()?;
        check_eq!(retained.converted(), art.converted());
        check_eq!(retained.recipe(), art.recipe());
        check_eq!(retained.original(), art.original());
        let canonical = restored.encode(ExportMode::Complete).checked()?;
        check_eq!(sections(&canonical)?.get(1..).checked()?, original.get(1..).checked()?);
        check_eq!(
            canonical,
            Project::new(&config, schema_six_profile(), Some(art))
                .checked()?
                .encode(ExportMode::Complete)
                .checked()?
        );
        check_eq!(
            Project::decode(&canonical)
                .checked()?
                .encode(ExportMode::Complete)
                .checked()?,
            canonical
        );
        if dashboard_config::VERSION == 6 {
            check_eq!(canonical, bytes);
        }
        Ok(())
    }

    /// Return one 100 ms red frame for `geometry`; source bytes test identity, not PNG decoding.
    ///
    /// # Errors
    ///
    /// Return invalid offsets, lengths or rejected synthetic pixels.
    pub(super) fn artwork_in(geometry: dashboard_config::Geometry) -> Result<Arc<Artwork>, String> {
        use dashboard_config::startup_asset::{MAGIC, VERSION, asset_crc32, crc32};
        let mut asset = vec![0; 52];
        asset.get_mut(..8).checked()?.copy_from_slice(MAGIC);
        asset.get_mut(8..10).checked()?.copy_from_slice(&VERSION.to_le_bytes());
        asset.get_mut(10..12).checked()?.copy_from_slice(&32_u16.to_le_bytes());
        asset
            .get_mut(16..18)
            .checked()?
            .copy_from_slice(&geometry.width().to_le_bytes());
        asset
            .get_mut(18..20)
            .checked()?
            .copy_from_slice(&geometry.height().to_le_bytes());
        asset.get_mut(20..22).checked()?.copy_from_slice(&1_u16.to_le_bytes());
        asset.get_mut(24..28).checked()?.copy_from_slice(&100_u32.to_le_bytes());
        asset.get_mut(32..36).checked()?.copy_from_slice(&100_u32.to_le_bytes());
        asset.get_mut(36..40).checked()?.copy_from_slice(&52_u32.to_le_bytes());
        let mut payload = Vec::new();
        for _ in 0..geometry.height() {
            payload.extend_from_slice(&(0x8000 | (geometry.width().checked_sub(1).checked()?)).to_le_bytes());
            payload.extend_from_slice(&[0xF8, 0]);
        }
        asset
            .get_mut(40..44)
            .checked()?
            .copy_from_slice(&(u32::try_from(payload.len()).checked()?).to_le_bytes());
        asset
            .get_mut(44..48)
            .checked()?
            .copy_from_slice(&crc32(&payload).to_le_bytes());
        *asset.get_mut(48).checked()? = 1;
        asset.extend(payload);
        let len = u32::try_from(asset.len()).checked()?;
        asset.get_mut(12..16).checked()?.copy_from_slice(&len.to_le_bytes());
        let crc = asset_crc32(&asset).checked()?;
        asset.get_mut(28..32).checked()?.copy_from_slice(&crc.to_le_bytes());
        let source: Arc<[u8]> = Arc::from(&b"\x89PNG\r\n\x1a\nsynthetic-original"[..]);
        let recipe = Recipe {
            version: RECIPE_VERSION,
            converter: CONVERTER.into(),
            label: "Example".into(),
            source_kind: SourceKind::Png,
            source_sha256: digest(&source),
            source_length: u32::try_from(source.len()).checked()?,
            original_included: true,
            asset_sha256: digest(&asset),
            fit: Fit::Contain,
            matte_rgb: [0; 3],
            sample_fps: 20,
            trim_start_ms: 0,
            trim_end_ms: 100,
            sheet: None,
            gif_background: GifBackground::Logical,
            geometry,
        };
        Ok(Arc::new(Artwork::new(asset.into(), recipe, Some(source)).checked()?))
    }
    #[test]
    /// Converted-only export preserves exact pixels and the resident original; invalid recipes fail admission.
    ///
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn smaller_projection_preserves_exact_pixels_and_does_not_mutate_original() -> Result<(), String> {
        let art = artwork()?;
        let config = validate(default_config()).checked()?;
        let profile = StartupProfile {
            theme: StartupTheme::Custom,
            ..StartupProfile::default()
        };
        let project = Project::new(&config, profile, Some(Arc::clone(&art))).checked()?;
        let full = project.encode(ExportMode::Complete).checked()?;
        let reduced = project.encode(ExportMode::ConvertedOnly).checked()?;
        check!(full.len() > reduced.len());
        check!(art.original().is_some());
        let complete = Project::decode(&full).checked()?;
        check_eq!(complete.artwork().checked()?.original(), art.original());
        let restored = Project::decode(&reduced).checked()?;
        let smaller = restored.artwork().checked()?;
        check!(smaller.original().is_none());
        check!(!smaller.recipe().original_included);
        check_eq!(smaller.converted(), art.converted());
        check_eq!(smaller.recipe().source_sha256, art.recipe().source_sha256);
        check_eq!(restored.encode(ExportMode::Complete).checked()?, reduced);
        check_eq!(project.encode(ExportMode::Complete).checked()?, full);
        check!(Project::new(&config, profile, None).is_err());
        let mut damaged = art.recipe().clone();
        damaged.asset_sha256 = [0; 32];
        check!(Artwork::new(Arc::from(art.converted()), damaged, art.original().cloned()).is_err());
        let mut recipe = art.recipe().clone();
        recipe.sample_fps = 21;
        check!(Artwork::new(Arc::from(art.converted()), recipe, art.original().cloned()).is_err());
        Ok(())
    }

    #[test]
    /// Reject a project whose resolved splash geometry disagrees with the converted asset.
    ///
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn splash_geometry_mismatch_cannot_be_admitted_as_a_project() -> Result<(), String> {
        let config = validate(default_config()).checked()?;
        let profile = StartupProfile {
            theme: StartupTheme::Custom,
            splash_orientation: Some(dashboard_config::Orientation::Portrait),
            ..StartupProfile::default()
        };
        check!(matches!(
            Project::new(&config, profile, Some(artwork()?)),
            Err(ProjectError::Orientation)
        ));
        Ok(())
    }

    #[test]
    /// Every mounting/default/override preserves matching artwork and rejects a geometry-changing replacement.
    ///
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn all_mountings_resolve_inheritance_without_reinterpreting_artwork() -> Result<(), String> {
        use dashboard_config::{Geometry, Orientation};
        for default in Orientation::ALL {
            let mut config = default_config();
            config.orientation = default;
            // Keep the default eight single-cell widgets in the new grid.
            for (index, widget) in config.widgets.iter_mut().enumerate() {
                widget.placement.column = u8::try_from(index)
                    .checked()?
                    .checked_rem(default.geometry().columns())
                    .checked()?;
                widget.placement.row = u8::try_from(index)
                    .checked()?
                    .checked_div(default.geometry().columns())
                    .checked()?;
            }
            let admitted = validate(config).checked()?;
            for override_ in iter::once(None).chain(Orientation::ALL.map(Some)) {
                let geometry = override_.unwrap_or(default).geometry();
                let profile = StartupProfile {
                    theme: StartupTheme::Custom,
                    splash_orientation: override_,
                    status_orientation: Some(Orientation::PortraitInverted),
                    ..StartupProfile::default()
                };
                let art = artwork_in(geometry)?;
                let project = Project::new(&admitted, profile, Some(Arc::clone(&art))).checked()?;
                let bytes = project.encode(ExportMode::Complete).checked()?;
                let restored = Project::decode(&bytes).checked()?;
                check_eq!(restored.profile(), profile);
                check_eq!(restored.artwork().checked()?.converted(), art.converted());
                check_eq!(restored.encode(ExportMode::Complete).checked()?, bytes);
                let other = if geometry == Geometry::Portrait {
                    Geometry::Landscape
                } else {
                    Geometry::Portrait
                };
                check!(matches!(
                    project.with_artwork(artwork_in(other)?),
                    Err(ProjectError::Orientation)
                ));
            }
        }
        Ok(())
    }

    /// Return five independently sliced payloads from fixture `bytes`.
    ///
    /// # Errors
    ///
    /// Reject a truncated descriptor, payload or impossible offset.
    fn sections(bytes: &[u8]) -> Result<[Vec<u8>; 5], String> {
        let mut result = array::from_fn(|_| Vec::new());
        let descriptors = bytes.get(32..272).checked()?.as_chunks::<48>().0;
        for (field, part) in descriptors.iter().zip(result.iter_mut()) {
            let start =
                usize::try_from(u32::from_le_bytes(field.get(4..8).checked()?.try_into().checked()?)).checked()?;
            let length =
                usize::try_from(u32::from_le_bytes(field.get(8..12).checked()?.try_into().checked()?)).checked()?;
            *part = bytes
                .get(start..start.checked_add(length).checked()?)
                .checked()?
                .to_vec();
        }
        Ok(result)
    }

    /// Return a resealed container for `version` and five `parts` without semantic admission.
    ///
    /// # Errors
    ///
    /// Reject offsets or lengths outside the fixture wire widths.
    fn container(
        version: u16,
        parts: &[Vec<u8>; 5],
    ) -> Result<Vec<u8>, String> {
        let mut bytes = vec![0_u8; 272];
        bytes.get_mut(..8).checked()?.copy_from_slice(b"EAVPROJ\0");
        bytes.get_mut(8..10).checked()?.copy_from_slice(&version.to_le_bytes());
        bytes.get_mut(10..12).checked()?.copy_from_slice(&5_u16.to_le_bytes());
        bytes.get_mut(16..20).checked()?.copy_from_slice(&32_u32.to_le_bytes());
        for ((tag, at), part) in (1_u16..=5).zip([32_usize, 80, 128, 176, 224]).zip(parts) {
            let offset = u32::try_from(bytes.len()).checked()?;
            let descriptor = bytes.get_mut(at..).checked()?;
            descriptor.get_mut(..2).checked()?.copy_from_slice(&tag.to_le_bytes());
            if !part.is_empty() {
                descriptor
                    .get_mut(4..8)
                    .checked()?
                    .copy_from_slice(&offset.to_le_bytes());
                descriptor
                    .get_mut(8..12)
                    .checked()?
                    .copy_from_slice(&u32::try_from(part.len()).checked()?.to_le_bytes());
                descriptor
                    .get_mut(12..16)
                    .checked()?
                    .copy_from_slice(&dashboard_config::crc32(part).to_le_bytes());
                descriptor.get_mut(16..48).checked()?.copy_from_slice(&digest(part));
                bytes.extend_from_slice(part);
            }
        }
        let size = u32::try_from(bytes.len()).checked()?;
        bytes.get_mut(12..16).checked()?.copy_from_slice(&size.to_le_bytes());
        let crc = dashboard_config::crc32(bytes.get(..28).checked()?);
        bytes.get_mut(28..32).checked()?.copy_from_slice(&crc.to_le_bytes());
        Ok(bytes)
    }

    #[test]
    /// Legacy artwork migration preserves converted pixels, original bytes and converter provenance.
    ///
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn legacy_artwork_migration_preserves_pixels_original_and_producer() -> Result<(), String> {
        use dashboard_config::startup_asset::asset_crc32;
        let mut parts = sections(include_bytes!("fixtures/v1-landscape.eavp"))?;
        let art = artwork()?;
        let profile = StartupProfile {
            theme: StartupTheme::Custom,
            ..StartupProfile::default()
        };
        parts[1] = profile.encode().checked()?.to_vec();
        *parts[1].get_mut(4).checked()? = 1;
        parts[2] = art.converted().to_vec();
        parts[2].get_mut(8..10).checked()?.copy_from_slice(&1_u16.to_le_bytes());
        let crc = asset_crc32(&parts[2]).checked()?;
        parts[2].get_mut(28..32).checked()?.copy_from_slice(&crc.to_le_bytes());
        // Synthetic historical artwork section: exactly the old field order/shape.
        let mut recipe = art.recipe().clone();
        recipe.version = 1;
        recipe.converter = "dashboard-startup-tools/1".into();
        recipe.asset_sha256 = digest(&parts[2]);
        let json = serde_json::to_string(&recipe).checked()?;
        parts[3] = format!("{}}}", json.strip_suffix(",\"geometry\":\"Landscape\"}").checked()?).into_bytes();
        parts[4] = art.original().checked()?.to_vec();
        let restored = Project::decode(&container(1, &parts)?).checked()?;
        let migrated = restored.artwork().checked()?;
        check_eq!(migrated.recipe().version, RECIPE_VERSION);
        check_eq!(migrated.recipe().converter, "dashboard-startup-tools/1");
        check_eq!(migrated.geometry(), dashboard_config::Geometry::Landscape);
        check_eq!(migrated.converted(), parts[2]);
        check_eq!(migrated.original().checked()?.as_ref(), parts[4]);
        let current = restored.encode(ExportMode::Complete).checked()?;
        check_eq!(
            Project::decode(&current)
                .checked()?
                .encode(ExportMode::Complete)
                .checked()?,
            current
        );
        // A current profile in a resealed old container is not a historical file.
        *parts[1].get_mut(4).checked()? = 2;
        check_eq!(
            Project::decode(&container(1, &parts)?).rejected()?,
            ProjectError::Profile
        );
        Ok(())
    }

    #[test]
    /// Valid outer checksums cannot admit mixed nested versions, mismatched geometry or noncanonical recipes.
    ///
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn resealed_mixed_versions_mismatch_and_noncanonical_recipes_are_rejected() -> Result<(), String> {
        let project = Project::new(
            &validate(default_config()).checked()?,
            StartupProfile {
                theme: StartupTheme::Custom,
                ..StartupProfile::default()
            },
            Some(artwork()?),
        )
        .checked()?;
        let original = sections(&project.encode(ExportMode::Complete).checked()?)?;
        let mut mixed = original.clone();
        mixed[0] = sections(include_bytes!("fixtures/v1-landscape.eavp"))?[0].clone();
        check_eq!(
            Project::decode(&container(PROJECT_VERSION, &mixed)?).rejected()?,
            ProjectError::Dashboard
        );
        check_eq!(
            Project::decode(&container(1, &original)?).rejected()?,
            ProjectError::Dashboard
        );
        let mut old_profile = original.clone();
        *old_profile[1].get_mut(4).checked()? = 1;
        check_eq!(
            Project::decode(&container(PROJECT_VERSION, &old_profile)?).rejected()?,
            ProjectError::Profile
        );
        let mut portrait = original.clone();
        *portrait[1].get_mut(13).checked()? = 2; // Valid Portrait override, wrong for the retained landscape pixels.
        check_eq!(
            Project::decode(&container(PROJECT_VERSION, &portrait)?).rejected()?,
            ProjectError::Orientation
        );
        for changed in [
            String::from_utf8(original[3].clone())
                .checked()?
                .replace("\"geometry\":\"Landscape\"", "\"geometry\":\"Portrait\""),
            String::from_utf8(original[3].clone())
                .checked()?
                .replace(",\"geometry\":\"Landscape\"", ""),
            String::from_utf8(original[3].clone()).checked()?.replace(
                "\"geometry\":\"Landscape\"",
                "\"geometry\":\"Landscape\",\"geometry\":\"Landscape\"",
            ),
            format!(" {}", String::from_utf8(original[3].clone()).checked()?),
        ] {
            let mut altered = original.clone();
            altered[3] = changed.into_bytes();
            check_eq!(
                Project::decode(&container(PROJECT_VERSION, &altered)?).rejected()?,
                ProjectError::Recipe
            );
        }
        Ok(())
    }

    #[test]
    /// Source sheet timing accepts 1 ms independently of converted frames, but rejects zero/60000 ms.
    ///
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn source_sheet_timing_is_distinct_from_converted_frame_minimum() -> Result<(), String> {
        let art = artwork()?;
        let mut recipe = art.recipe().clone();
        recipe.source_kind = SourceKind::SpriteSheet;
        recipe.sheet = Some(Sheet {
            columns: 2,
            rows: 1,
            frame_ms: 1,
        });
        check!(Artwork::new(Arc::from(art.converted()), recipe.clone(), art.original().cloned()).is_ok());
        recipe.sheet.as_mut().checked()?.frame_ms = 0;
        check!(Artwork::new(Arc::from(art.converted()), recipe.clone(), art.original().cloned()).is_err());
        recipe.sheet.as_mut().checked()?.frame_ms = 60000;
        check!(Artwork::new(Arc::from(art.converted()), recipe, art.original().cloned()).is_err());
        Ok(())
    }

    #[test]
    /// A portable recipe accepts a 10 s clip but rejects a clip extending that limit by 1 ms.
    ///
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn portable_recipe_cannot_exceed_converter_clip_duration() -> Result<(), String> {
        let art = artwork()?;
        let mut recipe = art.recipe().clone();
        recipe.trim_start_ms = 20000;
        recipe.trim_end_ms = 30000;
        check!(Artwork::new(Arc::from(art.converted()), recipe.clone(), art.original().cloned()).is_ok());
        recipe.trim_end_ms = 30001;
        check!(matches!(
            Artwork::new(Arc::from(art.converted()), recipe, art.original().cloned()),
            Err(ProjectError::Recipe)
        ));
        Ok(())
    }

    #[test]
    /// External source handles preserve identity, block complete export until materialized and reject wrong bytes.
    ///
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn immutable_original_handles_preserve_identity_without_retaining_source_bytes() -> Result<(), String> {
        let art = artwork()?;
        let source = Arc::clone(art.original().checked()?);
        let reference = Arc::new(OriginalReference::new(digest(&source), source.len()).checked()?);
        let external = Arc::new(art.externalized(Arc::clone(&reference)).checked()?);
        check!(external.original().is_none());
        check!(external.has_original());
        check_eq!(external.identity(), art.identity());
        check!(Arc::ptr_eq(external.original_reference().checked()?, &reference));
        check_eq!(reference.key().len(), 64);
        let config = validate(default_config()).checked()?;
        let profile = StartupProfile {
            theme: StartupTheme::Custom,
            ..StartupProfile::default()
        };
        let project = Project::new(&config, profile, Some(Arc::clone(&external))).checked()?;
        check!(matches!(
            project.encode(ExportMode::Complete),
            Err(ProjectError::SourceUnavailable)
        ));
        let reduced = project.encode(ExportMode::ConvertedOnly).checked()?;
        let restored = Project::decode(&reduced).checked()?;
        let restored_art = restored.artwork().checked()?;
        check!(!restored_art.has_original());
        check!(
            restored_art.identity() != art.identity(),
            "reduced recipe must change the cached digest"
        );
        let reattached = restored_art.externalized(reference).checked()?;
        check_eq!(reattached.identity(), art.identity());
        check!(external.materialized(Arc::from(&b"wrong"[..])).is_err());
        let mut same_length_wrong_source = source.to_vec();
        *same_length_wrong_source.last_mut().checked()? ^= 1;
        check!(matches!(
            external.materialized(same_length_wrong_source.into()),
            Err(ProjectError::Source)
        ));
        check_eq!(
            external.identity(),
            art.identity(),
            "failed materialization cannot mutate backing identity"
        );
        let full = project
            .with_artwork(Arc::new(external.materialized(source).checked()?))
            .checked()?;
        check_eq!(
            Project::decode(&full.encode(ExportMode::Complete).checked()?)
                .checked()?
                .artwork()
                .checked()?
                .identity(),
            art.identity()
        );
        check!(OriginalReference::new([0; 32], 0).is_err());
        check!(OriginalReference::new([0; 32], MAX_ORIGINAL_BYTES + 1).is_err());
        check!(
            art.externalized(Arc::new(OriginalReference::new([0; 32], 1).checked()?))
                .is_err()
        );
        Ok(())
    }

    #[test]
    /// EAVP2 migrates a frozen v5 dashboard with BLE defaults while preserving artwork and rejecting trailing data.
    ///
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn eavp2_v5_dashboard_migrates_while_retaining_artwork() -> Result<(), String> {
        let project = Project::new(
            &validate(default_config()).checked()?,
            StartupProfile {
                theme: StartupTheme::Custom,
                ..StartupProfile::default()
            },
            Some(artwork()?),
        )
        .checked()?;
        let mut parts = sections(&project.encode(ExportMode::Complete).checked()?)?;
        parts[0] = include_bytes!("../../dashboard-config/tests/fixtures/v5-default.eav").to_vec();
        let migrated = Project::decode(&container(2, &parts)?).checked()?;
        check_eq!(
            dashboard_config::decode(migrated.dashboard_bytes())
                .checked()?
                .config()
                .ble,
            dashboard_config::BleSettings::DEFAULT
        );
        check_eq!(migrated.artwork().checked()?.converted(), parts[2]);
        check_eq!(migrated.artwork().checked()?.original().checked()?.as_ref(), parts[4]);
        check_eq!(migrated.profile(), project.profile());
        let current = migrated.encode(ExportMode::Complete).checked()?;
        check_eq!(
            Project::decode(&current)
                .checked()?
                .encode(ExportMode::Complete)
                .checked()?,
            current
        );
        // Canonical historical decoder must still reject trailing bytes, even resealed.
        parts[0].push(0);
        check!(Project::decode(&container(2, &parts)?).is_err());
        Ok(())
    }

    #[test]
    /// Complete group projects retain all modes, startup, converted pixels and originals through current schema seven.
    ///
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn group_modes_roundtrip_without_losing_complete_project_sections() -> Result<(), String> {
        use dashboard_config::{IgnitionWarningPresentation, Readout, default_ignition_widget};
        for mode in [
            Readout::IgnitionNumeric,
            Readout::IgnitionStatus,
            Readout::IgnitionStatusAndNumber,
        ] {
            for presentation in [
                IgnitionWarningPresentation::Global,
                IgnitionWarningPresentation::CylinderLines,
            ] {
                let mut config = default_config();
                config.widgets.truncate(1);
                let widget = config.widgets.first_mut().checked()?;
                let placement = widget.placement;
                *widget = default_ignition_widget(1, 1, placement);
                widget.advanced.readout = mode;
                widget.advanced.ignition_warning = presentation;
                let admitted = validate(config).checked()?;
                let project = Project::new(&admitted, schema_six_profile(), Some(artwork()?)).checked()?;
                let bytes = project.encode(ExportMode::Complete).checked()?;
                let restored = Project::decode(&bytes).checked()?;
                check_eq!(
                    dashboard_config::decode(restored.dashboard_bytes()).checked()?,
                    admitted
                );
                check_eq!(restored.profile(), project.profile());
                check_eq!(
                    restored.artwork().checked()?.identity(),
                    project.artwork().checked()?.identity()
                );
                check_eq!(
                    restored.artwork().checked()?.original(),
                    project.artwork().checked()?.original()
                );
                check_eq!(restored.encode(ExportMode::Complete).checked()?, bytes);
                let mut parts = sections(&bytes)?;
                parts[0].push(0);
                check!(Project::decode(&container(2, &parts)?).is_err());
            }
        }
        Ok(())
    }
}
#[cfg(test)]
#[path = "."]
mod tests {
    //! Host-only direct build admission in a child with isolated environment and files.
    #[path = "../../../firmware/pico2/build_support.rs"]
    mod firmware_build;

    use core::iter::once;
    use std::io::{self, Error};
    use std::path::{Path, PathBuf};
    use std::process::{self, Command, Output};
    use std::{env, fs};

    use dashboard_config::startup::{StartupProfile, StartupTheme};
    use dashboard_config::{ConfigError, Geometry, Orientation, default_config, validate};
    use dashboard_config_tools::{Error as ToolError, compile};

    use super::projects::artwork_in;

    /// Run only the admission child with `inputs` and an existing output directory `dir`.
    ///
    /// # Errors
    ///
    /// Return executable lookup or child launch failures. The caller checks exit status.
    fn invoke(
        dir: &Path,
        inputs: &[(&str, PathBuf)],
    ) -> io::Result<Output> {
        let mut command = Command::new(env::current_exe()?);
        env::vars_os()
            .filter(|pair| {
                pair.0
                    .to_str()
                    .is_some_and(|name| name.starts_with("CARGO_FEATURE_") || name.starts_with("DASHBOARD_"))
            })
            .fold(&mut command, |child, (key, _)| child.env_remove(key))
            .args(["--exact", "tests::firmware_build_child", "--nocapture"])
            .env("EA888_TEST_STARTUP_BUILD", "1")
            .env("CARGO_MANIFEST_DIR", env!("CARGO_MANIFEST_DIR"))
            .env("OUT_DIR", dir)
            .env("OPT_LEVEL", "3")
            .envs(inputs.iter().map(|pair| (pair.0, &pair.1)))
            .output()
    }

    #[test]
    /// Run the worker only in an explicitly selected child.
    ///
    /// # Errors
    ///
    /// Return admission errors as test failures for the parent to inspect.
    ///
    /// # Panics
    ///
    /// Unexpected worker panics propagate to the test harness.
    fn firmware_build_child() -> io::Result<()> {
        if env::var_os("EA888_TEST_STARTUP_BUILD").is_some() {
            firmware_build::admit()?;
        }
        Ok(())
    }

    /// Check the exact failed admission stage in child `output` against `cause`.
    ///
    /// # Panics
    ///
    /// Unexpected success, a different error or a second injected Cargo line fails the test.
    fn check_rejection(
        output: &Output,
        cause: &str,
    ) {
        let diagnostic = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "expected rejection for {cause}");
        assert!(diagnostic.contains(cause), "expected {cause}, received {diagnostic}");
        assert!(
            !String::from_utf8_lossy(&output.stdout).contains("cargo:rerun-if-changed=unexpected"),
            "invalid path escaped into Cargo directives"
        );
    }

    /// Check that `path` names no snapshot after failed admission.
    ///
    /// # Panics
    ///
    /// Any emitted file or failed existence check fails this test.
    fn check_absent(path: &Path) {
        assert!(
            matches!(path.try_exists(), Ok(false)),
            "unexpected output at {}",
            path.display()
        );
    }

    #[test]
    /// Return success after both startup paths reject embedded line breaks before any dependency directive.
    ///
    /// # Errors
    ///
    /// Propagate fixture creation, child launch and cleanup errors.
    ///
    /// # Panics
    ///
    /// Fail if either invalid path reaches Cargo or is rejected for another reason.
    fn startup_path_is_one_cargo_line() -> io::Result<()> {
        let root = env::temp_dir().join(format!("ea888-startup-lines-{}", process::id()));
        fs::DirBuilder::new().create(&root)?;
        for variable in ["DASHBOARD_STARTUP_PROFILE", "DASHBOARD_STARTUP_ASSET"] {
            let output = invoke(&root, &[(variable, "bad\ncargo:rerun-if-changed=unexpected".into())])?;
            check_rejection(&output, "invalid Cargo dependency path");
        }
        fs::remove_dir_all(root)
    }

    /// Return success when directory inputs are rejected before file reads.
    ///
    /// # Errors
    /// Propagate temporary directory, child launch or cleanup errors.
    ///
    /// # Panics
    /// Fail if either startup path bypasses regular-file admission.
    #[test]
    fn startup_rejects_non_files_before_decode() -> io::Result<()> {
        let root = env::temp_dir().join(format!("ea888-startup-directory-{}", process::id()));
        fs::DirBuilder::new().create(&root)?;
        for variable in ["DASHBOARD_STARTUP_PROFILE", "DASHBOARD_STARTUP_ASSET"] {
            let output = invoke(&root, &[(variable, root.clone())])?;
            check_rejection(&output, "must name a regular file");
        }
        fs::remove_dir_all(root)
    }

    #[test]
    /// Return success after checking invalid profile bytes and the one-byte-over read limit.
    ///
    /// # Errors
    ///
    /// Propagate fixture I/O and process launch errors.
    ///
    /// # Panics
    ///
    /// Fail if admission reaches the wrong stage or writes the malformed profile.
    fn startup_profile_limit_precedes_decode() -> io::Result<()> {
        let root = env::temp_dir().join(format!("ea888-startup-length-{}", process::id()));
        fs::DirBuilder::new().create(&root)?;
        for (len, cause) in [
            (16_usize, "invalid .easp startup profile"),
            (17, "exceeds the input limit"),
        ] {
            let path = root.join("profile.easp");
            fs::write(&path, vec![0_u8; len])?;
            let output = invoke(&root, &[("DASHBOARD_STARTUP_PROFILE", path)])?;
            check_rejection(&output, cause);
            check_absent(&root.join("startup_profile.bin"));
        }
        fs::remove_dir_all(root)
    }

    /// Compare child `output` with `expected_success` and its files under `dir`.
    ///
    /// The expected `asset`, `profile` and `dashboard` are the original input bytes.
    ///
    /// # Panics
    ///
    /// Unexpected status, unreadable or unequal snapshots and partial writes fail the test.
    fn check_snapshots(
        dir: &Path,
        output: &Output,
        expected_success: bool,
        asset: &[u8],
        profile: &[u8],
        dashboard: &[u8],
    ) {
        let trace = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.status.success(), expected_success, "{}: {trace}", dir.display());
        if !expected_success {
            assert!(trace.contains("Orientation"), "unexpected failure: {trace}");
        }
        for (file, expected) in [
            ("startup_asset.bin", asset),
            ("startup_profile.bin", profile),
            ("dashboard.eav", dashboard),
        ] {
            let path = dir.join(file);
            if expected_success {
                assert_eq!(
                    fs::read(&path).as_deref().map_err(Error::kind),
                    Ok(expected),
                    "snapshot {}",
                    path.display()
                );
            } else {
                check_absent(&path);
            }
        }
    }

    #[test]
    /// Exercise all default and override pairs and reject mismatched artwork before embedding.
    ///
    /// # Errors
    ///
    /// Return invalid RGB565 fixtures, configuration, subprocess and filesystem failures.
    ///
    /// # Panics
    ///
    /// Fail on an unexpected child status or snapshot mismatch.
    fn direct_cargo_build_uses_prepared_default_and_explicit_splash_override() -> io::Result<()> {
        let root = env::temp_dir().join(format!("ea888-startup-admission-{}", process::id()));
        fs::DirBuilder::new().create(&root)?;
        for default in Orientation::ALL {
            let mut config = default_config();
            config.orientation = default;
            let grid = default.geometry();
            let cells = (0..grid.rows()).flat_map(|row| (0..grid.columns()).map(move |column| (column, row)));
            for (widget, (column, row)) in config.widgets.iter_mut().zip(cells) {
                widget.placement.column = column;
                widget.placement.row = row;
            }
            let validated = validate(config)
                .map_err(ConfigError::Validation)
                .map_err(ToolError::Config)
                .map_err(Error::other)?;
            let binary = compile(&validated).map_err(Error::other)?;
            for selection in once(None).chain(Orientation::ALL.map(Some)) {
                let effective = selection.unwrap_or(default).geometry();
                let profile = StartupProfile {
                    theme: StartupTheme::Custom,
                    splash_orientation: selection,
                    ..StartupProfile::default()
                };
                let bytes = profile
                    .encode()
                    .ok_or_else(|| Error::other("invalid fixture profile"))?;
                for geometry in Geometry::ALL {
                    let dir = root.join(format!("{default:?}-{selection:?}-{geometry:?}"));
                    fs::DirBuilder::new().create(&dir)?;
                    fs::write(dir.join("config.eav"), &binary)?;
                    fs::write(dir.join("profile.easp"), bytes)?;
                    let art = artwork_in(geometry).map_err(Error::other)?;
                    fs::write(dir.join("asset.easa"), art.converted())?;
                    let output = invoke(
                        &dir,
                        &[
                            ("DASHBOARD_CONFIG", dir.join("config.eav")),
                            ("DASHBOARD_STARTUP_PROFILE", dir.join("profile.easp")),
                            ("DASHBOARD_STARTUP_ASSET", dir.join("asset.easa")),
                        ],
                    )?;
                    check_snapshots(&dir, &output, geometry == effective, art.converted(), &bytes, &binary);
                }
            }
        }
        fs::remove_dir_all(root)
    }
}
