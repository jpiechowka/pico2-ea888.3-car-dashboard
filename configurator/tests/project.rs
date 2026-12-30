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
//! Complete project, original backing, orientation repair and validated-asset integration contracts.
#[cfg(test)]
#[path = "support/display_fixture.rs"]
/// Deterministic maximum-size EASA asset fixture shared with identity/performance tests.
pub mod fixture;

/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Complete project, original backing, orientation repair and validated-asset integration contracts.
    extern crate alloc;
    use dashboard_config_tools::project::{Artwork, ExportMode};
    use dashboard_configurator::config::default_config;
    use dashboard_configurator::config::startup::{StartupProfile, StartupTheme};
    use dashboard_configurator::editor::*;
    use dashboard_configurator::workspace::{CommandEffect, WorkspaceState};

    use super::fixture;
    use super::fixture_checks::{Checked as _, check, check_eq};

    #[cfg(test)]
    mod device_panel {
        //! Accepted settings shared by the startup timing card and indicator fieldsets.
        use dashboard_configurator::config::{LedPatternKind, LedSettings};

        use super::{
            Arc,
            Edit,
            Editor,
            EditorError,
            StartupNumber,
            StartupProfile,
            StartupTheme,
            backed_artwork,
            check,
            check_eq,
        };
        use crate::fixture_checks::Checked as _;

        /// Discarding invalid timing and undoing a normal LED edit preserve the same artwork allocation.
        #[test]
        /// # Errors
        /// Returns the first editor operation failure or mismatch with the expected state.
        fn indicator_undo_keeps_custom_startup() -> Result<(), String> {
            let mut editor = Editor::try_default().checked()?;
            check_eq!(
                editor.startup_profile(),
                StartupProfile::DEFAULT,
                "initial timing and theme"
            );
            check_eq!(
                editor.preview().config().led,
                LedSettings::DEFAULT,
                "initial indicator settings"
            );

            let artwork = backed_artwork("retained")?;
            let installation = editor.set_artwork_if_current(editor.stamp(), Arc::clone(&artwork));
            check_eq!(installation, Ok(editor.revision()), "artwork installation");
            let profile = editor.startup_profile();
            check_eq!(profile.theme, StartupTheme::Custom, "the custom theme must be active");
            let timing = editor.set_startup_number(editor.stamp(), StartupNumber::SplashMilliseconds, "10001");
            check_eq!(timing, Ok(editor.revision()), "retain out-of-range timing for repair");
            check_eq!(editor.undo(), Err(EditorError::StartupPending), "draft must block undo");
            let discarded = editor.discard_startup_timing(editor.stamp());
            check_eq!(
                discarded,
                Ok(editor.revision()),
                "discard timing without a history entry"
            );

            let mut indicator = LedSettings::DEFAULT;
            indicator.normal.kind = LedPatternKind::Off;
            let edited = editor.apply(Edit::SetLed(indicator));
            check_eq!(edited, Ok(editor.revision()), "admit the normal pattern independently");
            check_eq!(editor.preview().config().led, indicator, "retain all warning settings");
            let restored = editor.undo();
            check_eq!(restored, Ok(editor.revision()), "undo only the indicator edit");
            check_eq!(
                editor.preview().config().led,
                LedSettings::DEFAULT,
                "restore both patterns"
            );
            check_eq!(editor.startup_profile(), profile, "retain the original custom profile");
            check!(
                editor
                    .startup_artwork()
                    .is_some_and(|current| Arc::ptr_eq(current, &artwork)),
                "history must retain the exact artwork and original reference"
            );
            Ok(())
        }
    }

    #[test]
    /// Startup edits advance project stamp/history while preserving acquisition config identity; pending JSON denies
    /// mutation.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn startup_is_an_accepted_undoable_project_edit_without_restarting_acquisition() -> Result<(), String> {
        let mut editor = Editor::new(default_config()).checked()?;
        let key = editor.accepted_config_key();
        let stamp = editor.stamp();
        let profile = StartupProfile {
            theme: StartupTheme::Turbo,
            duration_ms: 7460,
            ..StartupProfile::default()
        };
        check_eq!(editor.set_startup_profile(profile), Ok(editor.revision()));
        check_eq!(editor.startup_profile(), profile);
        check!(editor.stamp() != stamp);
        check_eq!(editor.accepted_config_key(), key);
        check_eq!(editor.accepted_project().checked()?.profile(), profile);
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.startup_profile(), StartupProfile::default());
        check_eq!(editor.redo(), Ok(editor.revision()));
        check_eq!(editor.startup_profile(), profile);
        check_eq!(editor.accepted_config_key(), key);
        let handle = editor.open_json().checked()?;
        let parse_token = editor.set_json_text(handle, "{".into()).checked()?;
        check!(
            editor
                .json_draft()
                .is_some_and(|current| current.is_current_parse(parse_token))
        );
        check_eq!(
            editor.set_startup_profile(StartupProfile::default()),
            Err(EditorError::JsonPending)
        );
        check!(editor.accepted_project().is_err());

        Ok(())
    }
    #[test]
    /// Complete storage/import preserves startup atomically; dashboard-only import retains startup and failed/stale
    /// imports preserve history.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn project_import_and_storage_roundtrip_are_atomic_and_legacy_import_keeps_startup() -> Result<(), String> {
        use dashboard_config_tools::project::ExportMode;
        let mut source = Editor::try_default().checked()?;
        let profile = StartupProfile {
            theme: StartupTheme::Sanic,
            ..StartupProfile::default()
        };
        check_eq!(source.set_startup_profile(profile), Ok(source.revision()));
        let request = source.begin_save().checked()?;
        let bytes = request.project().encode(ExportMode::Complete).checked()?;
        let restored = Editor::from_project_saved(&bytes, request.json()).checked()?;
        check_eq!(restored.startup_profile(), profile);
        let mut target = Editor::try_default().checked()?;
        let token = target.begin_import().checked()?;
        check_eq!(target.complete_project_import(token, &bytes), Ok(target.revision()));
        check_eq!(target.startup_profile(), profile);
        check_eq!(target.undo(), Ok(target.revision()));
        check_eq!(target.startup_profile(), StartupProfile::default());
        check_eq!(target.redo(), Ok(target.revision()));
        check_eq!(target.startup_profile(), profile);
        let binary = Editor::try_default().checked()?.export_binary().checked()?;
        let prepared_token = target.begin_import().checked()?;
        check_eq!(
            target.complete_import(prepared_token, ImportFormat::Binary, &binary),
            Ok(target.revision())
        );
        check_eq!(target.startup_profile(), profile);
        let before = (target.stamp(), target.history_len());
        let malformed_token = target.begin_import().checked()?;
        check!(target.complete_project_import(malformed_token, b"bad").is_err());
        check_eq!((target.stamp(), target.history_len()), before);
        let stale_token = target.begin_import().checked()?;
        check_eq!(target.apply(Edit::SetReducedMotion(true)), Ok(target.revision()));
        check_eq!(
            target.complete_project_import(stale_token, &bytes),
            Err(EditorError::StaleToken)
        );
        Ok(())
    }

    #[test]
    /// Prepared import requires a live token and blocks snapshots until accepted; saved envelope must match its exact
    /// prepared project.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn prepared_project_import_stays_blocked_until_current_admission_and_restores_envelope() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let mut source = Editor::try_default().checked()?;
        check_eq!(
            source.set_startup_profile(StartupProfile {
                theme: StartupTheme::BoostBro,
                ..StartupProfile::default()
            }),
            Ok(source.revision())
        );
        let prepared = source.accepted_project().checked()?;
        let token = editor.begin_import().checked()?;
        check!(editor.accepted_project().is_err());
        check!(editor.begin_save().is_err());
        editor.cancel_import(token).checked()?;
        check_eq!(
            editor.complete_prepared_project_import(token, prepared.clone()),
            Err(EditorError::StaleToken)
        );
        check_eq!(editor.startup_profile(), StartupProfile::default());
        let prepared_token = editor.begin_import().checked()?;
        check_eq!(
            editor.complete_prepared_project_import(prepared_token, prepared),
            Ok(editor.revision())
        );
        let save = editor.begin_save().checked()?;
        let restored = Editor::from_prepared_project_saved(save.project().clone(), save.json()).checked()?;
        check_eq!(restored.startup_profile(), source.startup_profile());
        check!(
            Editor::from_prepared_project_saved(
                Editor::try_default().checked()?.accepted_project().checked()?,
                save.json()
            )
            .is_err()
        );
        Ok(())
    }
    use alloc::sync::Arc;
    /// Returns landscape artwork with recipe `label` and an external original reference; valid GIF conversion/fixture
    /// failures return errors.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn backed_artwork(label: &str) -> Result<Arc<Artwork>, String> {
        backed_artwork_in(label, dashboard_config::Geometry::Landscape)
    }
    /// Returns valid GIF-derived artwork for `geometry` and `label`, externalized to an
    /// immutable identity pin without browser storage; conversion/recipe failures return errors.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn backed_artwork_in(
        label: &str,
        geometry: dashboard_config::Geometry,
    ) -> Result<Arc<Artwork>, String> {
        use dashboard_config_tools::project;
        let source: Arc<[u8]>=Arc::from(&b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x44\x01\x00\x3b"[..]);
        let converted = dashboard_startup_tools::convert(
            &source,
            &dashboard_startup_tools::Options {
                geometry,
                kind: dashboard_startup_tools::SourceKind::Gif,
                ..Default::default()
            },
        )
        .checked()?;
        let recipe = project::Recipe {
            geometry,
            version: 2,
            converter: project::CONVERTER.into(),
            label: label.into(),
            source_kind: project::SourceKind::Gif,
            source_sha256: project::digest(&source),
            source_length: u32::try_from(source.len()).checked()?,
            original_included: true,
            asset_sha256: project::digest(&converted.asset),
            fit: project::Fit::Contain,
            matte_rgb: [0; 3],
            sample_fps: 20,
            trim_start_ms: 0,
            trim_end_ms: 100,
            sheet: None,
            gif_background: project::GifBackground::Logical,
        };
        let art = Artwork::new(converted.asset.into(), recipe, Some(Arc::clone(&source))).checked()?;
        Ok(Arc::new(
            art.externalized(Arc::new(
                project::OriginalReference::new(project::digest(&source), source.len()).checked()?,
            ))
            .checked()?,
        ))
    }
    #[test]
    /// Captured saves retain original pins beyond 32-entry history eviction; dropping the final owner releases backing
    /// without copying bytes.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn artwork_handles_follow_history_and_captured_save_without_original_arrays() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let first = backed_artwork("first")?;
        let original = Arc::downgrade(first.original_reference().checked()?);
        let token = editor.begin_import().checked()?;
        check!(editor.accepted_project().is_err());
        check_eq!(editor.complete_artwork_import(token, first), Ok(editor.revision()));
        let save = editor.begin_save().checked()?;
        for index in 0_i32..34_i32 {
            let restore_token = editor.begin_import().checked()?;
            check_eq!(
                editor.complete_artwork_import(restore_token, backed_artwork(&format!("replacement {index}"))?),
                Ok(editor.revision())
            );
        }
        check!(editor.startup_artwork().checked()?.original().is_none());
        check!(original.upgrade().is_some(), "captured save pins an evicted source");
        drop(save);
        check!(
            original.upgrade().is_none(),
            "evicted history releases its immutable backing pin"
        );
        check_eq!(editor.undo(), Ok(editor.revision()));
        check!(editor.startup_artwork().checked()?.has_original());
        check!(editor.startup_artwork().checked()?.original().is_none());
        let current_save = editor.begin_save().checked()?;
        let restored =
            Editor::from_prepared_project_saved(current_save.project().clone(), current_save.json()).checked()?;
        check_eq!(
            restored.startup_artwork().checked()?.identity(),
            editor.startup_artwork().checked()?.identity()
        );
        let cancelled_token = editor.begin_import().checked()?;
        editor.cancel_import(cancelled_token).checked()?;
        let before = editor.stamp();
        check_eq!(
            editor.complete_artwork_import(cancelled_token, backed_artwork("cancelled")?),
            Err(EditorError::StaleToken)
        );
        check_eq!(editor.stamp(), before);
        Ok(())
    }

    #[test]
    /// Artwork admission selects Custom; replacement/undo cannot revive old feedback or accept an obsolete worker
    /// token.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn actual_artwork_publication_scopes_feedback_and_stale_join_keeps_current_project() -> Result<(), String> {
        use dashboard_configurator::artwork_draft::ProjectFeedback;
        let mut editor = Editor::try_default().checked()?;
        let art = backed_artwork("owned source")?;
        let token = editor.begin_import().checked()?;
        check_eq!(
            editor.complete_artwork_import(token, Arc::clone(&art)),
            Ok(editor.revision())
        );
        let feedback = ProjectFeedback::new(&editor, "Conversion accepted".into());
        check_eq!(feedback.text(&editor), "Conversion accepted");
        check_eq!(editor.startup_profile().theme, StartupTheme::Custom);
        check_eq!(editor.startup_artwork().checked()?.identity(), art.identity());
        let pending = editor.begin_import().checked()?;
        let replacement = Editor::try_default().checked()?.accepted_project().checked()?;
        editor.cancel_import(pending).checked()?;
        let current = editor.begin_import().checked()?;
        check_eq!(
            editor.complete_prepared_project_import(current, replacement),
            Ok(editor.revision())
        );
        let before = editor.export_project(ExportMode::ConvertedOnly).checked()?;
        check_eq!(feedback.text(&editor), "");
        check_eq!(
            editor.complete_artwork_import(pending, art),
            Err(EditorError::StaleToken)
        );
        check_eq!(editor.export_project(ExportMode::ConvertedOnly).checked()?, before);
        check_eq!(feedback.text(&editor), "");
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.startup_profile().theme, StartupTheme::Custom);
        check!(editor.startup_artwork().checked()?.has_original());
        check_eq!(
            feedback.text(&editor),
            "",
            "history restoration cannot revive an old operation result"
        );
        Ok(())
    }

    #[test]
    /// Shape change keeps original/artwork handles but blocks snapshots until undo or matching splash override repairs
    /// admission.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn orientation_mismatch_retains_artwork_blocks_snapshots_and_undo_restores_exact_project() -> Result<(), String> {
        use dashboard_config_tools::project::ExportMode;
        use dashboard_configurator::config::Orientation;
        let mut editor = Editor::try_default().checked()?;
        let art = backed_artwork("retained")?;
        check_eq!(
            editor.set_artwork_if_current(editor.stamp(), Arc::clone(&art)),
            Ok(editor.revision())
        );
        let before = editor.export_project(ExportMode::ConvertedOnly).checked()?;
        let import = editor.begin_import().checked()?;
        check_eq!(
            editor.apply(Edit::SetOrientation(Orientation::Portrait)),
            Ok(editor.revision())
        );
        check!(editor.artwork_geometry_mismatch());
        check_eq!(editor.startup_artwork().checked()?.identity(), art.identity());
        check!(editor.startup_artwork().checked()?.has_original());
        check!(editor.begin_save().is_err());
        check!(editor.export_binary().is_err());
        check!(editor.accepted_project().is_err());
        check_eq!(
            editor.complete_artwork_import(import, art),
            Err(EditorError::StaleToken)
        );
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.export_project(ExportMode::ConvertedOnly).checked()?, before);
        check_eq!(editor.redo(), Ok(editor.revision()));
        check!(editor.artwork_geometry_mismatch());
        let mut profile = editor.startup_profile();
        profile.splash_orientation = Some(Orientation::LandscapeInverted);
        check_eq!(editor.set_startup_profile(profile), Ok(editor.revision()));
        check!(!editor.artwork_geometry_mismatch());
        check!(editor.accepted_project().is_ok());
        Ok(())
    }

    #[test]
    /// Retained and converted-only projects need different recovery instructions after rotation.
    ///
    /// # Errors
    /// Returns the first failed project operation, missing guidance or broken undo/redo boundary.
    fn splash_repair_instructions_follow_original_backing_and_history() -> Result<(), String> {
        use dashboard_configurator::config::Orientation;

        let mut editor = Editor::try_default().checked()?;
        let original = backed_artwork("mismatch")?;
        check_eq!(
            editor.set_artwork_if_current(editor.stamp(), original),
            Ok(editor.revision())
        );
        let converted = editor.export_project(ExportMode::ConvertedOnly).checked()?;
        check_eq!(editor.artwork_repair_hint(), None);
        check_eq!(
            editor.apply(Edit::SetOrientation(Orientation::Portrait)),
            Ok(editor.revision())
        );
        check!(editor.artwork_repair_hint().checked()?.contains("reconverting"));
        check_eq!(editor.undo(), Ok(editor.revision()));
        let token = editor.begin_import().checked()?;
        check_eq!(editor.complete_project_import(token, &converted), Ok(editor.revision()));
        check!(!editor.startup_artwork().checked()?.has_original());
        check_eq!(editor.artwork_repair_hint(), None);
        check_eq!(
            editor.apply(Edit::SetOrientation(Orientation::Portrait)),
            Ok(editor.revision())
        );
        let hint = editor.artwork_repair_hint().checked()?;
        check!(hint.contains("Converted pixels only"));
        check!(hint.contains("Reimport"));
        check!(!hint.contains("reconverting"));
        check!(editor.begin_save().is_err());
        check!(editor.export_binary().is_err());
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.artwork_repair_hint(), None);
        check_eq!(editor.export_project(ExportMode::ConvertedOnly).checked()?, converted);
        check_eq!(editor.redo(), Ok(editor.revision()));
        check_eq!(editor.artwork_repair_hint(), Some(hint));
        Ok(())
    }

    #[test]
    /// Geometry changes retire conversion tokens, and even fresh callbacks cannot admit wrong-shape pixels.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn stale_geometry_conversion_cannot_replace_project() -> Result<(), String> {
        use dashboard_configurator::config::Orientation;
        let mut editor = Editor::try_default().checked()?;
        let token = editor.begin_import().checked()?;
        let mut profile = editor.startup_profile();
        profile.splash_orientation = Some(Orientation::Portrait);
        check_eq!(editor.set_startup_profile(profile), Ok(editor.revision()));
        check_eq!(
            editor.complete_artwork_import(token, backed_artwork("obsolete")?),
            Err(EditorError::StaleToken)
        );
        check!(editor.startup_artwork().is_none());
        // Even a fresh callback cannot admit wrong-shape pixels.
        check!(
            editor
                .set_artwork_if_current(editor.stamp(), backed_artwork("wrong shape")?)
                .is_err()
        );
        check!(editor.startup_artwork().is_none());
        Ok(())
    }

    #[test]
    /// Matching reconversion admits a portrait project; undo restores the previous retained artwork and its mismatch
    /// before orientation undo.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn matching_reconversion_is_atomic_and_undo_keeps_the_retained_original() -> Result<(), String> {
        use dashboard_configurator::config::{Geometry, Orientation};
        let mut editor = Editor::try_default().checked()?;
        let old = backed_artwork("original")?;
        check_eq!(
            editor.set_artwork_if_current(editor.stamp(), Arc::clone(&old)),
            Ok(editor.revision())
        );
        check_eq!(
            editor.apply(Edit::SetOrientation(Orientation::Portrait)),
            Ok(editor.revision())
        );
        let converted = backed_artwork_in("original", Geometry::Portrait)?;
        let token = editor.begin_import().checked()?;
        check_eq!(
            editor.complete_artwork_import(token, Arc::clone(&converted)),
            Ok(editor.revision())
        );
        check!(!editor.artwork_geometry_mismatch());
        check!(editor.accepted_project().is_ok());
        check_eq!(editor.startup_artwork().checked()?.identity(), converted.identity());
        check!(editor.startup_artwork().checked()?.has_original());
        check_eq!(editor.undo(), Ok(editor.revision()));
        check!(editor.artwork_geometry_mismatch());
        check_eq!(editor.startup_artwork().checked()?.identity(), old.identity());
        check_eq!(editor.undo(), Ok(editor.revision()));
        check!(!editor.artwork_geometry_mismatch());
        check!(editor.accepted_project().is_ok());
        Ok(())
    }

    #[test]
    /// Undo/Redo may repair artwork mismatch while exports remain blocked; raw/JSON/startup/import/pointer blockers
    /// still deny history mutation.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn history_commands_repair_retained_artwork_mismatch_without_admitting_exports() -> Result<(), String> {
        use dashboard_config::{Geometry, Orientation};
        use dashboard_config_tools::project::ExportMode;
        use dashboard_configurator::workspace::{Command, ExportFormat, dispatch};

        let mut editor = Editor::try_default().checked()?;
        let mut workspace = WorkspaceState::default();
        let mut profile = editor.startup_profile();
        profile.splash_orientation = Some(Orientation::Portrait);
        check_eq!(editor.set_startup_profile(profile), Ok(editor.revision()));
        let portrait = backed_artwork_in("original", Geometry::Portrait)?;
        check_eq!(
            editor.set_artwork_if_current(editor.stamp(), Arc::clone(&portrait)),
            Ok(editor.revision())
        );
        profile = editor.startup_profile();
        profile.splash_orientation = Some(Orientation::Landscape);
        check_eq!(editor.set_startup_profile(profile), Ok(editor.revision()));
        let landscape = backed_artwork_in("original", Geometry::Landscape)?;
        let import = editor.begin_import().checked()?;
        check_eq!(editor.complete_artwork_import(import, landscape), Ok(editor.revision()));
        let converted = editor.export_project(ExportMode::ConvertedOnly).checked()?;
        let stamp = editor.stamp();
        check!(matches!(
            dispatch(&mut editor, &mut workspace, Command::Undo, stamp),
            Ok(CommandEffect::Changed)
        ));
        check!(editor.artwork_geometry_mismatch());
        check_eq!(editor.startup_artwork().checked()?.identity(), portrait.identity());
        for command in [Command::Undo, Command::Redo] {
            check_eq!(command.availability(&editor, editor.stamp()), None);
        }
        check_eq!(editor.history_readiness().block, None);
        check!(editor.export_project(ExportMode::ConvertedOnly).is_err());
        check!(editor.export_binary().is_err());
        check!(
            Command::Export(ExportFormat::Eav)
                .availability(&editor, editor.stamp())
                .is_some()
        );
        // Mismatch is the only exception: all draft and lifecycle blockers remain.
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::ControlHoldMilliseconds, "bad".into()),
            Ok(editor.revision())
        );
        blocked(&mut editor, &mut workspace, ActionBlock::InvalidDraft)?;
        check_eq!(editor.raw_fields().first().checked()?.text, "bad");
        check_eq!(editor.discard_raw(), Ok(editor.revision()));
        let json = editor.open_json().checked()?;
        let parse_token = editor.set_json_text(json, "{".into()).checked()?;
        check!(
            editor
                .json_draft()
                .is_some_and(|current| current.is_current_parse(parse_token))
        );
        blocked(&mut editor, &mut workspace, ActionBlock::JsonPending)?;
        check_eq!(editor.json_draft().checked()?.text(), "{");
        editor.discard_json().checked()?;
        check_eq!(
            editor.set_startup_number(editor.stamp(), StartupNumber::StatusMilliseconds, "bad"),
            Ok(editor.revision())
        );
        blocked(&mut editor, &mut workspace, ActionBlock::StartupPending)?;
        check_eq!(editor.discard_startup_timing(editor.stamp()), Ok(editor.revision()));
        let pending_import = editor.begin_import().checked()?;
        blocked(&mut editor, &mut workspace, ActionBlock::ImportPending)?;
        check!(editor.import_is_current(pending_import));
        editor.cancel_import(pending_import).checked()?;
        let pointer = editor.begin_pointer(7, PointerTarget::Widget(1)).checked()?;
        blocked(&mut editor, &mut workspace, ActionBlock::PointerActive)?;
        check_eq!(editor.active_pointer(), Some(pointer));
        editor.cancel_pointer(pointer).checked()?;
        check_eq!(editor.history_readiness().block, None);
        let prior_to_redo = editor.stamp();
        check!(matches!(
            dispatch(&mut editor, &mut workspace, Command::Redo, prior_to_redo),
            Ok(CommandEffect::Changed)
        ));
        check_eq!(editor.export_project(ExportMode::ConvertedOnly).checked()?, converted);
        let prior_to_undo = editor.stamp();
        check!(matches!(
            dispatch(&mut editor, &mut workspace, Command::Undo, prior_to_undo),
            Ok(CommandEffect::Changed)
        ));
        let final_stamp = editor.stamp();
        check!(matches!(
            dispatch(&mut editor, &mut workspace, Command::Undo, final_stamp),
            Ok(CommandEffect::Changed)
        ));
        check!(!editor.artwork_geometry_mismatch());
        check_eq!(editor.startup_profile().splash_orientation, Some(Orientation::Portrait));
        check_eq!(editor.startup_artwork().checked()?.identity(), portrait.identity());
        check!(editor.accepted_project().is_ok());
        Ok(())
    }

    #[test]
    /// Validated shared asset ownership preserves Arc bytes through history and matches raw decoding across
    /// time/shape/reduced-motion cases.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn validated_artwork_view_keeps_exact_pixels_timing_geometry_and_history() -> Result<(), String> {
        use dashboard_config::startup::{StartupProfile, StartupStatus};
        use dashboard_config::{Geometry, Orientation};
        use dashboard_configurator::preview::{Preview, PreviewError};
        use dashboard_configurator::simulator::ControlSimulator;
        for geometry in Geometry::ALL {
            let mut editor = Editor::try_default().checked()?;
            let orientation = if geometry == Geometry::Portrait {
                Orientation::Portrait
            } else {
                Orientation::Landscape
            };
            check_eq!(editor.apply(Edit::SetOrientation(orientation)), Ok(editor.revision()));
            let artwork = backed_artwork_in("validated", geometry)?;
            let bytes = artwork.converted_arc();
            check_eq!(
                editor.set_artwork_if_current(editor.stamp(), Arc::clone(&artwork)),
                Ok(editor.revision())
            );
            let profile = StartupProfile {
                status: StartupStatus::Off,
                duration_ms: 1000,
                ..editor.startup_profile()
            };
            check_eq!(editor.set_startup_profile(profile), Ok(editor.revision()));
            check_eq!(editor.undo(), Ok(editor.revision()));
            check_eq!(editor.redo(), Ok(editor.revision()));
            check!(Arc::ptr_eq(
                &bytes,
                &editor.startup_artwork().checked()?.converted_arc()
            ));
            let owned = artwork.owned_asset();
            check!(Arc::ptr_eq(&bytes, &owned.bytes_arc()));
            let mut expected = Preview::new();
            let mut actual = Preview::new();
            for reduced in [false, true] {
                for time in [0, 33, 50, 99, 100, 999, 1000] {
                    let raw = expected
                        .render_startup_asset(editor.preview(), 1, profile, time, reduced, Some(&bytes))
                        .checked()?;
                    let cached = actual
                        .render_startup_validated(editor.preview(), 1, profile, time, reduced, Some(owned.as_asset()))
                        .checked()?;
                    check_eq!(cached, raw);
                    check_eq!(actual.geometry(), geometry);
                }
            }
            let project = editor.accepted_project().checked()?;
            let mut sim = ControlSimulator::new(editor.preview().clone());
            sim.restart_project(&project).checked()?;
            let raw = expected
                .render_startup_asset(editor.preview(), 1, profile, 0, false, Some(&bytes))
                .checked()?;
            check_eq!(actual.render_simulation(&sim).checked()?, raw);
            let other = backed_artwork_in(
                "wrong shape",
                if geometry == Geometry::Portrait {
                    Geometry::Landscape
                } else {
                    Geometry::Portrait
                },
            )?;
            check_eq!(
                actual
                    .render_startup_validated(
                        editor.preview(),
                        1,
                        profile,
                        0,
                        false,
                        Some(other.owned_asset().as_asset())
                    )
                    .err()
                    .checked()?,
                PreviewError::StartupAsset
            );
        }
        Ok(())
    }

    #[test]
    /// Maximum four-frame asset cached parsing matches raw decoding at every frame/loop boundary, including
    /// still/reduced-motion modes.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn validated_maximum_animation_matches_raw_frame_boundaries() -> Result<(), String> {
        use dashboard_config::startup::{StartupProfile, StartupStatus, StartupTheme};
        use dashboard_configurator::preview::Preview;
        let artwork = fixture::artwork("maximum", 1)?;
        let config = dashboard_config::validate(default_config()).checked()?;
        let mut expected = Preview::new();
        let mut actual = Preview::new();
        for looping in [false, true] {
            for reduced in [false, true] {
                let profile = StartupProfile {
                    theme: StartupTheme::Custom,
                    status: StartupStatus::Off,
                    duration_ms: 1000,
                    loop_animation: looping,
                    ..Default::default()
                };
                for time in [0, 49, 50, 99, 100, 149, 150, 199, 200, 999] {
                    let raw = expected
                        .render_startup_asset(&config, 1, profile, time, reduced, Some(artwork.converted()))
                        .checked()?;
                    let owner = artwork.owned_asset();
                    check_eq!(
                        actual
                            .render_startup_validated(&config, 1, profile, time, reduced, Some(owner.as_asset()))
                            .checked()?,
                        raw
                    );
                }
            }
        }

        Ok(())
    }

    /// Check that `block` prevents both history commands in editor `owner` and workspace `panel`.
    ///
    /// # Errors
    /// Returns missing artwork, accepted history commands or changes to the blocked editor.
    fn blocked(
        owner: &mut Editor,
        panel: &mut WorkspaceState,
        block: ActionBlock,
    ) -> Result<(), String> {
        use dashboard_configurator::workspace::{Command, dispatch};
        check_eq!(owner.history_readiness().block, Some(block));
        let before = (
            owner.stamp(),
            owner.history_len(),
            owner.startup_artwork().checked()?.identity(),
        );
        for command in [Command::Undo, Command::Redo] {
            let command_stamp = owner.stamp();
            check!(command.availability(owner, command_stamp).is_some());
            check!(dispatch(owner, panel, command, command_stamp).is_err());
        }
        check_eq!(
            (
                owner.stamp(),
                owner.history_len(),
                owner.startup_artwork().checked()?.identity()
            ),
            before
        );
        Ok(())
    }
}
