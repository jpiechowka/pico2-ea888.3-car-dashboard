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
//! Cached artifact display identity compared with fresh real project encoding.
#[cfg(test)]
#[path = "support/display_fixture.rs"]
/// Shared deterministic maximum-size asset fixture, outside timed operations.
pub mod fixture;

/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Cached artifact display identity compared with fresh real project encoding.
    use alloc::sync::Arc;

    use dashboard_config::startup_asset::{asset_crc32, crc32 as startup_asset_crc32};
    use dashboard_config_tools::project::{Artwork, ExportMode, digest as project_digest};
    extern crate alloc;
    use dashboard_configurator::build_flash::BuildSelection;
    use dashboard_configurator::editor::*;
    use dashboard_configurator::helper_client::*;

    use super::fixture;
    use super::fixture_checks::{Checked as _, check, check_eq};

    /// Returns cached identity from `cache` for editor `editor` and selection `selection`, or None
    /// when admission fails; asserts exact equality with a fresh `PreparedBuild` capture.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn oracle(
        cache: &mut ArtifactDisplayCache,
        editor: &Editor,
        selection: &BuildSelection,
    ) -> Result<Option<ArtifactDisplayIdentity>, String> {
        let fresh = PreparedBuild::capture(editor, selection, 0).map(|prepared| prepared.display_identity());
        let cached = cache.inspect(editor, selection);
        check_eq!(cached, fresh);
        Ok(cached.ok())
    }
    #[test]
    /// Selection preserves content identity while pending drafts/pointers/imports block it;
    /// startup/config/options and editor replacement are checked against uncached encoding.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn display_identity_tracks_complete_content_and_live_readiness() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let mut selection = BuildSelection::default();
        let mut cache = ArtifactDisplayCache::default();
        let initial = oracle(&mut cache, &editor, &selection)?.checked()?;
        let widget = editor.preview().config().widgets.first().checked()?.id;
        check_eq!(
            editor.select(Selection {
                view: editor.selection().view,
                widget: Some(widget),
            }),
            Ok(editor.revision())
        );
        check_eq!(oracle(&mut cache, &editor, &selection)?, Some(initial.clone()));
        let stamp = editor.stamp();
        let json = editor.open_json().checked()?;
        let parse_token = editor.set_json_text(json, "{".into()).checked()?;
        check!(
            editor
                .json_draft()
                .is_some_and(|current| current.is_current_parse(parse_token))
        );
        check_eq!(editor.stamp(), stamp);
        check!(oracle(&mut cache, &editor, &selection)?.is_none());
        editor.discard_json().checked()?;
        check_eq!(oracle(&mut cache, &editor, &selection)?, Some(initial.clone()));
        check_eq!(
            editor.set_startup_number(editor.stamp(), StartupNumber::SplashMilliseconds, "bad"),
            Ok(editor.revision())
        );
        check!(oracle(&mut cache, &editor, &selection)?.is_none());
        check_eq!(editor.discard_startup_timing(editor.stamp()), Ok(editor.revision()));
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::ViewName(1), String::new()),
            Ok(editor.revision())
        );
        check!(oracle(&mut cache, &editor, &selection)?.is_none());
        check_eq!(editor.discard_raw(), Ok(editor.revision()));
        let pointer = editor.begin_pointer(1, PointerTarget::Widget(widget)).checked()?;
        check!(oracle(&mut cache, &editor, &selection)?.is_none());
        editor.cancel_pointer(pointer).checked()?;
        let import = editor.begin_import().checked()?;
        check!(oracle(&mut cache, &editor, &selection)?.is_none());
        editor.cancel_import(import).checked()?;
        let mut profile = editor.startup_profile();
        profile.duration_ms += 1;
        check_eq!(editor.set_startup_profile(profile), Ok(editor.revision()));
        check!(oracle(&mut cache, &editor, &selection)? != Some(initial.clone()));
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(oracle(&mut cache, &editor, &selection)?, Some(initial));
        check_eq!(editor.redo(), Ok(editor.revision()));
        check!(oracle(&mut cache, &editor, &selection)?.is_some());
        check_eq!(editor.apply(Edit::SetReducedMotion(true)), Ok(editor.revision()));
        check!(oracle(&mut cache, &editor, &selection)?.is_some());
        selection.options.full_frame = true.into();
        check!(oracle(&mut cache, &editor, &selection)?.is_some());
        selection.select("custom").checked()?;
        check!(oracle(&mut cache, &editor, &selection)?.is_none());
        selection.options.expert = true;
        check!(oracle(&mut cache, &editor, &selection)?.is_some());
        selection.cpu.set("oops");
        check!(oracle(&mut cache, &editor, &selection)?.is_none());
        selection.cpu.set("150000000");
        check!(oracle(&mut cache, &editor, &selection)?.is_some());
        let bytes = Editor::try_default().checked()?.export_binary().checked()?;
        let replacement_import = editor.begin_import().checked()?;
        check_eq!(
            editor.complete_import(replacement_import, ImportFormat::Binary, &bytes),
            Ok(editor.revision())
        );
        check!(oracle(&mut cache, &editor, &selection)?.is_some());
        check!(oracle(&mut cache, &Editor::try_default().checked()?, &selection)?.is_some());
        Ok(())
    }
    #[test]
    /// Recipe label, source identity and converted-pixel changes invalidate hashes; undo and
    /// converted-project import restore the identity dictated by actual serialized content.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn artwork_recipe_original_identity_and_undo_never_reuse_old_hashes() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let selection = BuildSelection::default();
        let mut cache = ArtifactDisplayCache::default();
        let asset = fixture::artwork("one", 1)?;
        check_eq!(
            editor.set_artwork_if_current(editor.stamp(), Arc::clone(&asset)),
            Ok(editor.revision())
        );
        let first = oracle(&mut cache, &editor, &selection)?.checked()?;
        let mut recipe = asset.recipe().clone();
        recipe.label = "two".into();
        recipe.original_included = false;
        let changed = Arc::new(Artwork::new(asset.converted_arc(), recipe, None).checked()?);
        check_eq!(
            editor.set_artwork_if_current(editor.stamp(), changed),
            Ok(editor.revision())
        );
        check!(oracle(&mut cache, &editor, &selection)? != Some(first.clone()));
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(oracle(&mut cache, &editor, &selection)?, Some(first.clone()));
        check_eq!(
            editor.set_artwork_if_current(editor.stamp(), fixture::artwork("one", 2)?),
            Ok(editor.revision())
        );
        check!(oracle(&mut cache, &editor, &selection)? != Some(first));
        check!(editor.startup_artwork().checked()?.original().is_none());
        let mut pixels = asset.converted().to_vec();
        *pixels.get_mut(112).checked()? ^= 1;
        let crc = startup_asset_crc32(pixels.get(112..112 + 153_600).checked()?);
        pixels.get_mut(44..48).checked()?.copy_from_slice(&crc.to_le_bytes());
        let pixel_crc = asset_crc32(&pixels).checked()?;
        pixels
            .get_mut(28..32)
            .checked()?
            .copy_from_slice(&pixel_crc.to_le_bytes());
        let mut pixel_recipe = asset.recipe().clone();
        pixel_recipe.asset_sha256 = project_digest(&pixels);
        pixel_recipe.original_included = false;
        let altered_pixels = Arc::new(Artwork::new(pixels.into(), pixel_recipe, None).checked()?);
        check_eq!(
            editor.set_artwork_if_current(editor.stamp(), altered_pixels),
            Ok(editor.revision())
        );
        check!(oracle(&mut cache, &editor, &selection)?.is_some());
        let saved = editor.export_project(ExportMode::ConvertedOnly).checked()?;
        let token = editor.begin_import().checked()?;
        check_eq!(editor.complete_project_import(token, &saved), Ok(editor.revision()));
        check!(oracle(&mut cache, &editor, &selection)?.is_some());
        Ok(())
    }
}
