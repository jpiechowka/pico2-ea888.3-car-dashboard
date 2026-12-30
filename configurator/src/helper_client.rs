//! Bounded browser-side job history. Capabilities stay outside diagnostic state.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_config_tools::project::Project;
//! use dashboard_configurator::build_flash::BuildSelection;
//! use dashboard_configurator::editor::Editor;
//! use dashboard_configurator::helper_client::PreparedBuild;
//! let initial = Editor::try_default();
//! assert!(initial.is_ok(), "default editor admitted");
//! if let Ok(editor) = initial {
//!     assert_eq!(editor.revision().get(), 0, "fresh editor");
//!     let selection = BuildSelection::default();
//!     let result = PreparedBuild::capture(&editor, &selection, 3);
//!     assert!(result.is_ok(), "accepted default project");
//!     if let Ok(build) = result {
//!         let decoded = Project::decode(PreparedBuild::bytes(&build));
//!         assert!(
//!             decoded.is_ok_and(|project| project.artwork().is_none()),
//!             "default upload omits originals"
//!         );
//!     }
//! }
//! ```
use alloc::collections::VecDeque;
use core::fmt;

use dashboard_config_tools::project::ExportMode;
use dashboard_config_tools::sha256_hex;
use dashboard_helper_protocol::{
    BuildOptions,
    Event,
    EventBatch,
    JobSummary,
    PROTOCOL_VERSION,
    ProjectBuildRequest,
    ProjectUploadResponse,
    SessionId,
    Text,
    Wire as _,
};
use serde::Deserialize;

use crate::build_flash::BuildSelection;
use crate::editor::{Editor, EditorStamp};

/// Content-digest caching for artifact freshness labels without build authority.
mod display_identity;
pub use display_identity::{ArtifactDisplayCache, ArtifactDisplayIdentity};

/// Explicit selected-descriptor, inspection and board-confirmation state.
mod device;
pub use self::device::DeviceSelection;
/// Bounded storage response decoding and cleanup eligibility presentation.
mod storage;
pub use self::storage::{BuildStorageView, StorageConflict};

/// Default maximum helper JSON response body in bytes.
pub const MAX_RESPONSE_BYTES: usize = 0x0004_0000;
/// Maximum retained browser event records; earlier records contribute to `omitted`.
pub const MAX_VISIBLE_EVENTS: usize = 512;

/// Frozen accepted project; originals never cross the native build boundary.
///
/// # Examples
///
/// ```rust
/// use dashboard_config_tools::project::Project;
/// use dashboard_configurator::build_flash::BuildSelection;
/// use dashboard_configurator::editor::Editor;
/// use dashboard_configurator::helper_client::PreparedBuild;
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let selection = BuildSelection::default();
///     let result = PreparedBuild::capture(&editor, &selection, 3);
///     assert!(result.is_ok(), "accepted default project");
///     if let Ok(build) = result {
///         let decoded = Project::decode(PreparedBuild::bytes(&build));
///         assert!(
///             decoded.is_ok_and(|project| project.artwork().is_none()),
///             "default upload omits originals"
///         );
///     }
/// }
/// ```
#[derive(PartialEq, Eq)]
pub struct PreparedBuild {
    /// Owner/revision stamp captured before asynchronous upload.
    stamp: EditorStamp,
    /// Editor action revision carried into the typed build request.
    revision: u64,
    /// Browser build-option generation used to reject changes during upload.
    options_revision: u64,
    /// Normalized requested profile/mode/options, captured atomically with content.
    options: BuildOptions,
    /// Converted-only project archive; original source artwork is excluded.
    bytes: Vec<u8>,
    /// Project/configuration/startup-profile/startup-asset SHA256 strings, in that order.
    hashes: [String; 4],
}

impl fmt::Debug for PreparedBuild {
    /// Write bounded state metadata for `PreparedBuild` to `f`.
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `f`.
    ///
    /// The captured options revision and project byte count are visible without hashes. See
    /// [`build_diagnostics_track_cached_content`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/state_contracts.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("PreparedBuild")
            .field("revision", &self.revision)
            .field("options_revision", &self.options_revision)
            .field("bytes_bytes", &self.bytes.len())
            .finish_non_exhaustive()
    }
}
impl PreparedBuild {
    /// Called from a freshly captured accepted project immediately before dispatch.
    /// Returns a validated flash request for matching `artifact`, `connection` and
    /// `device` acknowledgement. Invalid artifact, content/options/session mismatch
    /// or absent/wrong-session confirmation returns a diagnostic. Does not write
    /// hardware or recheck an editor after this snapshot was captured.
    ///
    /// # Errors
    ///
    /// Rejects invalid or stale artifacts and missing or foreign device acknowledgements.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_config_tools::sha256_hex;
    /// use dashboard_configurator::build_flash::BuildSelection;
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::helper_client::{Connection, DeviceSelection, PreparedBuild};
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
    ///     let result = PreparedBuild::capture(&editor, &selection, 3);
    ///     assert!(result.is_ok(), "accepted default project");
    ///     let bytes = format!(
    ///         r#"{{"protocol_version":2,"session_id":"{}","capability":"{}"}}"#,
    ///         "a".repeat(32),
    ///         "b".repeat(64)
    ///     );
    ///     let decoded = Connection::decode(bytes.as_bytes());
    ///     assert!(decoded.is_ok(), "synthetic session");
    ///     if let (Ok(summary), Ok(build), Ok(session)) = (artifact, result, decoded) {
    ///         let device = DeviceSelection::default();
    ///         assert!(
    ///             PreparedBuild::authorize_flash(&build, &summary, &session, &device).is_err(),
    ///             "stale artifact cannot authorize a write"
    ///         );
    ///     }
    /// }
    /// ```
    #[inline]
    pub fn authorize_flash(
        &self,
        artifact: &dashboard_helper_protocol::ArtifactSummary,
        connection: &Connection,
        device: &DeviceSelection,
    ) -> Result<dashboard_helper_protocol::FlashRequest, &'static str> {
        artifact.validate().map_err(|_cause| "Invalid firmware artifact")?;
        if !self.matches_artifact(artifact) || artifact.session_id != *connection.session() {
            return Err("Build this accepted project and options in the current helper session first");
        }
        let acknowledgement = device
            .acknowledgement()
            .ok_or("Inspect and explicitly confirm the selected Pico 2 W first")?;
        if acknowledgement.session_id != *connection.session() {
            return Err("Device inspection belongs to another helper session");
        }
        let request = dashboard_helper_protocol::FlashRequest {
            artifact_id: artifact.artifact_id.clone(),
            device_id: acknowledgement.device_id.clone(),
            editor_revision: artifact.editor_revision,
            project_sha256: artifact.project_sha256.clone(),
            config_sha256: artifact.config_sha256.clone(),
            expected_options: self.options,
            retry_of: None,
            board_acknowledgement: acknowledgement.clone(),
        };
        request.validate().map_err(|_cause| "Invalid flash request")?;
        Ok(request)
    }

    /// Returns whether `artifact` matches captured requested options and all four
    /// digests; does not establish session, device or source-checkout authority.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_config_tools::sha256_hex;
    /// use dashboard_configurator::build_flash::BuildSelection;
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::helper_client::PreparedBuild;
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
    ///     let result = PreparedBuild::capture(&editor, &selection, 3);
    ///     assert!(result.is_ok(), "accepted default project");
    ///     if let (Ok(summary), Ok(build)) = (artifact, result) {
    ///         assert!(
    ///             !PreparedBuild::matches_artifact(&build, &summary),
    ///             "wrong project hashes"
    ///         );
    ///     }
    /// }
    /// ```
    #[must_use = "check whether the displayed artifact is current"]
    #[inline]
    pub fn matches_artifact(
        &self,
        artifact: &dashboard_helper_protocol::ArtifactSummary,
    ) -> bool {
        display_identity::matches(&self.options, &self.hashes, artifact)
    }

    /// Display projection only; it cannot authorize upload or device operations.
    /// Returns cloned options/digests without project bytes or editor capabilities.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::build_flash::BuildSelection;
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::helper_client::{ArtifactDisplayCache, PreparedBuild};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let selection = BuildSelection::default();
    ///     let result = PreparedBuild::capture(&editor, &selection, 3);
    ///     assert!(result.is_ok(), "accepted default project");
    ///     if let Ok(build) = result {
    ///         let mut cache = ArtifactDisplayCache::default();
    ///         assert_eq!(
    ///             cache.inspect(&editor, &selection),
    ///             Ok(PreparedBuild::display_identity(&build)),
    ///             "same content and options"
    ///         );
    ///     }
    /// }
    /// ```
    #[must_use = "use this identity only for display"]
    #[inline]
    pub fn display_identity(&self) -> ArtifactDisplayIdentity { ArtifactDisplayIdentity::from_build(self) }

    /// Returns a frozen converted-only project and normalized `selection` for ready
    /// `editor`, recording `options_revision` for later stale-request rejection.
    /// Pending/invalid edits, invalid options, encoding/size/profile failures return
    /// diagnostics without changing editor or selection. Originals never enter bytes.
    ///
    /// # Errors
    ///
    /// A blocked editor, invalid options, failed packaging or an oversized upload prevents capture.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::build_flash::BuildSelection;
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::helper_client::PreparedBuild;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let selection = BuildSelection::default();
    ///     let mut custom = selection;
    ///     assert!(custom.select("custom").is_ok(), "choose manual input");
    ///     custom.cpu.set("invalid");
    ///     assert!(
    ///         PreparedBuild::capture(&editor, &custom, 0).is_err(),
    ///         "no upload for invalid input"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn capture(
        editor: &Editor,
        selection: &BuildSelection,
        options_revision: u64,
    ) -> Result<Self, &'static str> {
        let project = editor
            .accepted_project()
            .map_err(|_cause| "Finish or discard pending edits before building")?;
        let options = selection
            .normalized()
            .map_err(|_cause| "Correct build options before building")?
            .requested;
        let bytes = project
            .encode(ExportMode::ConvertedOnly)
            .map_err(|_cause| "Could not package accepted project")?;
        if bytes.len() > dashboard_helper_protocol::PROJECT_UPLOAD_BYTES {
            return Err("Project exceeds the build upload bound");
        }
        let hashes = [
            sha256_hex(&bytes),
            sha256_hex(project.dashboard_bytes()),
            sha256_hex(&project.profile().encode().ok_or("Invalid startup profile")?),
            sha256_hex(project.artwork().map_or(&[], |artwork| artwork.converted())),
        ];
        Ok(Self {
            stamp: editor.stamp(),
            revision: editor.revision().get(),
            options_revision,
            options,
            bytes,
            hashes,
        })
    }

    /// Returns the immutable converted-only archive bytes to upload to the helper.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_config_tools::project::Project;
    /// use dashboard_configurator::build_flash::BuildSelection;
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::helper_client::PreparedBuild;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let selection = BuildSelection::default();
    ///     let result = PreparedBuild::capture(&editor, &selection, 3);
    ///     assert!(result.is_ok(), "accepted default project");
    ///     if let Ok(build) = result {
    ///         assert!(
    ///             Project::decode(PreparedBuild::bytes(&build))
    ///                 .is_ok_and(|project| project.artwork().is_none()),
    ///             "default upload omits originals"
    ///         );
    ///     }
    /// }
    /// ```
    #[must_use = "upload only the converted project"]
    #[inline]
    pub fn bytes(&self) -> &[u8] { &self.bytes }

    /// Recheck immediately before dispatch; a completed upload is not permission to build stale edits.
    /// Returns a build request only when `editor` readiness/stamp, `selection`,
    /// `options_revision`, `connection` session and upload `reply` digests still
    /// match this snapshot. Otherwise returns a diagnostic and issues no request.
    ///
    /// # Errors
    ///
    /// A changed editor, options revision, session or content digest prevents build admission.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::build_flash::BuildSelection;
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::helper_client::{Connection, PreparedBuild};
    /// use dashboard_helper_protocol::{Error, ProjectId, ProjectUploadResponse, Sha256};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let selection = BuildSelection::default();
    ///     let result = PreparedBuild::capture(&editor, &selection, 3);
    ///     assert!(result.is_ok(), "accepted default project");
    ///     let bytes = format!(
    ///         r#"{{"protocol_version":2,"session_id":"{}","capability":"{}"}}"#,
    ///         "a".repeat(32),
    ///         "b".repeat(64)
    ///     );
    ///     let decoded = Connection::decode(bytes.as_bytes());
    ///     assert!(decoded.is_ok(), "synthetic session");
    ///     let synthetic = || -> Result<ProjectUploadResponse, Error> {
    ///         let hash = || Sha256::new("0".repeat(64));
    ///         Ok(ProjectUploadResponse {
    ///             session_id: dashboard_helper_protocol::SessionId::new("a".repeat(32))?,
    ///             project_id: ProjectId::new("f".repeat(32))?,
    ///             project_sha256: hash()?,
    ///             config_sha256: hash()?,
    ///             startup_profile_sha256: hash()?,
    ///             startup_asset_sha256: hash()?,
    ///         })
    ///     };
    ///     let receipt = synthetic();
    ///     assert!(receipt.is_ok(), "well-formed reply");
    ///     if let (Ok(reply), Ok(build), Ok(session)) = (receipt, result, decoded) {
    ///         assert!(
    ///             PreparedBuild::authorize(&build, &reply, &session, &editor, &selection, 3).is_err(),
    ///             "digest mismatch"
    ///         );
    ///     }
    /// }
    /// ```
    #[inline]
    pub fn authorize(
        &self,
        reply: &ProjectUploadResponse,
        connection: &Connection,
        editor: &Editor,
        selection: &BuildSelection,
        options_revision: u64,
    ) -> Result<ProjectBuildRequest, &'static str> {
        if editor.stamp() != self.stamp
            || editor.action_readiness().block.is_some()
            || options_revision != self.options_revision
            || selection
                .normalized()
                .map(|normalized| normalized.requested)
                .ok()
                .as_ref()
                != Some(&self.options)
        {
            return Err(
                "Project or build settings changed during upload. Click Build again for the current selection.",
            );
        }
        if reply.session_id != *connection.session()
            || [
                reply.project_sha256.as_str(),
                reply.config_sha256.as_str(),
                reply.startup_profile_sha256.as_str(),
                reply.startup_asset_sha256.as_str(),
            ] != self.hashes.each_ref().map(String::as_str)
        {
            return Err("Helper upload identity does not match the accepted project");
        }
        Ok(ProjectBuildRequest {
            editor_revision: self.revision,
            project_id: reply.project_id.clone(),
            project_sha256: reply.project_sha256.clone(),
            options: self.options,
            retry_of: None,
        })
    }
}

/// Returns `Ok(())` if downloaded `bytes` match validated `artifact` length and UF2
/// SHA256 within the protocol bound.
///
/// This does not independently validate ELF/UF2 structure or hardware.
///
/// # Errors
///
/// Rejects malformed metadata, length mismatches and SHA256 mismatches.
///
/// # Examples
///
/// ```rust
/// use dashboard_config_tools::sha256_hex;
/// use dashboard_configurator::helper_client::verify_artifact_download;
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
/// if let Ok(summary) = artifact {
///     assert!(
///         verify_artifact_download(&summary, &[7; 512]).is_ok(),
///         "matching digest"
///     );
///     assert!(
///         verify_artifact_download(&summary, &[8; 512]).is_err(),
///         "changed bytes"
///     );
/// }
/// ```
#[inline]
pub fn verify_artifact_download(
    artifact: &dashboard_helper_protocol::ArtifactSummary,
    bytes: &[u8],
) -> Result<(), &'static str> {
    artifact.validate().map_err(|_cause| "Invalid artifact metadata")?;
    if usize::try_from(artifact.uf2_bytes) != Ok(bytes.len()) || bytes.len() > dashboard_helper_protocol::MAX_UF2_BYTES
    {
        return Err("Artifact download length does not match its admitted metadata");
    }
    let hash = sha256_hex(bytes);
    if hash != artifact.uf2_sha256.as_str() {
        return Err("Artifact download checksum mismatch");
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
/// Strict connection response envelope; the secret is never diagnostic state.
struct ConnectReply {
    /// Wire version that must exactly match the browser protocol.
    protocol_version: u16,
    /// Distinct helper process/session identity.
    session_id: SessionId,
    /// Exactly 64 lowercase hexadecimal secret characters after decode validation.
    capability: Text<64>,
}

/// Deliberately has no Debug or serialization implementation.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::helper_client::Connection;
/// let bytes = format!(
///     r#"{{"protocol_version":2,"session_id":"{}","capability":"{}"}}"#,
///     "a".repeat(32),
///     "b".repeat(64)
/// );
/// let decoded = Connection::decode(bytes.as_bytes());
/// assert!(decoded.is_ok(), "synthetic session");
/// if let Ok(session) = decoded {
///     assert_eq!(
///         Connection::session(&session).as_str(),
///         "a".repeat(32),
///         "session identity"
///     );
///     assert_eq!(session.capability().len(), 64, "header width");
/// }
/// assert!(Connection::decode(b"{}").is_err(), "missing credentials");
/// ```
#[derive(Clone)]
pub struct Connection {
    /// Session identity used to reject stale job/device/upload responses.
    session: SessionId,
    /// Session secret; send only in the dedicated authorization header, never logs.
    capability: String,
}

impl fmt::Debug for Connection {
    /// Write the presence of an authenticated capability without disclosing session credentials to `f`.
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `f`.
    ///
    /// A live session reports credential presence without revealing its capability. See
    /// [`closed_jobs_keep_their_terminal_evidence`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/helper_client.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Connection")
            .field("has_capability", &!self.capability.is_empty())
            .finish_non_exhaustive()
    }
}
impl Connection {
    /// Returns a connection from at-most-1024 JSON `bytes`, requiring exact schema,
    /// protocol and 64 lowercase hex capability characters. Returns sanitized
    /// diagnostics on invalid input; no request is sent and no state is published.
    ///
    /// # Errors
    ///
    /// Malformed, oversized or incompatible session credentials require a fresh connection.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::helper_client::Connection;
    /// let bytes = format!(
    ///     r#"{{"protocol_version":2,"session_id":"{}","capability":"{}"}}"#,
    ///     "a".repeat(32),
    ///     "b".repeat(64)
    /// );
    /// let decoded = Connection::decode(bytes.as_bytes());
    /// assert!(decoded.is_ok(), "synthetic session");
    /// if let Ok(session) = decoded {
    ///     assert_eq!(
    ///         Connection::session(&session).as_str(),
    ///         "a".repeat(32),
    ///         "session identity"
    ///     );
    ///     assert_eq!(session.capability().len(), 64, "header width");
    /// }
    /// assert!(Connection::decode(b"{}").is_err(), "missing credentials");
    /// ```
    #[inline]
    pub fn decode(bytes: &[u8]) -> Result<Self, &'static str> {
        if bytes.len() > 1024 {
            return Err("Invalid helper connection response");
        }
        let reply: ConnectReply =
            serde_json::from_slice(bytes).map_err(|_cause| "Invalid helper connection response")?;
        let capability = reply.capability.as_str();
        if reply.protocol_version != PROTOCOL_VERSION {
            return Err("Helper protocol mismatch; restart the updated helper and refresh Studio");
        }
        if capability.len() != 64
            || !capability
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err("Incompatible helper connection response");
        }
        Ok(Self {
            session: reply.session_id,
            capability: capability.into(),
        })
    }

    /// Returns the authenticated helper-session identity used for response matching.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::helper_client::Connection;
    /// let bytes = format!(
    ///     r#"{{"protocol_version":2,"session_id":"{}","capability":"{}"}}"#,
    ///     "a".repeat(32),
    ///     "b".repeat(64)
    /// );
    /// let decoded = Connection::decode(bytes.as_bytes());
    /// assert!(decoded.is_ok(), "synthetic session");
    /// if let Ok(session) = decoded {
    ///     assert_eq!(
    ///         Connection::session(&session).as_str(),
    ///         "a".repeat(32),
    ///         "session identity"
    ///     );
    ///     assert_eq!(session.capability().len(), 64, "header width");
    /// }
    /// assert!(Connection::decode(b"{}").is_err(), "missing credentials");
    /// ```
    #[must_use = "use the current session identity"]
    #[inline]
    pub const fn session(&self) -> &SessionId { &self.session }

    /// Returns the secret request capability; callers must exclude it from diagnostics.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::helper_client::Connection;
    /// let bytes = format!(
    ///     r#"{{"protocol_version":2,"session_id":"{}","capability":"{}"}}"#,
    ///     "a".repeat(32),
    ///     "b".repeat(64)
    /// );
    /// let decoded = Connection::decode(bytes.as_bytes());
    /// assert!(decoded.is_ok(), "synthetic session");
    /// if let Ok(session) = decoded {
    ///     assert_eq!(
    ///         Connection::session(&session).as_str(),
    ///         "a".repeat(32),
    ///         "session identity"
    ///     );
    ///     assert_eq!(session.capability().len(), 64, "header width");
    /// }
    /// assert!(Connection::decode(b"{}").is_err(), "missing credentials");
    /// ```
    #[must_use = "use only for the authenticated loopback request"]
    #[inline]
    pub fn capability(&self) -> &str { &self.capability }
}

#[derive(Clone, Default)]
/// One selected job's bounded browser history and exact polling cursor.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::helper_client::JobFeed;
/// let feed = JobFeed::default();
/// assert_eq!(feed.after(), 0, "start before the first event");
/// assert!(!feed.active(), "no selected job");
/// assert!(!feed.drained(), "no closure evidence");
/// ```
pub struct JobFeed {
    /// Latest validated summary, absent before a selected job starts.
    summary: Option<JobSummary>,
    /// Up to 512 retained events in ascending sequence order.
    events: VecDeque<Event>,
    /// Saturating count omitted by helper retention gaps or local eviction.
    omitted: u64,
    /// Last consumed sequence, or the predecessor of the helper's retained window.
    after: u64,
    /// Latest producer next-sequence cursor; zero before the first event batch.
    next: u64,
}

impl fmt::Debug for JobFeed {
    /// Write bounded state metadata for `JobFeed` to `f`.
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `f`.
    ///
    /// A sealed feed reports its empty history without printing a job identity. See
    /// [`closed_jobs_keep_their_terminal_evidence`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/helper_client.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("JobFeed")
            .field("events_count", &self.events.len())
            .field("omitted", &self.omitted)
            .field("after", &self.after)
            .finish_non_exhaustive()
    }
}
impl JobFeed {
    /// Returns a reference to the latest validated job summary, or `None` before selection.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::helper_client::JobFeed;
    /// let feed = JobFeed::default();
    /// assert!(feed.summary().is_none(), "no job selected");
    /// ```
    #[must_use = "Read the captured state."]
    #[inline]
    pub const fn summary(&self) -> Option<&JobSummary> { self.summary.as_ref() }

    /// Returns a reference to the queue of up to 512 retained events in ascending sequence order.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::helper_client::JobFeed;
    /// let feed = JobFeed::default();
    /// assert!(feed.events().is_empty(), "no records yet");
    /// ```
    #[must_use = "Read the captured state."]
    #[inline]
    pub const fn events(&self) -> &VecDeque<Event> { &self.events }

    /// Returns the saturating count of gaps and local evictions.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::helper_client::JobFeed;
    /// let feed = JobFeed::default();
    /// assert_eq!(feed.omitted(), 0_u64, "no history lost");
    /// ```
    #[must_use = "Read the captured state."]
    #[inline]
    pub const fn omitted(&self) -> u64 { self.omitted }

    /// Return success after selecting a validated `summary` for `connection`.
    ///
    /// Reconnecting to the same job preserves records, gaps and the last consumed
    /// cursor. Only a different job or session starts a fresh history.
    ///
    /// # Errors
    ///
    /// Malformed, foreign or contradictory summaries leave all evidence intact.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::helper_client::{Connection, JobFeed};
    /// use dashboard_helper_protocol::{
    ///     Anomalies,
    ///     BoundedVec,
    ///     Error,
    ///     FirmwareObservation,
    ///     JobId,
    ///     JobSummary,
    ///     OperationKind,
    ///     ProbeStage,
    ///     SessionId,
    ///     StageId,
    ///     StageState,
    ///     StageSummary,
    ///     WriteOutcome,
    /// };
    /// let running = || -> Result<JobSummary, Error> {
    ///     Ok(JobSummary {
    ///         session_id: SessionId::new("f".repeat(32))?,
    ///         job_id: JobId::new("e".repeat(32))?,
    ///         operation: OperationKind::PrerequisiteCheck,
    ///         stages: BoundedVec::new(vec![StageSummary {
    ///             stage: StageId::Probe(ProbeStage::Prerequisites),
    ///             state: StageState::Running,
    ///             reason: None,
    ///             started_ms: Some(0),
    ///             ended_ms: None,
    ///             tools: BoundedVec::default(),
    ///         }])?,
    ///         cancel_requested: false,
    ///         raw_exit: None,
    ///         write_outcome: WriteOutcome::NotStarted,
    ///         artifact_id: None,
    ///         device_id: None,
    ///         retry_of: None,
    ///         terminal_cause: None,
    ///         final_next: None,
    ///         events_closed: false,
    ///         running_firmware_observed: FirmwareObservation::Unobserved,
    ///         output_incomplete: false,
    ///         output_dropped_chunks: 0,
    ///         output_dropped_bytes: 0,
    ///         anomalies: Anomalies::default(),
    ///         active_setup_step: None,
    ///     })
    /// };
    /// let summary = running();
    /// assert!(summary.is_ok(), "valid prerequisite job");
    /// let mut feed = JobFeed::default();
    /// let bytes = format!(
    ///     r#"{{"protocol_version":2,"session_id":"{}","capability":"{}"}}"#,
    ///     "a".repeat(32),
    ///     "b".repeat(64)
    /// );
    /// let decoded = Connection::decode(bytes.as_bytes());
    /// assert!(decoded.is_ok(), "synthetic session");
    /// if let (Ok(current), Ok(foreign)) = (decoded, summary) {
    ///     assert!(feed.start(&current, foreign).is_err(), "another session");
    ///     assert!(!feed.active(), "no job admitted");
    /// }
    /// ```
    #[inline]
    pub fn start(
        &mut self,
        connection: &Connection,
        summary: JobSummary,
    ) -> Result<(), &'static str> {
        summary.validate().map_err(|_cause| "Invalid helper job")?;
        if summary.session_id != *connection.session() {
            return Err("Helper session changed; reconnect");
        }
        if self
            .summary
            .as_ref()
            .is_some_and(|job| job.session_id == summary.session_id && job.job_id == summary.job_id)
        {
            self.check_update(&summary)?;
            self.summary = Some(summary);
            return Ok(());
        }
        *self = Self {
            summary: Some(summary),
            ..Self::default()
        };
        Ok(())
    }

    /// Returns the exclusive sequence cursor for the next polling request.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::helper_client::JobFeed;
    /// let feed = JobFeed::default();
    /// assert_eq!(feed.after(), 0, "start before the first event");
    /// assert!(!feed.active(), "no selected job");
    /// assert!(!feed.drained(), "no closure evidence");
    /// ```
    #[must_use = "request events after this cursor"]
    #[inline]
    pub const fn after(&self) -> u64 { self.after }

    /// Return success after retaining the active job's validated cancellation receipt without changing its cursor.
    ///
    /// # Errors
    /// Reject malformed, unsolicited, foreign, closed or unacknowledged `receipt` values
    /// without changing the feed. The helper issues this receipt under its worker lock.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::helper_client::JobFeed;
    /// use dashboard_helper_protocol::JobSummary;
    /// let reply = serde_json::json!({
    ///     "session_id": "a".repeat(32), "job_id": "b".repeat(32),
    ///     "operation": "prerequisite_check", "cancel_requested": true,
    ///     "stages": [{"stage": {"scope":"probe","name":"prerequisites"},
    ///         "state": "running", "started_ms": 0, "tools": []}],
    ///     "write_outcome":"not_started", "events_closed":false,
    ///     "running_firmware_observed":false, "output_incomplete":false,
    ///     "output_dropped_chunks":0, "output_dropped_bytes":0,
    ///     "anomalies":{"utc_unavailable":false,"elapsed_anomaly":false,
    ///         "counter_overflow":false,"event_sequence_exhausted":false}
    /// });
    /// let decoded = serde_json::from_value::<JobSummary>(reply);
    /// assert!(decoded.is_ok(), "complete cancellation receipt");
    /// if let Ok(receipt) = decoded {
    ///     assert!(
    ///         JobFeed::default().confirm_cancel(receipt).is_err(),
    ///         "must have an active job"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn confirm_cancel(
        &mut self,
        receipt: JobSummary,
    ) -> Result<(), &'static str> {
        receipt
            .validate()
            .map_err(|_invalid| "Invalid helper cancellation receipt")?;
        if !receipt.cancel_requested || receipt.events_closed || !self.active() {
            return Err("Cancellation was not confirmed for this job. Reconnect to check its status.");
        }
        self.check_update(&receipt)?;
        self.summary = Some(receipt);
        Ok(())
    }

    /// Return success if validated `update` is consistent with the previously selected job.
    ///
    /// Reconnection, cancellation and event pages share one history. Only accepted
    /// pages can advance the event cursor. A sealed summary is immutable.
    /// See [`reconnect_preserves_log_cursor_and_sealed_evidence`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/helper_client.rs).
    ///
    /// # Errors
    /// Reject changed identity, lost cancellation, a backward final cursor or altered terminal evidence.
    fn check_update(
        &self,
        update: &JobSummary,
    ) -> Result<(), &'static str> {
        let current = self.summary.as_ref().ok_or("No active helper job")?;
        if update.session_id != current.session_id
            || update.job_id != current.job_id
            || update.operation != current.operation
            || update.retry_of != current.retry_of
        {
            return Err("Helper job identity changed");
        }
        if current.events_closed && current != update {
            return Err("Closed helper job changed");
        }
        if current.cancel_requested && !update.cancel_requested {
            return Err("Helper cancellation acknowledgement changed");
        }
        if update.final_next.is_some_and(|next| next < self.next) {
            return Err("Out-of-order helper events");
        }
        Ok(())
    }

    /// Validate and append `batch` for this selected job, returning `Ok(())` only
    /// after identity/order/closure/gap checks. Rejections preserve all state.
    /// Helper retention gaps and local 512-record eviction increment `omitted`;
    /// duplicates, backward cursors and unexplained missing records are errors.
    /// Later pages must retain the operation, any cancellation request and the entire closed job summary.
    ///
    /// # Errors
    ///
    /// Invalid, foreign, stale or noncontiguous batches leave the previous cursor and log intact.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::helper_client::JobFeed;
    /// use dashboard_helper_protocol::{
    ///     Anomalies,
    ///     BoundedVec,
    ///     Error,
    ///     EventBatch,
    ///     FirmwareObservation,
    ///     JobId,
    ///     JobSummary,
    ///     OperationKind,
    ///     ProbeStage,
    ///     SessionId,
    ///     StageId,
    ///     StageState,
    ///     StageSummary,
    ///     WriteOutcome,
    /// };
    /// let running = || -> Result<JobSummary, Error> {
    ///     Ok(JobSummary {
    ///         session_id: SessionId::new("f".repeat(32))?,
    ///         job_id: JobId::new("e".repeat(32))?,
    ///         operation: OperationKind::PrerequisiteCheck,
    ///         stages: BoundedVec::new(vec![StageSummary {
    ///             stage: StageId::Probe(ProbeStage::Prerequisites),
    ///             state: StageState::Running,
    ///             reason: None,
    ///             started_ms: Some(0),
    ///             ended_ms: None,
    ///             tools: BoundedVec::default(),
    ///         }])?,
    ///         cancel_requested: false,
    ///         raw_exit: None,
    ///         write_outcome: WriteOutcome::NotStarted,
    ///         artifact_id: None,
    ///         device_id: None,
    ///         retry_of: None,
    ///         terminal_cause: None,
    ///         final_next: None,
    ///         events_closed: false,
    ///         running_firmware_observed: FirmwareObservation::Unobserved,
    ///         output_incomplete: false,
    ///         output_dropped_chunks: 0,
    ///         output_dropped_bytes: 0,
    ///         anomalies: Anomalies::default(),
    ///         active_setup_step: None,
    ///     })
    /// };
    /// let summary = running();
    /// assert!(summary.is_ok(), "valid prerequisite job");
    /// let mut feed = JobFeed::default();
    /// if let Ok(job) = summary {
    ///     let batch = EventBatch {
    ///         session_id: job.session_id.clone(),
    ///         job_id: job.job_id.clone(),
    ///         oldest: 1,
    ///         next: 1,
    ///         dropped: 0,
    ///         records: BoundedVec::default(),
    ///         summary: job,
    ///     };
    ///     assert!(
    ///         feed.accept(batch).is_err(),
    ///         "unsolicited events before start"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn accept(
        &mut self,
        batch: EventBatch,
    ) -> Result<(), &'static str> {
        batch.validate().map_err(|_cause| "Invalid helper event batch")?;
        // EventBatch validation already binds both envelope identities to its summary.
        self.check_update(&batch.summary)?;
        if batch.next < self.next || batch.records.iter().any(|event| event.sequence <= self.after) {
            return Err("Out-of-order helper events");
        }
        // Validation guarantees a nonzero oldest sequence, even for an empty batch.
        let prior = batch.oldest.strict_sub(1);
        let mut expected = self.after.max(prior).saturating_add(1);
        for event in batch.records.iter() {
            if event.sequence != expected {
                return Err("Missing helper events without a retention gap");
            }
            expected = expected.saturating_add(1);
        }
        if batch.records.is_empty() && expected < batch.next {
            return Err("Empty helper batch before pending events");
        }
        if prior > self.after {
            self.omitted = self.omitted.saturating_add(prior.strict_sub(self.after));
            self.after = prior;
        }
        for event in batch.records.iter() {
            self.after = event.sequence;
            if self.events.len() == MAX_VISIBLE_EVENTS && self.events.pop_front().is_some() {
                self.omitted = self.omitted.saturating_add(1);
            }
            self.events.push_back(event.clone());
        }
        self.next = batch.next;
        self.summary = Some(batch.summary);
        Ok(())
    }

    /// Returns true only after a closed job's nonzero final producer cursor is drained.
    /// A terminal-looking summary alone is insufficient before final batch admission.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::helper_client::JobFeed;
    /// let feed = JobFeed::default();
    /// assert_eq!(feed.after(), 0, "start before the first event");
    /// assert!(!feed.active(), "no selected job");
    /// assert!(!feed.drained(), "no closure evidence");
    /// ```
    #[must_use = "check whether polling can stop"]
    #[inline]
    pub fn drained(&self) -> bool {
        self.summary.as_ref().is_some_and(|job| {
            job.events_closed
                && job.final_next == Some(self.next)
                && self.next != 0
                && self.after.saturating_add(1) >= self.next
        })
    }

    /// Returns whether a selected job's event stream remains open.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::helper_client::JobFeed;
    /// let feed = JobFeed::default();
    /// assert_eq!(feed.after(), 0, "start before the first event");
    /// assert!(!feed.active(), "no selected job");
    /// assert!(!feed.drained(), "no closure evidence");
    /// ```
    #[must_use = "check whether the job is open"]
    #[inline]
    pub fn active(&self) -> bool { self.summary.as_ref().is_some_and(|job| !job.events_closed) }
}

/// The native cache's explicit not-run response is not a completed zero-check report.
///
/// Returns a presentation summary of `report`, counting passed/attention statuses.
/// Missing check rows produce zero counts; this helper does not validate/admit tools.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::helper_client::prerequisite_summary;
/// use serde_json::json;
/// let report=json!({"checks":[{"status":"passed"},{"status":"missing"}]});
/// let text=prerequisite_summary(&report);
/// assert!(text.contains("1 installed checks passed"),"one pass");
/// assert!(text.contains("1 need attention"),"one missing tool");
/// ```
#[must_use = "display the bounded prerequisite counts"]
#[inline]
pub fn prerequisite_summary(report: &serde_json::Value) -> String {
    if report["reason"] == "Check not run" {
        return "Not checked in this helper session. Choose Check prerequisites to inspect installed tool versions."
            .into();
    }
    let rows = report["checks"].as_array();
    let passed = rows
        .into_iter()
        .flatten()
        .filter(|row| row["status"] == "passed")
        .count();
    let missing = rows
        .into_iter()
        .flatten()
        .filter(|row| row["status"] != "passed" && row["status"] != "not_checked")
        .count();
    format!(
        "{passed} installed checks passed · {missing} need attention. Compilation and device programming are checked \
         separately."
    )
}

#[cfg(test)]
mod tests {
    //! Offline identity, cancellation and authorization checks, without a network or device.
    use dashboard_helper_protocol::{
        Anomalies,
        BootselFacts,
        BoundedVec,
        DeviceCapacity,
        DeviceCapacityState,
        DeviceId,
        DeviceInspection,
        DeviceStatus,
        DeviceSummary,
        FirmwareObservation,
        JobId,
        OperationKind,
        ProbeStage,
        Sha256,
        StageId,
        StageState,
        StageSummary,
        TerminalCause,
        WriteOutcome,
    };

    use super::{Connection, DeviceSelection, EventBatch, JobFeed, JobSummary, Text, sha256_hex};
    use crate::fixture_checks::{Checked as _, check, check_eq};

    /// Returns a synthetic protocol-2 connection. These values never leave the unit test.
    ///
    /// # Errors
    /// Return a schema or credential-shape error.
    ///
    /// A valid session starts a feed but cannot change a closed job. See
    /// [`closed_jobs_keep_their_terminal_evidence`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/helper_client.rs).
    fn connection() -> Result<Connection, String> {
        let body = format!(
            r#"{{"protocol_version":2,"session_id":"{}","capability":"{}"}}"#,
            "a".repeat(32),
            "b".repeat(64)
        );
        Connection::decode(body.as_bytes()).checked()
    }

    /// Returns a coherent successful prerequisite observation from `session` with zero events.
    ///
    /// # Errors
    /// Return malformed job identity or stage bounds.
    ///
    /// A later failure cannot overwrite the success. See
    /// [`closed_jobs_keep_their_terminal_evidence`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/helper_client.rs).
    fn closed(session: &Connection) -> Result<JobSummary, String> {
        Ok(JobSummary {
            session_id: session.session().clone(),
            job_id: JobId::new("e".repeat(32)).checked()?,
            operation: OperationKind::PrerequisiteCheck,
            stages: BoundedVec::new(vec![StageSummary {
                stage: StageId::Probe(ProbeStage::Prerequisites),
                state: StageState::Succeeded,
                reason: None,
                started_ms: Some(0),
                ended_ms: Some(12),
                tools: BoundedVec::default(),
            }])
            .checked()?,
            cancel_requested: false,
            raw_exit: None,
            write_outcome: WriteOutcome::NotStarted,
            artifact_id: None,
            device_id: None,
            retry_of: None,
            terminal_cause: Some(TerminalCause::Succeeded),
            final_next: Some(1),
            events_closed: true,
            running_firmware_observed: FirmwareObservation::Unobserved,
            output_incomplete: false,
            output_dropped_chunks: 0,
            output_dropped_bytes: 0,
            anomalies: Anomalies::default(),
            active_setup_step: None,
        })
    }

    /// Returns unit when a contradictory terminal batch is rejected without changing the prior summary.
    ///
    /// # Errors
    /// Return invalid fixture data, erroneous admission or loss of the successful result.
    #[test]
    fn closed_jobs_keep_their_terminal_evidence() -> Result<(), String> {
        use dashboard_helper_protocol::Wire as _;
        let session = connection()?;
        let original = closed(&session)?;
        let mut feed = JobFeed::default();
        feed.start(&session, original.clone()).checked()?;
        let session_debug = format!("{session:?}");
        let feed_debug = format!("{feed:?}");
        check!(session_debug.contains("has_capability: true"));
        check!(!session_debug.contains(session.capability()));
        check!(feed_debug.contains("events_count: 0"));
        check!(!feed_debug.contains(original.job_id.as_str()));
        let batch = EventBatch {
            session_id: original.session_id.clone(),
            job_id: original.job_id.clone(),
            oldest: 1,
            next: 1,
            dropped: 0,
            records: BoundedVec::default(),
            summary: original.clone(),
        };
        feed.accept(batch.clone()).checked()?;
        check!(feed.drained());
        let mut altered = batch.clone();
        altered.summary.terminal_cause = Some(TerminalCause::Failed);
        altered.validate().checked()?;
        check!(feed.accept(altered).is_err(), "immutable terminal cause");
        let mut changed_evidence = batch.clone();
        changed_evidence.summary.output_incomplete = true;
        changed_evidence.summary.output_dropped_chunks = 1;
        changed_evidence.validate().checked()?;
        check!(
            feed.accept(changed_evidence).is_err(),
            "sealed output evidence is immutable"
        );
        let mut replacement = batch;
        replacement.summary.operation = OperationKind::DeviceScan;
        let mut stages = replacement.summary.stages.into_vec();
        stages.first_mut().checked()?.stage = StageId::Probe(ProbeStage::DeviceDetection);
        replacement.summary.stages = BoundedVec::new(stages).checked()?;
        replacement.validate().checked()?;
        check!(feed.accept(replacement).is_err(), "same job cannot switch operation");
        check_eq!(feed.summary, Some(original));
        check!(feed.drained());
        Ok(())
    }

    /// Returns a synthetic descriptor with the given `serial` and no capacity authority.
    ///
    /// # Errors
    /// Return malformed fixture text or identity.
    ///
    /// Unsupported serial syntax prevents selection. See
    /// [`unsupported_serial_never_retains_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/helper_client.rs).
    fn descriptor(serial: &str) -> Result<DeviceSummary, String> {
        Ok(DeviceSummary {
            device_id: DeviceId::new("d".repeat(32)).checked()?,
            descriptor_sha256: Sha256::new("e".repeat(64)).checked()?,
            vid: 0x2E8A,
            pid: 0x000F,
            serial: Some(Text::new(serial).checked()?),
            product: None,
            status: DeviceStatus::DescriptorOnly,
            reason: Text::new("observed").checked()?,
            capacity: DeviceCapacity {
                state: DeviceCapacityState::Unverified,
                bytes: None,
                provenance: None,
            },
            flash_ready: false,
        })
    }

    /// Returns unit when unsupported selectors retire the previous selection.
    ///
    /// # Errors
    /// Return invalid fixtures or incorrect selector admission.
    #[test]
    fn unsupported_serial_never_retains_selection() -> Result<(), String> {
        let mut state = DeviceSelection::default();
        for serial in ["-bad", "bad\nname", "\u{e9}", ""] {
            state.select(descriptor("two words")?).checked()?;
            let metadata = format!("{state:?}");
            check!(metadata.contains("has_selected: true"));
            check!(!metadata.contains("two words"));
            check!(state.select(descriptor(serial)?).is_err(), "unsupported serial");
            check!(state.selected().is_none());
            check!(format!("{state:?}").contains("has_selected: false"));
        }
        Ok(())
    }

    /// Returns unit when contradictory capacity remains observable without board consent.
    ///
    /// # Errors
    /// Return fixture, binding or acknowledgement failures.
    #[test]
    fn estimate_cannot_override_board_contract() -> Result<(), String> {
        let session = connection()?;
        let mut state = DeviceSelection::default();
        let device = descriptor("selector")?;
        state.select(device.clone()).checked()?;
        for size in [
            None,
            Some(0x0020_0000),
            Some(0x0040_0000),
            Some(0x0040_0001),
            Some(0x0080_0000),
        ] {
            let facts = BootselFacts {
                revision: Text::new("A3").checked()?,
                chip_id: Text::new("0x0123456789abcdef").checked()?,
                boot_random: Text::new("00000001:00000002:00000003:00000004").checked()?,
                available_cpus: Text::new("ARM").checked()?,
                secure_boot: false,
                debug_enabled: true,
                secure_debug_enabled: true,
                unpartitioned_families: Text::new("rp2350-arm-s").checked()?,
                flash_size_estimate: size,
            };
            let report = DeviceInspection {
                session_id: session.session().clone(),
                device_id: device.device_id.clone(),
                descriptor_sha256: device.descriptor_sha256.clone(),
                complete: true,
                information_sha256: Some(Sha256::new(sha256_hex(&serde_json::to_vec(&facts).checked()?)).checked()?),
                facts: Some(facts),
                reason: Text::new("inspected").checked()?,
                capacity: device.capacity,
                flash_ready: false,
            };
            state.accept(&session, report.clone()).checked()?;
            check!(state.acknowledgement().is_none());
            let compatible = size.is_none_or(|bytes| bytes <= 0x0040_0000);
            check_eq!(state.acknowledge(true).is_ok(), compatible, "estimate {size:?}");
            check_eq!(state.acknowledgement().is_some(), compatible);
            check_eq!(state.inspection(), Some(&report));
            state.acknowledge(false).checked()?;
            check!(state.acknowledgement().is_none());
        }
        Ok(())
    }

    /// Returns unit when the largest possible retention gap is exact and zero cannot move the cursor.
    ///
    /// # Errors
    /// Return unexpected cursor movement or lost event accounting.
    #[test]
    fn terminal_cursor_boundaries() -> Result<(), String> {
        let session = connection()?;
        let mut initial = closed(&session)?;
        initial.final_next = Some(u64::MAX);
        let mut feed = JobFeed::default();
        feed.start(&session, initial.clone()).checked()?;
        let mut batch = EventBatch {
            session_id: initial.session_id.clone(),
            job_id: initial.job_id.clone(),
            oldest: u64::MAX,
            next: u64::MAX,
            dropped: u64::MAX.strict_sub(1),
            records: BoundedVec::default(),
            summary: initial,
        };
        feed.accept(batch.clone()).checked()?;
        check_eq!(feed.omitted, u64::MAX.strict_sub(1));
        check!(feed.drained());
        batch.oldest = 0;
        check!(feed.accept(batch).is_err());
        check_eq!(feed.after(), u64::MAX.strict_sub(1));
        Ok(())
    }
}
