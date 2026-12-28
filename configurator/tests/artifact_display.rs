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

use dashboard_configurator::build_flash::BuildSelection;
use dashboard_configurator::editor::*;
use dashboard_configurator::helper_client::*;
#[path = "support/display_fixture.rs"]
/// Shared deterministic maximum-size asset fixture, outside timed operations.
mod fixture;

/// Returns cached identity from `cache` for editor `e` and selection `s`, or None
/// when admission fails; asserts exact equality with a fresh PreparedBuild capture.
fn oracle(
    cache: &mut ArtifactDisplayCache,
    e: &Editor,
    s: &BuildSelection,
) -> Option<ArtifactDisplayIdentity> {
    let fresh = PreparedBuild::capture(e, s, 0).map(|p| p.display_identity());
    let cached = cache.inspect(e, s);
    assert_eq!(cached, fresh);
    cached.ok()
}
#[test]
/// Selection preserves content identity while pending drafts/pointers/imports block it;
/// startup/config/options and editor replacement are checked against uncached encoding.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn display_identity_tracks_complete_content_and_live_readiness() -> Result<(), EditorError> {
    let mut e = Editor::try_default()?;
    let mut s = BuildSelection::default();
    let mut c = ArtifactDisplayCache::default();
    let initial = oracle(&mut c, &e, &s).unwrap();
    let widget = e.preview().config().widgets[0].id;
    assert_eq!(
        e.select(Selection {
            view: e.selection().view,
            widget: Some(widget),
        }),
        Ok(e.revision())
    );
    assert_eq!(oracle(&mut c, &e, &s), Some(initial.clone()));
    let stamp = e.stamp();
    let json = e.open_json().unwrap();
    let parse_token = e.set_json_text(json, "{".into()).unwrap();
    assert!(e.json_draft().is_some_and(|draft| draft.is_current_parse(parse_token)));
    assert_eq!(e.stamp(), stamp);
    assert!(oracle(&mut c, &e, &s).is_none());
    e.discard_json().unwrap();
    assert_eq!(oracle(&mut c, &e, &s), Some(initial.clone()));
    assert_eq!(
        e.set_startup_number(e.stamp(), StartupNumber::SplashMilliseconds, "bad"),
        Ok(e.revision())
    );
    assert!(oracle(&mut c, &e, &s).is_none());
    assert_eq!(e.discard_startup_timing(e.stamp()), Ok(e.revision()));
    assert_eq!(
        e.set_raw(e.field_token(), RawField::ViewName(1), "".into()),
        Ok(e.revision())
    );
    assert!(oracle(&mut c, &e, &s).is_none());
    assert_eq!(e.discard_raw(), Ok(e.revision()));
    let pointer = e.begin_pointer(1, PointerTarget::Widget(widget)).unwrap();
    assert!(oracle(&mut c, &e, &s).is_none());
    e.cancel_pointer(pointer).unwrap();
    let import = e.begin_import().unwrap();
    assert!(oracle(&mut c, &e, &s).is_none());
    e.cancel_import(import).unwrap();
    let mut profile = e.startup_profile();
    profile.duration_ms += 1;
    assert_eq!(e.set_startup_profile(profile), Ok(e.revision()));
    assert_ne!(oracle(&mut c, &e, &s), Some(initial.clone()));
    assert_eq!(e.undo(), Ok(e.revision()));
    assert_eq!(oracle(&mut c, &e, &s), Some(initial.clone()));
    assert_eq!(e.redo(), Ok(e.revision()));
    assert!(oracle(&mut c, &e, &s).is_some());
    assert_eq!(e.apply(Edit::SetReducedMotion(true)), Ok(e.revision()));
    assert!(oracle(&mut c, &e, &s).is_some());
    s.options.full_frame = true.into();
    assert!(oracle(&mut c, &e, &s).is_some());
    s.select("custom").unwrap();
    assert!(oracle(&mut c, &e, &s).is_none());
    s.options.expert = true;
    assert!(oracle(&mut c, &e, &s).is_some());
    s.cpu.set("oops");
    assert!(oracle(&mut c, &e, &s).is_none());
    s.cpu.set("150000000");
    assert!(oracle(&mut c, &e, &s).is_some());
    let bytes = Editor::try_default()?.export_binary().unwrap();
    let import = e.begin_import().unwrap();
    assert_eq!(
        e.complete_import(import, ImportFormat::Binary, &bytes),
        Ok(e.revision())
    );
    assert!(oracle(&mut c, &e, &s).is_some());
    assert!(oracle(&mut c, &Editor::try_default()?, &s).is_some());
    Ok(())
}
#[test]
/// Recipe label, source identity and converted-pixel changes invalidate hashes; undo and
/// converted-project import restore the identity dictated by actual serialized content.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn artwork_recipe_original_identity_and_undo_never_reuse_old_hashes() -> Result<(), EditorError> {
    let mut e = Editor::try_default()?;
    let s = BuildSelection::default();
    let mut c = ArtifactDisplayCache::default();
    let asset = fixture::artwork("one", 1);
    assert_eq!(e.set_artwork_if_current(e.stamp(), asset.clone()), Ok(e.revision()));
    let first = oracle(&mut c, &e, &s).unwrap();
    let mut recipe = asset.recipe().clone();
    recipe.label = "two".into();
    recipe.original_included = false;
    let changed = std::sync::Arc::new(
        dashboard_config_tools::project::Artwork::new(asset.converted_arc(), recipe, None).unwrap(),
    );
    assert_eq!(e.set_artwork_if_current(e.stamp(), changed), Ok(e.revision()));
    assert_ne!(oracle(&mut c, &e, &s), Some(first.clone()));
    assert_eq!(e.undo(), Ok(e.revision()));
    assert_eq!(oracle(&mut c, &e, &s), Some(first.clone()));
    assert_eq!(
        e.set_artwork_if_current(e.stamp(), fixture::artwork("one", 2)),
        Ok(e.revision())
    );
    assert_ne!(oracle(&mut c, &e, &s), Some(first));
    assert!(e.startup_artwork().unwrap().original().is_none());
    let mut pixels = asset.converted().to_vec();
    pixels[112] ^= 1;
    let crc = dashboard_config::startup_asset::crc32(&pixels[112..112 + 153600]);
    pixels[44..48].copy_from_slice(&crc.to_le_bytes());
    let crc = dashboard_config::startup_asset::asset_crc32(&pixels).unwrap();
    pixels[28..32].copy_from_slice(&crc.to_le_bytes());
    let mut recipe = asset.recipe().clone();
    recipe.asset_sha256 = dashboard_config_tools::project::digest(&pixels);
    recipe.original_included = false;
    let changed =
        std::sync::Arc::new(dashboard_config_tools::project::Artwork::new(pixels.into(), recipe, None).unwrap());
    assert_eq!(e.set_artwork_if_current(e.stamp(), changed), Ok(e.revision()));
    assert!(oracle(&mut c, &e, &s).is_some());
    let saved = e
        .export_project(dashboard_config_tools::project::ExportMode::ConvertedOnly)
        .unwrap();
    let token = e.begin_import().unwrap();
    assert_eq!(e.complete_project_import(token, &saved), Ok(e.revision()));
    assert!(oracle(&mut c, &e, &s).is_some());
    Ok(())
}
