//! Transactional accepted project, repairable drafts and owner/revision-bound callbacks.
//!
//! Accepted bytes/history change only after shared validation; rejected candidates
//! remain inspectable. Action, accepted-project and accepted-configuration revisions
//! are distinct. Browser adapters own scheduling/storage and return original tokens.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_configurator::editor::{Editor, RawField};
//! let initial = Editor::try_default();
//! assert!(initial.is_ok(), "default editor admitted");
//! if let Ok(mut editor) = initial {
//!     assert_eq!(editor.revision().get(), 0, "fresh editor");
//!     let field = RawField::ControlHoldMilliseconds;
//!     let changed = editor.set_raw(editor.field_token(), field, "?".into());
//!     assert_eq!(changed, Ok(editor.revision()), "retain incomplete edit");
//!     assert!(editor.has_invalid_draft(), "incomplete input");
//!     assert_eq!(editor.history_len(), (0, 0), "no accepted edit");
//! }
//! ```
use alloc::collections::VecDeque;
use alloc::sync::Arc;
use core::ops::ControlFlow;
use core::sync::atomic::{AtomicUsize, Ordering};
use core::{fmt, mem};

use dashboard_config::startup::StartupProfile;
use dashboard_config::{
    BleSettings,
    Channel,
    ChannelSource,
    Color,
    ColorRole,
    Config,
    ConfigError,
    ControlMap,
    DensityReference,
    Field,
    Fuel,
    GraphRange,
    LedSettings,
    LimitMode,
    MAX_FILE_BYTES,
    MAX_JSON_BYTES,
    MAX_VIEWS,
    MAX_WIDGETS,
    Orientation,
    Placement,
    Poll,
    Route,
    Span,
    ValidatedConfig,
    ValidationError,
    ValidationLocation,
    View,
    WarningPresentation,
    Widget,
    WidgetChannel,
    decode,
    default_config,
    default_widget_for_channel,
    encode,
    from_json_bytes,
    parse_current_json_candidate,
    startup,
    to_json,
    validate,
    visit_validation,
};
use dashboard_config_tools::project::{Artwork, ExportMode, Project, ProjectError};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::appearance_presets::{
    AppearancePreview,
    AppearanceRequest,
    AppearanceScope,
    AppearanceSnapshot,
    apply_snapshot,
};
use crate::json_input::{JsonDraft, JsonPhase, ParsedCandidate};
pub use crate::json_input::{JsonDraftHandle, JsonParseToken};
use crate::orientation::repack_changed_views;
use crate::rejections::Draft;

/// Applicability checks and raw-text parsing without accepted-state publication.
mod raw;
use self::raw::{apply_widget, check_raw_available, check_raw_target};
use crate::ble::parse_address;

/// Maximum snapshots retained independently in Undo and Redo histories.
pub const HISTORY_LIMIT: usize = 32;
/// Maximum UTF-8 bytes accepted for an ordinary raw field edit.
pub const MAX_RAW_TEXT_BYTES: usize = 1024;
/// Maximum simultaneously retained raw field entries.
pub const MAX_RAW_FIELDS: usize = 64;
/// Browser selection/configuration envelope version, independent of project/config versions.
pub const SAVED_STATE_VERSION: u16 = 1;
/// Maximum serialized browser envelope bytes, shared with configuration JSON admission.
pub const MAX_SAVED_BYTES: usize = MAX_JSON_BYTES;

// A replacement Editor must never accidentally accept an earlier instance's
// callbacks, even if both happen to have the same local revision/request.
/// Nonwrapping process-local editor-owner issuer; exhaustion refuses new editors.
static NEXT_EDITOR: AtomicUsize = AtomicUsize::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Editor-local checked generation, not wall time and never restored from history.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{Editor, Revision};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(editor) = initial {
///     assert_eq!(
///         Revision::get(editor.revision()),
///         0,
///         "initial action revision"
///     );
/// }
/// ```
pub struct Revision(
    /// Monotonically issued generation; zero is initial state.
    u64,
);

impl Revision {
    /// Returns the exact generation for diagnostics/protocol transport.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, Revision};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(Revision::get(editor.revision()), 0, "before the first edit");
    /// }
    /// ```
    #[must_use = "read the revision number"]
    #[inline]
    pub const fn get(self) -> u64 { self.0 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Owner and revision cannot be supplied by a caller.
/// ```compile_fail,E0616
/// use dashboard_configurator::editor::Editor;
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let mut stamp = editor.stamp();
///     stamp.owner = 1;
/// }
/// ```
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{Editor, EditorStamp};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// let separate = Editor::try_default();
/// assert!(separate.is_ok(), "independent editor admitted");
/// if let Ok(editor) = initial
///     && let Ok(another_editor) = separate
/// {
///     assert_ne!(editor.stamp(), another_editor.stamp(), "distinct owners");
///     let own = editor.stamp();
///     assert!(
///         !EditorStamp::eq(&own, &another_editor.stamp()),
///         "independent editors"
///     );
/// }
/// ```
pub struct EditorStamp {
    /// Private editor instance identity; replacement editors never reuse it.
    owner: usize,
    /// Action revision, including rejected edits and selection changes.
    revision: Revision,
}

/// Acquisition synchronization key. Its revision changes only when accepted
/// canonical configuration changes; it is never restored from undo history.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{AcceptedConfigKey, Editor, RawField};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let key = editor.accepted_config_key();
///     let field = RawField::ControlHoldMilliseconds;
///     let changed = editor.set_raw(editor.field_token(), field, "?".into());
///     assert_eq!(changed, Ok(editor.revision()), "retain incomplete edit");
///     assert!(
///         AcceptedConfigKey::eq(&editor.accepted_config_key(), &key),
///         "failed edit does not replace accepted proof"
///     );
/// }
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AcceptedConfigKey {
    /// Owning editor identity, preventing cache/acquisition reuse across replacement.
    owner: usize,
    /// Last canonical-configuration transition, independent of selection/startup changes.
    revision: Revision,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Highest-priority reason snapshot/history UI actions are presently unavailable.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{ActionBlock, Editor, RawField};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let field = RawField::ControlHoldMilliseconds;
///     let changed = editor.set_raw(editor.field_token(), field, "?".into());
///     assert_eq!(changed, Ok(editor.revision()), "retain incomplete edit");
///     assert_eq!(
///         editor.action_readiness().block,
///         Some(ActionBlock::InvalidDraft),
///         "repair first"
///     );
/// }
/// ```
pub enum ActionBlock {
    /// Raw/rejected edits or required artwork geometry repair remain unresolved.
    InvalidDraft,
    /// Changed inline JSON awaits Apply/Discard.
    JsonPending,
    /// Startup timing text awaits Apply/Discard.
    StartupPending,
    /// A pointer gesture still owns layout interaction.
    PointerActive,
    /// An asynchronous import owns a pending request.
    ImportPending,
    /// A checked revision/request counter cannot issue another identity.
    IdentityExhausted,
}

impl From<ActionBlock> for EditorError {
    /// Returns the corresponding reducer error for readiness `block`.
    ///
    /// Pending timing blocks binary export with the corresponding editor error.
    /// See [`saved_project_and_draft_barriers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
    #[inline]
    fn from(block: ActionBlock) -> Self {
        match block {
            ActionBlock::InvalidDraft => Self::InvalidDraft,
            ActionBlock::JsonPending => Self::JsonPending,
            ActionBlock::StartupPending => Self::StartupPending,
            ActionBlock::PointerActive => Self::PointerActive,
            ActionBlock::ImportPending => Self::ImportPending,
            ActionBlock::IdentityExhausted => Self::CounterExhausted,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Snapshot of action provenance and its optional current admission blocker.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{ActionReadiness, Editor};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     assert_eq!(
///         editor.action_readiness(),
///         ActionReadiness {
///             stamp: editor.stamp(),
///             block: None
///         },
///         "initially ready"
///     );
/// }
/// ```
pub struct ActionReadiness {
    /// Editor owner/action revision at inspection time.
    pub stamp: EditorStamp,
    /// `None` means presently ready; adapters still recheck immediately before action.
    pub block: Option<ActionBlock>,
}

/// A navigation capability for the exact current candidate. IDs are hints,
/// never the owner of an indexed semantic inspection target.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{Editor,InspectionTarget,InspectionOwner};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let root:Result<InspectionTarget,_>=editor.object_inspection_target(InspectionOwner::Root);
///     assert!(matches!(root,Ok(target) if editor.inspect(target).is_ok_and(|location|location.view_index.is_none())),"root location");
/// }
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InspectionTarget {
    /// Editor action identity at minting time.
    stamp: EditorStamp,
    /// JSON `(draft_epoch, text_epoch, has_candidate)` identity, if JSON is open.
    candidate_epoch: Option<(u64, u64, bool)>,
    /// Exact indexed semantic/raw/object target, never resolved by ambiguous IDs alone.
    key: InspectionKey,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Private target coordinates carried by an editor-issued inspection capability.
enum InspectionKey {
    /// Shared validation visitor's indexed location.
    Semantic(
        /// Exact schema location, including optional owner indices.
        ValidationLocation,
    ),
    /// Existing raw-entry position plus identity, preventing retargeting after reorder.
    Raw {
        /// Zero-based retained raw-input index.
        index: usize,
        /// Field expected at that index.
        field: RawField,
    },
    /// Explicit read-only object coordinates.
    Object(
        /// Indexed object requested by the inspector.
        InspectionOwner,
    ),
}

/// Requested browser inspection coordinates; only Editor can mint authority.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{Editor, InspectionOwner};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let first = editor.object_inspection_target(InspectionOwner::View { index: 0 });
///     assert_eq!(
///         first
///             .and_then(|target| editor.inspect(target))
///             .map(|view| view.view_index),
///         Ok(Some(0)),
///         "first view"
///     );
/// }
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InspectionOwner {
    /// Configuration-level controls without a view/widget owner.
    Root,
    /// View at an indexed candidate position, not its potentially duplicated ID.
    View {
        /// Zero-based view-vector position.
        index: usize,
    },
    /// Widget at an indexed candidate position.
    Widget {
        /// Zero-based widget-vector position.
        index: usize,
    },
    /// Fixed channel catalogue entry.
    Channel(
        /// Channel whose source/history settings are inspected.
        Channel,
    ),
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Checked inspection coordinates for navigation; mutation requires a separate reducer gate.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{Editor,ResolvedInspection,InspectionOwner};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let root=editor.object_inspection_target(InspectionOwner::Root);
///     let location:Result<ResolvedInspection,_>=root.and_then(|target|editor.inspect(target));
///     assert!(matches!(location,Ok(value) if value.id_lookup_unambiguous),"root is unique");
/// }
/// ```
pub struct ResolvedInspection {
    /// Indexed view owner, absent for targets without one.
    pub view_index: Option<usize>,
    /// Indexed widget owner, absent for targets without one.
    pub widget_index: Option<usize>,
    /// Fixed source-channel index, absent for targets without one.
    pub channel_index: Option<usize>,
    /// Shared semantic field when targeting a validation issue.
    pub field: Option<Field>,
    /// Retained raw field when targeting existing text repair.
    pub raw_field: Option<RawField>,
    /// Exact retained raw-entry index, absent for semantic/object navigation.
    pub raw_index: Option<usize>,
    /// False for duplicate/missing widget or view ID owners. Even when true,
    /// mutation must use normal reducer admission and field capability checks.
    pub id_lookup_unambiguous: bool,
    /// Indexed JSON pointer for semantic/object targets; raw-entry targets have no path.
    pub json_path: Option<String>,
}

impl ResolvedInspection {
    /// Returns human-readable JSON/index coordinates, or `Configuration` for a root target.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor,ResolvedInspection,InspectionOwner};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let root=editor.object_inspection_target(InspectionOwner::Root);
    ///     let location=root.and_then(|target|editor.inspect(target));
    ///     assert!(matches!(location,Ok(value) if ResolvedInspection::display_location(&value)=="Configuration"),"root label");
    /// }
    /// ```
    #[must_use = "present the resolved field location"]
    #[inline]
    pub fn display_location(&self) -> String {
        let mut parts = Vec::new();
        if let Some(path) = self.json_path.as_deref().filter(|path| !path.is_empty()) {
            parts.push(format!("JSON path {path}"));
        }
        if let Some(index) = self.view_index {
            parts.push(format!("view index {index}"));
        }
        if let Some(index) = self.widget_index {
            parts.push(format!("widget index {index}"));
        }
        if let Some(index) = self.channel_index {
            parts.push(format!("channel index {index}"));
        }
        if let Some(index) = self.raw_index {
            parts.push(format!("raw input {index}"));
        }
        if parts.is_empty() {
            "Configuration".into()
        } else {
            parts.join(" \u{b7} ")
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Selected named view and optional widget within that view; IDs are not vector indices.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{Editor, Selection};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     assert_eq!(
///         editor.selection(),
///         Selection {
///             view: 1,
///             widget: None
///         },
///         "initial selection"
///     );
/// }
/// ```
pub struct Selection {
    /// Existing unique view ID.
    pub view: u8,
    /// Existing unique widget ID belonging to the view, or no widget selection.
    pub widget: Option<u16>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Field callback capability bound to editor instance and action revision.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{Editor, FieldToken, RawField};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let before = editor.field_token();
///     let field = RawField::ControlHoldMilliseconds;
///     let changed = editor.set_raw(editor.field_token(), field, "?".into());
///     assert_eq!(changed, Ok(editor.revision()), "retain incomplete edit");
///     assert!(
///         !FieldToken::eq(&editor.field_token(), &before),
///         "retire stale callbacks"
///     );
/// }
/// ```
pub struct FieldToken {
    /// Issuing editor identity.
    owner: usize,
    /// Action revision when the control callback was bound.
    revision: Revision,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Existing widget movement or a new library-channel placement.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{Editor, PointerTarget, PointerToken};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let token = editor.begin_pointer(7, PointerTarget::Widget(1));
///     assert_eq!(
///         token.map(PointerToken::target),
///         Ok(PointerTarget::Widget(1)),
///         "gesture owner"
///     );
/// }
/// ```
pub enum PointerTarget {
    /// Move/resize an existing widget.
    Widget(
        /// Unique widget ID, not vector index.
        u16,
    ),
    /// Add a widget using shared channel defaults.
    Library(
        /// Channel whose default widget will be inserted.
        WidgetChannel,
    ),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// One active gesture's immutable editor/request/pointer/target identity.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{Editor, PointerTarget, PointerToken};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let token = editor.begin_pointer(7, PointerTarget::Widget(1));
///     assert_eq!(
///         token.map(PointerToken::pointer_id),
///         Ok(7_i32),
///         "pointer identity"
///     );
/// }
/// ```
pub struct PointerToken {
    /// Issuing editor identity.
    owner: usize,
    /// Checked asynchronous-request sequence.
    request: u64,
    /// Action revision after any pointer-start selection.
    revision: Revision,
    /// Browser pointer ID captured at gesture start, including its signed representation.
    pointer_id: i32,
    /// Original widget/library target; later events cannot replace it.
    target: PointerTarget,
    /// View selected at gesture start, used for library insertion.
    view: u8,
}

impl PointerToken {
    /// Returns the exact captured browser pointer ID for capture/release matching.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor,PointerTarget,PointerToken};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let token=editor.begin_pointer(7,PointerTarget::Widget(1));
    ///     assert!(matches!(token,Ok(gesture) if PointerToken::pointer_id(gesture)==7_i32),"gesture binding");
    /// }
    /// ```
    #[must_use = "match the pointer event"]
    #[inline]
    pub const fn pointer_id(self) -> i32 { self.pointer_id }

    /// Returns the original gesture target without granting a fresh callback identity.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor,PointerTarget,PointerToken};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let token=editor.begin_pointer(7,PointerTarget::Widget(1));
    ///     assert!(matches!(token,Ok(gesture) if PointerToken::target(gesture)==PointerTarget::Widget(1)),"gesture binding");
    /// }
    /// ```
    #[must_use = "keep the original gesture target"]
    #[inline]
    pub const fn target(self) -> PointerTarget { self.target }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Capability for one asynchronous import; later edits or replacement retire it.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{Editor,ImportToken};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let import:Result<ImportToken,_>=editor.begin_import();
///     assert!(matches!(import,Ok(token) if editor.import_is_current(token)),"current request");
/// }
/// ```
pub struct ImportToken {
    /// Issuing editor identity.
    owner: usize,
    /// Checked import request sequence.
    request: u64,
    /// Action revision at import start.
    revision: Revision,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Explicit import codec selection; complete projects retain startup/artwork.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{Editor, EditorError, ImportFormat};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let import = editor.begin_import();
///     let result =
///         import.and_then(|token| editor.complete_import(token, ImportFormat::Json, b"{"));
///     assert!(matches!(result, Err(EditorError::Codec(_))), "invalid JSON");
/// }
/// ```
pub enum ImportFormat {
    /// Complete versioned project archive.
    Project,
    /// Dashboard JSON, with supported legacy migration through the shared codec.
    Json,
    /// Dashboard-only compact binary.
    Binary,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Prepared save identity; an old successful write can affect stored revision evidence.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{Editor,SaveToken};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let token:Result<SaveToken,_>=editor.begin_save().map(|request|request.token());
///     assert!(matches!(token,Ok(key) if editor.save_is_current(key)),"save ownership");
/// }
/// ```
pub struct SaveToken {
    /// Issuing editor identity.
    owner: usize,
    /// Checked save request sequence.
    request: u64,
    /// Action revision whose bytes were captured.
    revision: Revision,
}

/// Immutable browser-save payload whose actual storage completion must be acknowledged.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{Editor,SaveRequest};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let save=editor.begin_save();
///     assert!(matches!(save,Ok(request) if !SaveRequest::json(&request).is_empty()),"serialized state");
/// }
/// ```
pub struct SaveRequest {
    /// Original save capability checked immediately before the adapter writes.
    token: SaveToken,
    /// Bounded versioned selection/configuration envelope.
    json: String,
    /// Complete accepted project sharing immutable artwork allocations.
    project: Project,
}

impl fmt::Debug for SaveRequest {
    /// Write the JSON byte count without serializing saved settings to `f`.
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `f`.
    ///
    /// A saved view name stays out of debug output.
    /// See [`saved_project_and_draft_barriers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("SaveRequest")
            .field("json_bytes", &self.json.len())
            .finish_non_exhaustive()
    }
}

impl SaveRequest {
    /// Returns the original save capability; adapters must not refresh it after waiting.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor,SaveRequest};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let save=editor.begin_save();
    ///     assert!(matches!(save,Ok(request) if editor.save_is_current(SaveRequest::token(&request))),"frozen save request");
    /// }
    /// ```
    #[must_use = "acknowledge the exact request"]
    #[inline]
    pub const fn token(&self) -> SaveToken { self.token }

    /// Returns the exact serialized envelope bytes the adapter must write.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor,SaveRequest};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let save=editor.begin_save();
    ///     assert!(matches!(save,Ok(request) if Editor::from_saved_state(SaveRequest::json(&request).as_bytes()).is_ok_and(|saved|saved.selection()==editor.selection())),"frozen save request");
    /// }
    /// ```
    #[must_use = "persist the exact envelope bytes"]
    #[inline]
    pub fn json(&self) -> &str { &self.json }

    /// Returns the captured complete project paired with the selection envelope.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor,SaveRequest};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let save=editor.begin_save();
    ///     assert!(matches!(save,Ok(request) if SaveRequest::project(&request).profile()==editor.startup_profile()),"frozen save request");
    /// }
    /// ```
    #[must_use = "preserve the captured project"]
    #[inline]
    pub const fn project(&self) -> &Project { &self.project }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Sanitized browser persistence failure; raw exceptions stay outside the reducer.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{Editor, EditorError, StorageFailure};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let save = editor.begin_save();
///     let result = save.and_then(|request| {
///         editor.acknowledge_save(request.token(), Err(StorageFailure::Quota))
///     });
///     assert_eq!(
///         result,
///         Err(EditorError::Storage(StorageFailure::Quota)),
///         "retain storage failure"
///     );
/// }
/// ```
pub enum StorageFailure {
    /// Permission/lock/conflict policy denied the operation.
    Denied,
    /// Browser storage quota prevented completion.
    Quota,
    /// Storage unavailable or completion could not be established.
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Derived save indicator; only acknowledged actual writes can produce Saved.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{Editor, SaveStatus};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     assert_eq!(editor.save_status(), SaveStatus::Dirty, "not yet saved");
/// }
/// ```
pub enum SaveStatus {
    /// Current action revision differs from the last known stored revision.
    Dirty,
    /// Unresolved drafts or artwork mismatch block a current snapshot.
    InvalidDraft,
    /// A prepared save request is awaiting its real completion.
    Saving,
    /// Last acknowledged stored revision equals current action revision.
    Saved,
    /// The latest current save failed.
    Failed(
        /// Sanitized storage failure category.
        StorageFailure,
    ),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Raw editable widget property; quantities remain in the channel's canonical units.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{RawField, WidgetField};
/// use dashboard_configurator::field_registry::{FieldKey, Registry};
/// let field = RawField::Widget(1, WidgetField::Label);
/// assert_eq!(
///     Registry::raw_key(field),
///     FieldKey::Label,
///     "matching repair control"
/// );
/// ```
pub enum WidgetField {
    /// Widget's bounded user-visible label.
    Label,
    /// Number of decimal places in rendered numeric values.
    Decimals,
    /// Fixed history graph lower bound, available only in fixed-range mode.
    GraphMinimum,
    /// Fixed history graph upper bound, available only in fixed-range mode.
    GraphMaximum,
    /// Configured gauge lower bound in canonical channel units.
    GaugeMinimum,
    /// Configured gauge upper bound in canonical channel units.
    GaugeMaximum,
    /// One widget palette role, parsed through the shared colour parser.
    Color(
        /// Palette member being edited.
        ColorRole,
    ),
    /// Bounded warning popup text.
    WarningMessage,
    /// Primary warning trigger threshold in canonical channel units.
    WarningTrigger,
    /// Primary hysteresis clear threshold in canonical channel units.
    WarningClear,
    /// Minimum qualified load percentage for warning evaluation.
    WarningLoad,
    /// Warning blink on duration in milliseconds.
    WarningOn,
    /// Warning blink off duration in milliseconds.
    WarningOff,
    /// Display smoothing duration in milliseconds; does not delay raw warnings.
    SmoothingMilliseconds,
    /// Peak indicator hold duration in milliseconds.
    PeakHoldMilliseconds,
    /// Manual/reference value in canonical channel units.
    Reference,
    /// Existing gauge-band lower endpoint in canonical units.
    BandMinimum(
        /// Zero-based band index.
        u8,
    ),
    /// Existing gauge-band upper endpoint in canonical units.
    BandMaximum(
        /// Zero-based band index.
        u8,
    ),
    /// Existing band's bounded display label.
    BandLabel(
        /// Zero-based band index.
        u8,
    ),
    /// Existing band's colour.
    BandColor(
        /// Zero-based band index.
        u8,
    ),
    /// Upper trigger endpoint for window warning modes, in canonical units.
    WarningTriggerHigh,
    /// Upper hysteresis-clear endpoint for window modes, in canonical units.
    WarningClearHigh,
    /// Warning acknowledgement snooze duration in seconds.
    WarningSnoozeSeconds,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Raw BLE peer/timing controls; edits configure the prototype without generating traffic.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{BleField, RawField};
/// use dashboard_configurator::field_registry::{FieldKey, Registry};
/// let field = RawField::Ble(BleField::Address);
/// assert_eq!(
///     Registry::raw_key(field),
///     FieldKey::BleAddress,
///     "matching repair control"
/// );
/// ```
pub enum BleField {
    /// Colon-separated six-byte address in displayed/stored order.
    Address,
    /// Connection-attempt timeout in milliseconds.
    ConnectTimeout,
    /// Adapter response timeout in milliseconds.
    ResponseTimeout,
    /// Gap between permitted adapter requests in milliseconds.
    PollGap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Raw normal/warning RGB-pattern controls, validated by the shared configuration rules.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{LedField, RawField};
/// use dashboard_configurator::field_registry::{FieldKey, Registry};
/// let field = RawField::Led {
///     warning: true,
///     field: LedField::Period,
/// };
/// assert_eq!(
///     Registry::raw_key(field),
///     FieldKey::LedPeriod,
///     "matching repair control"
/// );
/// ```
pub enum LedField {
    /// Pattern RGB565 colour parsed from user text.
    Color,
    /// Pattern brightness percentage.
    Brightness,
    /// Pattern period in milliseconds.
    Period,
    /// Blink on-duty percentage.
    OnPercent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Fuel-assumption inputs used for derived AFR; none measures actual fuel composition.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{FuelField, RawField};
/// use dashboard_configurator::field_registry::{FieldKey, Registry};
/// let field = RawField::Fuel(FuelField::Ratio);
/// assert_eq!(
///     Registry::raw_key(field),
///     FieldKey::FuelRatio,
///     "matching repair control"
/// );
/// ```
pub enum FuelField {
    /// Explicit stoichiometric air/fuel mass ratio.
    Ratio,
    /// Declared ethanol blend percentage under the selected blend basis.
    Percent,
    /// Assumed gasoline stoichiometric air/fuel mass ratio.
    GasolineRatio,
    /// Assumed ethanol stoichiometric air/fuel mass ratio.
    EthanolRatio,
    /// Assumed gasoline density in kg/L at the declared reference temperature.
    GasolineDensity,
    /// Assumed ethanol density in kg/L at the declared reference temperature.
    EthanolDensity,
    /// Common density reference temperature in degrees Celsius.
    ReferenceCelsius,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Raw diagnostic source routing/timing controls; acceptance does not qualify ECU support.
///
/// # Examples
///
/// ```rust
/// use dashboard_config::Channel;
/// use dashboard_configurator::editor::{RawField, SourceField};
/// use dashboard_configurator::field_registry::{FieldKey, Registry};
/// let field = RawField::Source(Channel::Oil, SourceField::Response);
/// assert_eq!(
///     Registry::raw_key(field),
///     FieldKey::SourceResponse,
///     "matching repair control"
/// );
/// ```
pub enum SourceField {
    /// Physical 11-bit CAN request identifier, decimal or `0x` hexadecimal text.
    Request,
    /// Physical 11-bit CAN response identifier, decimal or `0x` hexadecimal text.
    Response,
    /// Requested polling interval in milliseconds when polling is enabled.
    PollMilliseconds,
    /// Sample freshness limit in milliseconds.
    FreshnessMilliseconds,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Stable identity for one retained raw text input, with variant-dependent applicability.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{Editor, EditorError, RawField};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let field = RawField::ControlHoldMilliseconds;
///     let changed = editor.set_raw(editor.field_token(), field, "?".into());
///     assert_eq!(changed, Ok(editor.revision()), "retain incomplete edit");
///     assert_eq!(
///         editor.draft_error(),
///         Some(EditorError::Parse(field)),
///         "parse failure"
///     );
/// }
/// ```
pub enum RawField {
    /// BLE prototype peer/timing input.
    Ble(
        /// Concrete BLE control.
        BleField,
    ),
    /// Shared channel history duration in seconds.
    HistorySeconds(
        /// Channel whose widgets share this history window.
        Channel,
    ),
    /// One property of the normal or warning RGB pattern.
    Led {
        /// True selects warning pattern, false selects normal pattern.
        warning: bool,
        /// Concrete RGB-pattern control.
        field: LedField,
    },
    /// Ordinary configurable button-hold threshold in milliseconds, excluding fixed Y recovery.
    ControlHoldMilliseconds,
    /// Name of the selected view.
    ViewName(
        /// Unique view ID.
        u8,
    ),
    /// Property of the selected or explicitly inspected widget.
    Widget(
        /// Unique widget ID.
        u16,
        /// Concrete widget property.
        WidgetField,
    ),
    /// Input supported by the current declared fuel-assumption variant.
    Fuel(
        /// Concrete assumption input.
        FuelField,
    ),
    /// One diagnostic channel source control.
    Source(
        /// Fixed channel catalogue entry.
        Channel,
        /// Concrete routing/timing property.
        SourceField,
    ),
    /// Duration of each warning page in milliseconds.
    WarningPageMilliseconds,
    /// Shared warning-overlay colour.
    WarningColor {
        /// True selects text, false selects background.
        foreground: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Original user text retained for repair until its complete candidate validates.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{Editor, RawField, RawInput};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let field = RawField::ControlHoldMilliseconds;
///     let changed = editor.set_raw(editor.field_token(), field, "?".into());
///     assert_eq!(changed, Ok(editor.revision()), "retain incomplete edit");
///     assert_eq!(
///         editor.raw_fields(),
///         &[RawInput {
///             field,
///             text: "?".into()
///         }],
///         "original text"
///     );
/// }
/// ```
pub struct RawInput {
    /// Applicable input identity in the current accepted/rejected candidate.
    pub field: RawField,
    /// At most `MAX_RAW_TEXT_BYTES` UTF-8 bytes, including incomplete/invalid syntax.
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
/// Typed reducer command; [`Editor::apply`] validates the complete resulting candidate.
/// IDs identify objects, indices identify ordering/bands, and measurements use canonical units.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{Edit, Editor, EditorError};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     assert_eq!(
///         editor.apply(Edit::DeleteView(0)),
///         Err(EditorError::MissingView(0)),
///         "unknown view"
///     );
/// }
/// ```
pub enum Edit {
    /// Change device orientation and deterministically repack affected views.
    SetOrientation(
        /// New device default including mounting flip.
        Orientation,
    ),
    /// Set/clear a named view's orientation override and repack changed geometry.
    SetViewOrientation {
        /// Unique view ID.
        id: u8,
        /// Override or `None` to inherit device orientation.
        orientation: Option<Orientation>,
    },
    /// Apply an already captured scoped appearance request atomically.
    ApplyAppearance(
        /// Snapshot and exact editor/target authority to recheck.
        AppearanceRequest,
    ),
    /// Change a channel's shared history window.
    SetHistory {
        /// Channel whose widgets share this duration.
        channel: Channel,
        /// History window length in seconds, checked by shared validation.
        seconds: u16,
    },
    /// Select reduced-motion rendering behavior.
    SetReducedMotion(
        /// Whether reduced motion is enabled.
        bool,
    ),
    /// Replace the complete RGB policy candidate.
    SetLed(
        /// Normal/warning patterns and off-screen policy.
        LedSettings,
    ),
    /// Replace BLE prototype settings without sending traffic.
    SetBle(
        /// Disabled/enabled peer/profile/timing configuration to validate.
        BleSettings,
    ),
    /// Remove a band and its raw fields, reindexing later retained band inputs.
    RemoveBand {
        /// Unique widget ID.
        id: u16,
        /// Zero-based existing band index.
        index: u8,
    },
    /// Replace control mappings; retained hold-duration text still takes precedence.
    SetControls(
        /// Complete mapping candidate checked for protected/reachable routes.
        ControlMap,
    ),
    /// Add an empty named view with a fresh ID and select it.
    AddView {
        /// New bounded display name.
        name: String,
    },
    /// Rename an existing view.
    RenameView {
        /// Unique view ID.
        id: u8,
        /// Replacement bounded display name.
        name: String,
    },
    /// Delete a nonfinal view and its widgets, repairing boot/selected view as needed.
    DeleteView(
        /// Unique view ID to remove.
        u8,
    ),
    /// Clone view settings/widgets with fresh IDs and select the new adjacent view.
    DuplicateView {
        /// Unique source view ID.
        id: u8,
        /// New bounded display name.
        name: String,
    },
    /// Move a named view within display/rotation order.
    ReorderView {
        /// Unique view ID to move.
        id: u8,
        /// Destination zero-based index in the existing view vector.
        index: usize,
    },
    /// Choose the view selected by a new device boot.
    SetBootView(
        /// Existing unique view ID.
        u8,
    ),
    /// Add a default channel widget with fresh ID and select it.
    AddWidget {
        /// Destination view ID.
        view: u8,
        /// Channel supplying shared widget defaults.
        channel: WidgetChannel,
        /// Requested grid origin/span, validated for fit/collision.
        placement: Placement,
    },
    /// Delete an existing widget, clearing selection when it was selected.
    DeleteWidget(
        /// Unique widget ID.
        u16,
    ),
    /// Clone a widget with fresh ID into a specified view/placement and select it.
    DuplicateWidget {
        /// Unique source widget ID.
        id: u16,
        /// Destination view ID.
        view: u8,
        /// New grid origin/span, validated for fit/collision.
        placement: Placement,
    },
    /// Move an existing widget, preserving its span and selecting the destination.
    MoveWidget {
        /// Unique widget ID.
        id: u16,
        /// Destination view ID.
        view: u8,
        /// Zero-based destination grid column.
        column: u8,
        /// Zero-based destination grid row.
        row: u8,
    },
    /// Change an existing widget's span at its retained grid origin.
    ResizeWidget {
        /// Unique widget ID.
        id: u16,
        /// Requested supported grid span.
        span: Span,
    },
    /// Replace grid origin/span in the widget's existing view and select it.
    PlaceWidget {
        /// Unique widget ID.
        id: u16,
        /// Full requested grid placement.
        placement: Placement,
    },
    /// Move a widget in configuration order without changing its position.
    ReorderWidget {
        /// Unique widget ID.
        id: u16,
        /// Destination zero-based index in the complete widget vector.
        index: usize,
    },
    /// Replace the widget matching the candidate's ID, preserving raw field repairs.
    UpdateWidget(
        /// Full unvalidated widget candidate.
        Widget,
    ),
    /// Change warning mode with coherent default/swap handling for its endpoints.
    SetWarningMode {
        /// Unique widget ID.
        id: u16,
        /// Requested threshold/window mode.
        mode: LimitMode,
    },
    /// Replace a diagnostic source definition without qualifying or issuing ECU requests.
    SetSource {
        /// Fixed channel catalogue entry.
        channel: Channel,
        /// Complete routing/scaling/timing candidate.
        source: ChannelSource,
    },
    /// Replace explicit fuel assumptions used for derived AFR.
    SetFuel(
        /// New model variant and its declared parameters.
        Fuel,
    ),
    /// Replace shared warning popup behavior.
    SetWarningPresentation(
        /// New warning presentation settings.
        WarningPresentation,
    ),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Reducer rejection; methods document whether a failed operation retains a repair draft.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{Editor, EditorError};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     assert_eq!(editor.undo(), Err(EditorError::NoUndo), "empty undo stack");
/// }
/// ```
pub enum EditorError {
    /// Complete project/startup/artwork admission failed.
    Project(
        /// Exact project validation/encoding failure.
        ProjectError,
    ),
    /// Shared configuration validation failed.
    Validation(
        /// Field/location-specific shared validation error.
        ValidationError,
    ),
    /// Configuration or saved-envelope encoding/parsing failed.
    Codec(
        /// Shared format/size/schema error.
        ConfigError,
    ),
    /// Required view ID is absent.
    MissingView(
        /// Requested view ID.
        u8,
    ),
    /// Required widget ID is absent.
    MissingWidget(
        /// Requested widget ID.
        u16,
    ),
    /// Attempted to remove the last remaining view.
    LastView,
    /// Bounded view collection cannot admit another view.
    ViewCapacity,
    /// Bounded widget collection cannot admit the requested insertion/copy.
    WidgetCapacity,
    /// Text exceeds the destination bounded string capacity.
    TextCapacity,
    /// Vector/band/inspection index is outside its current collection.
    InvalidIndex,
    /// Complete orientation repacking found no valid placement.
    LayoutCannotFit(
        /// View ID that cannot fit its widgets.
        u8,
    ),
    /// Widget/field ownership does not match the current selected view/widget.
    SelectionMismatch,
    /// Undo history is empty.
    NoUndo,
    /// Redo history is empty.
    NoRedo,
    /// Checked editor/request/draft identity would overflow.
    CounterExhausted,
    /// Retained invalid edits block this operation.
    InvalidDraft,
    /// Pending inline JSON requires Apply/Discard.
    JsonPending,
    /// Pending startup timing requires Apply/Discard, or no draft exists to Apply.
    StartupPending,
    /// Inline JSON exceeds the shared byte bound.
    JsonTooLong,
    /// A pointer gesture blocks snapshot/project editing.
    PointerActive,
    /// An import request blocks snapshot/project editing.
    ImportPending,
    /// Duplicate object IDs prevent unique mutation targeting.
    AmbiguousTarget,
    /// Callback owner/revision/request/target no longer matches current state.
    StaleToken,
    /// Raw input exceeds its retention bound.
    RawTooLong,
    /// Too many independent raw inputs are retained simultaneously.
    RawCapacity,
    /// Field does not apply to the current owner/variant or no retained entry exists.
    FieldUnavailable,
    /// Requested option change would hide/remove an unresolved raw control.
    RepairFieldFirst(
        /// Existing field that must be repaired first.
        RawField,
    ),
    /// Raw text cannot parse as the destination type.
    Parse(
        /// Field whose retained text failed parsing.
        RawField,
    ),
    /// Stored editor envelope version is unsupported.
    SavedVersion,
    /// Actual browser write acknowledgement reported failure.
    Storage(
        /// Sanitized persistence failure.
        StorageFailure,
    ),
}

#[derive(Clone)]
/// Immutable-by-publication project snapshot shared by accepted state and history.
struct Accepted {
    /// Fully validated canonical dashboard configuration.
    preview: ValidatedConfig,
    /// Valid view/widget selection belonging to this snapshot.
    selection: Selection,
    /// Accepted startup profile; artwork mismatch may remain repairable.
    startup: StartupProfile,
    /// Shared immutable converted/source artwork, absent for procedural startup.
    artwork: Option<Arc<Artwork>>,
}

/// Typed failed candidate retained for visual repair without entering accepted history.
struct Rejected {
    /// Unvalidated configuration after the rejected operation and raw-field replay.
    config: Config,
    /// Inspectable candidate selection, repaired when an operation removed its target.
    selection: Selection,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// Bounded browser envelope; raw JSON `C` permits strict nested schema decoding on restore.
struct SavedEnvelope<C> {
    /// Independent editor envelope version.
    editor_version: u16,
    /// Selected named view ID.
    selected_view: u8,
    /// Selected widget ID in that view, or absent.
    selected_widget: Option<u16>,
    /// Dashboard configuration or its raw JSON during restore validation.
    config: C,
    /// Accepted startup profile; missing legacy field defaults through serde.
    #[serde(default)]
    startup: StartupProfile,
    /// Converted artwork identity paired with the atomically stored project, if present.
    #[serde(default)]
    artwork: Option<[u8; 32]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Raw startup timing control; both numbers are applied together.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::{Editor, StartupNumber};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let stamp = editor.stamp();
///     let number = StartupNumber::StatusMilliseconds;
///     assert_eq!(
///         editor.set_startup_number(stamp, number, "?"),
///         Ok(editor.revision()),
///         "retain timing edit"
///     );
///     assert_eq!(
///         editor.startup_timing_text(number),
///         "?",
///         "original status text"
///     );
/// }
/// ```
pub enum StartupNumber {
    /// Status scene duration in milliseconds.
    StatusMilliseconds,
    /// Splash scene duration in milliseconds.
    SplashMilliseconds,
}
#[derive(Clone)]
/// Pending startup times, preserving rejected input apart from the accepted profile.
struct StartupTimingDraft {
    /// Raw decimal status milliseconds, at most 32 retained Unicode scalars.
    status: String,
    /// Raw decimal splash milliseconds, at most 32 retained Unicode scalars.
    splash: String,
    /// Per-field original input exceeded 32 UTF-8 bytes; prefix cannot be admitted.
    oversized: [bool; 2],
}
impl StartupTimingDraft {
    /// Returns `profile` with both times parsed and shared validity checked; oversized,
    /// parse/range failures return an error without changing retained text or caller state.
    ///
    /// # Errors
    ///
    /// Rejects oversized, malformed or out-of-range startup timings.
    ///
    /// A question mark is retained as invalid timing rather than applied as zero.
    /// See [`saved_project_and_draft_barriers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
    fn profile(
        &self,
        mut profile: StartupProfile,
    ) -> Result<StartupProfile, EditorError> {
        if self.oversized.contains(&true) {
            return Err(EditorError::RawTooLong);
        }
        profile.status_ms = self
            .status
            .parse()
            .map_err(|_cause| EditorError::Project(ProjectError::Profile))?;
        profile.duration_ms = self
            .splash
            .parse()
            .map_err(|_cause| EditorError::Project(ProjectError::Profile))?;
        if !profile.valid() {
            return Err(EditorError::Project(ProjectError::Profile));
        }
        Ok(profile)
    }
}

/// Accepted project reducer with bounded histories, repair drafts and private callback identities.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::Editor;
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     assert_eq!(editor.history_len(), (0, 0), "new editor");
/// }
/// ```
pub struct Editor {
    /// Nonreused editor instance identity.
    owner: usize,
    /// Current accepted project and selection; raw/rejected state never replaces it directly.
    accepted: Box<Accepted>,
    /// Current action generation, also advanced by rejected text/layout interactions.
    revision: Revision,
    /// Last accepted project/selection publication generation.
    accepted_revision: Revision,
    /// Last canonical dashboard configuration transition generation.
    accepted_config_revision: Revision,
    /// Pending status/splash raw times, absent when applied/discarded.
    startup_timing: Option<StartupTimingDraft>,
    /// Current editable or inspection-only JSON transaction.
    json: Option<JsonDraft>,
    /// Last issued JSON draft generation, never restored by Undo.
    json_epoch: u64,
    /// At most 32 previous accepted snapshots, oldest first.
    undo: VecDeque<Box<Accepted>>,
    /// At most 32 undone accepted snapshots, next redo at the back.
    redo: VecDeque<Box<Accepted>>,
    /// At most 64 retained raw field inputs; valid transactions clear them together.
    raw: Vec<RawInput>,
    /// Latest typed rejected candidate, if any.
    rejected: Option<Box<Rejected>>,
    /// Parse/validation reason paired with retained invalid draft state.
    draft_error: Option<EditorError>,
    /// Last issued pointer/import/save request generation.
    request: u64,
    /// Current pointer gesture capability, absent after cancellation/retirement.
    pointer: Option<PointerToken>,
    /// Current import capability, absent after completion/cancellation/retirement.
    import: Option<ImportToken>,
    /// Current prepared save capability; its real write still needs acknowledgement.
    save: Option<SaveToken>,
    /// Revision last known to have actually reached browser storage, even if older.
    saved_revision: Option<Revision>,
    /// Latest current-write failure; cleared by a new interaction or successful write.
    save_failure: Option<StorageFailure>,
}

impl fmt::Debug for Editor {
    /// Write the current revision and history sizes without showing user settings to `f`.
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `f`.
    ///
    /// A renamed view changes the history count without revealing its name.
    /// See [`saved_project_and_draft_barriers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Editor")
            .field("revision", &self.revision)
            .field("undo_count", &self.undo.len())
            .field("redo_count", &self.redo.len())
            .field("raw_count", &self.raw.len())
            .finish_non_exhaustive()
    }
}

impl Editor {
    /// Validates the shared defaults and creates a fresh unsaved editor at the boot view.
    ///
    /// # Errors
    ///
    /// Returns the shared validation error or [`EditorError::CounterExhausted`] without reusing an owner.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError};
    /// let initial = Editor::try_default();
    /// assert!(
    ///     !matches!(initial, Err(EditorError::CounterExhausted)),
    ///     "an owner is available"
    /// );
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert_eq!(
    ///         editor.selection().view,
    ///         editor.preview().config().boot_view,
    ///         "boot selection"
    ///     );
    ///     assert!(
    ///         editor.export_binary().is_ok(),
    ///         "shared defaults are exportable"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn try_default() -> Result<Self, EditorError> { Self::new(default_config()) }

    /// Validates `config` and returns an unsaved editor selecting its boot view.
    /// Returns validation or global owner-counter exhaustion errors before constructing state.
    ///
    /// # Errors
    ///
    /// Invalid configuration or exhausted editor identities prevent construction.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_config::default_config;
    /// use dashboard_configurator::editor::{Editor, EditorError};
    /// let mut invalid = default_config();
    /// invalid.views.clear();
    /// assert!(
    ///     matches!(Editor::new(invalid), Err(EditorError::Validation(_))),
    ///     "missing views"
    /// );
    /// ```
    #[inline]
    pub fn new(config: Config) -> Result<Self, EditorError> { Self::with_issuer(config, &NEXT_EDITOR) }

    /// Validate `config` before taking a unique owner from `issuer`. All public construction
    /// uses the process-wide counter. A rejected document consumes no identity.
    ///
    /// # Errors
    ///
    /// Returns validation failure or owner exhaustion without publishing a partial editor.
    /// See [`owner_issuance_exhausts_without_reuse`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
    fn with_issuer(
        config: Config,
        issuer: &AtomicUsize,
    ) -> Result<Self, EditorError> {
        let preview = validate(config).map_err(EditorError::Validation)?;
        let selection = Selection {
            view: preview.config().boot_view,
            widget: None,
        };
        let owner = issuer
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .map_err(|_cause| EditorError::CounterExhausted)?;
        Ok(Self {
            owner,
            accepted: Box::new(Accepted {
                preview,
                selection,
                startup: StartupProfile::default(),
                artwork: None,
            }),
            revision: Revision(0),
            accepted_revision: Revision(0),
            accepted_config_revision: Revision(0),
            startup_timing: None,
            json: None,
            json_epoch: 0,
            undo: VecDeque::new(),
            redo: VecDeque::new(),
            raw: Vec::new(),
            rejected: None,
            draft_error: None,
            request: 0,
            pointer: None,
            import: None,
            save: None,
            saved_revision: None,
            save_failure: None,
        })
    }

    /// Returns accepted startup settings, excluding unapplied timing text.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let profile = editor.startup_profile();
    ///     assert_eq!(
    ///         editor.set_startup_profile(profile),
    ///         Ok(editor.revision()),
    ///         "equal profile"
    ///     );
    ///     assert_eq!(editor.history_len(), (0, 0), "unchanged startup");
    /// }
    /// ```
    #[must_use = "use the accepted startup profile"]
    #[inline]
    pub fn startup_profile(&self) -> StartupProfile { self.accepted.startup }

    /// Returns whether either startup timing control belongs to an unapplied draft.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, StartupNumber};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let stamp = editor.stamp();
    ///     let number = StartupNumber::StatusMilliseconds;
    ///     assert_eq!(
    ///         editor.set_startup_number(stamp, number, "?"),
    ///         Ok(editor.revision()),
    ///         "retain timing edit"
    ///     );
    ///     assert!(editor.has_startup_draft(), "unapplied text");
    /// }
    /// ```
    #[must_use = "check timing edits before publishing"]
    #[inline]
    pub const fn has_startup_draft(&self) -> bool { self.startup_timing.is_some() }

    /// Returns retained text for `field`, or the accepted millisecond value when no draft exists.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, StartupNumber};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let stamp = editor.stamp();
    ///     let number = StartupNumber::StatusMilliseconds;
    ///     assert_eq!(
    ///         editor.set_startup_number(stamp, number, "?"),
    ///         Ok(editor.revision()),
    ///         "retain timing edit"
    ///     );
    ///     assert_eq!(
    ///         editor.startup_timing_text(number),
    ///         "?",
    ///         "unfinished duration"
    ///     );
    /// }
    /// ```
    #[must_use = "retain incomplete timing text"]
    #[inline]
    pub fn startup_timing_text(
        &self,
        field: StartupNumber,
    ) -> String {
        match (self.startup_timing.as_ref(), field) {
            (Some(draft), StartupNumber::StatusMilliseconds) => draft.status.clone(),
            (Some(draft), StartupNumber::SplashMilliseconds) => draft.splash.clone(),
            (None, StartupNumber::StatusMilliseconds) => self.accepted.startup.status_ms.to_string(),
            (None, StartupNumber::SplashMilliseconds) => self.accepted.startup.duration_ms.to_string(),
        }
    }

    /// Returns true only when a draft exists and both numbers pass shared startup validation.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, StartupNumber};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let stamp = editor.stamp();
    ///     let number = StartupNumber::StatusMilliseconds;
    ///     assert_eq!(
    ///         editor.set_startup_number(stamp, number, "?"),
    ///         Ok(editor.revision()),
    ///         "retain timing edit"
    ///     );
    ///     assert!(!editor.startup_draft_valid(), "invalid duration");
    /// }
    /// ```
    #[must_use = "validate timing before applying"]
    #[inline]
    pub fn startup_draft_valid(&self) -> bool {
        self.startup_timing
            .as_ref()
            .is_some_and(|draft| draft.profile(self.accepted.startup).is_ok())
    }

    /// Returns the unapplied/invalid timing banner, or `None` when no timing draft exists.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, StartupNumber};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert_eq!(editor.startup_draft_label(), None, "no timing draft");
    ///     let stamp = editor.stamp();
    ///     let number = StartupNumber::StatusMilliseconds;
    ///     assert_eq!(
    ///         editor.set_startup_number(stamp, number, "?"),
    ///         Ok(editor.revision()),
    ///         "retain timing edit"
    ///     );
    ///     assert!(
    ///         editor
    ///             .startup_draft_label()
    ///             .is_some_and(|label| label.starts_with("INVALID")),
    ///         "invalid banner"
    ///     );
    /// }
    /// ```
    #[must_use = "distinguish accepted and pending timing"]
    #[inline]
    pub fn startup_draft_label(&self) -> Option<&'static str> {
        self.startup_timing.as_ref().map(|_| {
            if self.startup_draft_valid() {
                "UNAPPLIED STARTUP TIMING \u{b7} showing accepted preview"
            } else {
                "INVALID STARTUP PREVIEW \u{b7} showing last accepted settings"
            }
        })
    }

    /// Own raw text without publishing it; revision changes retire pending imports and writes.
    /// `stamp` must be current; `field` selects the millisecond control. `text` retains at
    /// most 32 characters, with original UTF-8 length over 32 bytes marked invalid.
    /// Returns the advanced revision even for invalid text; stale/draft/counter errors leave state intact.
    ///
    /// # Errors
    ///
    /// A stale stamp, blocked project edit or exhausted revision rejects the change.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError, StartupNumber};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let stamp = editor.stamp();
    ///     let number = StartupNumber::StatusMilliseconds;
    ///     assert_eq!(
    ///         editor.set_startup_number(stamp, number, "?"),
    ///         Ok(editor.revision()),
    ///         "retain timing edit"
    ///     );
    ///     assert_eq!(
    ///         editor.set_startup_number(stamp, number, "50"),
    ///         Err(EditorError::StaleToken),
    ///         "stale input"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn set_startup_number(
        &mut self,
        stamp: EditorStamp,
        field: StartupNumber,
        text: &str,
    ) -> Result<Revision, EditorError> {
        if stamp != self.stamp() {
            return Err(EditorError::StaleToken);
        }
        if self.has_pending_json() {
            return Err(EditorError::JsonPending);
        }
        if self.has_invalid_draft() {
            return Err(EditorError::InvalidDraft);
        }
        let revision = self.next_revision()?;
        let mut draft = self.startup_timing.clone().unwrap_or_else(|| {
            StartupTimingDraft {
                status: self.accepted.startup.status_ms.to_string(),
                splash: self.accepted.startup.duration_ms.to_string(),
                oversized: [false; 2],
            }
        });
        let oversized = text.len() > 32;
        let retained = text.chars().take(32).collect();
        match field {
            StartupNumber::StatusMilliseconds => {
                draft.status = retained;
                draft.oversized[0] = oversized;
            }
            StartupNumber::SplashMilliseconds => {
                draft.splash = retained;
                draft.oversized[1] = oversized;
            }
        }
        self.changed(revision);
        self.startup_timing = Some(draft);
        Ok(revision)
    }

    /// Validates both numbers for current `stamp`; returns the advanced revision.
    /// A changed profile creates one history entry; equal settings still retire callbacks.
    /// Missing/invalid drafts, stale stamps and admission errors retain the draft.
    ///
    /// # Errors
    ///
    /// Stale or invalid timing and project admission failures preserve the draft.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert_eq!(
    ///         editor.apply_startup_timing(editor.stamp()),
    ///         Err(EditorError::StartupPending),
    ///         "no draft to apply"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn apply_startup_timing(
        &mut self,
        stamp: EditorStamp,
    ) -> Result<Revision, EditorError> {
        if stamp != self.stamp() {
            return Err(EditorError::StaleToken);
        }
        let draft = self.startup_timing.clone().ok_or(EditorError::StartupPending)?;
        let profile = draft.profile(self.accepted.startup)?;
        let next = self.next_revision()?;
        self.startup_timing = None;
        match self.set_startup_profile(profile) {
            Ok(revision) => {
                if revision != next {
                    self.changed(next);
                }
                Ok(self.revision)
            }
            Err(error) => {
                self.startup_timing = Some(draft);
                Err(error)
            }
        }
    }

    /// Discards timing text for current `stamp`; returns the current or advanced revision.
    /// Stale/counter errors preserve state. No history entry is created.
    ///
    /// # Errors
    ///
    /// Stale stamps or exhausted revisions preserve the text.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError, StartupNumber};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let stamp = editor.stamp();
    ///     let number = StartupNumber::StatusMilliseconds;
    ///     assert_eq!(
    ///         editor.set_startup_number(stamp, number, "?"),
    ///         Ok(editor.revision()),
    ///         "retain timing edit"
    ///     );
    ///     assert_eq!(
    ///         editor.discard_startup_timing(stamp),
    ///         Err(EditorError::StaleToken),
    ///         "older stamp"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn discard_startup_timing(
        &mut self,
        stamp: EditorStamp,
    ) -> Result<Revision, EditorError> {
        if stamp != self.stamp() {
            return Err(EditorError::StaleToken);
        }
        if self.startup_timing.is_some() {
            self.changed(self.next_revision()?);
            self.startup_timing = None;
        }
        Ok(self.revision)
    }

    /// Returns shared accepted artwork, including artwork retained during geometry repair, or `None`.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert!(editor.startup_artwork().is_none(), "procedural startup");
    /// }
    /// ```
    #[must_use = "keep the accepted artwork reference"]
    #[inline]
    pub fn startup_artwork(&self) -> Option<&Arc<Artwork>> { self.accepted.artwork.as_ref() }

    /// Returns whether converted artwork differs from the effective splash shape.
    /// The mismatch preserves the pixels and any original backing until repair or undo.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert!(!editor.artwork_geometry_mismatch(), "no external artwork");
    /// }
    /// ```
    #[must_use = "block incompatible artwork"]
    #[inline]
    pub fn artwork_geometry_mismatch(&self) -> bool {
        // Artwork admission already checked its immutable bytes against this geometry.
        self.accepted.artwork.as_ref().is_some_and(|art| {
            art.geometry()
                != self
                    .accepted
                    .startup
                    .effective_splash_orientation(self.preview().config().orientation)
                    .geometry()
        })
    }

    /// Returns repair guidance only for a splash shape mismatch. An original reference
    /// permits a conversion attempt but does not guarantee that the stored bytes are readable.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.artwork_repair_hint(), None, "no artwork to repair");
    /// }
    /// ```
    #[must_use = "show recovery steps for the current artwork"]
    #[inline]
    pub fn artwork_repair_hint(&self) -> Option<&'static str> {
        if !self.artwork_geometry_mismatch() {
            return None;
        }
        let art = self.startup_artwork()?;
        Some(if art.has_original() {
            "Try reconverting the original in Device \u{2192} Startup, reimport the source or Undo."
        } else {
            "Converted pixels only. Reimport the source in Device \u{2192} Startup, restore the previous shape or Undo."
        })
    }

    /// Returns success for clean, idle editing; rejects drafts, active pointers and imports.
    /// Retained artwork geometry mismatch is deliberately repairable here.
    ///
    /// # Errors
    ///
    /// Pending edits, gestures or imports prevent project replacement.
    ///
    /// Once timing is discarded the original profile can be accepted again.
    /// See [`saved_project_and_draft_barriers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
    fn ensure_project_edit_ready(&self) -> Result<(), EditorError> {
        // Artwork mismatch blocks snapshots, while conversion and orientation repair remain available.
        self.ensure_clean()?;
        if self.pointer.is_some() {
            return Err(EditorError::PointerActive);
        }
        if self.import.is_some() {
            return Err(EditorError::ImportPending);
        }
        Ok(())
    }

    /// A cheap immutable snapshot; artwork byte allocations are shared with history.
    /// Returns a validated project or an action-admission/project error without changing state.
    ///
    /// # Errors
    ///
    /// A blocked snapshot or incompatible project cannot be published.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError, RawField};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let field = RawField::ControlHoldMilliseconds;
    ///     let changed = editor.set_raw(editor.field_token(), field, "?".into());
    ///     assert_eq!(changed, Ok(editor.revision()), "retain incomplete edit");
    ///     assert!(
    ///         matches!(editor.accepted_project(), Err(EditorError::InvalidDraft)),
    ///         "repair before publication"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn accepted_project(&self) -> Result<Project, EditorError> {
        self.ensure_snapshot_ready()?;
        Project::new(self.preview(), self.accepted.startup, self.accepted.artwork.clone()).map_err(EditorError::Project)
    }

    /// Returns encoded accepted-project bytes with omissions controlled by `mode`.
    /// Pending/invalid state, identity exhaustion and project encoding errors block export.
    ///
    /// # Errors
    ///
    /// Propagates snapshot admission, project and encoding errors.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_config_tools::project::ExportMode;
    /// use dashboard_configurator::editor::{Editor, EditorError, RawField};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let field = RawField::ControlHoldMilliseconds;
    ///     let changed = editor.set_raw(editor.field_token(), field, "?".into());
    ///     assert_eq!(changed, Ok(editor.revision()), "retain incomplete edit");
    ///     assert!(
    ///         matches!(
    ///             editor.export_project(ExportMode::Complete),
    ///             Err(EditorError::InvalidDraft)
    ///         ),
    ///         "repair before publication"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn export_project(
        &self,
        mode: ExportMode,
    ) -> Result<Vec<u8>, EditorError> {
        self.accepted_project()?.encode(mode).map_err(EditorError::Project)
    }

    /// Applies `profile` as one undoable project edit; returns its revision or the unchanged revision.
    /// Non-custom themes remove artwork; custom geometry mismatches retain it for repair.
    /// Orientation changes may retire active operations; other changes require idle editing.
    /// Validation/admission/counter errors preserve accepted state.
    ///
    /// # Errors
    ///
    /// Conflicting drafts or invalid startup settings prevent publication.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError, RawField};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let field = RawField::ControlHoldMilliseconds;
    ///     let changed = editor.set_raw(editor.field_token(), field, "?".into());
    ///     assert_eq!(changed, Ok(editor.revision()), "retain incomplete edit");
    ///     assert_eq!(
    ///         editor.set_startup_profile(editor.startup_profile()),
    ///         Err(EditorError::InvalidDraft),
    ///         "repair before startup edit"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn set_startup_profile(
        &mut self,
        profile: StartupProfile,
    ) -> Result<Revision, EditorError> {
        if profile.status_orientation != self.accepted.startup.status_orientation
            || profile.splash_orientation != self.accepted.startup.splash_orientation
        {
            // Logical shape changes retire pending import/worker capabilities at commit.
            self.ensure_clean()?;
        } else {
            self.ensure_project_edit_ready()?;
        }
        let artwork = if profile.theme == startup::StartupTheme::Custom {
            self.accepted.artwork.clone()
        } else {
            None
        };
        match Project::new(self.preview(), profile, artwork.clone()) {
            Ok(_) | Err(ProjectError::Orientation) => {}
            Err(error) => return Err(EditorError::Project(error)),
        }
        self.accept_project(self.preview().clone(), self.accepted.selection, profile, artwork)
    }

    /// Admits immutable `artwork` for current `stamp`, selects Custom, and returns the project revision.
    /// Stale, busy, geometry/project and counter errors preserve the accepted project.
    ///
    /// # Errors
    ///
    /// Stale stamps, blocked edits or incompatible artwork prevent publication.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_config_tools::project::Project;
    /// use dashboard_configurator::editor::{Editor, EditorError};
    /// let bytes = include_bytes!(concat!(
    ///     env!("CARGO_MANIFEST_DIR"),
    ///     "/../crates/dashboard-config-tools/tests/fixtures/v2-schema6-artwork.eavp"
    /// ));
    /// let artwork = Project::decode(bytes).ok().and_then(Project::into_artwork);
    /// assert!(artwork.is_some(), "frozen artwork");
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// let separate = Editor::try_default();
    /// assert!(separate.is_ok(), "independent editor admitted");
    /// if let Ok(mut editor) = initial
    ///     && let Ok(another_editor) = separate
    /// {
    ///     assert_ne!(editor.stamp(), another_editor.stamp(), "distinct owners");
    ///     let stale = another_editor.stamp();
    ///     if let Some(source) = artwork {
    ///         assert_eq!(
    ///             editor.set_artwork_if_current(stale, source),
    ///             Err(EditorError::StaleToken),
    ///             "foreign callback"
    ///         );
    ///     }
    /// }
    /// ```
    #[inline]
    pub fn set_artwork_if_current(
        &mut self,
        stamp: EditorStamp,
        artwork: Arc<Artwork>,
    ) -> Result<Revision, EditorError> {
        if stamp != self.stamp() {
            return Err(EditorError::StaleToken);
        }
        self.ensure_project_edit_ready()?;
        let mut profile = self.accepted.startup;
        profile.theme = startup::StartupTheme::Custom;
        if let Err(error) = Project::new(self.preview(), profile, Some(Arc::clone(&artwork))) {
            return Err(EditorError::Project(error));
        }
        self.accept_project(self.preview().clone(), self.accepted.selection, profile, Some(artwork))
    }

    /// Finish an admitted artwork import before allowing snapshot actions again.
    /// `token` must still own the import; `artwork` must match current splash geometry.
    /// Returns the accepted revision. After token admission, failure consumes the import but retains the project.
    ///
    /// # Errors
    ///
    /// Rejects a stale import or failed artwork admission.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_config_tools::project::Project;
    /// use dashboard_configurator::editor::{Editor, EditorError};
    /// let bytes = include_bytes!(concat!(
    ///     env!("CARGO_MANIFEST_DIR"),
    ///     "/../crates/dashboard-config-tools/tests/fixtures/v2-schema6-artwork.eavp"
    /// ));
    /// let artwork = Project::decode(bytes).ok().and_then(Project::into_artwork);
    /// assert!(artwork.is_some(), "frozen artwork");
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// let separate = Editor::try_default();
    /// assert!(separate.is_ok(), "independent editor admitted");
    /// if let Ok(mut editor) = initial
    ///     && let Ok(mut another_editor) = separate
    /// {
    ///     assert_ne!(editor.stamp(), another_editor.stamp(), "distinct owners");
    ///     let foreign = another_editor.begin_import();
    ///     assert_ne!(
    ///         foreign,
    ///         Err(EditorError::CounterExhausted),
    ///         "issued identity"
    ///     );
    ///     if let (Ok(token), Some(source)) = (foreign, artwork) {
    ///         assert_eq!(
    ///             editor.complete_artwork_import(token, source),
    ///             Err(EditorError::StaleToken),
    ///             "foreign import"
    ///         );
    ///     }
    /// }
    /// ```
    #[inline]
    pub fn complete_artwork_import(
        &mut self,
        token: ImportToken,
        artwork: Arc<Artwork>,
    ) -> Result<Revision, EditorError> {
        if !self.import_is_current(token) {
            return Err(EditorError::StaleToken);
        }
        self.ensure_clean()?;
        self.import = None;
        self.set_artwork_if_current(self.stamp(), artwork)
    }

    /// Publishes already-admitted `preview`, `selection`, `startup` and shared `artwork`.
    /// Returns the current revision for canonical equality, otherwise advances once and records history.
    /// Codec/counter errors precede mutation; callers must validate selection and project compatibility.
    ///
    /// # Errors
    ///
    /// Rejected project state or exhausted revisions leave the accepted project intact.
    ///
    /// Restoring a saved renamed view replaces the previous accepted dashboard.
    /// See [`saved_project_and_draft_barriers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
    fn accept_project(
        &mut self,
        preview: ValidatedConfig,
        selection: Selection,
        startup: StartupProfile,
        artwork: Option<Arc<Artwork>>,
    ) -> Result<Revision, EditorError> {
        let same_config = same_canonical_config(self.preview(), &preview)?;
        let same_artwork = match (self.accepted.artwork.as_ref(), artwork.as_ref()) {
            (None, None) => true,
            (Some(previous), Some(next)) => Arc::ptr_eq(previous, next) || previous.recipe() == next.recipe(),
            _ => false,
        };
        if same_config && selection == self.accepted.selection && startup == self.accepted.startup && same_artwork {
            return Ok(self.revision);
        }
        let revision = self.next_revision()?;
        let current = mem::replace(
            &mut self.accepted,
            Box::new(Accepted {
                preview,
                selection,
                startup,
                artwork,
            }),
        );
        push_history(&mut self.undo, current);
        self.redo.clear();
        self.changed(revision);
        self.accepted_revision = revision;
        if !same_config {
            self.accepted_config_revision = revision;
        }
        Ok(revision)
    }

    /// Consumes current `token`, decodes project `bytes`, and returns the publication revision.
    /// Stale/dirty admission retains the token; later decode/admission failures consume it but retain accepted state.
    ///
    /// # Errors
    ///
    /// Rejects a stale request or an invalid project without replacing the accepted project.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let import = editor.begin_import();
    ///     assert!(
    ///         matches!(
    ///             import.and_then(|key| editor.complete_project_import(key, &[])),
    ///             Err(EditorError::Project(_))
    ///         ),
    ///         "empty project"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn complete_project_import(
        &mut self,
        token: ImportToken,
        bytes: &[u8],
    ) -> Result<Revision, EditorError> {
        if !self.import_is_current(token) {
            return Err(EditorError::StaleToken);
        }
        self.ensure_clean()?;
        self.import = None;
        let project = Project::decode(bytes).map_err(EditorError::Project)?;
        self.accept_imported_project(project)
    }

    /// Browser backing preparation finishes before this final token-checked commit.
    /// Consumes current `token` and returns the revision after accepting `project`.
    /// Stale/dirty admission leaves state intact; later admission errors retain the previous project.
    ///
    /// # Errors
    ///
    /// Rejects stale requests and failed project admission.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// let separate = Editor::try_default();
    /// assert!(separate.is_ok(), "independent editor admitted");
    /// if let Ok(mut editor) = initial
    ///     && let Ok(mut another_editor) = separate
    /// {
    ///     assert_ne!(editor.stamp(), another_editor.stamp(), "distinct owners");
    ///     let project = editor.accepted_project();
    ///     let other = another_editor.begin_import();
    ///     let result = project.and_then(|prepared| {
    ///         let token = other?;
    ///         editor.complete_prepared_project_import(token, prepared)
    ///     });
    ///     assert_eq!(result, Err(EditorError::StaleToken), "foreign request");
    /// }
    /// ```
    #[inline]
    pub fn complete_prepared_project_import(
        &mut self,
        token: ImportToken,
        project: Project,
    ) -> Result<Revision, EditorError> {
        if !self.import_is_current(token) {
            return Err(EditorError::StaleToken);
        }
        self.ensure_clean()?;
        self.import = None;
        self.accept_imported_project(project)
    }

    /// Decodes `project`'s dashboard and returns its accepted revision, selecting its boot view.
    /// Decode/project/counter errors preserve accepted state; artwork allocations remain shared.
    ///
    /// # Errors
    ///
    /// Invalid selection or exhausted revision leaves the old project accepted.
    ///
    /// A prepared project restores the renamed view under the new editor owner.
    /// See [`saved_project_and_draft_barriers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
    fn accept_imported_project(
        &mut self,
        project: Project,
    ) -> Result<Revision, EditorError> {
        let preview = decode(project.dashboard_bytes()).map_err(EditorError::Codec)?;
        let selection = Selection {
            view: preview.config().boot_view,
            widget: None,
        };
        self.accept_project(preview, selection, project.profile(), project.into_artwork())
    }

    /// Returns the last accepted dashboard proof, excluding all diagnostic candidates.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, RawField};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let before = editor.preview().clone();
    ///     let field = RawField::ControlHoldMilliseconds;
    ///     let changed = editor.set_raw(editor.field_token(), field, "?".into());
    ///     assert_eq!(changed, Ok(editor.revision()), "retain incomplete edit");
    ///     assert_eq!(editor.preview(), &before, "last valid document");
    /// }
    /// ```
    #[must_use = "render the accepted document"]
    #[inline]
    pub fn preview(&self) -> &ValidatedConfig { &self.accepted.preview }

    /// Returns rejected-candidate selection when present, otherwise accepted selection.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert_eq!(
    ///         editor.selection().widget,
    ///         None,
    ///         "boot view without a widget"
    ///     );
    /// }
    /// ```
    #[must_use = "use the current candidate selection"]
    #[inline]
    pub fn selection(&self) -> Selection {
        self.rejected
            .as_ref()
            .map_or(self.accepted.selection, |draft| draft.selection)
    }

    /// Editable geometry, including rejected structural changes. This is not a
    /// validation proof and must never be used for saving or firmware export.
    /// Returns the retained rejected configuration or accepted configuration; this borrow is not a validation proof.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert_eq!(
    ///         editor.editing_config(),
    ///         editor.preview().config(),
    ///         "no rejected candidate"
    ///     );
    /// }
    /// ```
    #[must_use = "use draft geometry for hit testing"]
    #[inline]
    pub fn editing_config(&self) -> &Config {
        self.rejected
            .as_ref()
            .map_or_else(|| self.preview().config(), |draft| &draft.config)
    }

    /// Returns whether raw drafts are absent or fully parse to a placement-only validation failure.
    /// Callers separately gate pending JSON/startup text and gesture ownership.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, RawField};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let field = RawField::ControlHoldMilliseconds;
    ///     let changed = editor.set_raw(editor.field_token(), field, "?".into());
    ///     assert_eq!(changed, Ok(editor.revision()), "retain incomplete edit");
    ///     assert!(!editor.can_edit_layout(), "incomplete number");
    /// }
    /// ```
    #[must_use = "keep layout locked during incomplete repairs"]
    #[inline]
    pub fn can_edit_layout(&self) -> bool {
        if self.raw.is_empty() {
            return true;
        }
        let mut candidate = self.editing_config().clone();
        self.raw.iter().all(|input| apply_raw(&mut candidate, input).is_ok())
            && validate(candidate).is_err_and(|issue| matches!(issue.field, Field::Placement))
    }

    /// Returns the action revision, which also advances for retained rejected edits.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, RawField};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let field = RawField::ControlHoldMilliseconds;
    ///     let changed = editor.set_raw(editor.field_token(), field, "?".into());
    ///     assert_eq!(changed, Ok(editor.revision()), "retain incomplete edit");
    ///     assert_eq!(editor.revision().get(), 1, "one interaction");
    /// }
    /// ```
    #[must_use = "compare action revisions"]
    #[inline]
    pub const fn revision(&self) -> Revision { self.revision }

    /// Returns editor-instance and action-revision identity for delayed callbacks.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// let separate = Editor::try_default();
    /// assert!(separate.is_ok(), "independent editor admitted");
    /// if let Ok(editor) = initial
    ///     && let Ok(another_editor) = separate
    /// {
    ///     assert_ne!(
    ///         Editor::stamp(&editor),
    ///         Editor::stamp(&another_editor),
    ///         "independent owners"
    ///     );
    /// }
    /// ```
    #[must_use = "bind callbacks to the observed state"]
    #[inline]
    pub const fn stamp(&self) -> EditorStamp {
        EditorStamp {
            owner: self.owner,
            revision: self.revision,
        }
    }

    /// Returns the revision of last accepted project/selection publication. Raw/rejected
    /// activity advances ordinary revision without publishing accepted state.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, RawField};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let field = RawField::ControlHoldMilliseconds;
    ///     let changed = editor.set_raw(editor.field_token(), field, "?".into());
    ///     assert_eq!(changed, Ok(editor.revision()), "retain incomplete edit");
    ///     assert_eq!(editor.accepted_revision().get(), 0, "nothing published");
    /// }
    /// ```
    #[must_use = "distinguish accepted and pending state"]
    #[inline]
    pub const fn accepted_revision(&self) -> Revision { self.accepted_revision }

    /// Returns owner and dashboard-content lineage; selection/startup/artwork changes do not advance it.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, Selection};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let original = editor.accepted_config_key();
    ///     let selection = Selection {
    ///         view: 1,
    ///         widget: Some(1),
    ///     };
    ///     assert_eq!(
    ///         editor.select(selection),
    ///         Ok(editor.revision()),
    ///         "select first widget"
    ///     );
    ///     assert_eq!(
    ///         editor.accepted_config_key(),
    ///         original,
    ///         "selection does not edit bytes"
    ///     );
    /// }
    /// ```
    #[must_use = "key only accepted configuration data"]
    #[inline]
    pub const fn accepted_config_key(&self) -> AcceptedConfigKey {
        AcceptedConfigKey {
            owner: self.owner,
            revision: self.accepted_config_revision,
        }
    }

    /// Returns whether owned JSON text remains unapplied, regardless of parse success.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let opened = editor.open_json();
    ///     let pending = opened.and_then(|handle| editor.set_json_text(handle, "{".into()));
    ///     assert_eq!(
    ///         pending.map(|_| editor.has_pending_json()),
    ///         Ok(true),
    ///         "retain text"
    ///     );
    ///     assert!(editor.has_pending_json(), "unparsed replacement");
    /// }
    /// ```
    #[must_use = "prevent loss of unapplied text"]
    #[inline]
    pub fn has_pending_json(&self) -> bool { self.json.as_ref().is_some_and(JsonDraft::pending) }

    /// Returns current identity and the first snapshot/action blocker, including artwork mismatch and exhausted
    /// counters.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{ActionBlock, Editor};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let opened = editor.open_json();
    ///     let pending = opened.and_then(|handle| editor.set_json_text(handle, "{".into()));
    ///     assert_eq!(
    ///         pending.map(|_| editor.has_pending_json()),
    ///         Ok(true),
    ///         "retain text"
    ///     );
    ///     assert_eq!(
    ///         editor.action_readiness().block,
    ///         Some(ActionBlock::JsonPending),
    ///         "apply or discard first"
    ///     );
    /// }
    /// ```
    #[must_use = "check all publication blockers"]
    #[inline]
    pub fn action_readiness(&self) -> ActionReadiness { self.readiness(true) }

    /// History can repair retained artwork with a different splash geometry.
    /// UI commands still wait for pending drafts, gestures and imports.
    /// Returns current identity and the first history-command blocker.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{ActionBlock, Editor};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let opened = editor.open_json();
    ///     let pending = opened.and_then(|handle| editor.set_json_text(handle, "{".into()));
    ///     assert_eq!(
    ///         pending.map(|_| editor.has_pending_json()),
    ///         Ok(true),
    ///         "retain text"
    ///     );
    ///     assert_eq!(
    ///         editor.history_readiness().block,
    ///         Some(ActionBlock::JsonPending),
    ///         "apply or discard first"
    ///     );
    /// }
    /// ```
    #[must_use = "check pending edits before undo or redo"]
    #[inline]
    pub fn history_readiness(&self) -> ActionReadiness { self.readiness(false) }

    /// Returns identity plus ordered state/counter admission; `require_artwork_match` enables the geometry gate.
    ///
    /// A malformed fuel ratio prevents snapshot publication.
    /// See [`saved_project_and_draft_barriers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
    fn readiness(
        &self,
        require_artwork_match: bool,
    ) -> ActionReadiness {
        let block = self.state_block(require_artwork_match).or_else(|| {
            (self.revision.0 == u64::MAX || self.request == u64::MAX).then_some(ActionBlock::IdentityExhausted)
        });
        ActionReadiness {
            stamp: self.stamp(),
            block,
        }
    }

    /// Data/lifecycle admission shared by new snapshots and already-issued
    /// writes. Exhausted issuance cannot invalidate an existing save token.
    /// Returns the first lifecycle/data blocker, or `None` for an admissible existing snapshot.
    ///
    /// Exhausting the request counter blocks applying a captured appearance.
    /// See [`appearance_issuance_exhaustion_preserves_existing_save_and_all_state`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
    fn snapshot_state_block(&self) -> Option<ActionBlock> { self.state_block(true) }

    /// Returns the first JSON, startup, invalid, pointer or import blocker, or `None`.
    /// `require_artwork_match` additionally treats retained geometry mismatch as invalid.
    ///
    /// An incomplete fuel edit blocks publication as an invalid draft.
    /// See [`saved_project_and_draft_barriers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
    fn state_block(
        &self,
        require_artwork_match: bool,
    ) -> Option<ActionBlock> {
        if self.has_pending_json() {
            Some(ActionBlock::JsonPending)
        } else if self.has_startup_draft() {
            Some(ActionBlock::StartupPending)
        } else if self.has_invalid_draft() || (require_artwork_match && self.artwork_geometry_mismatch()) {
            Some(ActionBlock::InvalidDraft)
        } else if self.pointer.is_some() {
            Some(ActionBlock::PointerActive)
        } else if self.import.is_some() {
            Some(ActionBlock::ImportPending)
        } else {
            None
        }
    }

    /// Returns the owned JSON workspace, or `None` while closed.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert!(editor.json_draft().is_none(),"initially closed");
    ///     let draft=editor.open_json();
    ///     assert!(matches!(draft,Ok(handle) if editor.json_draft().is_some_and(|text|text.handle()==handle)),"same handle");
    /// }
    /// ```
    #[must_use = "retain JSON editing state"]
    #[inline]
    pub const fn json_draft(&self) -> Option<&JsonDraft> { self.json.as_ref() }

    /// Returns an existing handle or opens bounded JSON without advancing action revision.
    /// Invalid visual state opens read-only diagnostic JSON. Startup, codec/size and epoch errors leave state intact.
    ///
    /// # Errors
    ///
    /// Rejects pending startup edits, unavailable epochs, serialization errors and oversized text.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError, StartupNumber};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let stamp = editor.stamp();
    ///     let number = StartupNumber::StatusMilliseconds;
    ///     assert_eq!(
    ///         editor.set_startup_number(stamp, number, "?"),
    ///         Ok(editor.revision()),
    ///         "retain timing edit"
    ///     );
    ///     assert_eq!(
    ///         editor.open_json(),
    ///         Err(EditorError::StartupPending),
    ///         "avoid overlapping drafts"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn open_json(&mut self) -> Result<JsonDraftHandle, EditorError> {
        if self.has_startup_draft() {
            return Err(EditorError::StartupPending);
        }
        if let Some(draft) = self.json.as_ref() {
            return Ok(draft.handle());
        }
        let epoch = self.json_epoch.checked_add(1).ok_or(EditorError::CounterExhausted)?;
        let handle = JsonDraftHandle::new(self.stamp(), self.accepted_revision, epoch);
        let diagnostic = self.diagnostic();
        let (text, state, read_only) = if let Some(visual) = diagnostic {
            let text = serde_json::to_string(&visual.config).map_err(|error| json_error(&error))?;
            let report = visual.validation_report();
            (text, Some(ParsedCandidate::new(Box::new(visual.config), report)), true)
        } else {
            (to_json(self.preview()).map_err(EditorError::Codec)?, None, false)
        };
        if text.len() > MAX_JSON_BYTES {
            return Err(EditorError::JsonTooLong);
        }
        self.json = Some(JsonDraft::new(handle, text, state, read_only));
        self.json_epoch = epoch;
        Ok(handle)
    }

    /// Replaces owned JSON `text` under current `handle`; returns a debounce parse capability.
    /// Bounds/read-only/identity errors preserve state. Success retires I/O and pointers without publishing a revision.
    ///
    /// # Errors
    ///
    /// Stale handles, read-only drafts, size limits or exhausted counters preserve the old text.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let original = editor.open_json();
    ///     assert_eq!(editor.discard_json(), Ok(()), "close the workspace");
    ///     let changed = original.and_then(|key| editor.set_json_text(key, "{}".into()));
    ///     assert_eq!(changed, Err(EditorError::StaleToken), "retired handle");
    /// }
    /// ```
    #[inline]
    pub fn set_json_text(
        &mut self,
        handle: JsonDraftHandle,
        text: String,
    ) -> Result<JsonParseToken, EditorError> {
        self.check_json_handle(handle)?;
        self.next_revision().map(|_revision| ())?;
        let token = self.json.as_mut().ok_or(EditorError::StaleToken)?.replace_text(text)?;
        // JSON typing does not publish an editor revision, but older I/O must
        // never revive after Discard at that same revision.
        self.import = None;
        self.save = None;
        self.pointer = None;
        Ok(token)
    }

    /// Debounce completion parses the actual owned text, never caller-supplied
    /// Config/result data. Check every identity component before doing work.
    /// `token` must match the current pending editable text. Returns success even for invalid JSON;
    /// syntax/validation diagnostics live in the draft. Stale tokens return an error without parsing.
    ///
    /// # Errors
    ///
    /// Rejects stale or nonpending text. Syntax failures remain inspectable in the draft.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let opened = editor.open_json();
    ///     let pending = opened.and_then(|handle| editor.set_json_text(handle, "{".into()));
    ///     assert_eq!(
    ///         pending.map(|_| editor.has_pending_json()),
    ///         Ok(true),
    ///         "retain text"
    ///     );
    ///     assert_eq!(editor.discard_json(), Ok(()), "close draft");
    ///     assert_eq!(
    ///         pending.and_then(|key| editor.finish_json_parse(key)),
    ///         Err(EditorError::StaleToken),
    ///         "late completion"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn finish_json_parse(
        &mut self,
        token: JsonParseToken,
    ) -> Result<(), EditorError> {
        self.check_json_handle(token.handle())?;
        let draft = self.json.as_mut().ok_or(EditorError::StaleToken)?;
        if !draft.is_current_parse(token) {
            return Err(EditorError::StaleToken);
        }
        draft.parse();
        Ok(())
    }

    /// Re-parses and validates owned pending JSON; returns the publication revision or current revision if unchanged
    /// text. A pending application records one history entry even for equal content. Invalid/stale/counter/codec
    /// errors preserve accepted state and draft; missing selection falls back to the imported boot view.
    ///
    /// # Errors
    ///
    /// Missing, read-only, stale, invalid or unpublishable text cannot replace the accepted document.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let opened = editor.open_json();
    ///     let pending = opened.and_then(|handle| editor.set_json_text(handle, "{".into()));
    ///     assert_eq!(
    ///         pending.map(|_| editor.has_pending_json()),
    ///         Ok(true),
    ///         "retain text"
    ///     );
    ///     assert!(
    ///         matches!(editor.apply_json(), Err(EditorError::Codec(_))),
    ///         "bad syntax"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn apply_json(&mut self) -> Result<Revision, EditorError> {
        let draft = self.json.as_ref().ok_or(EditorError::StaleToken)?;
        self.check_json_handle(draft.handle())?;
        if draft.is_read_only() || self.has_invalid_draft() {
            return Err(EditorError::InvalidDraft);
        }
        if !draft.pending() {
            return Ok(self.revision);
        }
        let config = parse_current_json_candidate(draft.text().as_bytes()).map_err(EditorError::Codec)?;
        let preview = validate(config).map_err(EditorError::Validation)?;
        let selection = if check_selection(preview.config(), self.accepted.selection).is_ok() {
            self.accepted.selection
        } else {
            Selection {
                view: preview.config().boot_view,
                widget: None,
            }
        };
        let changed_config = !same_canonical_config(self.preview(), &preview)?;
        let revision = self.next_revision()?;
        let next = Box::new(Accepted {
            preview,
            selection,
            startup: self.accepted.startup,
            artwork: self.accepted.artwork.clone(),
        });
        let current = mem::replace(&mut self.accepted, next);
        push_history(&mut self.undo, current);
        self.redo.clear();
        if changed_config {
            self.accepted_config_revision = revision;
        }
        self.changed(revision);
        self.accepted_revision = revision;
        Ok(revision)
    }

    /// Closes owned JSON without changing revision/history. Returns success, including when already closed.
    ///
    /// # Errors
    ///
    /// Closing is idempotent and currently cannot fail, including when already closed.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let opened = editor.open_json();
    ///     let pending = opened.and_then(|handle| editor.set_json_text(handle, "{".into()));
    ///     assert_eq!(
    ///         pending.map(|_| editor.has_pending_json()),
    ///         Ok(true),
    ///         "retain text"
    ///     );
    ///     assert_ne!(
    ///         editor.discard_json(),
    ///         Err(EditorError::StaleToken),
    ///         "discard does not require a live parse"
    ///     );
    ///     assert_eq!(editor.discard_json(), Ok(()), "already closed");
    ///     assert!(!editor.has_pending_json(), "no pending text");
    /// }
    /// ```
    #[inline]
    pub fn discard_json(&mut self) -> Result<(), EditorError> {
        self.json = None;
        Ok(())
    }

    /// Returns a syntax/invalid/unapplied candidate banner, or `None` for closed/unparsed/nonpending clean JSON.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert_eq!(editor.json_preview_label(), None, "closed");
    ///     let opened = editor.open_json();
    ///     let pending = opened.and_then(|handle| editor.set_json_text(handle, "{".into()));
    ///     assert_eq!(
    ///         pending.map(|_| editor.has_pending_json()),
    ///         Ok(true),
    ///         "retain text"
    ///     );
    ///     assert_eq!(
    ///         pending.and_then(|key| editor.finish_json_parse(key)),
    ///         Ok(()),
    ///         "parsed"
    ///     );
    ///     assert_eq!(
    ///         editor.json_preview_label(),
    ///         Some("INVALID JSON"),
    ///         "syntax banner"
    ///     );
    /// }
    /// ```
    #[must_use = "mark unaccepted previews"]
    #[inline]
    pub fn json_preview_label(&self) -> Option<&'static str> {
        let draft = self.json.as_ref()?;
        match draft.projection().phase() {
            JsonPhase::SyntaxError => Some("INVALID JSON"),
            JsonPhase::SemanticInvalid | JsonPhase::ReadOnly => Some("INVALID PREVIEW"),
            JsonPhase::ValidUnapplied => Some("UNAPPLIED JSON PREVIEW"),
            JsonPhase::Clean | JsonPhase::Pending => None,
        }
    }

    /// Returns success only if `handle` matches owned draft, action stamp and accepted revision; otherwise stale.
    ///
    /// # Errors
    ///
    /// A closed, replaced or revision-mismatched workspace is stale.
    ///
    /// Discarding the JSON workspace retires its last parse callback.
    /// See [`json_text_generation_rejects_delayed_parse`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/json_input.rs).
    fn check_json_handle(
        &self,
        handle: JsonDraftHandle,
    ) -> Result<(), EditorError> {
        if self.json.as_ref().is_none_or(|draft| draft.handle() != handle)
            || !handle.belongs_to(self.stamp(), self.accepted_revision)
        {
            Err(EditorError::StaleToken)
        } else {
            Ok(())
        }
    }

    /// Returns a current candidate capability for semantic `location`; rejects unresolved or ambiguous targets.
    ///
    /// # Errors
    ///
    /// Rejects a location that no longer resolves in the current candidate.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_config::default_config;
    /// use dashboard_configurator::diagnostic::collect_candidate;
    /// use dashboard_configurator::editor::{Editor, EditorError};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let mut other = default_config();
    ///     other.led.warning.brightness_percent = 101;
    ///     let report = collect_candidate(&other);
    ///     assert!(!report.issues.is_empty(), "invalid LED setting");
    ///     if let Some(issue) = report.issues.first() {
    ///         assert_ne!(
    ///             editor.inspection_target(issue.location),
    ///             Err(EditorError::InvalidIndex),
    ///             "global setting has no missing row"
    ///         );
    ///         assert!(
    ///             editor
    ///                 .inspection_target(issue.location)
    ///                 .is_ok_and(|target| {
    ///                     editor
    ///                         .inspect(target)
    ///                         .is_ok_and(|view| view.field.is_some())
    ///                 }),
    ///             "resolved semantic location"
    ///         );
    ///     }
    /// }
    /// ```
    #[inline]
    pub fn inspection_target(
        &self,
        location: ValidationLocation,
    ) -> Result<InspectionTarget, EditorError> {
        let target = InspectionTarget {
            stamp: self.stamp(),
            candidate_epoch: self.inspection_epoch(),
            key: InspectionKey::Semantic(location),
        };
        self.inspect(target).map(|_| target)
    }

    /// Returns a current candidate capability for indexed `owner`, or an unresolved-target error.
    ///
    /// # Errors
    ///
    /// Rejects a missing or invalid candidate owner.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError, InspectionOwner};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert_eq!(
    ///         editor.object_inspection_target(InspectionOwner::View { index: usize::MAX }),
    ///         Err(EditorError::InvalidIndex),
    ///         "unknown view position"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn object_inspection_target(
        &self,
        owner: InspectionOwner,
    ) -> Result<InspectionTarget, EditorError> {
        let target = InspectionTarget {
            stamp: self.stamp(),
            candidate_epoch: self.inspection_epoch(),
            key: InspectionKey::Object(owner),
        };
        self.inspect(target).map(|_| target)
    }

    /// One shared, borrowed candidate selection for bounded browser discovery.
    /// Calls `inspect` with parsed JSON, diagnostic visual state or accepted configuration in that order;
    /// returns its result. The borrowed configuration may be invalid and is never published here.
    ///
    /// The initial fuel target resolves against the current configuration without publishing it.
    /// See [`registry_inventory_preserves_numeric_owners`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/field_registry.rs).
    pub(crate) fn with_inspection_config<R>(
        &self,
        inspect: impl FnOnce(&Config) -> R,
    ) -> R {
        if let Some(config) = self.json.as_ref().and_then(JsonDraft::candidate) {
            return inspect(config);
        }
        let visual = self.diagnostic();
        inspect(
            visual
                .as_ref()
                .map_or_else(|| self.preview().config(), |draft| &draft.config),
        )
    }

    /// Returns an inspection capability for retained raw `index`; rejects missing or no-longer-resolvable fields.
    ///
    /// # Errors
    ///
    /// Rejects a missing raw entry or an unresolved owner.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert_eq!(
    ///         editor.raw_inspection_target(0),
    ///         Err(EditorError::InvalidIndex),
    ///         "empty raw list"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn raw_inspection_target(
        &self,
        index: usize,
    ) -> Result<InspectionTarget, EditorError> {
        let field = self.raw.get(index).ok_or(EditorError::InvalidIndex)?.field;
        let target = InspectionTarget {
            stamp: self.stamp(),
            candidate_epoch: self.inspection_epoch(),
            key: InspectionKey::Raw { index, field },
        };
        self.inspect(target).map(|_| target)
    }

    /// Pure navigation. No selection, revision, text, I/O or acceptance state
    /// changes; consumers open their workspace/group before focusing details.
    /// Returns resolved indices/path for current `target`; errors identify stale identity, missing/ambiguous
    /// semantic owners, invalid indices or unavailable fields. Indexed duplicate objects remain navigable.
    ///
    /// # Errors
    ///
    /// Rejects stale epochs, missing indices and ambiguous semantic owners without changing selection.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError, InspectionOwner};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// let separate = Editor::try_default();
    /// assert!(separate.is_ok(), "independent editor admitted");
    /// if let Ok(editor) = initial
    ///     && let Ok(another_editor) = separate
    /// {
    ///     assert_ne!(editor.stamp(), another_editor.stamp(), "distinct owners");
    ///     let target = another_editor.object_inspection_target(InspectionOwner::Root);
    ///     assert!(
    ///         matches!(
    ///             target.and_then(|key| editor.inspect(key)),
    ///             Err(EditorError::StaleToken)
    ///         ),
    ///         "different owner"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn inspect(
        &self,
        target: InspectionTarget,
    ) -> Result<ResolvedInspection, EditorError> {
        if target.stamp != self.stamp() || target.candidate_epoch != self.inspection_epoch() {
            return Err(EditorError::StaleToken);
        }
        let visual = self.diagnostic();
        let config = self.json.as_ref().and_then(JsonDraft::candidate).unwrap_or_else(|| {
            visual
                .as_ref()
                .map_or_else(|| self.preview().config(), |draft| &draft.config)
        });
        let (view_index, widget_index, channel_index, field, raw_field, raw_index, json_path) = match target.key {
            InspectionKey::Object(owner) => {
                let (view, widget, channel, path) = match owner {
                    InspectionOwner::Root => (None, None, None, String::new()),
                    InspectionOwner::View { index } => (Some(index), None, None, format!("/views/{index}")),
                    InspectionOwner::Widget { index } => (None, Some(index), None, format!("/widgets/{index}")),
                    InspectionOwner::Channel(channel) => {
                        (
                            None,
                            None,
                            Some(channel.index()),
                            format!("/sources/{}", channel.index()),
                        )
                    }
                };
                (view, widget, channel, None, None, None, Some(path))
            }
            InspectionKey::Semantic(location) => {
                (
                    location.view_index(),
                    location.widget_index(),
                    location.channel_index(),
                    Some(location.field()),
                    None,
                    None,
                    Some(location.to_string()),
                )
            }
            InspectionKey::Raw { index, field } => {
                if self.raw.get(index).is_none_or(|raw| raw.field != field) {
                    return Err(EditorError::StaleToken);
                }
                let (view, widget, channel) = match field {
                    RawField::ViewName(id) => (Some(unique_view_index(config, id)?), None, None),
                    RawField::Widget(id, _) => {
                        let position = unique_widget_index(config, id)?;
                        let parent = config.widgets.get(position).ok_or(EditorError::InvalidIndex)?.view;
                        unique_view_index(config, parent).map(|_| ())?;
                        (None, Some(position), None)
                    }
                    RawField::Source(channel, _) | RawField::HistorySeconds(channel) => {
                        (None, None, Some(channel.index()))
                    }
                    RawField::Ble(_)
                    | RawField::Fuel(_)
                    | RawField::Led { warning: _, field: _ }
                    | RawField::ControlHoldMilliseconds
                    | RawField::WarningPageMilliseconds
                    | RawField::WarningColor { foreground: _ } => (None, None, None),
                };
                check_raw_available(config, field)?;
                (view, widget, channel, None, Some(field), Some(index), None)
            }
        };
        if view_index.is_some_and(|index| config.views.get(index).is_none())
            || widget_index.is_some_and(|index| config.widgets.get(index).is_none())
            || channel_index.is_some_and(|index| config.sources.get(index).is_none())
        {
            return Err(EditorError::InvalidIndex);
        }
        if let Some(index) = widget_index {
            let widget = config.widgets.get(index).ok_or(EditorError::InvalidIndex)?;
            if inspected_band(field).is_some_and(|slot| widget.advanced.bands().get(slot).is_none()) {
                return Err(EditorError::InvalidIndex);
            }
        }
        let id_lookup_unambiguous = widget_index.is_none_or(|index| {
            config.widgets.get(index).is_some_and(|widget| {
                unique_widget_index(config, widget.id).is_ok() && unique_view_index(config, widget.view).is_ok()
            })
        }) && view_index.is_none_or(|index| {
            config
                .views
                .get(index)
                .is_some_and(|view| unique_view_index(config, view.id).is_ok())
        });
        Ok(ResolvedInspection {
            view_index,
            widget_index,
            channel_index,
            field,
            raw_field,
            raw_index,
            id_lookup_unambiguous,
            json_path,
        })
    }

    /// Returns JSON workspace/text epochs and candidate availability, or `None` outside JSON inspection.
    ///
    /// A retained raw target cannot survive an ambiguous owner replacement.
    /// See [`inspected_raw_authority_rechecks_index_ambiguity_missing_owner_applicability_and_exhaustion`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
    fn inspection_epoch(&self) -> Option<(u64, u64, bool)> { self.json.as_ref().map(JsonDraft::inspection_epoch) }

    /// Returns `(undo, redo)` entry counts, each bounded by [`HISTORY_LIMIT`].
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, Selection};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let selection = Selection {
    ///         view: 1,
    ///         widget: Some(1),
    ///     };
    ///     assert_eq!(
    ///         editor.select(selection),
    ///         Ok(editor.revision()),
    ///         "select first widget"
    ///     );
    ///     assert_eq!(
    ///         editor.history_len(),
    ///         (0, 0),
    ///         "selection alone has no undo entry"
    ///     );
    /// }
    /// ```
    #[must_use = "check available undo and redo entries"]
    #[inline]
    pub const fn history_len(&self) -> (usize, usize) { (self.undo.len(), self.redo.len()) }

    /// Returns current editor/action/selection authority for ordinary raw controls.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, RawField};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let token = editor.field_token();
    ///     let field = RawField::ControlHoldMilliseconds;
    ///     let changed = editor.set_raw(editor.field_token(), field, "?".into());
    ///     assert_eq!(changed, Ok(editor.revision()), "retain incomplete edit");
    ///     assert_ne!(editor.field_token(), token, "previous callback retired");
    /// }
    /// ```
    #[must_use = "bind the edit to its original target"]
    #[inline]
    pub const fn field_token(&self) -> FieldToken {
        FieldToken {
            owner: self.owner,
            revision: self.revision,
        }
    }

    /// Returns retained raw controls in replay order; successful complete validation clears this slice.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, RawField};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let field = RawField::ControlHoldMilliseconds;
    ///     let changed = editor.set_raw(editor.field_token(), field, "?".into());
    ///     assert_eq!(changed, Ok(editor.revision()), "retain incomplete edit");
    ///     assert!(
    ///         editor
    ///             .raw_fields()
    ///             .first()
    ///             .is_some_and(|input| input.text == "?"),
    ///         "repair text"
    ///     );
    /// }
    /// ```
    #[must_use = "show retained inputs during repair"]
    #[inline]
    pub fn raw_fields(&self) -> &[RawInput] { &self.raw }

    /// Inspector reveal seam for inactive preferences. Raw drafts and precise
    /// shared errors both keep their actual controls visible, including future
    /// candidate adapters that have not constructed per-field raw text.
    /// Returns whether widget `id` owns any retained `fields` or the precise `validation_field` error.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_config::Field;
    /// use dashboard_configurator::editor::{Editor, WidgetField};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert!(
    ///         !editor.widget_fields_need_repair(1, &[WidgetField::Label], Field::Label),
    ///         "valid first label"
    ///     );
    /// }
    /// ```
    #[must_use = "keep required repair controls visible"]
    #[inline]
    pub fn widget_fields_need_repair(
        &self,
        id: u16,
        fields: &[WidgetField],
        validation_field: Field,
    ) -> bool {
        self.raw.iter().any(
            |input| matches!(input.field, RawField::Widget(widget, field) if widget == id && fields.contains(&field)),
        ) || matches!(self.draft_error, Some(EditorError::Validation(error)) if error.widget == Some(id) && error.field == validation_field)
    }

    /// Returns the retained visual/raw failure, or `None` when no such draft needs repair.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError, RawField};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert_eq!(editor.draft_error(), None, "initially valid");
    ///     let field = RawField::ControlHoldMilliseconds;
    ///     let changed = editor.set_raw(editor.field_token(), field, "?".into());
    ///     assert_eq!(changed, Ok(editor.revision()), "retain incomplete edit");
    ///     assert_eq!(
    ///         editor.draft_error(),
    ///         Some(EditorError::Parse(field)),
    ///         "parser issue"
    ///     );
    /// }
    /// ```
    #[must_use = "report the active rejection"]
    #[inline]
    pub const fn draft_error(&self) -> Option<EditorError> { self.draft_error }

    /// Returns whether raw or rejected visual state exists; JSON/startup drafts have separate gates.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, RawField};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let field = RawField::ControlHoldMilliseconds;
    ///     let changed = editor.set_raw(editor.field_token(), field, "?".into());
    ///     assert_eq!(changed, Ok(editor.revision()), "retain incomplete edit");
    ///     assert!(editor.has_invalid_draft(), "pending numeric repair");
    /// }
    /// ```
    #[must_use = "block publication until repaired"]
    #[inline]
    pub const fn has_invalid_draft(&self) -> bool { !self.raw.is_empty() || self.rejected.is_some() }

    /// Inspection-only candidate. It never replaces the accepted document or
    /// enters serialization, acquisition, history, or firmware configuration.
    /// Returns a replayed candidate retaining all raw strings, or `None` without a visual/raw draft.
    /// Keeps the original failure, falling back to the first replay failure for incomplete state.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, RawField};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert!(editor.diagnostic().is_none(), "valid");
    ///     let field = RawField::ControlHoldMilliseconds;
    ///     let changed = editor.set_raw(editor.field_token(), field, "?".into());
    ///     assert_eq!(changed, Ok(editor.revision()), "retain incomplete edit");
    ///     assert!(
    ///         editor
    ///             .diagnostic()
    ///             .is_some_and(|draft| draft.raw.len() == 1),
    ///         "one retained input"
    ///     );
    /// }
    /// ```
    #[must_use = "present the unvalidated draft separately"]
    #[inline]
    pub fn diagnostic(&self) -> Option<Draft> {
        if !self.has_invalid_draft() {
            return None;
        }
        let mut config = self.editing_config().clone();
        let mut first_error = self.draft_error;
        for input in &self.raw {
            // Continue so unrelated valid edits remain visible with the original raw text.
            if let Err(failure) = apply_raw(&mut config, input) {
                first_error = first_error.or(Some(failure));
            }
        }
        Some(Draft {
            config,
            raw: self.raw.clone(),
            error: first_error.unwrap_or(EditorError::InvalidDraft),
        })
    }

    /// Returns current gesture ownership, or `None` after cancellation, completion or a retiring edit.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor,PointerTarget};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert_eq!(editor.active_pointer(),None,"no gesture");
    ///     let token=editor.begin_pointer(7,PointerTarget::Widget(1));
    ///     assert!(matches!(token,Ok(current) if editor.active_pointer()==Some(current)),"captured");
    /// }
    /// ```
    #[must_use = "route input to the captured gesture"]
    #[inline]
    pub const fn active_pointer(&self) -> Option<PointerToken> { self.pointer }

    /// Returns whether `token` owns the current revision's import with no invalid visual or pending JSON draft.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let import=editor.begin_import();
    ///     assert!(matches!(import,Ok(token) if editor.import_is_current(token)),"current import");
    /// }
    /// ```
    #[must_use = "reject stale import completions"]
    #[inline]
    pub fn import_is_current(
        &self,
        token: ImportToken,
    ) -> bool {
        self.import == Some(token)
            && token.revision == self.revision
            && !self.has_invalid_draft()
            && !self.has_pending_json()
    }

    /// Returns the last acknowledged persisted revision, including late writes, or `None` before one is known.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert_eq!(editor.last_saved_revision(), None, "unsaved");
    ///     let save = editor.begin_save();
    ///     assert_eq!(
    ///         save.and_then(|request| editor.acknowledge_save(request.token(), Ok(()))),
    ///         Ok(()),
    ///         "confirm write"
    ///     );
    ///     assert_eq!(
    ///         editor.last_saved_revision(),
    ///         Some(editor.revision()),
    ///         "persisted revision"
    ///     );
    /// }
    /// ```
    #[must_use = "distinguish saved and current revisions"]
    #[inline]
    pub const fn last_saved_revision(&self) -> Option<Revision> { self.saved_revision }

    /// Check immediately before a prepared write. Serialize browser writes;
    /// never interpret a cancelled timer as a successful storage completion.
    /// Returns whether `token` still owns this revision's write and lifecycle/data gates permit it.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let save=editor.begin_save();
    ///     assert!(matches!(save,Ok(request) if editor.save_is_current(request.token())),"pending write");
    /// }
    /// ```
    #[must_use = "check immediately before writing"]
    #[inline]
    pub fn save_is_current(
        &self,
        token: SaveToken,
    ) -> bool {
        self.save == Some(token) && token.revision == self.revision && self.snapshot_state_block().is_none()
    }

    /// Returns invalid, saving, failed, saved or dirty status in that priority order; no storage I/O occurs.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor,SaveStatus};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let save=editor.begin_save();
    ///     assert!(matches!(save,Ok(request) if editor.save_is_current(request.token())),"write pending");
    ///     assert_eq!(editor.save_status(),SaveStatus::Saving,"not yet saved");
    /// }
    /// ```
    #[must_use = "report persistence state"]
    #[inline]
    pub fn save_status(&self) -> SaveStatus {
        if self.has_invalid_draft()
            || self.has_pending_json()
            || self.has_startup_draft()
            || self.artwork_geometry_mismatch()
        {
            SaveStatus::InvalidDraft
        } else if self.save.is_some() {
            SaveStatus::Saving
        } else if let Some(failure) = self.save_failure {
            SaveStatus::Failed(failure)
        } else if self.saved_revision == Some(self.revision) {
            SaveStatus::Saved
        } else {
            SaveStatus::Dirty
        }
    }

    /// Return the exact versioned bytes to write. This does not claim that any
    /// storage operation succeeded; the adapter must acknowledge its result.
    /// Returns frozen envelope/project and a newly issued write token; admission/encoding/counter errors
    /// leave issuance and existing save state unchanged.
    ///
    /// # Errors
    ///
    /// Blocked snapshots, serialization failure or exhausted request identities prevent issuance.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError, RawField};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let field = RawField::ControlHoldMilliseconds;
    ///     let changed = editor.set_raw(editor.field_token(), field, "?".into());
    ///     assert_eq!(changed, Ok(editor.revision()), "retain incomplete edit");
    ///     assert!(
    ///         matches!(editor.begin_save(), Err(EditorError::InvalidDraft)),
    ///         "repair before publication"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn begin_save(&mut self) -> Result<SaveRequest, EditorError> {
        self.ensure_snapshot_ready()?;
        let request = self.next_request()?;
        let json = self.serialize_saved_envelope()?;
        let project = self.accepted_project()?;
        self.request = request;
        let token = SaveToken {
            owner: self.owner,
            request,
            revision: self.revision,
        };
        self.save = Some(token);
        self.save_failure = None;
        Ok(SaveRequest { token, json, project })
    }

    /// Exact browser-storage bytes without issuing a request or changing save
    /// status. Resource inspection uses this only after the same admission gate.
    /// Returns bounded JSON or a snapshot-admission/serialization error.
    ///
    /// # Errors
    ///
    /// Returns the snapshot blocker or serialization error.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError, RawField};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let field = RawField::ControlHoldMilliseconds;
    ///     let changed = editor.set_raw(editor.field_token(), field, "?".into());
    ///     assert_eq!(changed, Ok(editor.revision()), "retain incomplete edit");
    ///     assert!(
    ///         matches!(editor.saved_envelope_json(), Err(EditorError::InvalidDraft)),
    ///         "repair before publication"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn saved_envelope_json(&self) -> Result<String, EditorError> {
        self.ensure_snapshot_ready()?;
        self.serialize_saved_envelope()
    }

    /// Returns bounded selection/config/startup/artwork-identity JSON; serialization/size errors retain state.
    /// Caller must enforce snapshot admission before using these bytes for persistence.
    ///
    /// # Errors
    ///
    /// Rejects an unencodable or oversized saved envelope.
    ///
    /// The saved JSON preserves the renamed view.
    /// See [`saved_project_and_draft_barriers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
    fn serialize_saved_envelope(&self) -> Result<String, EditorError> {
        let envelope = SavedEnvelope {
            editor_version: SAVED_STATE_VERSION,
            selected_view: self.selection().view,
            selected_widget: self.selection().widget,
            config: self.preview().config(),
            startup: self.accepted.startup,
            artwork: self.accepted.artwork.as_ref().map(|artwork| artwork.identity()),
        };
        let json = serde_json::to_string(&envelope).map_err(|error| json_error(&error))?;
        if json.len() > MAX_SAVED_BYTES {
            return Err(EditorError::Codec(ConfigError::Length));
        }
        Ok(json)
    }

    /// Retire the matching `token` after the adapter rejected a write before submission.
    ///
    /// Return true only if this retired the active request. Older or foreign
    /// tokens cannot retire a newer save. No saved revision or storage fault
    /// is inferred. Use [`Self::acknowledge_save`] for actual write outcomes.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, SaveStatus};
    /// let mut editor = Editor::try_default()?;
    /// let save = editor.begin_save()?;
    /// let import = editor.begin_import()?;
    /// assert!(!editor.save_is_current(save.token()));
    /// assert!(editor.retire_unwritten_save(save.token()));
    /// editor.cancel_import(import)?;
    /// assert_ne!(editor.save_status(), SaveStatus::Saving);
    /// # Ok::<(), dashboard_configurator::editor::EditorError>(())
    /// ```
    #[inline]
    #[must_use = "Distinguish an unwritten snapshot from a superseded request."]
    pub fn retire_unwritten_save(
        &mut self,
        token: SaveToken,
    ) -> bool {
        if self.save != Some(token) {
            return false;
        }
        self.save = None;
        true
    }

    /// `Ok(())` means these bytes were actually written. If an older write
    /// completed late, remember its revision without accepting its stale token
    /// as current. This prevents a newer document falsely remaining "Saved".
    /// `token` identifies the actual write and `result` its storage outcome. Returns success for a current
    /// successful write, or stale/draft/storage failure. A successful stale same-owner write still updates
    /// the recorded persisted revision; it never publishes editor content.
    ///
    /// # Errors
    ///
    /// Rejects stale completions and reports storage failures without claiming new durability.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError, StorageFailure};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let save = editor.begin_save();
    ///     let result = save.and_then(|request| {
    ///         editor.acknowledge_save(request.token(), Err(StorageFailure::Quota))
    ///     });
    ///     assert_eq!(
    ///         result,
    ///         Err(EditorError::Storage(StorageFailure::Quota)),
    ///         "retain storage failure"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn acknowledge_save(
        &mut self,
        token: SaveToken,
        result: Result<(), StorageFailure>,
    ) -> Result<(), EditorError> {
        if self.save != Some(token) || token.revision != self.revision {
            if token.owner == self.owner && result.is_ok() {
                self.saved_revision = Some(token.revision);
                self.save_failure = None;
            }
            return Err(EditorError::StaleToken);
        }
        self.ensure_clean()?;
        self.save = None;
        match result {
            Ok(()) => {
                self.saved_revision = Some(token.revision);
                self.save_failure = None;
                Ok(())
            }
            Err(failure) => {
                self.save_failure = Some(failure);
                Err(EditorError::Storage(failure))
            }
        }
    }

    /// Restore at application initialization. Imported files use the tokened
    /// import methods so a delayed read cannot replace an already edited app.
    /// Returns an editor restored from bounded `bytes`, marked saved at revision zero.
    /// Rejects envelope/schema/selection errors, custom/artwork-dependent state and owner exhaustion.
    ///
    /// # Errors
    ///
    /// Rejects invalid envelopes, versions, configuration, selection or exhausted editor identities.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError};
    /// assert!(
    ///     matches!(Editor::from_saved_state(b"{"), Err(EditorError::Codec(_))),
    ///     "malformed envelope"
    /// );
    /// ```
    #[inline]
    pub fn from_saved_state(bytes: &[u8]) -> Result<Self, EditorError> {
        if bytes.len() > MAX_SAVED_BYTES {
            return Err(EditorError::Codec(ConfigError::Length));
        }
        let envelope: SavedEnvelope<Box<RawValue>> =
            serde_json::from_slice(bytes).map_err(|error| json_error(&error))?;
        if envelope.editor_version != SAVED_STATE_VERSION {
            return Err(EditorError::SavedVersion);
        }
        let selection = Selection {
            view: envelope.selected_view,
            widget: envelope.selected_widget,
        };
        let restored = from_json_bytes(envelope.config.get().as_bytes()).map_err(EditorError::Codec)?;
        if !envelope.startup.valid()
            || envelope.artwork.is_some()
            || envelope.startup.theme == startup::StartupTheme::Custom
        {
            return Err(EditorError::Project(ProjectError::Profile));
        }
        let mut editor = Self::restore_selection(&restored, selection, &NEXT_EDITOR)?;
        editor.accepted.startup = envelope.startup;
        Ok(editor)
    }

    /// Restore the atomically stored complete project and its bounded selection envelope.
    /// Returns a saved editor from project `bytes` and matching `envelope`; decode, identity,
    /// schema/selection and owner-counter failures reject the complete restore.
    ///
    /// # Errors
    ///
    /// Rejects invalid state, inconsistent project data or exhausted owner identities.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError};
    /// assert!(
    ///     matches!(
    ///         Editor::from_project_saved(&[], "{}"),
    ///         Err(EditorError::Project(_))
    ///     ),
    ///     "missing archive"
    /// );
    /// ```
    #[inline]
    pub fn from_project_saved(
        bytes: &[u8],
        envelope: &str,
    ) -> Result<Self, EditorError> {
        let project = Project::decode(bytes).map_err(EditorError::Project)?;
        Self::from_prepared_project_saved(project, envelope)
    }

    /// Returns a saved editor from prepared `project` and bounded `envelope` only when dashboard bytes,
    /// startup and artwork identity agree exactly. Schema/project/selection/counter errors reject restoration.
    ///
    /// # Errors
    ///
    /// Rejects mismatched saved state and project metadata or unavailable editor identities.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let restored = editor
    ///         .accepted_project()
    ///         .and_then(|project| Editor::from_prepared_project_saved(project, "{"));
    ///     assert!(
    ///         matches!(restored, Err(EditorError::Codec(_))),
    ///         "malformed saved envelope"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn from_prepared_project_saved(
        project: Project,
        envelope: &str,
    ) -> Result<Self, EditorError> {
        if envelope.len() > MAX_SAVED_BYTES {
            return Err(EditorError::Codec(ConfigError::Length));
        }
        let saved: SavedEnvelope<Box<RawValue>> = serde_json::from_str(envelope).map_err(|error| json_error(&error))?;
        if saved.editor_version != SAVED_STATE_VERSION {
            return Err(EditorError::SavedVersion);
        }

        let dashboard = from_json_bytes(saved.config.get().as_bytes()).map_err(EditorError::Codec)?;
        let expected =
            Project::new(&dashboard, saved.startup, project.artwork().cloned()).map_err(EditorError::Project)?;
        if expected.dashboard_bytes() != project.dashboard_bytes()
            || saved.startup != project.profile()
            || saved.artwork != project.artwork().map(|artwork| artwork.identity())
        {
            return Err(EditorError::Project(ProjectError::Integrity));
        }
        let selection = Selection {
            view: saved.selected_view,
            widget: saved.selected_widget,
        };
        let mut editor = Self::restore_selection(&dashboard, selection, &NEXT_EDITOR)?;
        editor.accepted.startup = project.profile();
        editor.accepted.artwork = project.into_artwork();
        Ok(editor)
    }

    /// Return a fresh editor with saved `selection` in `dashboard` at revision zero.
    /// Both restore paths use the process-wide `issuer`. A missing view consumes no identity.
    /// See [`restore_checks_selection_before_consuming_the_last_owner`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
    ///
    /// # Errors
    ///
    /// Reject an invalid selection, validation failure or exhausted issuer without replacing the editor.
    fn restore_selection(
        dashboard: &ValidatedConfig,
        selection: Selection,
        issuer: &AtomicUsize,
    ) -> Result<Self, EditorError> {
        check_selection(dashboard.config(), selection)?;
        let mut editor = Self::with_issuer(dashboard.config().clone(), issuer)?;
        editor.accepted.selection = selection;
        editor.saved_revision = Some(editor.revision);
        Ok(editor)
    }

    /// Returns a new gesture capability binding DOM `pointer_id` to `target` and current view/revision.
    /// Existing widgets are selected first; library additions require clean state. Draft/target/counter errors
    /// reject issuance, while successful issuance replaces previous pointer ownership.
    ///
    /// # Errors
    ///
    /// Pending edits, invalid targets or unavailable request identities prevent capture.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError, PointerTarget};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert_eq!(
    ///         editor.begin_pointer(7, PointerTarget::Widget(0)),
    ///         Err(EditorError::MissingWidget(0)),
    ///         "unknown widget"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn begin_pointer(
        &mut self,
        pointer_id: i32,
        target: PointerTarget,
    ) -> Result<PointerToken, EditorError> {
        self.ensure_no_json()?;
        match target {
            PointerTarget::Library(_) => self.ensure_clean()?,
            PointerTarget::Widget(_) if !self.can_edit_layout() => return Err(EditorError::InvalidDraft),
            PointerTarget::Widget(_) => {}
        }
        let request = self.next_request()?;
        let revision = if let PointerTarget::Widget(id) = target {
            let config = self.editing_config();
            if config
                .widgets
                .get(widget_index(config, id)?)
                .ok_or(EditorError::InvalidIndex)?
                .view
                != self.selection().view
            {
                return Err(EditorError::SelectionMismatch);
            }
            self.select(Selection {
                view: self.selection().view,
                widget: Some(id),
            })?
        } else {
            self.revision
        };
        self.request = request;
        let token = PointerToken {
            owner: self.owner,
            request,
            revision,
            pointer_id,
            target,
            view: self.selection().view,
        };
        self.pointer = Some(token);
        Ok(token)
    }

    /// Consumes current `token` only for matching DOM `pointer_id`, then applies grid `placement`.
    /// Returns the edit revision or stale/edit error. A failed placement may remain as a rejected candidate;
    /// the consumed gesture is never automatically resumed.
    ///
    /// # Errors
    ///
    /// Rejects stale ownership, invalid placement or a failed edit.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_config::{Placement, Span};
    /// use dashboard_configurator::editor::{Editor, EditorError, PointerTarget};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let token = editor.begin_pointer(7, PointerTarget::Widget(1));
    ///     let placement = Placement {
    ///         column: 0,
    ///         row: 0,
    ///         span: Span::OneByOne,
    ///     };
    ///     assert_eq!(
    ///         token.and_then(|key| editor.commit_pointer(key, 8, placement)),
    ///         Err(EditorError::StaleToken),
    ///         "different pointer"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn commit_pointer(
        &mut self,
        token: PointerToken,
        pointer_id: i32,
        placement: Placement,
    ) -> Result<Revision, EditorError> {
        if self.pointer != Some(token) || token.revision != self.revision || token.pointer_id != pointer_id {
            return Err(EditorError::StaleToken);
        }
        self.pointer = None;
        let edit = match token.target {
            PointerTarget::Widget(id) => Edit::PlaceWidget { id, placement },
            PointerTarget::Library(channel) => {
                Edit::AddWidget {
                    view: token.view,
                    channel,
                    placement,
                }
            }
        };
        self.apply(edit)
    }

    /// Clears gesture ownership if `token` is current; returns success or stale-token error without changing history.
    ///
    /// # Errors
    ///
    /// Rejects a gesture that no longer owns the pointer.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError, PointerTarget};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let token = editor.begin_pointer(7, PointerTarget::Widget(1));
    ///     assert_eq!(
    ///         token.and_then(|key| editor.cancel_pointer(key)),
    ///         Ok(()),
    ///         "first release"
    ///     );
    ///     assert_eq!(
    ///         token.and_then(|key| editor.cancel_pointer(key)),
    ///         Err(EditorError::StaleToken),
    ///         "replay"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn cancel_pointer(
        &mut self,
        token: PointerToken,
    ) -> Result<(), EditorError> {
        if self.pointer != Some(token) {
            return Err(EditorError::StaleToken);
        }
        self.pointer = None;
        Ok(())
    }

    /// Returns a new import capability for clean state, replacing prior import and cancelling pointer ownership.
    /// Draft/counter errors preserve state; this method performs no file read or worker operation.
    ///
    /// # Errors
    ///
    /// Conflicting edits or exhausted request identities prevent import.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError, RawField};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let field = RawField::ControlHoldMilliseconds;
    ///     let changed = editor.set_raw(editor.field_token(), field, "?".into());
    ///     assert_eq!(changed, Ok(editor.revision()), "retain incomplete edit");
    ///     assert_eq!(
    ///         editor.begin_import(),
    ///         Err(EditorError::InvalidDraft),
    ///         "repair before import"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn begin_import(&mut self) -> Result<ImportToken, EditorError> {
        self.ensure_clean()?;
        self.request = self.next_request()?;
        let token = ImportToken {
            owner: self.owner,
            request: self.request,
            revision: self.revision,
        };
        self.import = Some(token);
        self.pointer = None;
        Ok(token)
    }

    /// Check the token before parsing. A failed import consumes its request but
    /// leaves the accepted document, history, selection, and revision intact.
    /// `token` owns the read; `format` selects decoding of bounded `bytes`. Returns the publication revision
    /// or stale/draft/codec/project/counter error. Dashboard-only imports retain startup and artwork.
    ///
    /// # Errors
    ///
    /// Rejects stale requests, decoding failures, invalid selections and unavailable revisions.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError, ImportFormat};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let import = editor.begin_import();
    ///     assert!(
    ///         matches!(
    ///             import.and_then(|token| editor.complete_import(token, ImportFormat::Binary, &[])),
    ///             Err(EditorError::Codec(_))
    ///         ),
    ///         "missing binary header"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn complete_import(
        &mut self,
        token: ImportToken,
        format: ImportFormat,
        bytes: &[u8],
    ) -> Result<Revision, EditorError> {
        let parse = match format {
            ImportFormat::Project => return self.complete_project_import(token, bytes),
            ImportFormat::Json => from_json_bytes,
            ImportFormat::Binary => decode,
        };
        if self.import != Some(token) || token.revision != self.revision {
            return Err(EditorError::StaleToken);
        }
        self.ensure_clean()?;
        self.import = None;
        let preview = parse(bytes).map_err(EditorError::Codec)?;
        let selection = Selection {
            view: preview.config().boot_view,
            widget: None,
        };
        let revision = self.next_revision()?;
        self.accept_validated(preview, selection).map(|_| ())?;
        self.changed(revision);
        self.accepted_revision = revision;
        Ok(self.revision)
    }

    /// Clears current `token` ownership; returns success or stale-token error. Adapters must cancel their I/O
    /// separately.
    ///
    /// # Errors
    ///
    /// Rejects a request that no longer owns the import.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let import = editor.begin_import();
    ///     assert_eq!(
    ///         import.and_then(|key| editor.cancel_import(key)),
    ///         Ok(()),
    ///         "cancel"
    ///     );
    ///     assert_eq!(
    ///         import.and_then(|key| editor.cancel_import(key)),
    ///         Err(EditorError::StaleToken),
    ///         "already cancelled"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn cancel_import(
        &mut self,
        token: ImportToken,
    ) -> Result<(), EditorError> {
        if self.import != Some(token) {
            return Err(EditorError::StaleToken);
        }
        self.import = None;
        Ok(())
    }

    /// A successful call accepts the raw keystroke, which can still leave an
    /// invalid draft. Render `diagnostic` with a prominent invalid label.
    /// Inputs beyond the explicit editor bound are rejected without accepting
    /// the keystroke; controls should display state read back from this reducer.
    /// `token` binds current selection, `field` selects an applicable control, and `text` is UTF-8 bounded.
    /// Returns the new action revision; stale/draft/target/capacity/counter errors reject the keystroke.
    ///
    /// # Errors
    ///
    /// Rejects stale or unavailable fields. Invalid input may remain visible for repair.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError, RawField};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// let separate = Editor::try_default();
    /// assert!(separate.is_ok(), "independent editor admitted");
    /// if let Ok(mut editor) = initial
    ///     && let Ok(another_editor) = separate
    /// {
    ///     assert_ne!(editor.stamp(), another_editor.stamp(), "distinct owners");
    ///     let foreign = another_editor.field_token();
    ///     assert_eq!(
    ///         editor.set_raw(foreign, RawField::ViewName(1), "New".into()),
    ///         Err(EditorError::StaleToken),
    ///         "foreign callback"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn set_raw(
        &mut self,
        token: FieldToken,
        field: RawField,
        text: String,
    ) -> Result<Revision, EditorError> {
        if token != self.field_token() {
            return Err(EditorError::StaleToken);
        }
        self.ensure_no_json()?;
        if text.len() > MAX_RAW_TEXT_BYTES {
            return Err(EditorError::RawTooLong);
        }
        // A retained raw field remains repairable after a mapping operation
        // creates a rejected candidate. It must still exist and apply to the
        // current candidate; the accepted document cannot prove that target.
        check_raw_target(self.editing_config(), self.selection(), field)?;
        self.set_raw_transaction(field, text)
    }

    /// Repair only the actual retained raw entry authorized by a current
    /// inspection capability. This does not select its owner or permit new
    /// arbitrary fields; ordinary `set_raw` retains its selection guard.
    /// `target` must resolve a retained raw entry; `text` replaces its bounded contents.
    /// Returns the action revision even if still invalid, or an admission/identity/target/capacity error.
    ///
    /// # Errors
    ///
    /// Rejects stale or ambiguous targets. Invalid input remains available for repair.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError, InspectionOwner};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let root = editor.object_inspection_target(InspectionOwner::Root);
    ///     assert_eq!(
    ///         root.and_then(|target| editor.set_inspected_raw(target, "123".into())),
    ///         Err(EditorError::FieldUnavailable),
    ///         "object is not retained input"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn set_inspected_raw(
        &mut self,
        target: InspectionTarget,
        text: String,
    ) -> Result<Revision, EditorError> {
        self.ensure_no_json()?;
        let resolved = self.inspect(target)?;
        let field = resolved.raw_field.ok_or(EditorError::FieldUnavailable)?;
        check_raw_available(self.editing_config(), field)?;
        self.set_raw_transaction(field, text)
    }

    /// Explicit clean accepted-object editing without changing persisted selection.
    /// Invalid repair remains restricted to a genuine retained Raw capability.
    /// `target` must name an unambiguous accepted object owning `field`; `text` is bounded replacement text.
    /// Returns the action revision even if validation then retains a draft; admission/target/counter errors precede
    /// mutation.
    ///
    /// # Errors
    ///
    /// Rejects mismatched owners, unavailable fields and failed draft admission.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError, InspectionOwner, RawField};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let root = editor.object_inspection_target(InspectionOwner::Root);
    ///     assert_eq!(
    ///         root.and_then(|target| {
    ///             editor.set_located_raw(target, RawField::ViewName(1), "New".into())
    ///         }),
    ///         Err(EditorError::FieldUnavailable),
    ///         "root cannot rename view"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn set_located_raw(
        &mut self,
        target: InspectionTarget,
        field: RawField,
        text: String,
    ) -> Result<Revision, EditorError> {
        self.ensure_snapshot_ready()?;
        let resolved = self.inspect(target)?;
        let InspectionKey::Object(owner) = target.key else {
            return Err(EditorError::FieldUnavailable);
        };
        let config = self.preview().config();
        let matches = match (owner, field) {
            (InspectionOwner::Widget { index }, RawField::Widget(id, _)) => {
                config.widgets.get(index).is_some_and(|widget| widget.id == id)
            }
            (InspectionOwner::View { index }, RawField::ViewName(id)) => {
                config.views.get(index).is_some_and(|view| view.id == id)
            }
            (InspectionOwner::Channel(selected), RawField::Source(channel, _) | RawField::HistorySeconds(channel)) => {
                selected == channel
            }
            (
                InspectionOwner::Root,
                RawField::Fuel(_)
                | RawField::Led { warning: _, field: _ }
                | RawField::Ble(_)
                | RawField::ControlHoldMilliseconds
                | RawField::WarningPageMilliseconds
                | RawField::WarningColor { foreground: _ },
            ) => true,
            _ => false,
        };
        if !matches || !resolved.id_lookup_unambiguous {
            return Err(EditorError::FieldUnavailable);
        }
        check_raw_available(config, field)?;
        self.set_raw_transaction(field, text)
    }

    /// Replaces/adds bounded `text` for already-authorized `field`, then replays all retained raw controls.
    /// Returns the advanced revision whether accepted or retained invalid; capacity/counter errors reject the
    /// keystroke. Only fully validated content enters history. Raw replay stops at its first error in this
    /// transaction.
    ///
    /// # Errors
    ///
    /// Preflight errors preserve the draft. Parsing or validation failures retain repairable input.
    ///
    /// An incomplete ratio remains editable and does not replace accepted preferences.
    /// See [`saved_project_and_draft_barriers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
    fn set_raw_transaction(
        &mut self,
        field: RawField,
        text: String,
    ) -> Result<Revision, EditorError> {
        if text.len() > MAX_RAW_TEXT_BYTES {
            return Err(EditorError::RawTooLong);
        }
        let revision = self.next_revision()?;
        let mut fields = self.raw.clone();
        if let Some(input) = fields.iter_mut().find(|input| input.field == field) {
            input.text = text;
        } else {
            if fields.len() == MAX_RAW_FIELDS {
                return Err(EditorError::RawCapacity);
            }
            fields.push(RawInput { field, text });
        }
        let mut config = self.editing_config().clone();
        let result = fields
            .iter()
            .try_for_each(|input| apply_raw(&mut config, input))
            .and_then(|()| validate(config.clone()).map_err(EditorError::Validation));
        match result {
            Ok(preview) => {
                self.accept_validated(preview, self.selection()).map(|_| ())?;
                self.raw.clear();
                self.rejected = None;
                self.draft_error = None;
                // Correcting an invalid draft back to its original value is
                // still a new interaction and must retire earlier callbacks.
                self.changed(revision);
                self.accepted_revision = revision;
            }
            Err(error) => {
                if let Some(rejected) = self.rejected.as_mut() {
                    rejected.config = config;
                }
                self.raw = fields;
                self.draft_error = Some(error);
                self.changed(revision);
            }
        }
        Ok(self.revision)
    }

    /// Clears visual/raw rejection without history; returns the advanced revision, or unchanged revision if clean.
    /// Pending JSON/startup and counter errors preserve the draft.
    ///
    /// # Errors
    ///
    /// Conflicting edits or exhausted revisions prevent discard.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let opened = editor.open_json();
    ///     let pending = opened.and_then(|handle| editor.set_json_text(handle, "{".into()));
    ///     assert_eq!(
    ///         pending.map(|_| editor.has_pending_json()),
    ///         Ok(true),
    ///         "retain text"
    ///     );
    ///     assert_eq!(
    ///         editor.discard_raw(),
    ///         Err(EditorError::JsonPending),
    ///         "cannot discard JSON through raw controls"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn discard_raw(&mut self) -> Result<Revision, EditorError> {
        self.ensure_no_json()?;
        if self.has_invalid_draft() {
            let revision = self.next_revision()?;
            self.raw.clear();
            self.rejected = None;
            self.draft_error = None;
            self.changed(revision);
            self.accepted_revision = revision;
        }
        Ok(self.revision)
    }

    /// Returns accepted dashboard-only JSON; admission/codec errors block export. Startup/artwork are omitted.
    ///
    /// # Errors
    ///
    /// Rejects blocked snapshots or JSON serialization errors.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError, RawField};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let field = RawField::ControlHoldMilliseconds;
    ///     let changed = editor.set_raw(editor.field_token(), field, "?".into());
    ///     assert_eq!(changed, Ok(editor.revision()), "retain incomplete edit");
    ///     assert!(
    ///         matches!(editor.export_json(), Err(EditorError::InvalidDraft)),
    ///         "repair before publication"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn export_json(&self) -> Result<String, EditorError> {
        self.ensure_snapshot_ready()?;
        to_json(self.preview()).map_err(EditorError::Codec)
    }

    /// Returns exact-length accepted dashboard binary, bounded by [`MAX_FILE_BYTES`]; startup/artwork are omitted.
    /// Snapshot-admission or codec errors return no export.
    ///
    /// # Errors
    ///
    /// Rejects blocked snapshots or binary encoding errors.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError, RawField};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let field = RawField::ControlHoldMilliseconds;
    ///     let changed = editor.set_raw(editor.field_token(), field, "?".into());
    ///     assert_eq!(changed, Ok(editor.revision()), "retain incomplete edit");
    ///     assert!(
    ///         matches!(editor.export_binary(), Err(EditorError::InvalidDraft)),
    ///         "repair before publication"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn export_binary(&self) -> Result<Vec<u8>, EditorError> {
        self.ensure_snapshot_ready()?;
        let mut bytes = vec![0; MAX_FILE_BYTES];
        let len = encode(self.preview(), &mut bytes).map_err(EditorError::Codec)?.len();
        bytes.truncate(len);
        Ok(bytes)
    }

    /// Returns the selected widget's appearance for current `stamp`; stale, snapshot or selection errors reject
    /// capture.
    ///
    /// # Errors
    ///
    /// Requires a clean selection resolving to one widget.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert!(
    ///         matches!(
    ///             editor.selected_appearance(editor.stamp()),
    ///             Err(EditorError::SelectionMismatch)
    ///         ),
    ///         "select a widget"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn selected_appearance(
        &self,
        stamp: EditorStamp,
    ) -> Result<AppearanceSnapshot, EditorError> {
        if stamp != self.stamp() {
            return Err(EditorError::StaleToken);
        }
        self.ensure_snapshot_ready()?;
        let id = self.accepted.selection.widget.ok_or(EditorError::SelectionMismatch)?;
        let index = unique_widget_index(self.preview().config(), id)?;
        Ok(AppearanceSnapshot::from_widget(
            self.preview()
                .config()
                .widgets
                .get(index)
                .ok_or(EditorError::InvalidIndex)?,
        ))
    }

    /// Returns immutable appearance intent binding validated `snapshot` and `scope` to current `stamp` and selection.
    /// Stale, snapshot-admission, appearance-validation and target errors reject issuance without mutation.
    ///
    /// # Errors
    ///
    /// Rejects stale or unresolved appearance targets.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::appearance_presets::AppearanceScope;
    /// use dashboard_configurator::editor::{Editor, EditorError, Selection};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// let separate = Editor::try_default();
    /// assert!(separate.is_ok(), "independent editor admitted");
    /// if let Ok(mut editor) = initial
    ///     && let Ok(another_editor) = separate
    /// {
    ///     assert_ne!(editor.stamp(), another_editor.stamp(), "distinct owners");
    ///     let selection = Selection {
    ///         view: 1,
    ///         widget: Some(1),
    ///     };
    ///     assert_eq!(
    ///         editor.select(selection),
    ///         Ok(editor.revision()),
    ///         "select first widget"
    ///     );
    ///     let stamp = editor.stamp();
    ///     let snapshot = editor.selected_appearance(stamp);
    ///     let other = another_editor.stamp();
    ///     assert!(
    ///         matches!(
    ///             snapshot.and_then(|style| {
    ///                 editor.appearance_request(AppearanceScope::Selected, style, other)
    ///             }),
    ///             Err(EditorError::StaleToken)
    ///         ),
    ///         "foreign destination"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn appearance_request(
        &self,
        scope: AppearanceScope,
        snapshot: AppearanceSnapshot,
        stamp: EditorStamp,
    ) -> Result<AppearanceRequest, EditorError> {
        if stamp != self.stamp() {
            return Err(EditorError::StaleToken);
        }
        self.ensure_snapshot_ready()?;
        snapshot.validate()?;
        let config = self.preview().config();
        let owner = match scope {
            AppearanceScope::Selected => {
                InspectionOwner::Widget {
                    index: unique_widget_index(
                        config,
                        self.accepted.selection.widget.ok_or(EditorError::SelectionMismatch)?,
                    )?,
                }
            }
            AppearanceScope::ThisView => {
                InspectionOwner::View {
                    index: unique_view_index(config, self.accepted.selection.view)?,
                }
            }
            AppearanceScope::AllWidgets => InspectionOwner::Root,
        };
        Ok(AppearanceRequest::new(
            stamp,
            self.object_inspection_target(owner)?,
            scope,
            snapshot,
        ))
    }

    /// Returns resolved ownership for `request` after rechecking stamp, admission, snapshot and target uniqueness.
    /// Any stale, blocked, invalid or ambiguous request returns an error without mutation.
    ///
    /// # Errors
    ///
    /// Requires the original clean action stamp and matching source and destination.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::appearance_presets::AppearanceScope;
    /// use dashboard_configurator::editor::{Editor, EditorError, Selection};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// let separate = Editor::try_default();
    /// assert!(separate.is_ok(), "independent editor admitted");
    /// if let Ok(mut editor) = initial
    ///     && let Ok(other) = separate
    /// {
    ///     assert_ne!(editor.stamp(), other.stamp(), "distinct owners");
    ///     let selection = Selection {
    ///         view: 1,
    ///         widget: Some(1),
    ///     };
    ///     assert_eq!(
    ///         editor.select(selection),
    ///         Ok(editor.revision()),
    ///         "select first widget"
    ///     );
    ///     let stamp = editor.stamp();
    ///     let snapshot = editor.selected_appearance(stamp);
    ///     let request = snapshot
    ///         .and_then(|style| editor.appearance_request(AppearanceScope::Selected, style, stamp));
    ///     assert!(
    ///         matches!(
    ///             request.and_then(|offer| Editor::check_appearance_request(&other, offer)),
    ///             Err(EditorError::StaleToken)
    ///         ),
    ///         "owner changed"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn check_appearance_request(
        &self,
        request: AppearanceRequest,
    ) -> Result<ResolvedInspection, EditorError> {
        if request.stamp() != self.stamp() {
            return Err(EditorError::StaleToken);
        }
        self.ensure_snapshot_ready()?;
        request.snapshot().validate()?;
        let resolved = self.inspect(request.target())?;
        if !resolved.id_lookup_unambiguous {
            return Err(EditorError::AmbiguousTarget);
        }
        Ok(resolved)
    }

    /// Applies checked `request` to disposable `config` and returns affected/skipped counts.
    /// Admission/target errors abort; the candidate is not a validation proof and is never published here.
    ///
    /// # Errors
    ///
    /// Rejects stale requests, missing targets or inapplicable appearance changes.
    ///
    /// An exhausted request identity cannot publish a style change.
    /// See [`appearance_issuance_exhaustion_preserves_existing_save_and_all_state`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
    fn appearance_candidate(
        &self,
        request: AppearanceRequest,
        config: &mut Config,
    ) -> Result<AppearancePreview, EditorError> {
        let resolved = self.check_appearance_request(request)?;
        let view = match request.scope() {
            AppearanceScope::ThisView => {
                Some(
                    config
                        .views
                        .get(resolved.view_index.ok_or(EditorError::InvalidIndex)?)
                        .ok_or(EditorError::InvalidIndex)?
                        .id,
                )
            }
            AppearanceScope::Selected | AppearanceScope::AllWidgets => None,
        };
        let mut preview = AppearancePreview::default();
        for (index, widget) in config.widgets.iter_mut().enumerate() {
            let included = match request.scope() {
                AppearanceScope::Selected => Some(index) == resolved.widget_index,
                AppearanceScope::ThisView => Some(widget.view) == view,
                AppearanceScope::AllWidgets => true,
            };
            if included {
                apply_snapshot(widget, request.snapshot(), &mut preview);
            }
        }
        Ok(preview)
    }

    /// Returns affected/skipped counts and first shared validation error for `request` without publishing state.
    /// Invalid candidate content is reported inside the preview; request-admission failures return `Err`.
    ///
    /// # Errors
    ///
    /// Returns the candidate construction error. Semantic issues are reported in the preview.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::appearance_presets::AppearanceScope;
    /// use dashboard_configurator::editor::{Editor, EditorError, Selection};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// let separate = Editor::try_default();
    /// assert!(separate.is_ok(), "independent editor admitted");
    /// if let Ok(mut editor) = initial
    ///     && let Ok(other) = separate
    /// {
    ///     assert_ne!(editor.stamp(), other.stamp(), "distinct owners");
    ///     let selection = Selection {
    ///         view: 1,
    ///         widget: Some(1),
    ///     };
    ///     assert_eq!(
    ///         editor.select(selection),
    ///         Ok(editor.revision()),
    ///         "select first widget"
    ///     );
    ///     let stamp = editor.stamp();
    ///     let snapshot = editor.selected_appearance(stamp);
    ///     let request = snapshot
    ///         .and_then(|style| editor.appearance_request(AppearanceScope::Selected, style, stamp));
    ///     assert!(
    ///         matches!(
    ///             request.and_then(|offer| Editor::appearance_preview(&other, offer)),
    ///             Err(EditorError::StaleToken)
    ///         ),
    ///         "owner changed"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn appearance_preview(
        &self,
        request: AppearanceRequest,
    ) -> Result<AppearancePreview, EditorError> {
        let mut config = self.preview().config().clone();
        let mut preview = self.appearance_candidate(request, &mut config)?;
        // Read-only preview never issues a Config cache identity or a proof.
        // The same authoritative visitor is used by validate at actual Apply.
        let outcome = visit_validation(&config, |issue| {
            preview.error = Some(EditorError::Validation(issue.error));
            ControlFlow::Break(())
        });
        match outcome {
            ControlFlow::Break(()) | ControlFlow::Continue(Some(_)) => Ok(preview),
            ControlFlow::Continue(None) => Err(EditorError::InvalidDraft),
        }
    }

    /// Checks whether `edit` is permitted during draft repair and returns unit.
    /// Appearance requests run their own stamp and full snapshot checks.
    ///
    /// # Errors
    ///
    /// Conflicting drafts reject edits that cannot repair the retained candidate.
    ///
    /// Removing a band can repair an otherwise invalid pending edit.
    /// See [`rejected_band_removal_preserves_the_complete_transaction`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
    fn preflight(
        &self,
        edit: &Edit,
    ) -> Result<(), EditorError> {
        if matches!(*edit, Edit::ApplyAppearance(_)) {
            return Ok(());
        }
        self.ensure_no_json()?;
        let field_repair = matches!(
            *edit,
            Edit::SetControls(_)
                | Edit::UpdateWidget(_)
                | Edit::SetWarningMode { id: _, mode: _ }
                | Edit::SetHistory { channel: _, seconds: _ }
                | Edit::SetReducedMotion(_)
                | Edit::SetLed(_)
                | Edit::SetBle(_)
                | Edit::RemoveBand { id: _, index: _ }
                | Edit::SetWarningPresentation(_)
                | Edit::SetFuel(_)
                | Edit::SetSource { channel: _, source: _ }
        );
        if !field_repair
            && self.has_invalid_draft()
            && (!self.can_edit_layout()
                || !matches!(
                    *edit,
                    Edit::MoveWidget {
                        id: _,
                        view: _,
                        column: _,
                        row: _
                    } | Edit::ResizeWidget { id: _, span: _ }
                        | Edit::PlaceWidget { id: _, placement: _ }
                        | Edit::DeleteWidget(_)
                ))
        {
            return Err(EditorError::InvalidDraft);
        }
        Ok(())
    }

    /// Removes band `index` from widget `id` in disposable `config` and returns reindexed raw fields.
    ///
    /// # Errors
    ///
    /// Rejects missing owners, absent bands and invalid replacement lists before publishing anything.
    ///
    /// Removing band zero remaps the next band's invalid maximum to zero.
    /// See [`rejected_band_removal_preserves_the_complete_transaction`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
    fn remove_band(
        &self,
        config: &mut Config,
        id: u16,
        index: u8,
    ) -> Result<Vec<RawInput>, EditorError> {
        let widget = widget_mut(config, id)?;
        let mut bands = widget.advanced.bands().to_vec();
        if usize::from(index) >= bands.len() {
            return Err(EditorError::InvalidIndex);
        }
        drop(bands.drain(usize::from(index)..=usize::from(index)));
        widget.advanced.set_bands(&bands).map_err(EditorError::Validation)?;
        let mut inputs = self.raw.clone();
        inputs.retain_mut(|input| {
            let RawField::Widget(owner, ref mut property) = input.field else {
                return true;
            };
            if owner != id {
                return true;
            }
            let (WidgetField::BandMinimum(ref mut band)
            | WidgetField::BandMaximum(ref mut band)
            | WidgetField::BandLabel(ref mut band)
            | WidgetField::BandColor(ref mut band)) = *property
            else {
                return true;
            };
            if *band == index {
                return false;
            }
            if *band > index {
                *band = band.strict_sub(1);
            }
            true
        });
        Ok(inputs)
    }

    /// Applies `edit` to a disposable candidate and returns its accepted revision (or unchanged revision for equality).
    /// Ordinary validation failure retains an inspectable rejected candidate and advances action identity while
    /// preserving accepted state/history. Preflight, capacity and counter failures do not publish that candidate.
    /// Appearance application is atomic on failure. Option changes cannot silently discard unrelated raw repairs.
    ///
    /// # Errors
    ///
    /// Invalid targets, draft conflicts, capacity limits and exhausted counters can block an edit. Validation can
    /// retain a repair candidate.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Edit, Editor, EditorError};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert_eq!(
    ///         editor.apply(Edit::DeleteView(0)),
    ///         Err(EditorError::MissingView(0)),
    ///         "unknown view"
    ///     );
    ///     assert_eq!(editor.history_len(), (0, 0), "no partial edit");
    /// }
    /// ```
    #[inline]
    pub fn apply(
        &mut self,
        edit: Edit,
    ) -> Result<Revision, EditorError> {
        self.preflight(&edit)?;
        let mut config = self.editing_config().clone();
        let mut selection = self.selection();
        let mut remapped_raw = None;
        match edit {
            Edit::ApplyAppearance(request) => {
                self.appearance_candidate(request, &mut config).map(|_counts| ())?;
                let preview = validate(config).map_err(EditorError::Validation)?;
                return self.accept_validated(preview, self.accepted.selection);
            }
            Edit::SetHistory { channel, seconds } => {
                *config
                    .history_seconds
                    .get_mut(channel.index())
                    .ok_or(EditorError::InvalidIndex)? = seconds;
            }
            Edit::SetOrientation(orientation) => {
                let before = config.clone();
                config.orientation = orientation;
                repack_changed_views(&before, &mut config).map(|_| ())?;
            }
            Edit::SetViewOrientation { id, orientation } => orient_view(&mut config, id, orientation)?,
            Edit::SetReducedMotion(value) => config.reduced_motion = value,
            Edit::SetLed(value) => config.led = value,
            Edit::SetBle(value) => config.ble = value,
            Edit::RemoveBand { id, index } => {
                remapped_raw = Some(self.remove_band(&mut config, id, index)?);
            }
            Edit::SetControls(mut controls) => {
                // The current hold text wins over a map captured by a picker.
                if self
                    .raw
                    .iter()
                    .any(|input| input.field == RawField::ControlHoldMilliseconds)
                {
                    controls.hold_ms = config.controls.hold_ms;
                }
                config.controls = controls;
            }
            Edit::AddView { name } => selection = add_view(&mut config, &name)?,
            Edit::RenameView { id, name } => {
                let index = view_index(&config, id)?;
                config.views.get_mut(index).ok_or(EditorError::InvalidIndex)?.name = bounded(&name)?;
            }
            Edit::DeleteView(id) => selection = delete_view(&mut config, id, selection)?,
            Edit::DuplicateView { id, name } => selection = duplicate_view(&mut config, id, &name)?,
            Edit::ReorderView { id, index } => {
                let old = view_index(&config, id)?;
                reorder(&mut config.views, old, index)?;
            }
            Edit::SetBootView(id) => config.boot_view = id,
            Edit::AddWidget {
                view,
                channel,
                placement,
            } => selection = add_widget(&mut config, channel, view, placement)?,
            Edit::DeleteWidget(id) => {
                let index = widget_index(&config, id)?;
                let removed = config.widgets.remove(index);
                if selection.widget == Some(removed.id) {
                    selection.widget = None;
                }
            }
            Edit::DuplicateWidget { id, view, placement } => {
                selection = duplicate_widget(&mut config, id, view, placement)?;
            }
            Edit::MoveWidget { id, view, column, row } => selection = move_widget(&mut config, id, view, column, row)?,
            Edit::ResizeWidget { id, span } => {
                widget_mut(&mut config, id)?.placement.span = span;
            }
            Edit::PlaceWidget { id, placement } => selection = place_widget(&mut config, id, placement)?,
            Edit::ReorderWidget { id, index } => {
                let old = widget_index(&config, id)?;
                reorder(&mut config.widgets, old, index)?;
            }
            Edit::UpdateWidget(widget) => {
                let index = widget_index(&config, widget.id)?;
                if selection.widget == Some(widget.id) {
                    selection.view = widget.view;
                }
                *config.widgets.get_mut(index).ok_or(EditorError::InvalidIndex)? = widget;
            }
            Edit::SetWarningMode { id, mode } => {
                update_warning(widget_mut(&mut config, id)?, mode);
            }
            Edit::SetSource { channel, source } => {
                *config
                    .sources
                    .get_mut(channel.index())
                    .ok_or(EditorError::InvalidIndex)? = source;
            }
            Edit::SetFuel(fuel) => config.fuel = fuel,
            Edit::SetWarningPresentation(warnings) => config.warnings = warnings,
        }
        self.publish_candidate(config, selection, remapped_raw)
    }

    /// Replays retained text on `config` under `selection` and optional band-adjusted `remapped_raw`.
    /// Returns the publication revision after validation and callback retirement.
    ///
    /// # Errors
    ///
    /// Inapplicable fields and counter exhaustion preserve all state. Validation failures retain the repair draft.
    ///
    /// Exhaustion prevents partial publication of a band repair.
    /// See [`rejected_band_removal_preserves_the_complete_transaction`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
    fn publish_candidate(
        &mut self,
        mut config: Config,
        mut selection: Selection,
        remapped_raw: Option<Vec<RawInput>>,
    ) -> Result<Revision, EditorError> {
        let recovering = self.has_invalid_draft();
        // A variant change cannot remove the parent of a retained raw field.
        // Reject before storing the candidate so its original input, token and
        // diagnostics remain addressable until the user repairs that field.
        let candidate_raw = remapped_raw.as_ref().unwrap_or(&self.raw);
        for input in candidate_raw {
            check_raw_available(&config, input.field).map_err(|_cause| EditorError::RepairFieldFirst(input.field))?;
        }
        let mut raw_error = None;
        for input in candidate_raw {
            if let Err(error) = apply_raw(&mut config, input) {
                raw_error = raw_error.or(Some(error));
            }
        }
        let result = raw_error.map_or_else(|| validate(config.clone()).map_err(EditorError::Validation), Err);
        match result {
            Ok(preview) => {
                let repair_revision = if recovering { Some(self.next_revision()?) } else { None };
                self.accept_validated(preview, selection).map(|_| ())?;
                self.rejected = None;
                self.raw.clear();
                self.draft_error = None;
                // Even a repair back to the original accepted bytes retires
                // callbacks created for the rejected layout.
                if let Some(revision) = repair_revision {
                    self.changed(revision);
                    self.accepted_revision = revision;
                }
                Ok(self.revision)
            }
            Err(error) => {
                let revision = self.next_revision()?;
                if check_selection(&config, selection).is_err() {
                    selection = self.accepted.selection;
                    if check_selection(&config, selection).is_err() {
                        selection = Selection {
                            view: config.views.first().ok_or(EditorError::LastView)?.id,
                            widget: None,
                        };
                    }
                }
                if let Some(raw) = remapped_raw {
                    self.raw = raw;
                }
                self.rejected = Some(Box::new(Rejected { config, selection }));
                self.draft_error = Some(error);
                self.changed(revision);
                Err(error)
            }
        }
    }

    /// Inspector callbacks capture a field token. Synchronous commands that
    /// deliberately operate on current state can use `apply` directly.
    /// Returns the result of `edit` only if `token` still binds current selection/revision; otherwise stale without
    /// mutation.
    ///
    /// # Errors
    ///
    /// Rejects stale callbacks before attempting the edit and propagates edit failures.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Edit, Editor, EditorError};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// let separate = Editor::try_default();
    /// assert!(separate.is_ok(), "independent editor admitted");
    /// if let Ok(mut editor) = initial
    ///     && let Ok(another_editor) = separate
    /// {
    ///     assert_ne!(editor.stamp(), another_editor.stamp(), "distinct owners");
    ///     let foreign = another_editor.field_token();
    ///     assert_eq!(
    ///         editor.apply_if_current(foreign, Edit::SetReducedMotion(true)),
    ///         Err(EditorError::StaleToken),
    ///         "wrong owner"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn apply_if_current(
        &mut self,
        token: FieldToken,
        edit: Edit,
    ) -> Result<Revision, EditorError> {
        if token != self.field_token() {
            return Err(EditorError::StaleToken);
        }
        self.apply(edit)
    }

    /// Changes to valid candidate `selection` without a history entry; returns current or advanced revision.
    /// JSON/startup, non-placement raw repair, missing/mismatched targets and exhausted counters reject navigation.
    ///
    /// # Errors
    ///
    /// Invalid selections, conflicting drafts or exhausted revisions prevent selection.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError, Selection};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert_eq!(
    ///         editor.select(Selection {
    ///             view: 0,
    ///             widget: None
    ///         }),
    ///         Err(EditorError::MissingView(0)),
    ///         "unknown view"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn select(
        &mut self,
        selection: Selection,
    ) -> Result<Revision, EditorError> {
        self.ensure_no_json()?;
        if !self.can_edit_layout() {
            return Err(EditorError::InvalidDraft);
        }
        check_selection(self.editing_config(), selection)?;
        if selection != self.selection() {
            self.changed(self.next_revision()?);
            match self.rejected.as_mut() {
                Some(draft) => draft.selection = selection,
                None => self.accepted.selection = selection,
            }
            if !self.has_invalid_draft() {
                self.accepted_revision = self.revision;
            }
        }
        Ok(self.revision)
    }

    /// Restores one accepted project from undo and returns its new revision, retiring pending operations.
    /// Draft, empty-history, codec and counter errors preserve both histories; UI additionally uses history readiness.
    ///
    /// # Errors
    ///
    /// Rejects blocked history, absent undo entries and exhausted revisions.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert_eq!(editor.undo(), Err(EditorError::NoUndo), "empty history");
    /// }
    /// ```
    #[inline]
    pub fn undo(&mut self) -> Result<Revision, EditorError> {
        self.ensure_clean()?;
        if self.undo.is_empty() {
            return Err(EditorError::NoUndo);
        }
        let revision = self.next_revision()?;
        let changed_config =
            !same_canonical_config(self.preview(), &self.undo.back().ok_or(EditorError::NoUndo)?.preview)?;
        let previous = self.undo.pop_back().ok_or(EditorError::NoUndo)?;
        let current = mem::replace(&mut self.accepted, previous);
        push_history(&mut self.redo, current);
        self.changed(revision);
        self.accepted_revision = revision;
        if changed_config {
            self.accepted_config_revision = revision;
        }
        Ok(revision)
    }

    /// Restores one accepted project from redo and returns its new revision, retiring pending operations.
    /// Draft, empty-history, codec and counter errors preserve both histories; UI additionally uses history readiness.
    ///
    /// # Errors
    ///
    /// Rejects blocked history, absent redo entries and exhausted revisions.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor, EditorError};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert_eq!(editor.redo(), Err(EditorError::NoRedo), "empty history");
    /// }
    /// ```
    #[inline]
    pub fn redo(&mut self) -> Result<Revision, EditorError> {
        self.ensure_clean()?;
        if self.redo.is_empty() {
            return Err(EditorError::NoRedo);
        }
        let revision = self.next_revision()?;
        let changed_config =
            !same_canonical_config(self.preview(), &self.redo.back().ok_or(EditorError::NoRedo)?.preview)?;
        let next = self.redo.pop_back().ok_or(EditorError::NoRedo)?;
        let current = mem::replace(&mut self.accepted, next);
        push_history(&mut self.undo, current);
        self.changed(revision);
        self.accepted_revision = revision;
        if changed_config {
            self.accepted_config_revision = revision;
        }
        Ok(revision)
    }

    /// Returns the next action revision without reserving it, or exhaustion instead of wrapping.
    ///
    /// # Errors
    ///
    /// Rejects exhaustion without wrapping or publishing a revision.
    ///
    /// A failed revision reservation leaves retained raw indices intact.
    /// See [`rejected_band_removal_preserves_the_complete_transaction`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
    fn next_revision(&self) -> Result<Revision, EditorError> {
        self.revision
            .0
            .checked_add(1)
            .map(Revision)
            .ok_or(EditorError::CounterExhausted)
    }

    /// Returns the next asynchronous request identity without reserving it, or exhaustion instead of wrapping.
    ///
    /// # Errors
    ///
    /// Rejects exhaustion without reusing an earlier identity.
    ///
    /// A save receives its own generation before the issuer reaches exhaustion.
    /// See [`appearance_issuance_exhaustion_preserves_existing_save_and_all_state`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
    fn next_request(&self) -> Result<u64, EditorError> {
        self.request.checked_add(1).ok_or(EditorError::CounterExhausted)
    }

    /// Publishes `preview` with valid `selection`, retaining startup/artwork; returns current revision for equality
    /// or a new revision with one history entry. Selection/codec/counter errors precede mutation.
    ///
    /// # Errors
    ///
    /// Rejects invalid selection or exhausted publication revisions.
    ///
    /// Correcting the final retained band field creates a single undoable repair.
    /// See [`rejected_band_removal_preserves_the_complete_transaction`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
    fn accept_validated(
        &mut self,
        preview: ValidatedConfig,
        selection: Selection,
    ) -> Result<Revision, EditorError> {
        check_selection(preview.config(), selection)?;
        let same_config = same_canonical_config(self.preview(), &preview)?;
        if same_config && selection == self.accepted.selection {
            return Ok(self.revision);
        }
        let revision = self.next_revision()?;
        let next = Box::new(Accepted {
            preview,
            selection,
            startup: self.accepted.startup,
            artwork: self.accepted.artwork.clone(),
        });
        let current = mem::replace(&mut self.accepted, next);
        push_history(&mut self.undo, current);
        self.redo.clear();
        self.changed(revision);
        self.accepted_revision = revision;
        if !same_config {
            self.accepted_config_revision = revision;
        }
        Ok(revision)
    }

    /// Installs reserved `revision` and retires JSON/startup drafts, pointers, imports and save requests/errors.
    /// Caller owns accepted-content/history/raw-draft updates; persisted-revision evidence is retained.
    ///
    /// A startup edit invalidates previously captured action stamps.
    /// See [`saved_project_and_draft_barriers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
    fn changed(
        &mut self,
        revision: Revision,
    ) {
        self.revision = revision;
        self.json = None;
        self.startup_timing = None;
        self.pointer = None;
        self.import = None;
        self.save = None;
        self.save_failure = None;
    }

    /// Returns success without pending JSON/startup or invalid visual/raw drafts; does not gate gestures/imports.
    ///
    /// # Errors
    ///
    /// Rejects pending or invalid edits before a clean-state operation.
    ///
    /// A pending timing edit stops the user from exporting binary data.
    /// See [`saved_project_and_draft_barriers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
    fn ensure_clean(&self) -> Result<(), EditorError> {
        self.ensure_no_json()?;
        if self.has_invalid_draft() {
            Err(EditorError::InvalidDraft)
        } else {
            Ok(())
        }
    }

    /// Returns success without pending JSON or startup timing, otherwise the first corresponding draft error.
    ///
    /// # Errors
    ///
    /// Rejects pending JSON or startup timing before a conflicting edit.
    ///
    /// Retained band repairs remain possible outside a pending JSON transaction.
    /// See [`rejected_band_removal_preserves_the_complete_transaction`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
    fn ensure_no_json(&self) -> Result<(), EditorError> {
        if self.has_pending_json() {
            Err(EditorError::JsonPending)
        } else if self.has_startup_draft() {
            Err(EditorError::StartupPending)
        } else {
            Ok(())
        }
    }

    /// Returns success only when action readiness permits a new snapshot, mapping its first blocker to an error.
    ///
    /// # Errors
    ///
    /// Reports the current blocker without changing editor state.
    ///
    /// Exhausted identities prevent reusing appearance authority.
    /// See [`appearance_issuance_exhaustion_preserves_existing_save_and_all_state`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
    fn ensure_snapshot_ready(&self) -> Result<(), EditorError> {
        self.action_readiness().block.map_or(Ok(()), |block| Err(block.into()))
    }
}

/// Returns whether `before` and `after` encode identically, preserving distinctions such as signed zero.
/// Shared binary codec failure returns an error; no editor state is changed.
///
/// # Errors
///
/// Propagates a canonical encoding failure before comparing accepted configuration bytes.
///
/// Adding a widget changes the accepted configuration.
/// See [`layout_replay_keeps_owners_and_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
fn same_canonical_config(
    before: &ValidatedConfig,
    after: &ValidatedConfig,
) -> Result<bool, EditorError> {
    let mut before_bytes = vec![0; MAX_FILE_BYTES];
    let mut after_bytes = vec![0; MAX_FILE_BYTES];
    Ok(encode(before, &mut before_bytes).map_err(EditorError::Codec)?
        == encode(after, &mut after_bytes).map_err(EditorError::Codec)?)
}

/// Returns the sole index of view `id` in `config`; missing and duplicate IDs produce distinct errors.
///
/// # Errors
///
/// A missing or repeated view identifier cannot resolve uniquely.
///
/// An added view can be addressed by identity after reordering.
/// See [`layout_replay_keeps_owners_and_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
fn unique_view_index(
    config: &Config,
    id: u8,
) -> Result<usize, EditorError> {
    let mut indices = config
        .views
        .iter()
        .enumerate()
        .filter_map(|(index, view)| (view.id == id).then_some(index));
    let index = indices.next().ok_or(EditorError::MissingView(id))?;
    if indices.next().is_some() {
        return Err(EditorError::AmbiguousTarget);
    }
    Ok(index)
}

/// Returns the sole index of widget `id` in `config`; missing and duplicate IDs produce distinct errors.
///
/// # Errors
///
/// A missing or repeated widget identifier cannot resolve uniquely.
///
/// Duplicate widget IDs cannot acquire field authority.
/// See [`inspected_raw_authority_rechecks_index_ambiguity_missing_owner_applicability_and_exhaustion`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
fn unique_widget_index(
    config: &Config,
    id: u16,
) -> Result<usize, EditorError> {
    let mut indices = config
        .widgets
        .iter()
        .enumerate()
        .filter_map(|(index, widget)| (widget.id == id).then_some(index));
    let index = indices.next().ok_or(EditorError::MissingWidget(id))?;
    if indices.next().is_some() {
        return Err(EditorError::AmbiguousTarget);
    }
    Ok(index)
}

/// Parses `input` into mutable candidate `config`; returns parsing, capacity, missing-owner or variant errors.
///
/// Numeric text is trimmed; CAN IDs additionally accept `0x`/`0X`. Parsing floats can admit nonfinite values,
/// so callers must run full shared validation before publication. This does not enforce selection/applicability
/// for every variant; call the target checks before accepting user input. No accepted editor state is touched.
///
/// # Errors
///
/// Rejects invalid syntax, unavailable targets and text beyond capacity. Only the candidate is mutated.
///
/// A question mark fails numeric fuel parsing without losing the text.
/// See [`saved_project_and_draft_barriers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
pub(crate) fn apply_raw(
    config: &mut Config,
    input: &RawInput,
) -> Result<(), EditorError> {
    let text = input.text.as_str();
    let parse_error = || EditorError::Parse(input.field);
    let integer = || text.trim().parse::<u16>().map_err(|_cause| parse_error());
    match input.field {
        RawField::Ble(field) => {
            match field {
                BleField::Address => {
                    config.ble.peer.address = parse_address(text).ok_or_else(parse_error)?;
                }
                BleField::ConnectTimeout => config.ble.connect_timeout_ms = integer()?,
                BleField::ResponseTimeout => config.ble.response_timeout_ms = integer()?,
                BleField::PollGap => config.ble.poll_gap_ms = integer()?,
            }
        }
        RawField::HistorySeconds(channel) => {
            *config
                .history_seconds
                .get_mut(channel.index())
                .ok_or(EditorError::InvalidIndex)? = integer()?;
        }
        RawField::Led { warning, field } => {
            let pattern = if warning {
                &mut config.led.warning
            } else {
                &mut config.led.normal
            };
            match field {
                LedField::Color => pattern.color = Color::parse(text).ok_or_else(parse_error)?,
                LedField::Brightness => {
                    pattern.brightness_percent = text.trim().parse().map_err(|_cause| parse_error())?;
                }
                LedField::Period => pattern.period_ms = integer()?,
                LedField::OnPercent => pattern.on_percent = text.trim().parse().map_err(|_cause| parse_error())?,
            }
        }
        RawField::ControlHoldMilliseconds => config.controls.hold_ms = integer()?,
        RawField::ViewName(id) => {
            let index = view_index(config, id)?;
            config.views.get_mut(index).ok_or(EditorError::InvalidIndex)?.name = bounded(text)?;
        }
        RawField::Widget(id, field) => apply_widget(config, id, field, text)?,
        RawField::Fuel(field) => apply_fuel(config, field, text)?,
        RawField::Source(channel, field) => {
            let source = config
                .sources
                .get_mut(channel.index())
                .ok_or(EditorError::InvalidIndex)?;
            match field {
                SourceField::Request | SourceField::Response => {
                    let Route::Physical11 {
                        ref mut request,
                        ref mut response,
                    } = source.route
                    else {
                        return Err(EditorError::FieldUnavailable);
                    };
                    let trimmed = text.trim();
                    let value = if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
                        u16::from_str_radix(hex, 16).map_err(|_cause| parse_error())?
                    } else {
                        integer()?
                    };
                    if field == SourceField::Request {
                        *request = value;
                    } else {
                        *response = value;
                    }
                }
                SourceField::PollMilliseconds => source.poll = Poll::EveryMs(integer()?),
                SourceField::FreshnessMilliseconds => source.freshness_ms = integer()?,
            }
        }
        RawField::WarningPageMilliseconds => config.warnings.page_ms = integer()?,
        RawField::WarningColor { foreground } => {
            let color = Color::parse(text).ok_or_else(parse_error)?;
            if foreground {
                config.warning_colors.foreground = color;
            } else {
                config.warning_colors.background = color;
            }
        }
    }
    Ok(())
}

/// Removes view `id` and its widgets from `config`, returning `selection` or its next surviving view.
///
/// # Errors
///
/// Rejects an absent view or deletion of the last view.
///
/// Removing the selected first view selects its successor.
/// See [`layout_replay_keeps_owners_and_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
fn delete_view(
    config: &mut Config,
    id: u8,
    mut selection: Selection,
) -> Result<Selection, EditorError> {
    let index = view_index(config, id)?;
    if config.views.len() == 1 {
        return Err(EditorError::LastView);
    }
    let removed = config.views.remove(index);
    config.widgets.retain(|widget| widget.view != removed.id);
    if config.boot_view == id {
        config.boot_view = config.views.first().ok_or(EditorError::LastView)?.id;
    }
    if selection.view == id {
        selection = Selection {
            view: config
                .views
                .get(index)
                .or_else(|| config.views.first())
                .ok_or(EditorError::LastView)?
                .id,
            widget: None,
        };
    }
    Ok(selection)
}

/// Copies view `id` in disposable `config` under `name` and returns the new view selection.
///
/// # Errors
///
/// Missing targets, excessive text or exhausted capacity abort the temporary edit.
///
/// Copying a portrait view preserves the override with a new ID.
/// See [`layout_replay_keeps_owners_and_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
fn duplicate_view(
    config: &mut Config,
    id: u8,
    name: &str,
) -> Result<Selection, EditorError> {
    let index = view_index(config, id)?;
    let orientation = config.views.get(index).ok_or(EditorError::InvalidIndex)?.orientation;
    let new_id = fresh_view(config)?;
    let copies: Vec<_> = config
        .widgets
        .iter()
        .filter(|widget| widget.view == id)
        .cloned()
        .collect();
    if config.widgets.len().saturating_add(copies.len()) > MAX_WIDGETS {
        return Err(EditorError::WidgetCapacity);
    }
    config
        .views
        .insert(
            index.strict_add(1),
            View {
                id: new_id,
                name: bounded(name)?,
                orientation,
            },
        )
        .map_err(|_cause| EditorError::ViewCapacity)?;
    for mut widget in copies {
        widget.id = fresh_widget(config)?;
        widget.view = new_id;
        config
            .widgets
            .push(widget)
            .map_err(|_cause| EditorError::WidgetCapacity)?;
    }
    let selection = Selection {
        view: new_id,
        widget: None,
    };
    Ok(selection)
}

/// Appends `name` to disposable `config` and returns the fresh view selection.
///
/// # Errors
///
/// Excessive text or unavailable view capacity prevents insertion.
///
/// A new view obtains a fresh ID and selection.
/// See [`layout_replay_keeps_owners_and_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
fn add_view(
    config: &mut Config,
    name: &str,
) -> Result<Selection, EditorError> {
    let id = fresh_view(config)?;
    config
        .views
        .push(View {
            id,
            name: bounded(name)?,
            orientation: None,
        })
        .map_err(|_cause| EditorError::ViewCapacity)?;
    let selection = Selection { view: id, widget: None };
    Ok(selection)
}

/// Copies widget `id` into `view` at `placement` in `config` and returns the new selection.
///
/// # Errors
///
/// Rejects absent widgets or insufficient capacity.
///
/// The second widget has a fresh ID even with the same channel.
/// See [`layout_replay_keeps_owners_and_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
fn duplicate_widget(
    config: &mut Config,
    id: u16,
    view: u8,
    placement: Placement,
) -> Result<Selection, EditorError> {
    let mut widget = config
        .widgets
        .get(widget_index(config, id)?)
        .ok_or(EditorError::InvalidIndex)?
        .clone();
    let new_id = fresh_widget(config)?;
    widget.id = new_id;
    widget.view = view;
    widget.placement = placement;
    config
        .widgets
        .push(widget)
        .map_err(|_cause| EditorError::WidgetCapacity)?;
    let selection = Selection {
        view,
        widget: Some(new_id),
    };
    Ok(selection)
}

/// Moves the entry at `old` to `index` in `items` and returns unit, preserving intervening order.
///
/// # Errors
///
/// Both endpoints must exist. The checked inclusive range always contains at least one entry.
///
/// Moving the second entry to index zero preserves widget identity.
/// See [`layout_replay_keeps_owners_and_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
fn reorder<Item>(
    items: &mut [Item],
    old: usize,
    index: usize,
) -> Result<(), EditorError> {
    let affected = items
        .get_mut(old.min(index)..=old.max(index))
        .ok_or(EditorError::InvalidIndex)?;
    if old < index {
        affected.rotate_left(1);
    } else {
        affected.rotate_right(1);
    }
    Ok(())
}

/// Returns the unique mutable widget `id` in candidate `config`.
///
/// # Errors
///
/// Rejects a missing, repeated or out-of-range widget.
///
/// Repositioning the second widget leaves the first untouched.
/// See [`layout_replay_keeps_owners_and_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
fn widget_mut(
    config: &mut Config,
    id: u16,
) -> Result<&mut Widget, EditorError> {
    let slot = widget_index(config, id)?;
    config.widgets.get_mut(slot).ok_or(EditorError::InvalidIndex)
}

/// Switches `widget` to warning `mode`, preserving single-threshold hysteresis or reseeding window endpoints.
///
/// A High to Low change swaps thresholds, a lambda deviation transition does not.
/// See [`warning_modes_preserve_threshold_direction`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
fn update_warning(
    widget: &mut Widget,
    mode: LimitMode,
) {
    let id = widget.id;
    let (low, high) = widget.channel.domain();
    let defaults = default_widget_for_channel(widget.channel, id, widget.view, widget.placement).warning;
    let warning = &mut widget.warning;
    let window = |candidate| matches!(candidate, LimitMode::OutsideWindow | LimitMode::InsideWindow);
    if mode == warning.mode {
        return;
    }
    if window(mode) {
        let step = (high - low) / 5.;
        // Keep separately rounded binary32 products before addition, matching the stored thresholds.
        let offsets = [step, 2. * step, 3. * step, 4. * step];
        let endpoints = offsets.map(|offset| low + offset);
        let [outer_low, inner_low, inner_high, outer_high] = endpoints;
        (
            warning.trigger,
            warning.clear,
            warning.advanced.clear_high,
            warning.advanced.trigger_high,
        ) = if mode == LimitMode::OutsideWindow {
            (outer_low, inner_low, inner_high, outer_high)
        } else {
            (inner_low, outer_low, outer_high, inner_high)
        };
    }
    if window(warning.mode) && !window(mode) {
        (warning.trigger, warning.clear) = if mode == defaults.mode {
            (defaults.trigger, defaults.clear)
        } else {
            (defaults.clear, defaults.trigger)
        };
        warning.advanced.trigger_high = 0.;
        warning.advanced.clear_high = 0.;
    }
    if matches!(
        (warning.mode, mode),
        (LimitMode::High, LimitMode::Low) | (LimitMode::Low, LimitMode::High)
    ) {
        mem::swap(&mut warning.trigger, &mut warning.clear);
    }
    warning.mode = mode;
}

/// Applies numeric `text` to the selected fuel `field` in `config` and returns unit.
///
/// # Errors
///
/// Rejects an inactive fuel field or malformed number. The caller validates resulting ranges.
///
/// A malformed ratio reports the corresponding raw field.
/// See [`saved_project_and_draft_barriers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
fn apply_fuel(
    config: &mut Config,
    field: FuelField,
    text: &str,
) -> Result<(), EditorError> {
    let number = || {
        text.trim()
            .parse::<f32>()
            .map_err(|_cause| EditorError::Parse(RawField::Fuel(field)))
    };

    match config.fuel {
        Fuel::Stoichiometric { ref mut ratio } if field == FuelField::Ratio => *ratio = number()?,
        Fuel::MassBlend {
            inputs: ref mut blend,
            origin: _,
        }
        | Fuel::VolumeBlend {
            inputs: ref mut blend,
            origin: _,
        } => {
            match field {
                FuelField::Percent => blend.percent = number()?,
                FuelField::GasolineRatio => blend.gasoline_stoich = number()?,
                FuelField::EthanolRatio => blend.ethanol_stoich = number()?,
                FuelField::GasolineDensity => blend.gasoline_density = number()?,
                FuelField::EthanolDensity => blend.ethanol_density = number()?,
                FuelField::ReferenceCelsius => {
                    blend.density_reference = DensityReference::CommonCelsius(number()?);
                }
                FuelField::Ratio => return Err(EditorError::FieldUnavailable),
            }
        }
        Fuel::EquivalentGasoline | Fuel::Stoichiometric { ratio: _ } => {
            return Err(EditorError::FieldUnavailable);
        }
    }
    Ok(())
}

/// Returns the band index addressed by `field`, or none for other validation locations.
///
/// A band colour resolves to its exact index while a label has no band owner.
/// See [`warning_modes_preserve_threshold_direction`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
fn inspected_band(field: Option<Field>) -> Option<usize> {
    match field {
        Some(
            Field::BandLabel(i)
            | Field::BandMinimum(i)
            | Field::BandMaximum(i)
            | Field::BandOrder(i)
            | Field::BandColor(i),
        ) => Some(usize::from(i)),
        _ => None,
    }
}

/// Repositions widget `id` in `config` at `column` and `row` in `view` and returns its selection.
///
/// # Errors
///
/// A missing or ambiguous widget cannot be moved.
///
/// Moving the second widget updates its row without replacing its ID.
/// See [`layout_replay_keeps_owners_and_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
fn move_widget(
    config: &mut Config,
    id: u16,
    view: u8,
    column: u8,
    row: u8,
) -> Result<Selection, EditorError> {
    let widget = widget_mut(config, id)?;
    widget.view = view;
    widget.placement.column = column;
    widget.placement.row = row;
    Ok(Selection { view, widget: Some(id) })
}

/// Sets the `placement` of widget `id` in `config` and returns its current view and selection.
///
/// # Errors
///
/// An absent or repeated ID prevents replacement.
///
/// Replacing placement restores row zero.
/// See [`layout_replay_keeps_owners_and_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
fn place_widget(
    config: &mut Config,
    id: u16,
    placement: Placement,
) -> Result<Selection, EditorError> {
    let widget = widget_mut(config, id)?;
    widget.placement = placement;
    Ok(Selection {
        view: widget.view,
        widget: Some(id),
    })
}

/// Adds the default widget for `channel` at `placement` in `view` of `config` and returns its selection.
///
/// # Errors
///
/// An exhausted ID range or full widget list prevents insertion.
///
/// The first widget in an empty inventory receives ID one.
/// See [`layout_replay_keeps_owners_and_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
fn add_widget(
    config: &mut Config,
    channel: WidgetChannel,
    view: u8,
    placement: Placement,
) -> Result<Selection, EditorError> {
    let id = fresh_widget(config)?;
    config
        .widgets
        .push(default_widget_for_channel(channel, id, view, placement))
        .map_err(|_widget| EditorError::WidgetCapacity)?;
    Ok(Selection { view, widget: Some(id) })
}

/// Replaces the orientation of `id` in `config` with the supplied `orientation` and repacks affected widgets.
/// Returns unit after repacking.
///
/// # Errors
///
/// Rejects a missing view or a layout that cannot be repacked. Only disposable state may be edited.
///
/// An empty view accepts portrait geometry before duplication.
/// See [`layout_replay_keeps_owners_and_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
fn orient_view(
    config: &mut Config,
    id: u8,
    orientation: Option<Orientation>,
) -> Result<(), EditorError> {
    let index = view_index(config, id)?;
    let before = config.clone();
    config
        .views
        .get_mut(index)
        .ok_or(EditorError::InvalidIndex)?
        .orientation = orientation;
    repack_changed_views(&before, config).map(|_moved| ())
}

/// Returns a bounded codec diagnostic retaining `error`'s line/column without embedding source text.
///
/// A truncated JSON envelope preserves the first-line coordinate.
/// See [`saved_project_and_draft_barriers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
fn json_error(error: &serde_json::Error) -> EditorError {
    EditorError::Codec(ConfigError::Json {
        line: error.line(),
        column: error.column(),
    })
}

/// Appends accepted `value` to `history`, evicting its oldest entry at [`HISTORY_LIMIT`].
/// Caller maintains the invariant that history never already exceeds the limit; artwork remains shared.
///
/// Undo restores the original two-band document after repair.
/// See [`rejected_band_removal_preserves_the_complete_transaction`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
fn push_history(
    history: &mut VecDeque<Box<Accepted>>,
    value: Box<Accepted>,
) {
    if history.len() == HISTORY_LIMIT {
        drop(history.pop_front());
    }
    history.push_back(value);
}

/// Returns owned UTF-8 `text` within `N` bytes, or text-capacity error without truncation.
///
/// # Errors
///
/// Rejects text that cannot fit in the destination.
///
/// A short view name survives project encoding and decoding.
/// See [`saved_project_and_draft_barriers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
fn bounded<const N: usize>(text: &str) -> Result<heapless::String<N>, EditorError> {
    text.try_into().map_err(|_cause| EditorError::TextCapacity)
}

/// Returns the unique view `id` index in `config`, rejecting missing or duplicate IDs.
///
/// # Errors
///
/// Rejects an unknown view identifier.
///
/// A reordered view remains addressable by ID.
/// See [`layout_replay_keeps_owners_and_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
fn view_index(
    config: &Config,
    id: u8,
) -> Result<usize, EditorError> {
    unique_view_index(config, id)
}

/// Returns the unique widget `id` index in `config`, rejecting missing or duplicate IDs.
///
/// # Errors
///
/// Rejects an unknown widget identifier.
///
/// A duplicate widget remains distinct after reordering.
/// See [`layout_replay_keeps_owners_and_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
fn widget_index(
    config: &Config,
    id: u16,
) -> Result<usize, EditorError> {
    unique_widget_index(config, id)
}

/// Returns success if `selection` resolves uniquely in `config` and any widget belongs to its view.
/// Missing/duplicate IDs and cross-view widget ownership are errors.
///
/// # Errors
///
/// Rejects a missing view or a widget outside the selected view.
///
/// The selected view follows deletion of the first row.
/// See [`layout_replay_keeps_owners_and_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
fn check_selection(
    config: &Config,
    selection: Selection,
) -> Result<(), EditorError> {
    view_index(config, selection.view).map(|_| ())?;
    if let Some(id) = selection.widget
        && config
            .widgets
            .get(widget_index(config, id)?)
            .ok_or(EditorError::InvalidIndex)?
            .view
            != selection.view
    {
        return Err(EditorError::SelectionMismatch);
    }
    Ok(())
}

/// Returns the first unused positive view ID in bounded `config`, or capacity error when no slot/ID remains.
///
/// # Errors
///
/// Rejects a full view list or exhaustion of its bounded ID range.
///
/// An added view never reuses the initial view ID.
/// See [`layout_replay_keeps_owners_and_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
fn fresh_view(config: &Config) -> Result<u8, EditorError> {
    if config.views.len() == MAX_VIEWS {
        return Err(EditorError::ViewCapacity);
    }
    let upper = u8::try_from(MAX_VIEWS).map_err(|_width| EditorError::ViewCapacity)?;
    (1..=upper)
        .find(|id| config.views.iter().all(|view| view.id != *id))
        .ok_or(EditorError::ViewCapacity)
}

/// Returns the first unused positive widget ID in bounded `config`, or capacity error when no slot/ID remains.
///
/// # Errors
///
/// Rejects a full widget list or exhaustion of its bounded ID range.
///
/// The first two IDs in a cleared widget list are one and two.
/// See [`layout_replay_keeps_owners_and_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/transactions.rs).
fn fresh_widget(config: &Config) -> Result<u16, EditorError> {
    if config.widgets.len() == MAX_WIDGETS {
        return Err(EditorError::WidgetCapacity);
    }
    let upper = u16::try_from(MAX_WIDGETS).map_err(|_width| EditorError::WidgetCapacity)?;
    (1..=upper)
        .find(|id| config.widgets.iter().all(|widget| widget.id != *id))
        .ok_or(EditorError::WidgetCapacity)
}

#[cfg(test)]
mod transaction_tests {
    //! Atomicity and stale-capability regressions at exhausted counters and retained repairs.
    use dashboard_config::Band;

    use super::*;
    use crate::fixture_checks::{Checked as _, check, check_eq};

    /// Returns success if an invalid saved view cannot claim the last editor identity.
    ///
    /// # Errors
    ///
    /// Report a missing validation failure, incorrect owner, or acceptance after exhaustion.
    #[test]
    fn restore_checks_selection_before_consuming_the_last_owner() -> Result<(), String> {
        let issuer = AtomicUsize::new(usize::MAX.strict_sub(1));
        let config = validate(default_config()).checked()?;
        let valid = Selection {
            view: config.config().boot_view,
            widget: None,
        };
        let missing = (0..=u8::MAX)
            .find(|id| config.config().views.iter().all(|view| view.id != *id))
            .checked()?;
        let invalid = Selection {
            view: missing,
            widget: None,
        };
        check!(
            matches!(Editor::restore_selection(&config, invalid, &issuer), Err(EditorError::MissingView(id)) if id == missing)
        );
        check_eq!(issuer.load(Ordering::Relaxed), usize::MAX.strict_sub(1));
        let last = Editor::restore_selection(&config, valid, &issuer).checked()?;
        check_eq!(last.selection(), valid);
        check_eq!(last.saved_revision, Some(last.revision()));
        check!(matches!(
            Editor::restore_selection(&config, valid, &issuer),
            Err(EditorError::CounterExhausted)
        ));
        check!(last.export_binary().is_ok());
        Ok(())
    }

    /// Returns success when validation preserves the last available owner ID and exhaustion never reuses it.
    ///
    /// # Errors
    ///
    /// Reports validation or issuance errors, counter reuse or loss of export access for the last owner.
    #[test]
    fn owner_issuance_exhausts_without_reuse() -> Result<(), String> {
        let issuer = AtomicUsize::new(usize::MAX.strict_sub(1));
        let mut invalid = default_config();
        invalid.views.clear();
        check!(matches!(
            Editor::with_issuer(invalid, &issuer),
            Err(EditorError::Validation(_))
        ));
        let last = Editor::with_issuer(default_config(), &issuer).checked()?;
        check_eq!(last.owner, usize::MAX.strict_sub(1));
        for _ in 0_u8..2 {
            check!(matches!(
                Editor::with_issuer(default_config(), &issuer),
                Err(EditorError::CounterExhausted)
            ));
            check_eq!(issuer.load(Ordering::Relaxed), usize::MAX);
        }
        check!(last.export_binary().is_ok());
        Ok(())
    }

    /// A cached resource result cannot bypass newly exhausted request issuance at the same action stamp.
    #[test]
    /// Returns unit after the state checks succeed.
    ///
    /// # Errors
    ///
    /// Reports fixture setup errors or stale cached availability.
    fn resource_cache_rechecks_identity_exhaustion_with_an_unchanged_stamp() -> Result<(), String> {
        use crate::budgets::{ResourceAvailability, ResourceCache};

        let mut editor = Editor::try_default().checked()?;
        let mut cache = ResourceCache::default();
        let original = cache.inspect(&editor).checked()?.accepted.checked()?;
        editor.request = u64::MAX;
        check_eq!(editor.stamp(), original.stamp);
        check_eq!(
            cache.inspect(&editor).checked()?.availability,
            ResourceAvailability::LastAccepted(ActionBlock::IdentityExhausted)
        );
        check_eq!(editor.saved_envelope_json(), Err(EditorError::CounterExhausted));
        Ok(())
    }

    /// Appearance admission failure preserves an already-issued save and every editor state component.
    #[test]
    /// Returns unit after the state checks succeed.
    ///
    /// # Errors
    ///
    /// Reports fixture setup errors or an altered save or appearance state.
    fn appearance_issuance_exhaustion_preserves_existing_save_and_all_state() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor
                .select(Selection {
                    view: 1,
                    widget: Some(1),
                })
                .checked()?,
            editor.revision()
        );
        let save = editor.begin_save().checked()?;
        let mut snapshot = editor.selected_appearance(editor.stamp()).checked()?;
        snapshot.decimals = 3;
        let request = editor
            .appearance_request(AppearanceScope::AllWidgets, snapshot, editor.stamp())
            .checked()?;
        editor.request = u64::MAX;
        let before = (
            editor.stamp(),
            editor.accepted_config_key(),
            editor.history_len(),
            editor.selection(),
        );
        let config = serde_json::to_string(editor.preview().config()).checked()?;
        check_eq!(
            editor.apply(Edit::ApplyAppearance(request)),
            Err(EditorError::CounterExhausted)
        );
        check_eq!(
            (
                editor.stamp(),
                editor.accepted_config_key(),
                editor.history_len(),
                editor.selection()
            ),
            before
        );
        check_eq!(serde_json::to_string(editor.preview().config()).checked()?, config);
        check!(!editor.has_invalid_draft());
        check!(editor.save_is_current(save.token()));
        editor.acknowledge_save(save.token(), Ok(())).checked()?;
        check_eq!(editor.save_status(), SaveStatus::Saved);
        Ok(())
    }

    /// Exhausted located editing cannot publish a raw field or mutate accepted/history state.
    #[test]
    /// Returns unit after the state checks succeed.
    ///
    /// # Errors
    ///
    /// Reports fixture setup errors or publication of an exhausted edit.
    fn located_object_exhaustion_never_publishes_raw_or_history() -> Result<(), String> {
        for request_exhausted in [false, true] {
            let mut editor = Editor {
                revision: Revision(if request_exhausted { 0 } else { u64::MAX }),
                request: if request_exhausted { u64::MAX } else { 0 },
                ..Editor::try_default().checked()?
            };
            let target = editor.object_inspection_target(InspectionOwner::Root).checked()?;
            let before = (
                editor.stamp(),
                editor.accepted_config_key(),
                editor.history_len(),
                editor.selection(),
                editor.preview().clone(),
            );
            check_eq!(
                editor.set_located_raw(target, RawField::ControlHoldMilliseconds, "900".into()),
                Err(EditorError::CounterExhausted)
            );
            check_eq!(
                (
                    editor.stamp(),
                    editor.accepted_config_key(),
                    editor.history_len(),
                    editor.selection(),
                    editor.preview().clone()
                ),
                before
            );
            check!(editor.raw_fields().is_empty());
        }
        Ok(())
    }

    /// Cancelling a competing import must not revive an unwritten request.
    ///
    /// # Errors
    /// Return setup or assertion failures for overlapping saves and imports.
    #[test]
    fn unwritten_save_retires_only_its_own_token() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let before = editor.save_status();
        let old = editor.begin_save().checked()?;
        let current = editor.begin_save().checked()?;
        let import = editor.begin_import().checked()?;
        check!(!editor.save_is_current(current.token()));
        check!(!editor.retire_unwritten_save(old.token()));
        check_eq!(editor.save_status(), SaveStatus::Saving);
        check!(editor.retire_unwritten_save(current.token()));
        editor.cancel_import(import).checked()?;
        check_eq!(editor.save_status(), before);
        check!(!editor.save_is_current(current.token()));
        check!(!editor.retire_unwritten_save(current.token()));
        let retry = editor.begin_save().checked()?;
        editor.acknowledge_save(retry.token(), Ok(())).checked()?;
        check_eq!(editor.save_status(), SaveStatus::Saved);
        Ok(())
    }

    /// The final issued save can complete after further issuance becomes impossible.
    #[test]
    /// Returns unit after the state checks succeed.
    ///
    /// # Errors
    ///
    /// Reports fixture setup errors or loss of the final save ticket.
    fn final_save_request_remains_current_and_completes_while_next_issuance_is_exhausted() -> Result<(), String> {
        let mut editor = Editor {
            request: u64::MAX - 1,
            ..Editor::try_default().checked()?
        };
        let request = editor.begin_save().checked()?;
        let token = request.token();
        check_eq!(token.request, u64::MAX);
        check_eq!(editor.action_readiness().block, Some(ActionBlock::IdentityExhausted));
        check_eq!(editor.save_status(), SaveStatus::Saving);
        check!(
            editor.save_is_current(token),
            "the last successfully issued save must remain writable"
        );
        let before = (editor.stamp(), editor.accepted_config_key(), editor.history_len());
        check!(matches!(editor.begin_save(), Err(EditorError::CounterExhausted)));
        check!(
            editor.save_is_current(token),
            "failed next issuance must preserve the already issued request"
        );
        check_eq!(
            (editor.stamp(), editor.accepted_config_key(), editor.history_len()),
            before
        );
        editor.acknowledge_save(token, Ok(())).checked()?;
        check_eq!(editor.save_status(), SaveStatus::Saved);
        check_eq!(editor.last_saved_revision(), Some(editor.revision()));
        check!(!editor.save_is_current(token));
        check!(matches!(editor.begin_save(), Err(EditorError::CounterExhausted)));
        check_eq!(editor.request, u64::MAX);
        check_eq!(editor.save_status(), SaveStatus::Saved);
        Ok(())
    }

    /// Retained-raw authority rechecks identity, index, unique ownership and applicability before mutation.
    #[test]
    /// Returns unit after the state checks succeed.
    ///
    /// # Errors
    ///
    /// Reports fixture setup errors or a stale, ambiguous or inapplicable raw repair.
    fn inspected_raw_authority_rechecks_index_ambiguity_missing_owner_applicability_and_exhaustion()
    -> Result<(), String> {
        for case in 0_u8..5 {
            let mut config = default_config();
            config.widgets.first_mut().checked()?.display.graph_range = GraphRange::Fixed { min: -0.4, max: 2.5 };
            let mut editor = Editor::new(config).checked()?;
            check_eq!(
                editor
                    .select(Selection {
                        view: 1,
                        widget: Some(1),
                    })
                    .checked()?,
                editor.revision()
            );
            let field = RawField::Widget(1, WidgetField::GraphMinimum);
            check_eq!(
                editor.set_raw(editor.field_token(), field, "bad".into()).checked()?,
                editor.revision()
            );
            editor.rejected = Some(Box::new(Rejected {
                config: editor.preview().config().clone(),
                selection: editor.selection(),
            }));
            let mut target = editor.raw_inspection_target(0).checked()?;
            let expected = match case {
                0 => {
                    target.key = InspectionKey::Raw { index: 1, field };
                    EditorError::StaleToken
                }
                1 => {
                    editor
                        .rejected
                        .as_mut()
                        .checked()?
                        .config
                        .widgets
                        .get_mut(1)
                        .checked()?
                        .id = 1;
                    EditorError::AmbiguousTarget
                }
                2 => {
                    editor.rejected.as_mut().checked()?.config.widgets.clear();
                    EditorError::MissingWidget(1)
                }
                3 => {
                    editor
                        .rejected
                        .as_mut()
                        .checked()?
                        .config
                        .widgets
                        .first_mut()
                        .checked()?
                        .display
                        .graph_range = GraphRange::Auto;
                    EditorError::FieldUnavailable
                }
                _ => {
                    editor.revision = Revision(u64::MAX);
                    target = editor.raw_inspection_target(0).checked()?;
                    EditorError::CounterExhausted
                }
            };
            let before = (
                editor.stamp(),
                editor.accepted_config_key(),
                editor.history_len(),
                editor.raw.clone(),
                editor.selection(),
            );
            check_eq!(editor.set_inspected_raw(target, "-0.4".into()), Err(expected));
            check_eq!(
                (
                    editor.stamp(),
                    editor.accepted_config_key(),
                    editor.history_len(),
                    editor.raw.clone(),
                    editor.selection()
                ),
                before
            );
        }
        Ok(())
    }

    /// JSON counter exhaustion preserves text, identities, history and existing callback ownership.
    #[test]
    /// Returns unit after the state checks succeed.
    ///
    /// # Errors
    ///
    /// Reports fixture setup errors or loss of original JSON state.
    fn json_exhaustion_leaves_owned_text_identity_history_and_callbacks_unchanged() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let handle = editor.open_json().checked()?;
        let original = editor.json_draft().checked()?.text().to_owned();
        editor.json.as_mut().checked()?.exhaust_text_epoch();
        let before = (editor.stamp(), editor.accepted_config_key(), editor.history_len());
        check_eq!(
            editor.set_json_text(handle, "{}".into()),
            Err(EditorError::CounterExhausted)
        );
        check_eq!(editor.json_draft().checked()?.text(), original);
        check!(!editor.has_pending_json());
        check_eq!(
            (editor.stamp(), editor.accepted_config_key(), editor.history_len()),
            before
        );
        editor.discard_json().checked()?;
        editor.json_epoch = u64::MAX;
        check_eq!(editor.open_json(), Err(EditorError::CounterExhausted));
        check!(editor.json_draft().is_none());
        editor.json_epoch = 0;
        editor.revision = Revision(u64::MAX);
        let final_handle = editor.open_json().checked()?;
        check_eq!(editor.action_readiness().block, Some(ActionBlock::IdentityExhausted));
        check_eq!(
            editor.set_json_text(final_handle, "{}".into()),
            Err(EditorError::CounterExhausted)
        );
        check!(!editor.has_pending_json());
        Ok(())
    }

    /// History command readiness rejects exhausted revision and request counters independently.
    #[test]
    /// Returns unit after the state checks succeed.
    ///
    /// # Errors
    ///
    /// Reports fixture setup errors or history admitted after exhaustion.
    fn history_commands_keep_revision_and_request_exhaustion_blocked() -> Result<(), String> {
        use crate::navigation::Command;
        for request_exhausted in [false, true] {
            let mut editor = Editor::try_default().checked()?;
            check_eq!(editor.apply(Edit::SetReducedMotion(true)).checked()?, editor.revision());
            check_eq!(
                editor.apply(Edit::SetReducedMotion(false)).checked()?,
                editor.revision()
            );
            check_eq!(editor.undo().checked()?, editor.revision());
            if request_exhausted {
                editor.request = u64::MAX;
            } else {
                editor.revision = Revision(u64::MAX);
            }
            check_eq!(editor.history_readiness().block, Some(ActionBlock::IdentityExhausted));
            for command in [Command::Undo, Command::Redo] {
                check_eq!(
                    command.availability(&editor, editor.stamp()),
                    Some("Editor identity exhausted; no new action can be accepted")
                );
            }
        }
        Ok(())
    }

    /// Apply/undo/redo preflight counter capacity before changing accepted configuration or either history.
    #[test]
    /// Returns unit after the state checks succeed.
    ///
    /// # Errors
    ///
    /// Reports fixture setup errors or a changed accepted configuration.
    fn accepted_configuration_exhaustion_is_atomic_for_apply_undo_and_redo() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(editor.apply(Edit::SetReducedMotion(true)).checked()?, editor.revision());
        check_eq!(editor.undo().checked()?, editor.revision());
        let key = editor.accepted_config_key();
        let accepted = editor.preview().clone();
        let history = editor.history_len();
        editor.revision = Revision(u64::MAX);
        check_eq!(editor.redo(), Err(EditorError::CounterExhausted));
        check_eq!(
            editor.apply(Edit::SetReducedMotion(true)),
            Err(EditorError::CounterExhausted)
        );
        check_eq!(editor.accepted_config_key(), key);
        check_eq!(editor.preview(), &accepted);
        check_eq!(editor.history_len(), history);
        editor.revision = Revision(5);
        check_eq!(editor.redo().checked()?, editor.revision());
        let after_key = editor.accepted_config_key();
        let after_history = editor.history_len();
        editor.revision = Revision(u64::MAX);
        check_eq!(editor.undo(), Err(EditorError::CounterExhausted));
        check_eq!(editor.accepted_config_key(), after_key);
        check_eq!(editor.history_len(), after_history);
        Ok(())
    }

    /// Returns both history stacks of `source` with every accepted configuration and selection.
    fn history(source: &Editor) -> [Vec<(ValidatedConfig, Selection)>; 2] {
        [&source.undo, &source.redo].map(|stack| {
            stack
                .iter()
                .map(|entry| (entry.preview.clone(), entry.selection))
                .collect()
        })
    }

    /// Band deletion preserves the full failed transaction and remaps retained repair fields only on admitted edits.
    #[test]
    /// Returns unit after the state checks succeed.
    ///
    /// # Errors
    ///
    /// Reports fixture setup errors or an inconsistent band removal.
    fn rejected_band_removal_preserves_the_complete_transaction() -> Result<(), String> {
        // Both a successful repair and a still-invalid partial repair must
        // reserve the revision before deleting or retargeting retained text.
        for partial in [false, true] {
            let mut editor = band_deletion_fixture(partial)?;
            let accepted = editor.preview().clone();
            let candidate = editor.editing_config().clone();
            let raw = editor.raw.clone();
            let error = editor.draft_error;
            let diagnostic = editor.diagnostic().map(|draft| (draft.config, draft.raw, draft.error));
            let selection = editor.selection();
            let tokens = (editor.field_token(), editor.pointer, editor.import, editor.save);
            let before_history = history(&editor);
            check_eq!(
                editor.apply(Edit::RemoveBand { id: 1, index: 0 }),
                Err(EditorError::CounterExhausted)
            );
            check_eq!(editor.preview(), &accepted);
            check_eq!(editor.editing_config(), &candidate);
            check_eq!(editor.raw, raw);
            check_eq!(editor.draft_error, error);
            check_eq!(
                editor.diagnostic().map(|draft| (draft.config, draft.raw, draft.error)),
                diagnostic
            );
            check_eq!(editor.selection(), selection);
            check_eq!(
                (editor.field_token(), editor.pointer, editor.import, editor.save),
                tokens
            );
            check_eq!(history(&editor), before_history);
            check_eq!(editor.revision, Revision(u64::MAX));
            check_eq!(editor.request, 13);
            check_eq!(editor.saved_revision, Some(Revision(1)));
            check_eq!(editor.save_failure, Some(StorageFailure::Quota));
            // Once admission is possible, the same operation either repairs
            // completely or retains the surviving band's invalid text at 0.
            editor.revision = Revision(20);
            let result = editor.apply(Edit::RemoveBand { id: 1, index: 0 });
            check_eq!(
                editor
                    .editing_config()
                    .widgets
                    .first()
                    .checked()?
                    .advanced
                    .bands()
                    .len(),
                1
            );
            check!(editor.pointer.is_none() && editor.import.is_none() && editor.save.is_none());
            check_eq!(editor.revision, Revision(21));
            if partial {
                check_eq!(
                    result,
                    Err(EditorError::Parse(RawField::Widget(1, WidgetField::BandMaximum(0))))
                );
                check_eq!(
                    editor.raw,
                    vec![RawInput {
                        field: RawField::Widget(1, WidgetField::BandMaximum(0)),
                        text: "bad".into()
                    }]
                );
                check_eq!(editor.preview(), &accepted);
                check_eq!(history(&editor), before_history);
                check_eq!(
                    editor
                        .set_raw(
                            editor.field_token(),
                            RawField::Widget(1, WidgetField::BandMaximum(0)),
                            "2.5".into(),
                        )
                        .checked()?,
                    editor.revision()
                );
            } else {
                check_eq!(result, Ok(editor.revision()));
            }
            check!(!editor.has_invalid_draft());
            check_eq!(
                editor
                    .preview()
                    .config()
                    .widgets
                    .first()
                    .checked()?
                    .advanced
                    .bands()
                    .first()
                    .checked()?
                    .max
                    .to_bits(),
                2.5_f32.to_bits()
            );
            check_eq!(editor.undo().checked()?, editor.revision());
            check_eq!(editor.preview(), &accepted);
        }
        Ok(())
    }

    /// Returns the exhausted editor with a live save, undo and redo history and two retained band fields.
    /// When `partial` is true the second value still needs repair after deletion.
    ///
    /// # Errors
    ///
    /// Reports a missing widget or failed initialization before exercising band deletion.
    fn band_deletion_fixture(partial: bool) -> Result<Editor, String> {
        let mut config = default_config();
        config.widgets.truncate(1);
        config
            .widgets
            .first_mut()
            .checked()?
            .advanced
            .set_bands(&[
                Band::new(0., 1., Color(0xFFFF), "ONE").checked()?,
                Band::new(1., 2., Color(0xFFFF), "TWO").checked()?,
            ])
            .checked()?;
        let mut editor = Editor::new(config).checked()?;
        check_eq!(
            editor
                .select(Selection {
                    view: 1,
                    widget: Some(1),
                })
                .checked()?,
            editor.revision()
        );
        check_eq!(editor.apply(Edit::SetReducedMotion(true)).checked()?, editor.revision());
        check_eq!(
            editor.apply(Edit::SetReducedMotion(false)).checked()?,
            editor.revision()
        );
        check_eq!(editor.undo().checked()?, editor.revision());
        for (field, value) in [
            (WidgetField::BandMinimum(0), "bad"),
            (WidgetField::BandMaximum(1), if partial { "bad" } else { "2.5" }),
        ] {
            check_eq!(
                editor
                    .set_raw(editor.field_token(), RawField::Widget(1, field), value.into())
                    .checked()?,
                editor.revision()
            );
        }
        // Populate all callback slots to detect accidental retirement.
        editor.revision = Revision(u64::MAX);
        editor.pointer = Some(PointerToken {
            owner: editor.owner,
            request: 11,
            revision: editor.revision,
            pointer_id: 7,
            target: PointerTarget::Widget(1),
            view: 1,
        });
        editor.import = Some(ImportToken {
            owner: editor.owner,
            request: 12,
            revision: editor.revision,
        });
        editor.save = Some(SaveToken {
            owner: editor.owner,
            request: 13,
            revision: editor.revision,
        });
        editor.request = 13;
        editor.saved_revision = Some(Revision(1));
        editor.save_failure = Some(StorageFailure::Quota);
        Ok(editor)
    }
    /// Returns unit after exercising insert, reorder, orientation and deletion on a two-widget layout.
    ///
    /// # Errors
    ///
    /// Reports an incorrect ID, selected view, placement, order or failure effect.
    #[test]
    fn layout_replay_keeps_owners_and_selection() -> Result<(), String> {
        let mut config = default_config();
        config.widgets.clear();
        let mut editor = Editor::new(config).checked()?;
        let initial = editor.selection().view;
        let placement = Placement {
            column: 0,
            row: 0,
            span: Span::OneByOne,
        };
        check_eq!(
            editor.apply(Edit::AddWidget {
                view: initial,
                channel: Channel::Oil.into(),
                placement
            }),
            Ok(editor.revision())
        );
        let first = editor.selection().widget.checked()?;
        check_eq!(first, 1);
        check_eq!(
            editor.apply(Edit::DuplicateWidget {
                id: first,
                view: initial,
                placement: Placement { column: 1, ..placement }
            }),
            Ok(editor.revision())
        );
        let second = editor.selection().widget.checked()?;
        check_eq!(second, 2);
        check_eq!(
            editor.apply(Edit::MoveWidget {
                id: second,
                view: initial,
                column: 1,
                row: 1
            }),
            Ok(editor.revision())
        );
        check_eq!(
            editor.apply(Edit::PlaceWidget {
                id: second,
                placement: Placement { column: 1, ..placement }
            }),
            Ok(editor.revision())
        );
        check_eq!(
            editor.apply(Edit::ReorderWidget { id: second, index: 0 }),
            Ok(editor.revision())
        );
        let reordered = editor.preview().config().widgets.first().checked()?;
        check_eq!(reordered.id, second);
        check_eq!(reordered.placement.column, 1);
        check_eq!(reordered.placement.row, 0);
        let token = editor.stamp();
        check_eq!(
            editor.apply(Edit::ReorderWidget {
                id: first,
                index: usize::MAX
            }),
            Err(EditorError::InvalidIndex)
        );
        check_eq!(editor.stamp(), token);
        check_eq!(
            editor.apply(Edit::AddView { name: "New".into() }),
            Ok(editor.revision())
        );
        let added = editor.selection().view;
        check!(initial != added);
        check_eq!(
            editor.apply(Edit::SetViewOrientation {
                id: added,
                orientation: Some(Orientation::Portrait)
            }),
            Ok(editor.revision())
        );
        check_eq!(
            editor.apply(Edit::DuplicateView {
                id: added,
                name: "Copy".into()
            }),
            Ok(editor.revision())
        );
        let copied = editor.selection().view;
        check!(added != copied);
        check_eq!(
            editor.apply(Edit::ReorderView { id: copied, index: 0 }),
            Ok(editor.revision())
        );
        check_eq!(
            editor.preview().config().views.first().checked()?.orientation,
            Some(Orientation::Portrait)
        );
        check_eq!(editor.apply(Edit::DeleteView(copied)), Ok(editor.revision()));
        check_eq!(editor.selection().view, initial);
        Ok(())
    }

    /// Returns unit after confirming that lambda deviation is distinct from a High to Low reversal.
    ///
    /// # Errors
    ///
    /// Reports lost hysteresis, unexpected rounding or missing band-owner evidence.
    #[test]
    fn warning_modes_preserve_threshold_direction() -> Result<(), String> {
        let mut widget = default_widget_for_channel(
            WidgetChannel::Lambda,
            1,
            1,
            Placement {
                column: 0,
                row: 0,
                span: Span::OneByOne,
            },
        );
        widget.warning.mode = LimitMode::High;
        widget.warning.trigger = 1.5;
        widget.warning.clear = 1.25;
        update_warning(&mut widget, LimitMode::Low);
        check_eq!(widget.warning.trigger.to_bits(), 1.25_f32.to_bits());
        update_warning(&mut widget, LimitMode::LambdaDeviation);
        check_eq!(widget.warning.trigger.to_bits(), 1.25_f32.to_bits());
        check_eq!(widget.warning.clear.to_bits(), 1.5_f32.to_bits());
        let (low, high) = widget.channel.domain();
        let step = (high - low) / 5.0;
        update_warning(&mut widget, LimitMode::OutsideWindow);
        check_eq!(widget.warning.trigger.to_bits(), (low + step).to_bits());
        check_eq!(inspected_band(Some(Field::BandColor(1))), Some(1));
        check_eq!(inspected_band(Some(Field::Label)), None);
        Ok(())
    }

    /// Returns unit after restoring a saved project and rejecting malformed timing and JSON.
    ///
    /// # Errors
    ///
    /// Reports incorrect ownership, acceptance of invalid inputs or an exposed project value.
    #[test]
    fn saved_project_and_draft_barriers() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        check_eq!(
            editor.apply(Edit::RenameView {
                id: 1,
                name: "Sentinel".into()
            }),
            Ok(editor.revision())
        );
        let save = editor.begin_save().checked()?;
        check!(save.json().contains("Sentinel"));
        check!(!format!("{save:?}").contains("Sentinel"));
        check!(!format!("{editor:?}").contains("Sentinel"));
        let project = editor.accepted_project().checked()?;
        let mut second = Editor::try_default().checked()?;
        let import = second.begin_import().checked()?;
        check_eq!(
            second.complete_prepared_project_import(import, project),
            Ok(second.revision())
        );
        check_eq!(second.preview(), editor.preview());
        let parsed = Editor::from_saved_state(b"{");
        check!(matches!(
            parsed,
            Err(EditorError::Codec(ConfigError::Json { line: 1, column: _ }))
        ));
        let stamp = editor.stamp();
        check_eq!(
            editor.set_startup_number(stamp, StartupNumber::StatusMilliseconds, "?"),
            Ok(editor.revision())
        );
        check!(!editor.startup_draft_valid());
        check_eq!(editor.export_binary(), Err(EditorError::StartupPending));
        check_eq!(editor.discard_startup_timing(editor.stamp()), Ok(editor.revision()));
        let profile = editor.startup_profile();
        check_eq!(editor.set_startup_profile(profile), Ok(editor.revision()));
        check_eq!(
            editor.apply(Edit::SetFuel(Fuel::Stoichiometric { ratio: 14.7 })),
            Ok(editor.revision())
        );
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::Fuel(FuelField::Ratio), "?".into()),
            Ok(editor.revision())
        );
        check_eq!(
            editor.draft_error(),
            Some(EditorError::Parse(RawField::Fuel(FuelField::Ratio)))
        );
        check_eq!(editor.action_readiness().block, Some(ActionBlock::InvalidDraft));
        Ok(())
    }
}
