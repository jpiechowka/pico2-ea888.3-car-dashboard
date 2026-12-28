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

use dashboard_configurator::config::default_config;
use dashboard_configurator::config::startup::{StartupProfile, StartupTheme};
use dashboard_configurator::editor::*;

#[cfg(test)]
mod device_panel {
    //! Accepted settings shared by the startup timing card and indicator fieldsets.
    use dashboard_configurator::config::{LedPatternKind, LedSettings};

    use super::{Arc, Edit, Editor, EditorError, StartupNumber, StartupProfile, StartupTheme, backed_artwork};

    /// Discarding invalid timing and undoing a normal LED edit preserve the same artwork allocation.
    ///
    /// # Panics
    ///
    /// Panics if the fixture cannot be admitted or any edit changes unrelated project state.
    #[test]
    /// # Errors
    /// Returns an error if the default editor cannot be initialized.
    fn indicator_undo_keeps_custom_startup() -> Result<(), EditorError> {
        let mut editor = Editor::try_default()?;
        assert_eq!(
            editor.startup_profile(),
            StartupProfile::DEFAULT,
            "initial timing and theme"
        );
        assert_eq!(
            editor.preview().config().led,
            LedSettings::DEFAULT,
            "initial indicator settings"
        );

        let artwork = backed_artwork("retained");
        let installation = editor.set_artwork_if_current(editor.stamp(), Arc::clone(&artwork));
        assert_eq!(installation, Ok(editor.revision()), "artwork installation");
        let profile = editor.startup_profile();
        assert_eq!(profile.theme, StartupTheme::Custom, "the custom theme must be active");
        let timing = editor.set_startup_number(editor.stamp(), StartupNumber::SplashMilliseconds, "10001");
        assert_eq!(timing, Ok(editor.revision()), "retain out-of-range timing for repair");
        assert_eq!(editor.undo(), Err(EditorError::StartupPending), "draft must block undo");
        let discarded = editor.discard_startup_timing(editor.stamp());
        assert_eq!(
            discarded,
            Ok(editor.revision()),
            "discard timing without a history entry"
        );

        let mut indicator = LedSettings::DEFAULT;
        indicator.normal.kind = LedPatternKind::Off;
        let edited = editor.apply(Edit::SetLed(indicator));
        assert_eq!(edited, Ok(editor.revision()), "admit the normal pattern independently");
        assert_eq!(editor.preview().config().led, indicator, "retain all warning settings");
        let restored = editor.undo();
        assert_eq!(restored, Ok(editor.revision()), "undo only the indicator edit");
        assert_eq!(
            editor.preview().config().led,
            LedSettings::DEFAULT,
            "restore both patterns"
        );
        assert_eq!(editor.startup_profile(), profile, "retain the original custom profile");
        assert!(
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
fn startup_is_an_accepted_undoable_project_edit_without_restarting_acquisition() {
    let mut editor = Editor::new(default_config()).unwrap();
    let key = editor.accepted_config_key();
    let stamp = editor.stamp();
    let profile = StartupProfile {
        theme: StartupTheme::Turbo,
        duration_ms: 7460,
        ..StartupProfile::default()
    };
    assert_eq!(editor.set_startup_profile(profile), Ok(editor.revision()));
    assert_eq!(editor.startup_profile(), profile);
    assert_ne!(editor.stamp(), stamp);
    assert_eq!(editor.accepted_config_key(), key);
    assert_eq!(editor.accepted_project().unwrap().profile(), profile);
    assert_eq!(editor.undo(), Ok(editor.revision()));
    assert_eq!(editor.startup_profile(), StartupProfile::default());
    assert_eq!(editor.redo(), Ok(editor.revision()));
    assert_eq!(editor.startup_profile(), profile);
    assert_eq!(editor.accepted_config_key(), key);
    let handle = editor.open_json().unwrap();
    let parse_token = editor.set_json_text(handle, "{".into()).unwrap();
    assert!(
        editor
            .json_draft()
            .is_some_and(|draft| draft.is_current_parse(parse_token))
    );
    assert_eq!(
        editor.set_startup_profile(StartupProfile::default()),
        Err(EditorError::JsonPending)
    );
    assert!(editor.accepted_project().is_err());
}
#[test]
/// Complete storage/import preserves startup atomically; dashboard-only import retains startup and failed/stale imports
/// preserve history.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn project_import_and_storage_roundtrip_are_atomic_and_legacy_import_keeps_startup() -> Result<(), EditorError> {
    use dashboard_config_tools::project::ExportMode;
    let mut source = Editor::try_default()?;
    let profile = StartupProfile {
        theme: StartupTheme::Sanic,
        ..StartupProfile::default()
    };
    assert_eq!(source.set_startup_profile(profile), Ok(source.revision()));
    let request = source.begin_save().unwrap();
    let bytes = request.project().encode(ExportMode::Complete).unwrap();
    let restored = Editor::from_project_saved(&bytes, request.json()).unwrap();
    assert_eq!(restored.startup_profile(), profile);
    let mut target = Editor::try_default()?;
    let token = target.begin_import().unwrap();
    assert_eq!(target.complete_project_import(token, &bytes), Ok(target.revision()));
    assert_eq!(target.startup_profile(), profile);
    assert_eq!(target.undo(), Ok(target.revision()));
    assert_eq!(target.startup_profile(), StartupProfile::default());
    assert_eq!(target.redo(), Ok(target.revision()));
    assert_eq!(target.startup_profile(), profile);
    let binary = Editor::try_default()?.export_binary().unwrap();
    let token = target.begin_import().unwrap();
    assert_eq!(
        target.complete_import(token, ImportFormat::Binary, &binary),
        Ok(target.revision())
    );
    assert_eq!(target.startup_profile(), profile);
    let before = (target.stamp(), target.history_len());
    let token = target.begin_import().unwrap();
    assert!(target.complete_project_import(token, b"bad").is_err());
    assert_eq!((target.stamp(), target.history_len()), before);
    let token = target.begin_import().unwrap();
    assert_eq!(target.apply(Edit::SetReducedMotion(true)), Ok(target.revision()));
    assert_eq!(
        target.complete_project_import(token, &bytes),
        Err(EditorError::StaleToken)
    );
    Ok(())
}

#[test]
/// Prepared import requires a live token and blocks snapshots until accepted; saved envelope must match its exact
/// prepared project.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn prepared_project_import_stays_blocked_until_current_admission_and_restores_envelope() -> Result<(), EditorError> {
    let mut editor = Editor::try_default()?;
    let mut source = Editor::try_default()?;
    assert_eq!(
        source.set_startup_profile(StartupProfile {
            theme: StartupTheme::BoostBro,
            ..StartupProfile::default()
        }),
        Ok(source.revision())
    );
    let prepared = source.accepted_project().unwrap();
    let token = editor.begin_import().unwrap();
    assert!(editor.accepted_project().is_err());
    assert!(editor.begin_save().is_err());
    editor.cancel_import(token).unwrap();
    assert_eq!(
        editor.complete_prepared_project_import(token, prepared.clone()),
        Err(EditorError::StaleToken)
    );
    assert_eq!(editor.startup_profile(), StartupProfile::default());
    let token = editor.begin_import().unwrap();
    assert_eq!(
        editor.complete_prepared_project_import(token, prepared),
        Ok(editor.revision())
    );
    let save = editor.begin_save().unwrap();
    let restored = Editor::from_prepared_project_saved(save.project().clone(), save.json()).unwrap();
    assert_eq!(restored.startup_profile(), source.startup_profile());
    assert!(
        Editor::from_prepared_project_saved(Editor::try_default()?.accepted_project().unwrap(), save.json()).is_err()
    );
    Ok(())
}
use std::sync::Arc;
/// Returns landscape artwork with recipe `label` and an external original reference; valid GIF conversion/fixture
/// failures panic.
fn backed_artwork(label: &str) -> Arc<dashboard_config_tools::project::Artwork> {
    backed_artwork_in(label, dashboard_config::Geometry::Landscape)
}
/// Returns valid GIF-derived artwork for `geometry` and `label`, externalized to an
/// immutable identity pin without browser storage; conversion/recipe failures panic.
fn backed_artwork_in(
    label: &str,
    geometry: dashboard_config::Geometry,
) -> Arc<dashboard_config_tools::project::Artwork> {
    use dashboard_config_tools::project as p;
    let source: Arc<[u8]>=Arc::from(&b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x44\x01\x00\x3b"[..]);
    let converted = dashboard_startup_tools::convert(
        &source,
        &dashboard_startup_tools::Options {
            geometry,
            kind: dashboard_startup_tools::SourceKind::Gif,
            ..Default::default()
        },
    )
    .unwrap();
    let recipe = p::Recipe {
        geometry,
        version: 2,
        converter: p::CONVERTER.into(),
        label: label.into(),
        source_kind: p::SourceKind::Gif,
        source_sha256: p::digest(&source),
        source_length: source.len() as u32,
        original_included: true,
        asset_sha256: p::digest(&converted.asset),
        fit: p::Fit::Contain,
        matte_rgb: [0; 3],
        sample_fps: 20,
        trim_start_ms: 0,
        trim_end_ms: 100,
        sheet: None,
        gif_background: p::GifBackground::Logical,
    };
    let art = p::Artwork::new(converted.asset.into(), recipe, Some(source.clone())).unwrap();
    Arc::new(
        art.externalized(Arc::new(
            p::OriginalReference::new(p::digest(&source), source.len()).unwrap(),
        ))
        .unwrap(),
    )
}
#[test]
/// Captured saves retain original pins beyond 32-entry history eviction; dropping the final owner releases backing
/// without copying bytes.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn artwork_handles_follow_history_and_captured_save_without_original_arrays() -> Result<(), EditorError> {
    let mut editor = Editor::try_default()?;
    let first = backed_artwork("first");
    let original = Arc::downgrade(first.original_reference().unwrap());
    let token = editor.begin_import().unwrap();
    assert!(editor.accepted_project().is_err());
    assert_eq!(editor.complete_artwork_import(token, first), Ok(editor.revision()));
    let save = editor.begin_save().unwrap();
    for index in 0..34 {
        let token = editor.begin_import().unwrap();
        assert_eq!(
            editor.complete_artwork_import(token, backed_artwork(&format!("replacement {index}"))),
            Ok(editor.revision())
        );
    }
    assert!(editor.startup_artwork().unwrap().original().is_none());
    assert!(original.upgrade().is_some(), "captured save pins an evicted source");
    drop(save);
    assert!(
        original.upgrade().is_none(),
        "evicted history releases its immutable backing pin"
    );
    assert_eq!(editor.undo(), Ok(editor.revision()));
    assert!(editor.startup_artwork().unwrap().has_original());
    assert!(editor.startup_artwork().unwrap().original().is_none());
    let save = editor.begin_save().unwrap();
    let restored = Editor::from_prepared_project_saved(save.project().clone(), save.json()).unwrap();
    assert_eq!(
        restored.startup_artwork().unwrap().identity(),
        editor.startup_artwork().unwrap().identity()
    );
    let token = editor.begin_import().unwrap();
    editor.cancel_import(token).unwrap();
    let before = editor.stamp();
    assert_eq!(
        editor.complete_artwork_import(token, backed_artwork("cancelled")),
        Err(EditorError::StaleToken)
    );
    assert_eq!(editor.stamp(), before);
    Ok(())
}

#[test]
/// Artwork admission selects Custom; replacement/undo cannot revive old feedback or accept an obsolete worker token.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn actual_artwork_publication_scopes_feedback_and_stale_join_keeps_current_project() -> Result<(), EditorError> {
    use dashboard_configurator::artwork_draft::ProjectFeedback;
    let mut editor = Editor::try_default()?;
    let art = backed_artwork("owned source");
    let token = editor.begin_import().unwrap();
    assert_eq!(
        editor.complete_artwork_import(token, art.clone()),
        Ok(editor.revision())
    );
    let feedback = ProjectFeedback::new(&editor, "Conversion accepted".into());
    assert_eq!(feedback.text(&editor), "Conversion accepted");
    assert_eq!(editor.startup_profile().theme, StartupTheme::Custom);
    assert_eq!(editor.startup_artwork().unwrap().identity(), art.identity());
    let pending = editor.begin_import().unwrap();
    let replacement = Editor::try_default()?.accepted_project().unwrap();
    editor.cancel_import(pending).unwrap();
    let current = editor.begin_import().unwrap();
    assert_eq!(
        editor.complete_prepared_project_import(current, replacement),
        Ok(editor.revision())
    );
    let before = editor
        .export_project(dashboard_config_tools::project::ExportMode::ConvertedOnly)
        .unwrap();
    assert_eq!(feedback.text(&editor), "");
    assert_eq!(
        editor.complete_artwork_import(pending, art),
        Err(EditorError::StaleToken)
    );
    assert_eq!(
        editor
            .export_project(dashboard_config_tools::project::ExportMode::ConvertedOnly)
            .unwrap(),
        before
    );
    assert_eq!(feedback.text(&editor), "");
    assert_eq!(editor.undo(), Ok(editor.revision()));
    assert_eq!(editor.startup_profile().theme, StartupTheme::Custom);
    assert!(editor.startup_artwork().unwrap().has_original());
    assert_eq!(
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
/// Returns a default configuration or editor identity error during fixture setup.
fn orientation_mismatch_retains_artwork_blocks_snapshots_and_undo_restores_exact_project() -> Result<(), EditorError> {
    use dashboard_config_tools::project::ExportMode;
    use dashboard_configurator::config::Orientation;
    let mut e = Editor::try_default()?;
    let art = backed_artwork("retained");
    assert_eq!(e.set_artwork_if_current(e.stamp(), art.clone()), Ok(e.revision()));
    let before = e.export_project(ExportMode::ConvertedOnly).unwrap();
    let import = e.begin_import().unwrap();
    assert_eq!(e.apply(Edit::SetOrientation(Orientation::Portrait)), Ok(e.revision()));
    assert!(e.artwork_geometry_mismatch());
    assert_eq!(e.startup_artwork().unwrap().identity(), art.identity());
    assert!(e.startup_artwork().unwrap().has_original());
    assert!(e.begin_save().is_err());
    assert!(e.export_binary().is_err());
    assert!(e.accepted_project().is_err());
    assert_eq!(
        e.complete_artwork_import(import, art.clone()),
        Err(EditorError::StaleToken)
    );
    assert_eq!(e.undo(), Ok(e.revision()));
    assert_eq!(e.export_project(ExportMode::ConvertedOnly).unwrap(), before);
    assert_eq!(e.redo(), Ok(e.revision()));
    assert!(e.artwork_geometry_mismatch());
    let mut profile = e.startup_profile();
    profile.splash_orientation = Some(Orientation::LandscapeInverted);
    assert_eq!(e.set_startup_profile(profile), Ok(e.revision()));
    assert!(!e.artwork_geometry_mismatch());
    assert!(e.accepted_project().is_ok());
    Ok(())
}

#[test]
/// Geometry changes retire conversion tokens, and even fresh callbacks cannot admit wrong-shape pixels.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn stale_geometry_conversion_cannot_replace_project() -> Result<(), EditorError> {
    use dashboard_configurator::config::Orientation;
    let mut e = Editor::try_default()?;
    let token = e.begin_import().unwrap();
    let mut profile = e.startup_profile();
    profile.splash_orientation = Some(Orientation::Portrait);
    assert_eq!(e.set_startup_profile(profile), Ok(e.revision()));
    assert_eq!(
        e.complete_artwork_import(token, backed_artwork("obsolete")),
        Err(EditorError::StaleToken)
    );
    assert!(e.startup_artwork().is_none());
    // Even a fresh callback cannot admit wrong-shape pixels.
    assert!(
        e.set_artwork_if_current(e.stamp(), backed_artwork("wrong shape"))
            .is_err()
    );
    assert!(e.startup_artwork().is_none());
    Ok(())
}

#[test]
/// Matching reconversion admits a portrait project; undo restores the previous retained artwork and its mismatch before
/// orientation undo.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn matching_reconversion_is_atomic_and_undo_keeps_the_retained_original() -> Result<(), EditorError> {
    use dashboard_configurator::config::{Geometry, Orientation};
    let mut e = Editor::try_default()?;
    let old = backed_artwork("original");
    assert_eq!(e.set_artwork_if_current(e.stamp(), old.clone()), Ok(e.revision()));
    assert_eq!(e.apply(Edit::SetOrientation(Orientation::Portrait)), Ok(e.revision()));
    let converted = backed_artwork_in("original", Geometry::Portrait);
    let token = e.begin_import().unwrap();
    assert_eq!(e.complete_artwork_import(token, converted.clone()), Ok(e.revision()));
    assert!(!e.artwork_geometry_mismatch());
    assert!(e.accepted_project().is_ok());
    assert_eq!(e.startup_artwork().unwrap().identity(), converted.identity());
    assert!(e.startup_artwork().unwrap().has_original());
    assert_eq!(e.undo(), Ok(e.revision()));
    assert!(e.artwork_geometry_mismatch());
    assert_eq!(e.startup_artwork().unwrap().identity(), old.identity());
    assert_eq!(e.undo(), Ok(e.revision()));
    assert!(!e.artwork_geometry_mismatch());
    assert!(e.accepted_project().is_ok());
    Ok(())
}

#[test]
/// Undo/Redo may repair artwork mismatch while exports remain blocked; raw/JSON/startup/import/pointer blockers still
/// deny history mutation.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn history_commands_repair_retained_artwork_mismatch_without_admitting_exports() -> Result<(), EditorError> {
    use dashboard_config::{Geometry, Orientation};
    use dashboard_config_tools::project::ExportMode;
    use dashboard_configurator::workspace::{Command, ExportFormat, WorkspaceState, dispatch};

    let mut editor = Editor::try_default()?;
    let mut workspace = WorkspaceState::default();
    let mut profile = editor.startup_profile();
    profile.splash_orientation = Some(Orientation::Portrait);
    assert_eq!(editor.set_startup_profile(profile), Ok(editor.revision()));
    let portrait = backed_artwork_in("original", Geometry::Portrait);
    assert_eq!(
        editor.set_artwork_if_current(editor.stamp(), portrait.clone()),
        Ok(editor.revision())
    );
    profile = editor.startup_profile();
    profile.splash_orientation = Some(Orientation::Landscape);
    assert_eq!(editor.set_startup_profile(profile), Ok(editor.revision()));
    let landscape = backed_artwork_in("original", Geometry::Landscape);
    let import = editor.begin_import().unwrap();
    assert_eq!(
        editor.complete_artwork_import(import, landscape.clone()),
        Ok(editor.revision())
    );
    let converted = editor.export_project(ExportMode::ConvertedOnly).unwrap();
    let stamp = editor.stamp();
    assert!(matches!(
        dispatch(&mut editor, &mut workspace, Command::Undo, stamp),
        Ok(dashboard_configurator::workspace::CommandEffect::Changed)
    ));
    assert!(editor.artwork_geometry_mismatch());
    assert_eq!(editor.startup_artwork().unwrap().identity(), portrait.identity());
    for command in [Command::Undo, Command::Redo] {
        assert_eq!(command.availability(&editor, editor.stamp()), None);
    }
    assert_eq!(editor.history_readiness().block, None);
    assert!(editor.export_project(ExportMode::ConvertedOnly).is_err());
    assert!(editor.export_binary().is_err());
    assert!(
        Command::Export(ExportFormat::Eav)
            .availability(&editor, editor.stamp())
            .is_some()
    );
    // Mismatch is the only exception: all draft and lifecycle blockers remain.
    let blocked = |editor: &mut Editor, workspace: &mut WorkspaceState, block| {
        assert_eq!(editor.history_readiness().block, Some(block));
        let before = (
            editor.stamp(),
            editor.history_len(),
            editor.startup_artwork().unwrap().identity(),
        );
        for command in [Command::Undo, Command::Redo] {
            let stamp = editor.stamp();
            assert!(command.availability(editor, stamp).is_some());
            assert!(dispatch(editor, workspace, command, stamp).is_err());
        }
        assert_eq!(
            (
                editor.stamp(),
                editor.history_len(),
                editor.startup_artwork().unwrap().identity()
            ),
            before
        );
    };
    assert_eq!(
        editor.set_raw(editor.field_token(), RawField::ControlHoldMilliseconds, "bad".into()),
        Ok(editor.revision())
    );
    blocked(&mut editor, &mut workspace, ActionBlock::InvalidDraft);
    assert_eq!(editor.raw_fields()[0].text, "bad");
    assert_eq!(editor.discard_raw(), Ok(editor.revision()));
    let json = editor.open_json().unwrap();
    let parse_token = editor.set_json_text(json, "{".into()).unwrap();
    assert!(
        editor
            .json_draft()
            .is_some_and(|draft| draft.is_current_parse(parse_token))
    );
    blocked(&mut editor, &mut workspace, ActionBlock::JsonPending);
    assert_eq!(editor.json_draft().unwrap().text(), "{");
    editor.discard_json().unwrap();
    assert_eq!(
        editor.set_startup_number(editor.stamp(), StartupNumber::StatusMilliseconds, "bad"),
        Ok(editor.revision())
    );
    blocked(&mut editor, &mut workspace, ActionBlock::StartupPending);
    assert_eq!(editor.discard_startup_timing(editor.stamp()), Ok(editor.revision()));
    let import = editor.begin_import().unwrap();
    blocked(&mut editor, &mut workspace, ActionBlock::ImportPending);
    assert!(editor.import_is_current(import));
    editor.cancel_import(import).unwrap();
    let pointer = editor.begin_pointer(7, PointerTarget::Widget(1)).unwrap();
    blocked(&mut editor, &mut workspace, ActionBlock::PointerActive);
    assert_eq!(editor.active_pointer(), Some(pointer));
    editor.cancel_pointer(pointer).unwrap();
    assert_eq!(editor.history_readiness().block, None);
    let stamp = editor.stamp();
    assert!(matches!(
        dispatch(&mut editor, &mut workspace, Command::Redo, stamp),
        Ok(dashboard_configurator::workspace::CommandEffect::Changed)
    ));
    assert_eq!(editor.export_project(ExportMode::ConvertedOnly).unwrap(), converted);
    let stamp = editor.stamp();
    assert!(matches!(
        dispatch(&mut editor, &mut workspace, Command::Undo, stamp),
        Ok(dashboard_configurator::workspace::CommandEffect::Changed)
    ));
    let stamp = editor.stamp();
    assert!(matches!(
        dispatch(&mut editor, &mut workspace, Command::Undo, stamp),
        Ok(dashboard_configurator::workspace::CommandEffect::Changed)
    ));
    assert!(!editor.artwork_geometry_mismatch());
    assert_eq!(editor.startup_profile().splash_orientation, Some(Orientation::Portrait));
    assert_eq!(editor.startup_artwork().unwrap().identity(), portrait.identity());
    assert!(editor.accepted_project().is_ok());
    Ok(())
}

#[test]
/// Validated shared asset ownership preserves Arc bytes through history and matches raw decoding across
/// time/shape/reduced-motion cases.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn validated_artwork_view_keeps_exact_pixels_timing_geometry_and_history() -> Result<(), EditorError> {
    use dashboard_config::startup::{StartupProfile, StartupStatus};
    use dashboard_config::{Geometry, Orientation};
    use dashboard_configurator::preview::{Preview, PreviewError};
    use dashboard_configurator::simulator::ControlSimulator;
    for geometry in Geometry::ALL {
        let mut editor = Editor::try_default()?;
        let orientation = if geometry == Geometry::Portrait {
            Orientation::Portrait
        } else {
            Orientation::Landscape
        };
        assert_eq!(editor.apply(Edit::SetOrientation(orientation)), Ok(editor.revision()));
        let artwork = backed_artwork_in("validated", geometry);
        let bytes = artwork.converted_arc();
        assert_eq!(
            editor.set_artwork_if_current(editor.stamp(), artwork.clone()),
            Ok(editor.revision())
        );
        let profile = StartupProfile {
            status: StartupStatus::Off,
            duration_ms: 1000,
            ..editor.startup_profile()
        };
        assert_eq!(editor.set_startup_profile(profile), Ok(editor.revision()));
        assert_eq!(editor.undo(), Ok(editor.revision()));
        assert_eq!(editor.redo(), Ok(editor.revision()));
        assert!(Arc::ptr_eq(&bytes, &editor.startup_artwork().unwrap().converted_arc()));
        let owned = artwork.owned_asset();
        assert!(Arc::ptr_eq(&bytes, &owned.bytes_arc()));
        let mut expected = Preview::new();
        let mut actual = Preview::new();
        for reduced in [false, true] {
            for time in [0, 33, 50, 99, 100, 999, 1000] {
                let raw = expected
                    .render_startup_asset(editor.preview(), 1, profile, time, reduced, Some(&bytes))
                    .unwrap();
                let cached = actual
                    .render_startup_validated(editor.preview(), 1, profile, time, reduced, Some(owned.as_asset()))
                    .unwrap();
                assert_eq!(cached, raw);
                assert_eq!(actual.geometry(), geometry);
            }
        }
        let project = editor.accepted_project().unwrap();
        let mut sim = ControlSimulator::new(editor.preview().clone());
        sim.restart_project(&project).unwrap();
        let raw = expected
            .render_startup_asset(editor.preview(), 1, profile, 0, false, Some(&bytes))
            .unwrap();
        assert_eq!(actual.render_simulation(&sim).unwrap(), raw);
        let other = backed_artwork_in(
            "wrong shape",
            if geometry == Geometry::Portrait {
                Geometry::Landscape
            } else {
                Geometry::Portrait
            },
        );
        assert_eq!(
            actual
                .render_startup_validated(
                    editor.preview(),
                    1,
                    profile,
                    0,
                    false,
                    Some(other.owned_asset().as_asset())
                )
                .unwrap_err(),
            PreviewError::StartupAsset
        );
    }
    Ok(())
}

#[test]
/// Maximum four-frame asset cached parsing matches raw decoding at every frame/loop boundary, including
/// still/reduced-motion modes.
fn validated_maximum_animation_matches_raw_frame_boundaries() {
    #[path = "support/display_fixture.rs"]
    /// Deterministic maximum-size EASA asset fixture shared with identity/performance tests.
    mod fixture;
    use dashboard_config::startup::{StartupProfile, StartupStatus, StartupTheme};
    use dashboard_configurator::preview::Preview;
    let artwork = fixture::artwork("maximum", 1);
    let config = dashboard_config::validate(default_config()).unwrap();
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
                    .unwrap();
                let owner = artwork.owned_asset();
                assert_eq!(
                    actual
                        .render_startup_validated(&config, 1, profile, time, reduced, Some(owner.as_asset()))
                        .unwrap(),
                    raw
                );
            }
        }
    }
}
