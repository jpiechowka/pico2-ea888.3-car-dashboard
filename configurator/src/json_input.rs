//! Bounded Editor-owned JSON transactions. These candidates are not proof.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_configurator::json_draft::JsonPhase;
//! use dashboard_configurator::editor::Editor;
//! let initial = Editor::try_default();
//! assert!(initial.is_ok(), "default editor admitted");
//! if let Ok(mut editor) = initial {
//!     assert_eq!(editor.revision().get(), 0, "fresh editor");
//!     let opened=editor.open_json();
//!     assert!(matches!(opened,Ok(handle) if editor.open_json()==Ok(handle)),"same handle");
//!     if let Ok(handle)=opened{
//!     let parsed=editor.set_json_text(handle,"{".into()).and_then(|token|editor.finish_json_parse(token));
//!     assert_eq!(parsed,Ok(()),"parse completed");
//!     }
//!     assert_eq!(editor.json_draft().map(|draft|draft.projection().phase()),Some(JsonPhase::SyntaxError),"incomplete object");
//! }
//! ```
use alloc::sync::Arc;
use core::fmt;

use dashboard_config::{Config, ConfigError, MAX_JSON_BYTES, ValidatedConfig, validate};

use crate::rejections::{ValidationReport, collect_candidate};
use crate::transactions::{EditorError, EditorStamp, Revision};

/// Only Editor can issue handles. Read-only visual inspection never promotes
/// an old handle to an editable transaction after repair.
///
/// ```compile_fail,E0616
/// use dashboard_configurator::editor::Editor;
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let mut handle = editor.open_json().unwrap();
///     handle.epoch = 1;
/// }
/// ```
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::Editor;
/// use dashboard_configurator::json_draft::JsonDraftHandle;
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let opened = editor.open_json();
///     let handle: Result<JsonDraftHandle, _> = opened;
///     assert_eq!(editor.open_json(), handle, "same workspace");
/// }
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JsonDraftHandle {
    /// Editor owner/action revision that opened this draft.
    stamp: EditorStamp,
    /// Accepted-project revision at opening, independently checked by the editor.
    accepted_revision: Revision,
    /// Checked draft generation; a reopened draft cannot inherit prior authority.
    epoch: u64,
}

/// Debounce callbacks retain this exact token; they never obtain a fresh one.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::json_draft::JsonParseToken;
/// use dashboard_configurator::editor::Editor;
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let opened=editor.open_json();
///     assert!(matches!(opened,Ok(handle) if editor.open_json()==Ok(handle)),"same handle");
///     if let Ok(handle)=opened{
///     let token:Result<JsonParseToken,_>=editor.set_json_text(handle,"{".into());
///     assert!(matches!(token,Ok(current) if editor.json_draft().is_some_and(|draft|draft.is_current_parse(current))),"current generation");
///     }
/// }
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JsonParseToken {
    /// Exact editor-owned draft capability captured when text changed.
    handle: JsonDraftHandle,
    /// Checked raw-text generation; old debounce callbacks cannot parse newer input.
    text_epoch: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Read-only presentation phase; none grants editor mutation or firmware admission.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::json_draft::JsonPhase;
/// assert_eq!(
///     JsonPhase::ValidUnapplied.label(),
///     "UNAPPLIED JSON PREVIEW",
///     "not accepted"
/// );
/// ```
pub enum JsonPhase {
    /// No unapplied JSON text changes.
    Clean,
    /// Changed text awaits parsing; accepted pixels remain the fallback.
    Pending,
    /// Current text failed syntax/schema/version parsing.
    SyntaxError,
    /// Typed candidate has semantic issues or omitted diagnostic findings.
    SemanticInvalid,
    /// Candidate passed collected diagnostics but still needs explicit Apply.
    ValidUnapplied,
    /// Visual rejected-draft inspection; JSON controls cannot edit this projection.
    ReadOnly,
}

impl JsonPhase {
    /// Returns the UI phase label, explicitly marking candidate inspection/unapplied state.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::json_draft::JsonPhase;
    /// assert!(
    ///     JsonPhase::ReadOnly.label().starts_with("INVALID PREVIEW"),
    ///     "inspection only"
    /// );
    /// ```
    #[must_use = "report the current state"]
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Clean => "JSON \u{b7} no pending edits",
            Self::Pending => "JSON PENDING \u{b7} parsing \u{b7} accepted display",
            Self::SyntaxError => "INVALID JSON \u{b7} accepted display",
            Self::SemanticInvalid | Self::ReadOnly => "INVALID PREVIEW \u{b7} inspection only",
            Self::ValidUnapplied => "UNAPPLIED JSON PREVIEW",
        }
    }
}

/// Read-only equality projection. Not a new owner or callback authority.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::json_draft::{JsonProjection,JsonPhase};
/// use dashboard_configurator::editor::Editor;
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let opened=editor.open_json();
///     assert!(matches!(opened,Ok(handle) if editor.open_json()==Ok(handle)),"same handle");
///     assert_eq!(editor.json_draft().map(|draft|JsonProjection::phase(draft.projection())),Some(JsonPhase::Clean),"no edits");
/// }
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JsonProjection {
    /// Owning draft's immutable identity.
    handle: JsonDraftHandle,
    /// Raw-text generation represented by the projection.
    text_epoch: u64,
    /// Rendering/inspection phase at capture time.
    phase: JsonPhase,
}
impl JsonProjection {
    /// Returns this projection's captured presentation phase.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::json_draft::{JsonProjection,JsonPhase};
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let opened=editor.open_json();
    ///     assert!(matches!(opened,Ok(handle) if editor.open_json()==Ok(handle)),"same handle");
    ///     if let Ok(handle)=opened{
    ///     let parsed=editor.set_json_text(handle,"{".into()).and_then(|token|editor.finish_json_parse(token));
    ///     assert_eq!(parsed,Ok(()),"parse completed");
    ///     }
    ///     assert_eq!(editor.json_draft().map(|draft|JsonProjection::phase(draft.projection())),Some(JsonPhase::SyntaxError),"syntax issue");
    /// }
    /// ```
    #[must_use = "distinguish unapplied and rejected text"]
    #[inline]
    pub const fn phase(self) -> JsonPhase { self.phase }
}

/// Preview navigation does not select or mutate the firmware view.
///
/// Returns a unique view ID in `config`, preferring `preferred`, then boot view,
/// then stored order. Missing/repeated IDs are skipped; `None` means no unique view.
///
/// # Examples
///
/// ```rust
/// use dashboard_config::default_config;
/// use dashboard_configurator::json_draft::inspection_view;
/// let mut config = default_config();
/// assert_eq!(
///     inspection_view(&config, 0),
///     Some(config.boot_view),
///     "fall back to boot"
/// );
/// config.views.clear();
/// assert_eq!(inspection_view(&config, 1), None, "no view");
/// ```
#[must_use = "avoid ambiguous view identities"]
#[inline]
pub fn inspection_view(
    config: &Config,
    preferred: u8,
) -> Option<u8> {
    let unique = |id| config.views.iter().filter(|view| view.id == id).count() == 1;
    [preferred, config.boot_view]
        .into_iter()
        .chain(config.views.iter().map(|view| view.id))
        .find(|id| unique(*id))
}

#[derive(Clone, Copy, Debug)]
/// Borrowed current raw-text parse result; a typed candidate can still be semantically invalid.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::json_draft::JsonState;
/// use dashboard_configurator::editor::Editor;
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let opened=editor.open_json();
///     assert!(matches!(opened,Ok(handle) if editor.open_json()==Ok(handle)),"same handle");
///     if let Ok(handle)=opened{
///     let parsed=editor.set_json_text(handle,"{".into()).and_then(|token|editor.finish_json_parse(token));
///     assert_eq!(parsed,Ok(()),"parse completed");
///     }
///     assert!(matches!(editor.json_draft(),Some(draft) if matches!(draft.state(),JsonState::SyntaxError {line:1,column:_,message:_})),"first line");
/// }
/// ```
pub enum JsonState<'draft> {
    /// No result for current text, either initially clean or awaiting debounce.
    Unparsed,
    /// Syntax/schema/version failure with an optional source location.
    SyntaxError {
        /// One-based parser line; zero when no source location is available.
        line: usize,
        /// Parser column; zero for version/general failures without location.
        column: usize,
        /// Bounded-by-input diagnostic generated from the shared parser result.
        message: &'draft str,
    },
    /// Strictly typed configuration and collected diagnostics, not an acceptance proof.
    Candidate {
        /// Unvalidated configuration borrowed from the current raw-text generation.
        config: &'draft Config,
        /// Collected semantic/raw issues, including an omitted-issue count.
        report: &'draft ValidationReport,
    },
}

/// Configuration and report produced together for one exact text generation.
#[derive(Debug)]
pub(crate) struct ParsedCandidate {
    /// Unvalidated candidate, kept off the browser stack.
    config: Box<Config>,
    /// Issues and omissions from this configuration only.
    report: ValidationReport,
}

impl ParsedCandidate {
    /// Returns a candidate owning the parsed `config` and its matching `report` for inspection.
    /// Construction does not validate the configuration or admit it for export.
    ///
    /// The current text retains its own issues in
    /// [`json_text_generation_rejects_delayed_parse`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/json_input.rs).
    pub(crate) const fn new(
        config: Box<Config>,
        report: ValidationReport,
    ) -> Self {
        Self { config, report }
    }
}

/// Syntax or schema diagnosis for the current text.
#[derive(Debug)]
struct SyntaxIssue {
    /// One-based line, or zero when absent.
    line: usize,
    /// Column reported by the parser, or zero when absent.
    column: usize,
    /// Bounded explanation without ownership of the input.
    message: String,
}

#[derive(Debug)]
/// Editor-owned bounded JSON transaction, retaining text independently of accepted state.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::json_draft::JsonDraft;
/// use dashboard_configurator::editor::Editor;
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let opened=editor.open_json();
///     assert!(matches!(opened,Ok(handle) if editor.open_json()==Ok(handle)),"same handle");
///     assert!(editor.json_draft().is_some_and(|draft|!JsonDraft::is_read_only(draft)),"editable");
/// }
/// ```
pub struct JsonDraft {
    /// Authority sealed to editor owner/action/accepted revisions and draft generation.
    handle: JsonDraftHandle,
    /// Current JSON text, bounded by `MAX_JSON_BYTES` at construction/replacement.
    text: String,
    /// Nonwrapping text generation used by debounce tokens.
    text_epoch: u64,
    /// Text changes require Apply/Discard even after successful parsing.
    pending: bool,
    /// Draft is inspection-only and rejects raw text replacement.
    read_only: bool,
    /// Latest parse result for the current text generation.
    state: Option<Result<ParsedCandidate, SyntaxIssue>>,
}

/// Immutable validation proof sealed to one actual Editor-owned JSON projection.
/// Clones share the proof; they do not own editable text or acquisition state.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::json_draft::{JsonPreviewProof,JsonPhase};
/// use dashboard_configurator::editor::Editor;
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let opened=editor.open_json();
///     assert!(matches!(opened,Ok(handle) if editor.open_json()==Ok(handle)),"same handle");
///     if let Ok(handle)=opened{
///     let original=editor.json_draft().map(|candidate|candidate.text().to_owned());
///     assert!(original.as_ref().is_some_and(|text| !text.is_empty()),"accepted JSON");
///     if let Some(text)=original{
///     let parsed=editor.set_json_text(handle,text).and_then(|token|editor.finish_json_parse(token));
///     assert_eq!(parsed,Ok(()),"current parse");
///     }
///     }
///     let proof=editor.json_draft().and_then(|draft|draft.preview_proof().ok());
///     assert_eq!(proof.map(|value|JsonPreviewProof::projection(&value).phase()),Some(JsonPhase::ValidUnapplied),"validation does not publish");
/// }
/// ```
#[derive(Clone)]
pub struct JsonPreviewProof {
    /// Exact text/phase identity for which full validation succeeded.
    projection: JsonProjection,
    /// Shared immutable fully validated configuration for preview rendering only.
    config: Arc<ValidatedConfig>,
}

impl fmt::Debug for JsonPreviewProof {
    /// Write bounded state metadata for `JsonPreviewProof` to `f`.
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `f`.
    ///
    /// The validated draft reports its unapplied phase without embedding project text.
    /// See [`json_text_generation_rejects_delayed_parse`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/json_input.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("JsonPreviewProof")
            .field("phase", &self.projection.phase())
            .finish_non_exhaustive()
    }
}
impl JsonPreviewProof {
    /// Returns the projection identity sealed into this proof.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::json_draft::{JsonPreviewProof,JsonPhase};
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let opened=editor.open_json();
    ///     assert!(matches!(opened,Ok(handle) if editor.open_json()==Ok(handle)),"same handle");
    ///     if let Ok(handle)=opened{
    ///     let original=editor.json_draft().map(|candidate|candidate.text().to_owned());
    ///     assert!(original.as_ref().is_some_and(|text| !text.is_empty()),"accepted JSON");
    ///     if let Some(text)=original{
    ///     let parsed=editor.set_json_text(handle,text).and_then(|token|editor.finish_json_parse(token));
    ///     assert_eq!(parsed,Ok(()),"current parse");
    ///     }
    ///     }
    ///     let proof=editor.json_draft().and_then(|draft|draft.preview_proof().ok());
    ///     assert_eq!(proof.map(|value|JsonPreviewProof::projection(&value).phase()),Some(JsonPhase::ValidUnapplied),"still pending");
    /// }
    /// ```
    #[must_use = "bind preview to current text"]
    #[inline]
    pub const fn projection(&self) -> JsonProjection { self.projection }

    /// Returns borrowed validated preview configuration; does not publish accepted state.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::json_draft::JsonPreviewProof;
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let opened=editor.open_json();
    ///     assert!(matches!(opened,Ok(handle) if editor.open_json()==Ok(handle)),"same handle");
    ///     if let Ok(handle)=opened{
    ///     let original=editor.json_draft().map(|candidate|candidate.text().to_owned());
    ///     assert!(original.as_ref().is_some_and(|text| !text.is_empty()),"accepted JSON");
    ///     if let Some(text)=original{
    ///     let parsed=editor.set_json_text(handle,text).and_then(|token|editor.finish_json_parse(token));
    ///     assert_eq!(parsed,Ok(()),"current parse");
    ///     }
    ///     }
    ///     let proof=editor.json_draft().and_then(|draft|draft.preview_proof().ok());
    ///     assert!(proof.is_some_and(|value|JsonPreviewProof::config(&value).config()==editor.preview().config()),"unchanged valid document");
    /// }
    /// ```
    #[must_use = "inspect only the validated candidate"]
    #[inline]
    pub fn config(&self) -> &ValidatedConfig { &self.config }
}

impl JsonDraftHandle {
    /// Returns the identity of the draft opened at `stamp` and `accepted_revision` for checked generation `epoch`.
    ///
    /// Opening a fresh draft starts a new workspace epoch.
    /// See [`json_text_generation_rejects_delayed_parse`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/json_input.rs).
    pub(crate) const fn new(
        stamp: EditorStamp,
        accepted_revision: Revision,
        epoch: u64,
    ) -> Self {
        Self {
            stamp,
            accepted_revision,
            epoch,
        }
    }

    /// Returns whether `stamp` and `accepted_revision` still belong to the opening editor.
    ///
    /// A closed workspace cannot accept a delayed parse.
    /// See [`json_text_generation_rejects_delayed_parse`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/json_input.rs).
    pub(crate) fn belongs_to(
        self,
        stamp: EditorStamp,
        accepted_revision: Revision,
    ) -> bool {
        self.stamp == stamp && self.accepted_revision == accepted_revision
    }
}
impl JsonParseToken {
    /// Returns the workspace identity to check before accepting a parse.
    ///
    /// The callback retains the handle of its original workspace.
    /// See [`json_text_generation_rejects_delayed_parse`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/json_input.rs).
    pub(crate) const fn handle(self) -> JsonDraftHandle { self.handle }
}

impl JsonDraft {
    /// Returns a clean transaction for bounded `text` and its starting `candidate` under `handle`.
    /// The `read_only` flag protects visual diagnostics even when they parse successfully.
    ///
    /// Replacing the first text twice leaves the editor stamp unchanged.
    /// See [`json_text_generation_rejects_delayed_parse`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/json_input.rs).
    pub(crate) fn new(
        handle: JsonDraftHandle,
        text: String,
        candidate: Option<ParsedCandidate>,
        read_only: bool,
    ) -> Self {
        Self {
            handle,
            text,
            text_epoch: 0,
            pending: false,
            read_only,
            state: candidate.map(Ok),
        }
    }

    /// Returns whether text still needs Apply or Discard, even after successful parsing.
    ///
    /// Successful parsing leaves an edit pending until Apply or Discard.
    /// See [`json_text_generation_rejects_delayed_parse`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/json_input.rs).
    pub(crate) const fn pending(&self) -> bool { self.pending }

    /// Returns the opening and text epochs plus candidate presence for stale inspection detection.
    ///
    /// Two text replacements produce text epoch two within the same draft.
    /// See [`json_text_generation_rejects_delayed_parse`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/json_input.rs).
    pub(crate) const fn inspection_epoch(&self) -> (u64, u64, bool) {
        (self.handle.epoch, self.text_epoch, matches!(self.state, Some(Ok(_))))
    }

    /// Simulates exhausted text ownership without changing the existing draft or pending state.
    #[cfg(test)]
    /// Forcing the final epoch leaves the prior text intact when another edit is attempted.
    /// See [`json_exhaustion_leaves_owned_text_identity_history_and_callbacks_unchanged`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/transactions.rs).
    pub(crate) const fn exhaust_text_epoch(&mut self) { self.text_epoch = u64::MAX; }

    /// Returns the candidate and the report computed from that exact text, without cloning either.
    ///
    /// A current valid parse exposes the exact document and its clean report.
    /// See [`json_text_generation_rejects_delayed_parse`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/json_input.rs).
    fn parsed(&self) -> Option<&ParsedCandidate> { self.state.as_ref()?.as_ref().ok() }

    /// Returns the parsed configuration even when its report contains issues.
    ///
    /// Replacing the text with the original JSON retains the same configuration.
    /// See [`json_text_generation_rejects_delayed_parse`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/json_input.rs).
    pub(crate) fn candidate(&self) -> Option<&Config> { self.parsed().map(|value| value.config.as_ref()) }

    /// Returns the current candidate report without falling back to accepted state.
    ///
    /// A valid pending document has no semantic issues.
    /// See [`json_text_generation_rejects_delayed_parse`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/json_input.rs).
    pub(crate) fn report(&self) -> Option<&ValidationReport> { self.parsed().map(|value| &value.report) }

    /// Returns a fresh full-validation proof for the current typed candidate and
    /// projection. Noncandidate state returns `StaleToken`; invalid configuration
    /// returns its shared validation error. This does not Apply or authorize editing.
    ///
    /// # Errors
    ///
    /// Rejects missing or unparsed candidates and shared validation failures.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::{Editor,EditorError};
    /// use dashboard_configurator::json_draft::JsonDraft;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let opened=editor.open_json();
    ///     assert!(matches!(opened,Ok(handle) if editor.open_json()==Ok(handle)),"same handle");
    ///     assert!(editor.json_draft().is_some_and(|draft|matches!(JsonDraft::preview_proof(draft),Err(EditorError::StaleToken))),"unparsed text");
    /// }
    /// ```
    #[inline]
    pub fn preview_proof(&self) -> Result<JsonPreviewProof, EditorError> {
        let config = self.candidate().ok_or(EditorError::StaleToken)?;
        Ok(JsonPreviewProof {
            projection: self.projection(),
            config: Arc::new(validate(config.clone()).map_err(EditorError::Validation)?),
        })
    }

    /// Returns the existing editor-issued draft handle, without refreshing its authority.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::json_draft::JsonDraft;
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let opened=editor.open_json();
    ///     assert!(matches!(editor.json_draft(),Some(draft) if Ok(JsonDraft::handle(draft))==opened),"retained identity");
    /// }
    /// ```
    #[must_use = "retain the JSON workspace identity"]
    #[inline]
    pub const fn handle(&self) -> JsonDraftHandle { self.handle }

    /// Returns the exact retained JSON text, including syntax/semantic errors.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::json_draft::JsonDraft;
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let opened=editor.open_json();
    ///     assert!(matches!(opened,Ok(handle) if editor.open_json()==Ok(handle)),"same handle");
    ///     if let Ok(handle)=opened{
    ///     let parsed=editor.set_json_text(handle,"{".into()).and_then(|token|editor.finish_json_parse(token));
    ///     assert_eq!(parsed,Ok(()),"parse completed");
    ///     }
    ///     assert!(matches!(editor.json_draft(),Some(draft) if JsonDraft::text(draft)=="{"),"retain malformed input");
    /// }
    /// ```
    #[must_use = "display the current text"]
    #[inline]
    pub fn text(&self) -> &str { &self.text }

    /// Returns the current parse result without parsing or validation work.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::json_draft::{JsonDraft,JsonState};
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let opened=editor.open_json();
    ///     assert!(matches!(opened,Ok(handle) if editor.open_json()==Ok(handle)),"same handle");
    ///     assert!(matches!(editor.json_draft(),Some(draft) if matches!(JsonDraft::state(draft),JsonState::Unparsed)),"no pending parse");
    /// }
    /// ```
    #[must_use = "distinguish syntax and semantic failures"]
    #[inline]
    pub const fn state(&self) -> JsonState<'_> {
        match self.state.as_ref() {
            None => JsonState::Unparsed,
            Some(result) => {
                match result.as_ref() {
                    Ok(value) => {
                        JsonState::Candidate {
                            config: &value.config,
                            report: &value.report,
                        }
                    }
                    Err(error) => {
                        JsonState::SyntaxError {
                            line: error.line,
                            column: error.column,
                            message: error.message.as_str(),
                        }
                    }
                }
            }
        }
    }

    /// Returns whether this draft permits inspection only and refuses text replacement.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::json_draft::JsonDraft;
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let opened=editor.open_json();
    ///     assert!(matches!(opened,Ok(handle) if editor.open_json()==Ok(handle)),"same handle");
    ///     if let Ok(handle)=opened{
    ///     let parsed=editor.set_json_text(handle,"{".into()).and_then(|token|editor.finish_json_parse(token));
    ///     assert_eq!(parsed,Ok(()),"parse completed");
    ///     }
    ///     assert!(editor.json_draft().is_some_and(|draft|!JsonDraft::is_read_only(draft)),"syntax remains editable");
    /// }
    /// ```
    #[must_use = "prevent editing diagnostic text"]
    #[inline]
    pub const fn is_read_only(&self) -> bool { self.read_only }

    /// Return whether `token` belongs to this editable draft's pending text.
    /// Editor ownership and accepted revisions are checked again on completion.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::json_draft::JsonDraft;
    ///
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let opened=editor.open_json();
    ///     assert!(matches!(opened,Ok(handle) if editor.json_draft().is_some_and(|draft|draft.handle()==handle)),"open transaction");
    ///     if let Ok(handle)=opened{
    ///     let old=editor.set_json_text(handle,"{".into());
    ///     let current=editor.set_json_text(handle,"{}".into());
    ///     assert!(matches!((old,current,editor.json_draft()),(Ok(first),Ok(last),Some(pending)) if !JsonDraft::is_current_parse(pending,first)&&JsonDraft::is_current_parse(pending,last)),"only newest parse is current");
    ///     }
    /// }
    /// ```
    #[inline]
    #[must_use = "only the pending text generation should be parsed"]
    pub fn is_current_parse(
        &self,
        token: JsonParseToken,
    ) -> bool {
        self.handle == token.handle && self.text_epoch == token.text_epoch && self.pending && !self.read_only
    }

    /// Returns true for any retained or omitted candidate issue.
    ///
    /// A clean report selects the unapplied phase.
    /// See [`json_text_generation_rejects_delayed_parse`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/json_input.rs).
    const fn has_issues(&self) -> bool {
        matches!(self.state(),JsonState::Candidate {config:_,report} if !report.issues.is_empty() || !report.raw_errors.is_empty() || report.omitted != 0)
    }

    /// Returns equality-only text/phase identity, prioritizing read-only state,
    /// then parsing/diagnostic issues and unapplied text. Does not mint new authority.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::json_draft::{JsonDraft,JsonPhase};
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let opened=editor.open_json();
    ///     assert!(matches!(opened,Ok(handle) if editor.open_json()==Ok(handle)),"same handle");
    ///     assert_eq!(editor.json_draft().map(|draft|JsonDraft::projection(draft).phase()),Some(JsonPhase::Clean),"unchanged");
    /// }
    /// ```
    #[must_use = "bind preview to current text"]
    #[inline]
    pub const fn projection(&self) -> JsonProjection {
        let phase = if self.read_only {
            JsonPhase::ReadOnly
        } else {
            match self.state() {
                JsonState::Unparsed if self.pending => JsonPhase::Pending,
                JsonState::SyntaxError {
                    line: _,
                    column: _,
                    message: _,
                } => JsonPhase::SyntaxError,
                JsonState::Candidate { config: _, report: _ } if self.has_issues() => JsonPhase::SemanticInvalid,
                JsonState::Candidate { config: _, report: _ } if self.pending => JsonPhase::ValidUnapplied,
                JsonState::Unparsed | JsonState::Candidate { config: _, report: _ } => JsonPhase::Clean,
            }
        };
        JsonProjection {
            handle: self.handle,
            text_epoch: self.text_epoch,
            phase,
        }
    }

    /// Replace with owned `text`, retire the prior parse result and return its new
    /// debounce token. Read-only, byte-bound and checked epoch-exhaustion errors
    /// preserve prior state. Successful replacement always becomes pending/unparsed.
    ///
    /// # Errors
    ///
    /// Rejects read-only text, oversized input and exhausted text generations before mutation.
    ///
    /// A second replacement invalidates the first callback.
    /// See [`json_text_generation_rejects_delayed_parse`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/json_input.rs).
    pub(crate) fn replace_text(
        &mut self,
        text: String,
    ) -> Result<JsonParseToken, EditorError> {
        if self.read_only {
            return Err(EditorError::InvalidDraft);
        }
        if text.len() > MAX_JSON_BYTES {
            return Err(EditorError::JsonTooLong);
        }
        let text_epoch = self.text_epoch.checked_add(1).ok_or(EditorError::CounterExhausted)?;
        self.text = text;
        self.text_epoch = text_epoch;
        self.pending = true;
        self.state = None;
        Ok(JsonParseToken {
            handle: self.handle,
            text_epoch,
        })
    }

    /// Parse current owned text using the strict current-version schema and replace
    /// its result with candidate diagnostics or a syntax/schema/version error.
    /// Preserves pending/read-only flags; the editor checks token identity beforehand.
    ///
    /// The retained valid text becomes a candidate without publishing it.
    /// See [`json_text_generation_rejects_delayed_parse`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/json_input.rs).
    pub(crate) fn parse(&mut self) {
        self.state = Some(
            match dashboard_config::parse_current_json_candidate(self.text.as_bytes()) {
                Ok(config) => {
                    let report = collect_candidate(&config);
                    Ok(ParsedCandidate::new(Box::new(config), report))
                }
                Err(error) => {
                    let (line, column, message) = match error {
                        ConfigError::Json { line, column } => {
                            (
                                line,
                                column,
                                format!("Invalid JSON syntax or schema at line {line}, column {column}"),
                            )
                        }
                        ConfigError::Version => {
                            (
                                0,
                                0,
                                "Inline JSON requires the current version; use Import for legacy files".into(),
                            )
                        }
                        ConfigError::Header
                        | ConfigError::Length
                        | ConfigError::Checksum
                        | ConfigError::Payload
                        | ConfigError::Output
                        | ConfigError::Validation(_) => (0, 0, format!("JSON parse rejected: {error:?}")),
                    };
                    Err(SyntaxIssue { line, column, message })
                }
            },
        );
    }
}

#[cfg(test)]
/// Checks delayed parse ownership through candidate and error phases.
mod tests {
    use super::{EditorError, JsonPhase};
    use crate::fixture_checks::{Checked as _, check, check_eq};
    use crate::transactions::Editor;

    /// Returns unit when delayed text cannot replace a newer parsed candidate.
    ///
    /// # Errors
    ///
    /// Reports a stale callback mutating the draft, a mismatched report or premature publication.
    #[test]
    fn json_text_generation_rejects_delayed_parse() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let initial = editor.stamp();
        let handle = editor.open_json().checked()?;
        let text = editor.json_draft().checked()?.text().to_owned();
        let old = editor.set_json_text(handle, "{".into()).checked()?;
        let current = editor.set_json_text(handle, text).checked()?;
        check_eq!(editor.finish_json_parse(old), Err(EditorError::StaleToken));
        check_eq!(editor.json_draft().checked()?.projection().phase(), JsonPhase::Pending);
        check_eq!(editor.finish_json_parse(current), Ok(()));
        let draft = editor.json_draft().checked()?;
        check!(draft.pending());
        check_eq!(draft.inspection_epoch(), (1, 2, true));
        check!(draft.report().checked()?.issues.is_empty());
        check_eq!(draft.candidate(), Some(editor.preview().config()));
        let proof = draft.preview_proof().checked()?;
        check_eq!(proof.projection().phase(), JsonPhase::ValidUnapplied);
        check!(format!("{proof:?}").contains("ValidUnapplied"));
        check_eq!(editor.stamp(), initial);
        check_eq!(editor.discard_json(), Ok(()));
        check_eq!(editor.finish_json_parse(current), Err(EditorError::StaleToken));
        Ok(())
    }
}
