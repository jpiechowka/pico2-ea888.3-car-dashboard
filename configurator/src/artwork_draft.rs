//! Bounded importer numbers. Invalid text never silently reuses older options.
//!
//! # Examples
//!
//! ```
//! use dashboard_configurator::artwork_draft::{Number, Numbers};
//! use dashboard_startup_tools::Options;
//! let base = Options::default();
//! let mut draft = Numbers::new(&base);
//! draft.set(Number::Fps, "");
//! assert!(draft.options(&base).is_err(), "do not reuse old options");
//! ```
use core::fmt;

use dashboard_startup_tools::{ConvertError, Converted, Options};

use crate::editor::{AcceptedConfigKey, Editor, Revision};

/// Seven-element JSON sequence transferred separately from the artwork buffer.
///
/// Preserves the existing field order and integer widths. Decoding the summary
/// alone does not validate the asset, its geometry or outstanding request.
///
/// # Examples
///
/// ```
/// use dashboard_configurator::artwork_draft::WorkerSummary;
///
/// let decoded=serde_json::from_str::<WorkerSummary>("[320,240,2,200,1,true,180]");
/// let encoded=decoded.and_then(|summary|{
/// let converted=summary.with_asset(vec![1,2]);
/// serde_json::to_string(&WorkerSummary::from(&converted))
/// });
/// assert!(matches!(encoded,Ok(text) if text=="[320,240,2,200,1,true,180]"),"worker field order");
/// assert!(serde_json::from_str::<WorkerSummary>("[320,240,2]").is_err(),"incomplete metadata");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WorkerSummary(
    /// Original source width in pixels.
    u32,
    /// Original source height in pixels.
    u32,
    /// Source frame count before sampling.
    u16,
    /// Source duration in milliseconds.
    u32,
    /// Number of source frames using the zero-delay fallback.
    u16,
    /// Whether resampling changed frame timing.
    bool,
    /// Effective end of the selected clip in source milliseconds.
    u32,
);

impl From<&Converted> for WorkerSummary {
    /// Return the metadata of `converted` without copying the animation bytes.
    ///
    /// Worker metadata survives reassembly with the original field order in
    /// [`worker_metadata_and_private_draft_text`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/artwork_draft.rs).
    #[inline]
    fn from(converted: &Converted) -> Self {
        Self(
            converted.source_width,
            converted.source_height,
            converted.source_frames,
            converted.source_duration_ms,
            converted.zero_delay_frames,
            converted.timing_changed,
            converted.trim_end_ms,
        )
    }
}

impl WorkerSummary {
    /// Return the worker result owning the separately transferred `asset`.
    /// The caller still checks its size, parser result and captured geometry.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_configurator::artwork_draft::WorkerSummary;
    ///
    /// let result=serde_json::from_str::<WorkerSummary>("[1,1,1,100,0,false,100]")
    /// .map(|summary| WorkerSummary::with_asset(summary,vec![1,2,3]));
    /// assert!(matches!(result,Ok(converted) if converted.source_duration_ms==100 && converted.asset==[1_u8,2,3]),"asset and timing");
    /// ```
    #[inline]
    #[must_use = "validate the transferred asset before admitting the worker result"]
    pub const fn with_asset(
        self,
        asset: Vec<u8>,
    ) -> Converted {
        let Self(
            source_width,
            source_height,
            source_frames,
            source_duration_ms,
            zero_delay_frames,
            timing_changed,
            trim_end_ms,
        ) = self;
        Converted {
            asset,
            source_width,
            source_height,
            source_frames,
            source_duration_ms,
            zero_delay_frames,
            timing_changed,
            trim_end_ms,
        }
    }
}

#[derive(Clone, Copy, Debug)]
/// Numeric importer control addressing one of six retained raw strings.
///
/// # Examples
///
/// ```
/// use dashboard_configurator::artwork_draft::Number;
/// assert_eq!(Number::Start.label(), "Clip start (ms)", "milliseconds");
/// ```
pub enum Number {
    /// Requested output sampling rate in frames per second.
    Fps,
    /// Inclusive source clip start in milliseconds.
    Start,
    /// Source clip end in milliseconds, interpreted by the converter options.
    End,
    /// Sprite-sheet horizontal frame count.
    Columns,
    /// Sprite-sheet vertical frame count.
    Rows,
    /// Duration of each sprite-sheet frame in milliseconds.
    Frame,
}
impl Number {
    /// Every numeric control in its storage and display order.
    pub const ALL: [Self; 6] = [
        Self::Fps,
        Self::Start,
        Self::End,
        Self::Columns,
        Self::Rows,
        Self::Frame,
    ];

    /// Return the static UI label, including units where applicable, for `self`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_configurator::artwork_draft::Number;
    /// assert_eq!(
    ///     Number::Frame.label(),
    ///     "Sheet frame duration (ms)",
    ///     "sheet timing"
    /// );
    /// ```
    #[inline]
    #[must_use = "Display the numeric field label."]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Fps => "Output fps (1\u{2013}20)",
            Self::Start => "Clip start (ms)",
            Self::End => "Clip end (ms)",
            Self::Columns => "Sheet columns",
            Self::Rows => "Sheet rows",
            Self::Frame => "Sheet frame duration (ms)",
        }
    }
}
#[derive(Clone)]
/// Raw numeric input retained independently of the last valid conversion options.
///
/// # Examples
///
/// ```
/// use dashboard_configurator::artwork_draft::{Number, Numbers};
/// use dashboard_startup_tools::Options;
/// let base = Options::default();
/// let draft = Numbers::new(&base);
/// assert_eq!(draft.text(Number::Columns), "1", "inactive sheet default");
/// ```
pub struct Numbers(
    /// Strings in [`Number::ALL`] order. Malformed text remains visible.
    [String; 6],
);

impl fmt::Debug for Numbers {
    /// Write field byte counts without the editable strings to `f`.
    ///
    /// Numbers expose lengths without raw field contents in
    /// [`worker_metadata_and_private_draft_text`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/artwork_draft.rs).
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Numbers")
            .field("field_bytes", &self.0.each_ref().map(String::len))
            .finish_non_exhaustive()
    }
}
impl Numbers {
    /// Return the slot for `field` in `fields` without depending on enum discriminants.
    ///
    /// Every field retains its exact 32-byte value independently in
    /// [`worker_metadata_and_private_draft_text`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/artwork_draft.rs).
    fn slot<Slot>(
        fields: [Slot; 6],
        field: Number,
    ) -> Slot {
        let [fps, start, end, columns, rows, frame] = fields;
        match field {
            Number::Fps => fps,
            Number::Start => start,
            Number::End => end,
            Number::Columns => columns,
            Number::Rows => rows,
            Number::Frame => frame,
        }
    }

    /// Returns editable decimal strings from `options`; absent sheet settings use 1×1/100 ms.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_configurator::artwork_draft::{Number, Numbers};
    /// use dashboard_startup_tools::Options;
    /// let base = Options::default();
    /// let draft = Numbers::new(&base);
    /// assert_eq!(draft.text(Number::Fps), "20", "default sampling rate");
    /// ```
    #[inline]
    #[must_use = "Keep the captured input state."]
    pub fn new(options: &Options) -> Self {
        Self([
            options.sample_fps.to_string(),
            options.trim_start_ms.to_string(),
            options.trim_end_ms.to_string(),
            options.sheet.map_or(1, |sheet| sheet.columns).to_string(),
            options.sheet.map_or(1, |sheet| sheet.rows).to_string(),
            options.sheet.map_or(100, |sheet| sheet.frame_ms).to_string(),
        ])
    }

    /// Returns the exact retained string for `field`, including invalid input.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_configurator::artwork_draft::{Number, Numbers};
    /// use dashboard_startup_tools::Options;
    /// let base = Options::default();
    /// let mut draft = Numbers::new(&base);
    /// draft.set(Number::End, " 500 ");
    /// assert_eq!(draft.text(Number::End), " 500 ", "exact raw text");
    /// ```
    #[inline]
    #[must_use = "Display the retained text."]
    pub fn text(
        &self,
        field: Number,
    ) -> &str {
        Self::slot(self.0.each_ref(), field).as_str()
    }

    /// Replace `field` with `text`; inputs over 32 UTF-8 bytes become an invalid sentinel.
    /// No parsing or accepted-option mutation occurs.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_configurator::artwork_draft::{Number, Numbers};
    /// use dashboard_startup_tools::Options;
    /// let base = Options::default();
    /// let mut draft = Numbers::new(&base);
    /// draft.set(Number::Rows, &"0".repeat(33));
    /// assert_eq!(
    ///     draft.text(Number::Rows),
    ///     "[input exceeds limit]",
    ///     "over 32 bytes"
    /// );
    /// ```
    #[inline]
    pub fn set(
        &mut self,
        field: Number,
        text: &str,
    ) {
        *Self::slot(self.0.each_mut(), field) = if text.len() > 32 {
            "[input exceeds limit]".into()
        } else {
            text.into()
        };
    }

    /// Copy `base`, parse active numeric fields and return validated conversion options.
    ///
    /// Sheet fields are ignored when `base.sheet` is absent. Whitespace is trimmed.
    ///
    /// # Errors
    /// Parse and narrowing failures return `ConvertError::Options`. Validation errors
    /// propagate without modifying `base` or these raw strings.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_configurator::artwork_draft::{Numbers,Number};
    /// use dashboard_startup_tools::Options;
    /// let base=Options::default();
    /// let mut draft=Numbers::new(&base);
    /// draft.set(Number::Fps,"21");
    /// assert!(draft.options(&base).is_err(),"rate exceeds twenty");
    /// draft.set(Number::Fps," 10 ");
    /// assert!(matches!(draft.options(&base),Ok(recipe) if recipe.sample_fps==10),"trimmed rate");
    /// ```
    #[inline]
    pub fn options(
        &self,
        base: &Options,
    ) -> Result<Options, ConvertError> {
        let mut next = *base;
        let parse = |field| {
            self.text(field)
                .trim()
                .parse::<u32>()
                .map_err(|_invalid| ConvertError::Options)
        };
        next.sample_fps = parse(Number::Fps)?
            .try_into()
            .map_err(|_invalid| ConvertError::Options)?;
        next.trim_start_ms = parse(Number::Start)?;
        next.trim_end_ms = parse(Number::End)?;
        if let Some(sheet) = next.sheet.as_mut() {
            sheet.columns = parse(Number::Columns)?
                .try_into()
                .map_err(|_invalid| ConvertError::Options)?;
            sheet.rows = parse(Number::Rows)?
                .try_into()
                .map_err(|_invalid| ConvertError::Options)?;
            sheet.frame_ms = parse(Number::Frame)?
                .try_into()
                .map_err(|_invalid| ConvertError::Options)?;
        }
        next.validate()?;
        Ok(next)
    }
}

/// Operation feedback belongs to one accepted project, including its Editor owner.
///
/// # Examples
///
/// ```
/// use dashboard_configurator::artwork_draft::ProjectFeedback;
/// use dashboard_configurator::editor::Editor;
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let feedback = ProjectFeedback::new(&editor, "ready".into());
///     assert_eq!(feedback.text(&editor), "ready", "same editor");
/// }
/// ```
#[derive(Clone)]
pub struct ProjectFeedback {
    /// Accepted configuration identity, including the owning editor instance.
    owner: AcceptedConfigKey,
    /// Complete accepted-project revision, including startup/artwork changes.
    revision: Revision,
    /// Feedback retained for this exact project snapshot.
    text: String,
}

impl fmt::Debug for ProjectFeedback {
    /// Write bounded state metadata for `ProjectFeedback` to `f`.
    ///
    /// Feedback hides user text while retaining its size in
    /// [`worker_metadata_and_private_draft_text`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/artwork_draft.rs).
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("ProjectFeedback")
            .field("revision", &self.revision)
            .field("text_bytes", &self.text.len())
            .finish_non_exhaustive()
    }
}
impl ProjectFeedback {
    /// Returns owned feedback `text` bound to `editor`'s accepted identity/revision.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_configurator::artwork_draft::ProjectFeedback;
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// let separate = Editor::try_default();
    /// assert!(separate.is_ok(), "independent editor admitted");
    /// if let (Ok(editor), Ok(another_editor)) = (initial, separate) {
    ///     assert_ne!(editor.stamp(), another_editor.stamp(), "distinct owners");
    ///     let feedback = ProjectFeedback::new(&editor, "ready".into());
    ///     assert_eq!(feedback.text(&another_editor), "", "another owner");
    /// }
    /// ```
    #[inline]
    #[must_use = "Keep the captured input state."]
    pub const fn new(
        editor: &Editor,
        text: String,
    ) -> Self {
        Self {
            owner: editor.accepted_config_key(),
            revision: editor.accepted_revision(),
            text,
        }
    }

    /// Return stored feedback only while `editor` matches both identities; otherwise `""`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_configurator::artwork_draft::ProjectFeedback;
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// let separate = Editor::try_default();
    /// assert!(separate.is_ok(), "independent editor admitted");
    /// if let (Ok(editor), Ok(another_editor)) = (initial, separate) {
    ///     assert_ne!(editor.stamp(), another_editor.stamp(), "distinct owners");
    ///     let feedback = ProjectFeedback::new(&editor, "ready".into());
    ///     assert_eq!(feedback.text(&editor), "ready", "current snapshot");
    ///     assert_eq!(feedback.text(&another_editor), "", "stale owner");
    /// }
    /// ```
    #[inline]
    #[must_use = "Display the retained text."]
    pub fn text(
        &self,
        editor: &Editor,
    ) -> &str {
        if self.owner == editor.accepted_config_key() && self.revision == editor.accepted_revision() {
            &self.text
        } else {
            ""
        }
    }
}

#[cfg(test)]
mod tests {
    //! Worker wire identity and privacy of raw conversion drafts.
    use super::{Editor, Number, Numbers, Options, ProjectFeedback, WorkerSummary};
    use crate::fixture_checks::{Checked as _, check, check_eq};

    /// Keep a seven-element worker response, clip by byte length and never debug private text.
    ///
    /// # Errors
    /// Return a fixture, wire, redaction or input retention discrepancy.
    #[test]
    fn worker_metadata_and_private_draft_text() -> Result<(), String> {
        let metadata = "[320,240,2,200,1,true,180]";
        let summary: WorkerSummary = serde_json::from_str(metadata).checked()?;
        let converted = summary.with_asset(vec![1, 2]);
        check_eq!(converted.trim_end_ms, 180_u32);
        check_eq!(converted.zero_delay_frames, 1_u16);
        check_eq!(
            serde_json::to_string(&WorkerSummary::from(&converted)).checked()?,
            metadata
        );

        let mut draft = Numbers::new(&Options::default());
        let exact = "\u{e9}".repeat(16);
        for field in Number::ALL {
            draft.set(field, &exact);
            check_eq!(draft.text(field), exact);
        }
        draft.set(Number::Frame, &format!("{exact}x"));
        check_eq!(draft.text(Number::Frame), "[input exceeds limit]");
        check_eq!(draft.text(Number::Rows), exact);
        check!(!format!("{draft:?}").contains(&exact));
        let feedback = ProjectFeedback::new(&Editor::try_default().checked()?, exact.clone());
        let display = format!("{feedback:?}");
        check!(display.contains("text_bytes: 32"));
        check!(!display.contains(&exact));
        Ok(())
    }
}
