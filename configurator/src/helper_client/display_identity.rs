//! Memoized display facts, never a captured build or device authorization.
use core::fmt;

use dashboard_config::startup::StartupProfile;
use dashboard_helper_protocol::ArtifactSummary;

use super::{BuildOptions, BuildSelection, Editor, PreparedBuild};
use crate::editor::AcceptedConfigKey;

#[derive(Clone, Debug, PartialEq, Eq)]
/// Content/options comparison used to label an artifact current or stale in the UI.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::build_flash::BuildSelection;
/// use dashboard_configurator::editor::Editor;
/// use dashboard_configurator::helper_client::{ArtifactDisplayCache, ArtifactDisplayIdentity};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let selection = BuildSelection::default();
///     let mut cache = ArtifactDisplayCache::default();
///     let identity = cache.inspect(&editor, &selection);
///     assert!(identity.is_ok(), "accepted default content");
///     if let Ok(current) = identity {
///         let cloned = ArtifactDisplayIdentity::clone(&current);
///         assert_eq!(
///             cache.inspect(&editor, &selection),
///             Ok(cloned),
///             "repeat inspection"
///         );
///     }
///     let mut invalid = selection;
///     assert!(invalid.select("custom").is_ok(), "custom selected");
///     invalid.cpu.set("x");
///     assert!(
///         cache.inspect(&editor, &invalid).is_err(),
///         "recheck clock syntax"
///     );
/// }
/// ```
pub struct ArtifactDisplayIdentity {
    /// Normalized requested build options; not a captured build request.
    options: BuildOptions,
    /// Project, configuration, startup-profile and startup-asset SHA256 strings, in order.
    hashes: [String; 4],
}
impl ArtifactDisplayIdentity {
    /// Returns the options and four display hashes from `build` without retaining upload bytes.
    ///
    /// A replaced startup asset hash makes the displayed artifact stale.
    /// See [`display_identity_follows_converted_bytes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/helper_client/display_identity.rs).
    pub(super) fn from_build(build: &PreparedBuild) -> Self {
        Self {
            options: build.options,
            hashes: build.hashes.clone(),
        }
    }

    /// Returns whether `artifact` matches these options and four content digests.
    /// Does not check helper session, source revision, device or flash authorization.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_config_tools::sha256_hex;
    /// use dashboard_configurator::build_flash::BuildSelection;
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::helper_client::{ArtifactDisplayCache, ArtifactDisplayIdentity};
    /// use dashboard_helper_protocol::{
    ///     ArtifactId,
    ///     ArtifactSummary,
    ///     BuildOptions,
    ///     Error,
    ///     SessionId,
    ///     Sha256,
    ///     normalize,
    /// };
    /// let metadata = || -> Result<ArtifactSummary, Error> {
    ///     let hash = || Sha256::new("0".repeat(64));
    ///     Ok(ArtifactSummary {
    ///         artifact_id: ArtifactId::new("1".repeat(64))?,
    ///         session_id: SessionId::new("a".repeat(32))?,
    ///         editor_revision: 0,
    ///         project_sha256: hash()?,
    ///         config_sha256: hash()?,
    ///         startup_profile_sha256: hash()?,
    ///         startup_asset_sha256: hash()?,
    ///         source_sha256: hash()?,
    ///         elf_sha256: hash()?,
    ///         uf2_sha256: Sha256::new(sha256_hex(&[7; 512]))?,
    ///         converter_sha256: hash()?,
    ///         options: normalize(&BuildOptions::default())?,
    ///         uf2_bytes: 512,
    ///         hardware_qualified: false,
    ///         flash_ready: false,
    ///     })
    /// };
    /// let artifact = metadata();
    /// assert!(artifact.is_ok(), "synthetic metadata");
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let selection = BuildSelection::default();
    ///     let mut cache = ArtifactDisplayCache::default();
    ///     let identity = cache.inspect(&editor, &selection);
    ///     assert!(identity.is_ok(), "default project");
    ///     if let (Ok(summary), Ok(current)) = (artifact, identity) {
    ///         assert!(
    ///             !ArtifactDisplayIdentity::matches_artifact(&current, &summary),
    ///             "wrong project hashes"
    ///         );
    ///     }
    /// }
    /// ```
    #[must_use = "check whether the displayed artifact is current"]
    #[inline]
    pub fn matches_artifact(
        &self,
        artifact: &ArtifactSummary,
    ) -> bool {
        matches(&self.options, &self.hashes, artifact)
    }
}

#[derive(PartialEq, Eq)]
/// Accepted-content cache key, independent of selection-only UI changes/build options.
struct ContentKey {
    /// Owning editor and accepted configuration lineage.
    config: AcceptedConfigKey,
    /// Accepted startup behavior, included even if configuration itself is unchanged.
    profile: StartupProfile,
    /// Accepted converted-artwork hash, or absent when no artwork is attached.
    artwork: Option<[u8; 32]>,
}

/// Retains only the last display digests: no payload, original pin, or session capability.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::build_flash::BuildSelection;
/// use dashboard_configurator::editor::Editor;
/// use dashboard_configurator::helper_client::{ArtifactDisplayCache, ArtifactDisplayIdentity};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let selection = BuildSelection::default();
///     let mut cache = ArtifactDisplayCache::default();
///     let identity = cache.inspect(&editor, &selection);
///     assert!(identity.is_ok(), "accepted default content");
///     if let Ok(current) = identity {
///         let cloned = ArtifactDisplayIdentity::clone(&current);
///         assert_eq!(
///             cache.inspect(&editor, &selection),
///             Ok(cloned),
///             "repeat inspection"
///         );
///     }
///     let mut invalid = selection;
///     assert!(invalid.select("custom").is_ok(), "custom selected");
///     invalid.cpu.set("x");
///     assert!(
///         cache.inspect(&editor, &invalid).is_err(),
///         "recheck clock syntax"
///     );
/// }
/// ```
#[derive(Default)]
pub struct ArtifactDisplayCache {
    /// Most recent accepted-content identity and ordered digests; no payload is retained.
    content: Option<(ContentKey, [String; 4])>,
}

impl fmt::Debug for ArtifactDisplayCache {
    /// Write bounded state metadata for `ArtifactDisplayCache` to `f`.
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `f`.
    ///
    /// A verified display identity changes the content presence indicator. See
    /// [`build_diagnostics_track_cached_content`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/state_contracts.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("ArtifactDisplayCache")
            .field("has_content", &self.content.is_some())
            .finish_non_exhaustive()
    }
}
impl ArtifactDisplayCache {
    /// Returns display identity for `editor` and normalized `selection`, reusing
    /// digests only when accepted content matches. Readiness/options/capture failures
    /// return diagnostics without replacing cached content. Every call rechecks
    /// pending edits even when its content hash would otherwise be cached.
    ///
    /// # Errors
    ///
    /// Pending edits, invalid build options or packaging failures leave the previous cached digests intact.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::build_flash::BuildSelection;
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::helper_client::{ArtifactDisplayCache, ArtifactDisplayIdentity};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let selection = BuildSelection::default();
    ///     let mut cache = ArtifactDisplayCache::default();
    ///     let identity = cache.inspect(&editor, &selection);
    ///     assert!(identity.is_ok(), "accepted default content");
    ///     if let Ok(current) = identity {
    ///         let cloned = ArtifactDisplayIdentity::clone(&current);
    ///         assert_eq!(
    ///             cache.inspect(&editor, &selection),
    ///             Ok(cloned),
    ///             "repeat inspection"
    ///         );
    ///     }
    ///     let mut invalid = selection;
    ///     assert!(invalid.select("custom").is_ok(), "custom selected");
    ///     invalid.cpu.set("x");
    ///     assert!(
    ///         cache.inspect(&editor, &invalid).is_err(),
    ///         "recheck clock syntax"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn inspect(
        &mut self,
        editor: &Editor,
        selection: &BuildSelection,
    ) -> Result<ArtifactDisplayIdentity, &'static str> {
        // JSON/pointer/import readiness can change without accepted content publication.
        if editor.action_readiness().block.is_some() {
            return Err("Finish or discard pending edits before building");
        }
        let options = selection
            .normalized()
            .map_err(|_cause| "Correct build options before building")?
            .requested;
        let key = ContentKey {
            config: editor.accepted_config_key(),
            profile: editor.startup_profile(),
            artwork: editor.startup_artwork().map(|art| art.identity()),
        };
        if let Some(cached) = self.content.as_ref()
            && cached.0 == key
        {
            return Ok(ArtifactDisplayIdentity {
                options,
                hashes: cached.1.clone(),
            });
        }
        let fresh = PreparedBuild::capture(editor, selection, 0)?;
        let identity = fresh.display_identity();
        self.content = Some((key, fresh.hashes));
        Ok(identity)
    }
}

/// Returns whether `artifact` has requested `options` and ordered `hashes`
/// (project/configuration/startup-profile/startup-asset); performs no authorization.
///
/// A replaced startup asset hash makes the displayed artifact stale.
/// See [`display_identity_follows_converted_bytes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/helper_client/display_identity.rs).
pub(super) fn matches(
    options: &BuildOptions,
    hashes: &[String; 4],
    artifact: &ArtifactSummary,
) -> bool {
    artifact.options.requested == *options
        && [
            artifact.project_sha256.as_str(),
            artifact.config_sha256.as_str(),
            artifact.startup_profile_sha256.as_str(),
            artifact.startup_asset_sha256.as_str(),
        ] == hashes.each_ref().map(String::as_str)
}

#[cfg(test)]
/// Cache-key ownership and allocation-retention regressions.
mod tests {
    use super::*;
    use crate::editor::Selection;
    use crate::fixture_checks::{Checked as _, check, check_eq};
    #[test]
    /// Assert selection/options reuse digest allocations, while a new editor replaces lineage.
    /// Returns unit when cached hashes survive selection changes and refresh for another owner.
    ///
    /// # Errors
    /// Return an invalid fixture, unexpected reallocation or stale content identity.
    fn hits_retain_digest_allocations_but_new_owner_changes_key() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let mut selection = BuildSelection::default();
        let mut cache = ArtifactDisplayCache::default();
        let initial = cache.inspect(&editor, &selection).checked()?;
        let ptr = cache.content.as_ref().checked()?.1.first().checked()?.as_ptr();
        check_eq!(
            editor
                .select(Selection {
                    view: 1,
                    widget: Some(editor.preview().config().widgets.first().checked()?.id),
                })
                .checked()?,
            editor.revision()
        );
        selection.options.full_frame = true.into();
        let changed = cache.inspect(&editor, &selection).checked()?;
        check_eq!(initial.hashes, changed.hashes);
        check!(initial.options != changed.options);
        check_eq!(cache.content.as_ref().checked()?.1.first().checked()?.as_ptr(), ptr);
        let old = cache.content.as_ref().checked()?.0.config;
        let replacement = Editor::try_default().checked()?;
        check_eq!(cache.inspect(&replacement, &selection).checked()?, changed);
        check!(cache.content.as_ref().checked()?.0.config != old);
        Ok(())
    }

    /// Returns unit when the four frozen digests agree and a replaced artwork hash marks the result stale.
    ///
    /// # Errors
    /// Return missing synthetic identities or incorrect content equivalence.
    #[test]
    fn display_identity_follows_converted_bytes() -> Result<(), String> {
        use dashboard_helper_protocol::{ArtifactId, SessionId, Sha256};
        let editor = Editor::try_default().checked()?;
        let selection = BuildSelection::default();
        let prepared = PreparedBuild::capture(&editor, &selection, 0).checked()?;
        let display = prepared.display_identity();
        let [project, config, startup, artwork] = prepared.hashes.each_ref();
        let hash = Sha256::new("0".repeat(64)).checked()?;
        let mut artifact = ArtifactSummary {
            artifact_id: ArtifactId::new("1".repeat(64)).checked()?,
            session_id: SessionId::new("a".repeat(32)).checked()?,
            editor_revision: 0,
            project_sha256: Sha256::new(project.as_str()).checked()?,
            config_sha256: Sha256::new(config.as_str()).checked()?,
            startup_profile_sha256: Sha256::new(startup.as_str()).checked()?,
            startup_asset_sha256: Sha256::new(artwork.as_str()).checked()?,
            source_sha256: hash.clone(),
            elf_sha256: hash.clone(),
            uf2_sha256: hash.clone(),
            converter_sha256: hash.clone(),
            options: selection.normalized().checked()?,
            uf2_bytes: 512,
            hardware_qualified: false,
            flash_ready: false,
        };
        check!(display.matches_artifact(&artifact));
        check!(prepared.matches_artifact(&artifact));
        artifact.startup_asset_sha256 = hash;
        check!(!display.matches_artifact(&artifact));
        check!(!prepared.matches_artifact(&artifact));
        Ok(())
    }
}
